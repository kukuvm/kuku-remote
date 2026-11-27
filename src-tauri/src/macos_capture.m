#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <VideoToolbox/VideoToolbox.h>
#include <mach/mach_time.h>
#include <os/lock.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#define KUKU_H264_RING_CAP 16

typedef struct {
    uint8_t *data;
    size_t len;
    uint32_t width;
    uint32_t height;
    uint32_t seq;
    uint8_t isKey;
} KukuH264Slot;

@interface KukuMacCaptureOutput : NSObject <SCStreamOutput, SCStreamDelegate> {
@public
    os_unfair_lock _lock;
    uint8_t *_rgbaBuf;
    size_t _rgbaCap;
    uint32_t _width;
    uint32_t _height;
    uint32_t _seq;
    BOOL _active;
    uint32_t _displayId;
    uint32_t _targetFps;
    SCStream *_stream;
    dispatch_queue_t _sampleQueue;

    // Zero-copy SCStream CVImageBuffer -> VideoToolbox H.264 hardware pipeline
    os_unfair_lock _vtLock;
    VTCompressionSessionRef _vtSession;
    uint32_t _vtWidth;
    uint32_t _vtHeight;
    uint32_t _vtFps;
    uint32_t _vtBitrateBps;
    uint32_t _desiredBitrateBps;
    int64_t _vtFrameIndex;
    BOOL _preferH264;
    BOOL _forceKeyframe;
    uint64_t _lastRgbaCopyTick;
    KukuH264Slot _h264Ring[KUKU_H264_RING_CAP];
    size_t _h264Head;
    size_t _h264Count;
    uint32_t _h264Seq;
}
- (void)clearH264RingLocked;
- (void)pushH264AnnexB:(uint8_t *)bytes len:(size_t)len width:(uint32_t)w height:(uint32_t)h isKey:(uint8_t)isKey;
- (void)teardownVtSession;
@end

static void kuku_vt_apply_bitrate(VTCompressionSessionRef session, uint32_t bps) {
    if (!session) return;
    int32_t avgBps = (int32_t)bps;
    CFNumberRef avgNum = CFNumberCreate(NULL, kCFNumberSInt32Type, &avgBps);
    if (avgNum) {
        VTSessionSetProperty(session, kVTCompressionPropertyKey_AverageBitRate, avgNum);
        CFRelease(avgNum);
    }
    // Allow up to 2.8x burst so window drags / scrolling stay razor-sharp without QP=51 mosaic
    int32_t burstBytes = (int32_t)(((uint64_t)bps * 7ULL) / 20ULL);
    if (burstBytes < 131072) burstBytes = 131072;
    double periodSecs = 1.0;
    CFNumberRef bytesNum = CFNumberCreate(NULL, kCFNumberSInt32Type, &burstBytes);
    CFNumberRef secsNum = CFNumberCreate(NULL, kCFNumberFloat64Type, &periodSecs);
    if (bytesNum && secsNum) {
        const void *vals[2] = { bytesNum, secsNum };
        CFArrayRef limits = CFArrayCreate(NULL, vals, 2, &kCFTypeArrayCallBacks);
        if (limits) {
            VTSessionSetProperty(session, kVTCompressionPropertyKey_DataRateLimits, limits);
            CFRelease(limits);
        }
    }
    if (bytesNum) CFRelease(bytesNum);
    if (secsNum) CFRelease(secsNum);
}

static void kuku_vt_output_callback(
    void *outputCallbackRefCon,
    void *sourceFrameRefCon,
    OSStatus status,
    VTEncodeInfoFlags infoFlags,
    CMSampleBufferRef sampleBuffer
) {
    (void)sourceFrameRefCon;
    (void)infoFlags;
    if (status != noErr || !sampleBuffer || !outputCallbackRefCon) {
        return;
    }
    if (!CMSampleBufferDataIsReady(sampleBuffer)) {
        return;
    }
    KukuMacCaptureOutput *cap = (__bridge KukuMacCaptureOutput *)outputCallbackRefCon;

    uint8_t isKey = 1;
    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, false);
    if (attachments && CFArrayGetCount(attachments) > 0) {
        CFDictionaryRef dict = (CFDictionaryRef)CFArrayGetValueAtIndex(attachments, 0);
        if (dict && CFDictionaryContainsKey(dict, kCMSampleAttachmentKey_NotSync)) {
            CFBooleanRef notSync = (CFBooleanRef)CFDictionaryGetValue(dict, kCMSampleAttachmentKey_NotSync);
            if (notSync && CFBooleanGetValue(notSync)) {
                isKey = 0;
            }
        }
    }

    CMFormatDescriptionRef fmt = CMSampleBufferGetFormatDescription(sampleBuffer);
    if (!fmt) {
        return;
    }
    CMVideoDimensions dims = CMVideoFormatDescriptionGetDimensions(fmt);
    uint32_t outW = (uint32_t)(dims.width > 0 ? dims.width : 0);
    uint32_t outH = (uint32_t)(dims.height > 0 ? dims.height : 0);

    size_t paramCount = 0;
    int nalHdrLen = 4;
    OSStatus psStatus = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
        fmt, 0, NULL, NULL, &paramCount, &nalHdrLen
    );
    size_t naluLenBytes = (psStatus == noErr && nalHdrLen >= 1 && nalHdrLen <= 4) ? (size_t)nalHdrLen : 4;

    CMBlockBufferRef blockBuf = CMSampleBufferGetDataBuffer(sampleBuffer);
    if (!blockBuf) {
        return;
    }
    size_t lenAtOffset = 0;
    size_t totalLen = 0;
    char *dataPtr = NULL;
    if (CMBlockBufferGetDataPointer(blockBuf, 0, &lenAtOffset, &totalLen, &dataPtr) != kCMBlockBufferNoErr || totalLen == 0) {
        return;
    }

    uint8_t *ownedAvcc = NULL;
    const uint8_t *avcc = NULL;
    if (lenAtOffset >= totalLen && dataPtr != NULL) {
        avcc = (const uint8_t *)dataPtr;
    } else {
        ownedAvcc = (uint8_t *)malloc(totalLen);
        if (!ownedAvcc) return;
        if (CMBlockBufferCopyDataBytes(blockBuf, 0, totalLen, ownedAvcc) != kCMBlockBufferNoErr) {
            free(ownedAvcc);
            return;
        }
        avcc = ownedAvcc;
    }

    size_t estCap = totalLen + 256;
    uint8_t *annexB = (uint8_t *)malloc(estCap);
    if (!annexB) {
        if (ownedAvcc) free(ownedAvcc);
        return;
    }
    size_t pos = 0;

    static const uint8_t kStartCode[4] = { 0, 0, 0, 1 };

    if (isKey && psStatus == noErr) {
        for (size_t i = 0; i < paramCount; i++) {
            const uint8_t *pPtr = NULL;
            size_t pLen = 0;
            if (CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt, i, &pPtr, &pLen, NULL, NULL) == noErr
                && pPtr && pLen > 0) {
                if (pos + 4 + pLen > estCap) {
                    size_t nextCap = (pos + 4 + pLen) * 2;
                    uint8_t *grown = (uint8_t *)realloc(annexB, nextCap);
                    if (!grown) {
                        free(annexB);
                        if (ownedAvcc) free(ownedAvcc);
                        return;
                    }
                    annexB = grown;
                    estCap = nextCap;
                }
                memcpy(annexB + pos, kStartCode, 4);
                pos += 4;
                memcpy(annexB + pos, pPtr, pLen);
                pos += pLen;
            }
        }
    }

    size_t offset = 0;
    while (offset + naluLenBytes <= totalLen) {
        size_t naluLen = 0;
        for (size_t b = 0; b < naluLenBytes; b++) {
            naluLen = (naluLen << 8) | (size_t)avcc[offset + b];
        }
        offset += naluLenBytes;
        if (naluLen == 0 || offset + naluLen > totalLen) {
            break;
        }
        if (pos + 4 + naluLen > estCap) {
            size_t nextCap = (pos + 4 + naluLen) * 2;
            uint8_t *grown = (uint8_t *)realloc(annexB, nextCap);
            if (!grown) {
                free(annexB);
                if (ownedAvcc) free(ownedAvcc);
                return;
            }
            annexB = grown;
            estCap = nextCap;
        }
        memcpy(annexB + pos, kStartCode, 4);
        pos += 4;
        memcpy(annexB + pos, avcc + offset, naluLen);
        pos += naluLen;
        offset += naluLen;
    }

    if (ownedAvcc) {
        free(ownedAvcc);
    }
    if (pos == 0) {
        free(annexB);
        return;
    }

    [cap pushH264AnnexB:annexB len:pos width:outW height:outH isKey:isKey];
}

static inline void kuku_bgra_to_rgba_row_u32(const uint8_t *srcRow, uint8_t *dstRow, size_t width) {
    const uint32_t *src32 = (const uint32_t *)srcRow;
    uint32_t *dst32 = (uint32_t *)dstRow;
    for (size_t x = 0; x < width; x++) {
        uint32_t px = src32[x];
        // Little-endian BGRA [B,G,R,A] -> RGBA [R,G,B,255]
        dst32[x] = ((px & 0x000000FFu) << 16)
            | (px & 0x0000FF00u)
            | ((px >> 16) & 0x000000FFu)
            | 0xFF000000u;
    }
}

@implementation KukuMacCaptureOutput

- (instancetype)init {
    self = [super init];
    if (self) {
        _lock = OS_UNFAIR_LOCK_INIT;
        _vtLock = OS_UNFAIR_LOCK_INIT;
        _rgbaBuf = NULL;
        _rgbaCap = 0;
        _width = 0;
        _height = 0;
        _seq = 0;
        _active = NO;
        _displayId = 0;
        _targetFps = 60;
        _sampleQueue = dispatch_queue_create("com.kukuvm.remote.scstream", DISPATCH_QUEUE_SERIAL);
        _vtSession = NULL;
        _vtWidth = 0;
        _vtHeight = 0;
        _vtFps = 60;
        _vtBitrateBps = 5000000;
        _desiredBitrateBps = 5000000;
        _vtFrameIndex = 0;
        _preferH264 = YES;
        _forceKeyframe = YES;
        _lastRgbaCopyTick = 0;
        memset(_h264Ring, 0, sizeof(_h264Ring));
        _h264Head = 0;
        _h264Count = 0;
        _h264Seq = 0;
    }
    return self;
}

- (void)clearH264RingLocked {
    for (size_t i = 0; i < KUKU_H264_RING_CAP; i++) {
        if (_h264Ring[i].data) {
            free(_h264Ring[i].data);
            _h264Ring[i].data = NULL;
            _h264Ring[i].len = 0;
        }
    }
    _h264Head = 0;
    _h264Count = 0;
}

- (void)pushH264AnnexB:(uint8_t *)bytes len:(size_t)len width:(uint32_t)w height:(uint32_t)h isKey:(uint8_t)isKey {
    os_unfair_lock_lock(&_lock);
    if (isKey) {
        // Fresh IDR supersedes stale GOPs so viewers never decode outdated frames
        [self clearH264RingLocked];
    } else if (_h264Count >= KUKU_H264_RING_CAP) {
        if (_h264Ring[_h264Head].data) {
            free(_h264Ring[_h264Head].data);
            _h264Ring[_h264Head].data = NULL;
            _h264Ring[_h264Head].len = 0;
        }
        _h264Head = (_h264Head + 1) % KUKU_H264_RING_CAP;
        _h264Count -= 1;
    }
    _h264Seq += 1;
    if (_h264Seq == 0) {
        _h264Seq = 1;
    }
    size_t idx = (_h264Head + _h264Count) % KUKU_H264_RING_CAP;
    _h264Ring[idx].data = bytes;
    _h264Ring[idx].len = len;
    _h264Ring[idx].width = w;
    _h264Ring[idx].height = h;
    _h264Ring[idx].seq = _h264Seq;
    _h264Ring[idx].isKey = isKey;
    _h264Count += 1;
    os_unfair_lock_unlock(&_lock);
}

- (void)teardownVtSession {
    os_unfair_lock_lock(&_vtLock);
    VTCompressionSessionRef old = _vtSession;
    _vtSession = NULL;
    _vtWidth = 0;
    _vtHeight = 0;
    _vtFrameIndex = 0;
    os_unfair_lock_unlock(&_vtLock);
    if (old) {
        VTCompressionSessionInvalidate(old);
        CFRelease(old);
    }
}

- (BOOL)ensureVtSessionForWidth:(uint32_t)w height:(uint32_t)h fps:(uint32_t)fps bitrate:(uint32_t)bps {
    uint32_t evenW = (w & ~1u);
    uint32_t evenH = (h & ~1u);
    if (evenW < 16) evenW = 16;
    if (evenH < 16) evenH = 16;
    if (fps < 10) fps = 10;
    if (fps > 120) fps = 120;
    if (bps < 250000) bps = 250000;
    if (bps > 20000000) bps = 20000000;

    if (_vtSession && _vtWidth == evenW && _vtHeight == evenH) {
        int64_t diff = (int64_t)bps - (int64_t)_vtBitrateBps;
        if (diff < 0) diff = -diff;
        if (diff >= 50000) {
            _vtBitrateBps = bps;
            kuku_vt_apply_bitrate(_vtSession, bps);
        }
        return YES;
    }

    if (_vtSession) {
        VTCompressionSessionInvalidate(_vtSession);
        CFRelease(_vtSession);
        _vtSession = NULL;
    }

    VTCompressionSessionRef session = NULL;
    OSStatus st = VTCompressionSessionCreate(
        NULL,
        (int32_t)evenW,
        (int32_t)evenH,
        kCMVideoCodecType_H264,
        NULL,
        NULL,
        NULL,
        kuku_vt_output_callback,
        (__bridge void *)self,
        &session
    );
    if (st != noErr || !session) {
        return NO;
    }

    VTSessionSetProperty(session, kVTCompressionPropertyKey_RealTime, kCFBooleanTrue);
    VTSessionSetProperty(session, kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse);
    VTSessionSetProperty(session, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_Baseline_AutoLevel);

    int32_t expFps = (int32_t)fps;
    CFNumberRef fpsNum = CFNumberCreate(NULL, kCFNumberSInt32Type, &expFps);
    if (fpsNum) {
        VTSessionSetProperty(session, kVTCompressionPropertyKey_ExpectedFrameRate, fpsNum);
        CFRelease(fpsNum);
    }
    int32_t gop = (int32_t)(fps * 2);
    if (gop < 30) gop = 30;
    if (gop > 240) gop = 240;
    CFNumberRef gopNum = CFNumberCreate(NULL, kCFNumberSInt32Type, &gop);
    if (gopNum) {
        VTSessionSetProperty(session, kVTCompressionPropertyKey_MaxKeyFrameInterval, gopNum);
        CFRelease(gopNum);
    }
    kuku_vt_apply_bitrate(session, bps);

    if (VTCompressionSessionPrepareToEncodeFrames(session) != noErr) {
        VTCompressionSessionInvalidate(session);
        CFRelease(session);
        return NO;
    }

    _vtSession = session;
    _vtWidth = evenW;
    _vtHeight = evenH;
    _vtFps = fps;
    _vtBitrateBps = bps;
    _vtFrameIndex = 0;
    return YES;
}

- (void)dealloc {
    [self teardownVtSession];
    os_unfair_lock_lock(&_lock);
    [self clearH264RingLocked];
    if (_rgbaBuf) {
        free(_rgbaBuf);
        _rgbaBuf = NULL;
        _rgbaCap = 0;
    }
    os_unfair_lock_unlock(&_lock);
}

- (void)stream:(SCStream *)stream
didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer
        ofType:(SCStreamOutputType)type {
    (void)stream;
    if (type != SCStreamOutputTypeScreen || !sampleBuffer || !CMSampleBufferIsValid(sampleBuffer)) {
        return;
    }
    CVImageBufferRef imageBuf = CMSampleBufferGetImageBuffer(sampleBuffer);
    if (!imageBuf) {
        return;
    }
    size_t w = CVPixelBufferGetWidth(imageBuf);
    size_t h = CVPixelBufferGetHeight(imageBuf);
    if (w == 0 || h == 0) {
        return;
    }

    os_unfair_lock_lock(&_lock);
    BOOL wantH264 = _preferH264;
    BOOL forceKey = _forceKeyframe;
    if (forceKey) {
        _forceKeyframe = NO;
    }
    uint32_t desiredBps = _desiredBitrateBps;
    uint32_t targetFps = _targetFps;
    BOOL haveRgbaYet = (_seq > 0);
    os_unfair_lock_unlock(&_lock);

    BOOL h264Encoded = NO;
    if (wantH264) {
        os_unfair_lock_lock(&_vtLock);
        if ([self ensureVtSessionForWidth:(uint32_t)w height:(uint32_t)h fps:targetFps bitrate:desiredBps]) {
            CMTime pts = CMTimeMake(_vtFrameIndex, (int32_t)_vtFps);
            _vtFrameIndex += 1;
            CFDictionaryRef frameProps = NULL;
            if (forceKey || _vtFrameIndex == 1) {
                const void *keys[1] = { kVTEncodeFrameOptionKey_ForceKeyFrame };
                const void *vals[1] = { kCFBooleanTrue };
                frameProps = CFDictionaryCreate(
                    NULL, keys, vals, 1,
                    &kCFTypeDictionaryKeyCallBacks,
                    &kCFTypeDictionaryValueCallBacks
                );
            }
            VTEncodeInfoFlags infoFlags = 0;
            OSStatus encSt = VTCompressionSessionEncodeFrame(
                _vtSession,
                imageBuf,
                pts,
                kCMTimeInvalid,
                frameProps,
                NULL,
                &infoFlags
            );
            if (frameProps) {
                CFRelease(frameProps);
            }
            if (encSt == noErr) {
                h264Encoded = YES;
            }
        }
        os_unfair_lock_unlock(&_vtLock);
    }

    // Zero-copy win: when hardware H.264 is active, skip CPU BGRA->RGBA copy on 99% of frames!
    // Only refresh the RGBA cache on the very first frame (or every ~2s for thumbnail RPCs),
    // or on every frame when the remote client falls back to RGBA/RGB565.
    uint64_t nowTick = mach_continuous_time();
    BOOL needRgbaCopy = !h264Encoded || !haveRgbaYet;
    if (!needRgbaCopy) {
        // Rough ~2s check (mach_continuous_time is 24MHz on Apple Silicon => ~48M ticks = 2s)
        if (nowTick - _lastRgbaCopyTick > 48000000ULL) {
            needRgbaCopy = YES;
        }
    }
    if (!needRgbaCopy) {
        return;
    }
    _lastRgbaCopyTick = nowTick;

    if (CVPixelBufferLockBaseAddress(imageBuf, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
        return;
    }
    size_t bpr = CVPixelBufferGetBytesPerRow(imageBuf);
    const uint8_t *base = (const uint8_t *)CVPixelBufferGetBaseAddress(imageBuf);

    if (base != NULL && bpr >= w * 4) {
        size_t needed = w * h * 4;
        os_unfair_lock_lock(&_lock);
        if (_rgbaCap < needed) {
            uint8_t *nextBuf = (uint8_t *)realloc(_rgbaBuf, needed);
            if (nextBuf) {
                _rgbaBuf = nextBuf;
                _rgbaCap = needed;
            }
        }
        if (_rgbaBuf && _rgbaCap >= needed) {
            for (size_t y = 0; y < h; y++) {
                kuku_bgra_to_rgba_row_u32(base + y * bpr, _rgbaBuf + y * w * 4, w);
            }
            _width = (uint32_t)w;
            _height = (uint32_t)h;
            _seq += 1;
            if (_seq == 0) {
                _seq = 1;
            }
        }
        os_unfair_lock_unlock(&_lock);
    }

    CVPixelBufferUnlockBaseAddress(imageBuf, kCVPixelBufferLock_ReadOnly);
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    (void)stream;
    (void)error;
    os_unfair_lock_lock(&_lock);
    _active = NO;
    os_unfair_lock_unlock(&_lock);
}

@end

static KukuMacCaptureOutput *gCapture = nil;
static os_unfair_lock gInitLock = OS_UNFAIR_LOCK_INIT;
static os_unfair_lock gPermProbeLock = OS_UNFAIR_LOCK_INIT;
static volatile int gScreenCaptureConfirmed = 0;
static volatile int gScreenCaptureRequested = 0;
static volatile int gScreenCaptureProbeInFlight = 0;
static CFAbsoluteTime gLastScreenCaptureProbeAt = 0.0;
static NSString * const kKukuScreenCapturePromptedKey = @"kuku.screenCapturePromptedOnce";

static KukuMacCaptureOutput *kuku_get_capture_singleton(void) {
    os_unfair_lock_lock(&gInitLock);
    if (!gCapture) {
        gCapture = [[KukuMacCaptureOutput alloc] init];
    }
    KukuMacCaptureOutput *inst = gCapture;
    os_unfair_lock_unlock(&gInitLock);
    return inst;
}

static int kuku_probe_sck_sync_ms(int timeout_ms) {
    __block int granted = 0;
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    [SCShareableContent getShareableContentExcludingDesktopWindows:YES
                                               onScreenWindowsOnly:YES
                                                 completionHandler:^(SCShareableContent * _Nullable content, NSError * _Nullable error) {
        if (!error && content && content.displays.count > 0) {
            granted = 1;
            gScreenCaptureConfirmed = 1;
        }
        dispatch_semaphore_signal(sem);
    }];
    dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)timeout_ms * NSEC_PER_MSEC));
    return granted;
}

static void kuku_trigger_async_sck_probe_if_prompted(void) {
    if (gScreenCaptureConfirmed) {
        return;
    }
    BOOL promptedBefore = (gScreenCaptureRequested != 0)
        || [[NSUserDefaults standardUserDefaults] boolForKey:kKukuScreenCapturePromptedKey];
    if (!promptedBefore) {
        return;
    }
    CFAbsoluteTime now = CFAbsoluteTimeGetCurrent();
    os_unfair_lock_lock(&gPermProbeLock);
    if (gScreenCaptureProbeInFlight || (now - gLastScreenCaptureProbeAt) < 0.65) {
        os_unfair_lock_unlock(&gPermProbeLock);
        return;
    }
    gScreenCaptureProbeInFlight = 1;
    gLastScreenCaptureProbeAt = now;
    os_unfair_lock_unlock(&gPermProbeLock);

    [SCShareableContent getShareableContentExcludingDesktopWindows:YES
                                               onScreenWindowsOnly:YES
                                                 completionHandler:^(SCShareableContent * _Nullable content, NSError * _Nullable error) {
        if (!error && content && content.displays.count > 0) {
            gScreenCaptureConfirmed = 1;
        }
        os_unfair_lock_lock(&gPermProbeLock);
        gScreenCaptureProbeInFlight = 0;
        os_unfair_lock_unlock(&gPermProbeLock);
    }];
}

int kuku_macos_preflight_screen_capture(void) {
    if (gScreenCaptureConfirmed) {
        return 1;
    }
    if (CGPreflightScreenCaptureAccess()) {
        gScreenCaptureConfirmed = 1;
        return 1;
    }
    // `CGPreflightScreenCaptureAccess()` caches `false` for the lifetime of a process launched
    // before Screen Recording was toggled ON. Once the user has initiated authorization, probe
    // `SCShareableContent` asynchronously so toggling the switch ON is detected within <0.8s
    // without restarting the app and without ever popping an unrequested dialog on first launch.
    kuku_trigger_async_sck_probe_if_prompted();
    return gScreenCaptureConfirmed ? 1 : 0;
}

int kuku_macos_probe_screen_capture_live(void) {
    if (gScreenCaptureConfirmed || CGPreflightScreenCaptureAccess()) {
        gScreenCaptureConfirmed = 1;
        return 1;
    }
    BOOL promptedBefore = (gScreenCaptureRequested != 0)
        || [[NSUserDefaults standardUserDefaults] boolForKey:kKukuScreenCapturePromptedKey];
    if (!promptedBefore) {
        return 0;
    }
    return kuku_probe_sck_sync_ms(350);
}

int kuku_macos_request_screen_capture(void) {
    gScreenCaptureRequested = 1;
    [[NSUserDefaults standardUserDefaults] setBool:YES forKey:kKukuScreenCapturePromptedKey];
    [[NSUserDefaults standardUserDefaults] synchronize];
    if (gScreenCaptureConfirmed || CGPreflightScreenCaptureAccess()) {
        gScreenCaptureConfirmed = 1;
        return 1;
    }
    BOOL ok = CGRequestScreenCaptureAccess();
    if (ok) {
        gScreenCaptureConfirmed = 1;
        return 1;
    }
    return 0;
}

int kuku_macos_is_accessibility_trusted(void) {
    NSDictionary *opts = @{(__bridge id)kAXTrustedCheckOptionPrompt : @NO};
    return AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)opts) ? 1 : 0;
}

int kuku_macos_prompt_accessibility(void) {
    NSDictionary *opts = @{(__bridge id)kAXTrustedCheckOptionPrompt : @YES};
    return AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)opts) ? 1 : 0;
}

int kuku_macos_capture_start(uint32_t display_id, uint32_t max_w, uint32_t max_h, uint32_t fps) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_lock);
    BOOL alreadySame = cap->_active && cap->_displayId == display_id && cap->_stream != nil;
    os_unfair_lock_unlock(&cap->_lock);
    if (alreadySame) {
        return 0;
    }

    // Stop previous stream cleanly if switching monitors
    SCStream *oldStream = nil;
    os_unfair_lock_lock(&cap->_lock);
    oldStream = cap->_stream;
    cap->_stream = nil;
    cap->_active = NO;
    cap->_forceKeyframe = YES;
    [cap clearH264RingLocked];
    os_unfair_lock_unlock(&cap->_lock);
    [cap teardownVtSession];
    if (oldStream) {
        [oldStream stopCaptureWithCompletionHandler:^(NSError * _Nullable err) { (void)err; }];
    }

    __block int resultCode = -2;
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);

    [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                               onScreenWindowsOnly:YES
                                                 completionHandler:^(SCShareableContent * _Nullable content, NSError * _Nullable error) {
        if (error || !content || content.displays.count == 0) {
            resultCode = -3;
            dispatch_semaphore_signal(sem);
            return;
        }
        SCDisplay *target = nil;
        for (SCDisplay *d in content.displays) {
            if (d.displayID == display_id) {
                target = d;
                break;
            }
        }
        if (!target) {
            target = content.displays.firstObject;
        }

        uint32_t srcW = (uint32_t)target.width;
        uint32_t srcH = (uint32_t)target.height;
        if (srcW == 0) srcW = 1280;
        if (srcH == 0) srcH = 720;

        uint32_t outW = srcW;
        uint32_t outH = srcH;
        if (max_w > 0 && outW > max_w) {
            double scale = (double)max_w / (double)outW;
            outW = max_w;
            outH = (uint32_t)((double)outH * scale);
        }
        if (max_h > 0 && outH > max_h) {
            double scale = (double)max_h / (double)outH;
            outH = max_h;
            outW = (uint32_t)((double)outW * scale);
        }
        outW = (outW & ~1u);
        outH = (outH & ~1u);
        if (outW < 320) outW = 320;
        if (outH < 240) outH = 240;

        uint32_t clampedFps = fps;
        if (clampedFps < 10) clampedFps = 10;
        if (clampedFps > 120) clampedFps = 120;

        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:target excludingWindows:@[]];
        SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
        cfg.width = outW;
        cfg.height = outH;
        cfg.pixelFormat = kCVPixelFormatType_32BGRA;
        // Never bake the host OS cursor into the video stream: clients render their own 0ms local
        // cursor (native CSS cursor on desktop, single virtual cursor on mobile) via OP_CURSOR_SHAPE_SYNC.
        cfg.showsCursor = NO;
        cfg.capturesAudio = NO;
        cfg.queueDepth = 2;
        cfg.minimumFrameInterval = CMTimeMake(1, (int32_t)clampedFps);

        SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:cfg delegate:cap];
        NSError *addErr = nil;
        if (![stream addStreamOutput:cap type:SCStreamOutputTypeScreen sampleHandlerQueue:cap->_sampleQueue error:&addErr]) {
            resultCode = -4;
            dispatch_semaphore_signal(sem);
            return;
        }

        [stream startCaptureWithCompletionHandler:^(NSError * _Nullable startErr) {
            if (startErr) {
                resultCode = -5;
            } else {
                gScreenCaptureConfirmed = 1;
                os_unfair_lock_lock(&cap->_lock);
                cap->_stream = stream;
                cap->_displayId = target.displayID;
                cap->_targetFps = clampedFps;
                cap->_active = YES;
                cap->_forceKeyframe = YES;
                os_unfair_lock_unlock(&cap->_lock);
                resultCode = 0;
            }
            dispatch_semaphore_signal(sem);
        }];
    }];

    dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(3 * NSEC_PER_SEC)));
    return resultCode;
}

void kuku_macos_capture_stop(void) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    SCStream *oldStream = nil;
    os_unfair_lock_lock(&cap->_lock);
    oldStream = cap->_stream;
    cap->_stream = nil;
    cap->_active = NO;
    [cap clearH264RingLocked];
    os_unfair_lock_unlock(&cap->_lock);
    [cap teardownVtSession];
    if (oldStream) {
        [oldStream stopCaptureWithCompletionHandler:^(NSError * _Nullable err) { (void)err; }];
    }
}

void kuku_macos_capture_set_h264_mode(int enabled) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_lock);
    BOOL next = (enabled != 0);
    if (cap->_preferH264 != next) {
        cap->_preferH264 = next;
        cap->_forceKeyframe = YES;
        if (!next) {
            [cap clearH264RingLocked];
        }
    }
    os_unfair_lock_unlock(&cap->_lock);
}

void kuku_macos_capture_set_h264_bitrate(uint32_t bitrate_bps) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    if (bitrate_bps < 250000) bitrate_bps = 250000;
    if (bitrate_bps > 20000000) bitrate_bps = 20000000;
    os_unfair_lock_lock(&cap->_lock);
    cap->_desiredBitrateBps = bitrate_bps;
    os_unfair_lock_unlock(&cap->_lock);
}

void kuku_macos_capture_request_h264_keyframe(void) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_lock);
    cap->_forceKeyframe = YES;
    os_unfair_lock_unlock(&cap->_lock);
}

int kuku_macos_capture_take_h264(
    uint32_t after_seq,
    uint32_t *out_w,
    uint32_t *out_h,
    uint32_t *out_seq,
    uint8_t *out_is_key,
    uint8_t **out_ptr,
    size_t *out_len
) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_lock);
    if (cap->_h264Count == 0) {
        os_unfair_lock_unlock(&cap->_lock);
        return 0;
    }

    KukuH264Slot *chosen = NULL;
    if (after_seq == 0) {
        // Pick newest IDR keyframe for instant TTFF
        for (size_t i = cap->_h264Count; i > 0; i--) {
            size_t idx = (cap->_h264Head + i - 1) % KUKU_H264_RING_CAP;
            if (cap->_h264Ring[idx].isKey && cap->_h264Ring[idx].data && cap->_h264Ring[idx].len > 0) {
                chosen = &cap->_h264Ring[idx];
                break;
            }
        }
        if (!chosen) {
            cap->_forceKeyframe = YES;
            os_unfair_lock_unlock(&cap->_lock);
            return 0;
        }
    } else {
        // Fast catch-up: if a newer IDR keyframe exists after `after_seq`, jump straight to it
        for (size_t i = cap->_h264Count; i > 0; i--) {
            size_t idx = (cap->_h264Head + i - 1) % KUKU_H264_RING_CAP;
            KukuH264Slot *s = &cap->_h264Ring[idx];
            if (s->seq > after_seq && s->isKey && s->data && s->len > 0) {
                chosen = s;
                break;
            }
        }
        if (!chosen) {
            for (size_t i = 0; i < cap->_h264Count; i++) {
                size_t idx = (cap->_h264Head + i) % KUKU_H264_RING_CAP;
                KukuH264Slot *s = &cap->_h264Ring[idx];
                if (s->seq > after_seq && s->data && s->len > 0) {
                    chosen = s;
                    break;
                }
            }
        }
    }

    if (!chosen) {
        os_unfair_lock_unlock(&cap->_lock);
        return 0;
    }

    uint8_t *copy = (uint8_t *)malloc(chosen->len);
    if (!copy) {
        os_unfair_lock_unlock(&cap->_lock);
        return 0;
    }
    memcpy(copy, chosen->data, chosen->len);
    *out_w = chosen->width;
    *out_h = chosen->height;
    *out_seq = chosen->seq;
    *out_is_key = chosen->isKey;
    *out_ptr = copy;
    *out_len = chosen->len;
    os_unfair_lock_unlock(&cap->_lock);
    return 1;
}

int kuku_macos_capture_is_active(void) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_lock);
    int act = cap->_active ? 1 : 0;
    os_unfair_lock_unlock(&cap->_lock);
    return act;
}

uint32_t kuku_macos_capture_latest_seq(void) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_lock);
    uint32_t seq = cap->_seq;
    os_unfair_lock_unlock(&cap->_lock);
    return seq;
}

uint32_t kuku_macos_capture_latest_h264_seq(void) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_lock);
    uint32_t seq = cap->_h264Seq;
    os_unfair_lock_unlock(&cap->_lock);
    return seq;
}

/// Copies the latest captured RGBA frame into a newly malloc'd buffer returned via `*out_ptr`.
/// Caller MUST free `*out_ptr` via `kuku_macos_free_buffer`. Returns `1` on new frame, `0` otherwise.
int kuku_macos_capture_take_rgba(
    uint32_t since_seq,
    uint32_t *out_w,
    uint32_t *out_h,
    uint32_t *out_seq,
    uint8_t **out_ptr,
    size_t *out_len
) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_lock);
    if (!cap->_rgbaBuf || cap->_width == 0 || cap->_height == 0 || cap->_seq == 0 || cap->_seq == since_seq) {
        os_unfair_lock_unlock(&cap->_lock);
        return 0;
    }
    size_t len = (size_t)cap->_width * (size_t)cap->_height * 4;
    uint8_t *copy = (uint8_t *)malloc(len);
    if (!copy) {
        os_unfair_lock_unlock(&cap->_lock);
        return 0;
    }
    memcpy(copy, cap->_rgbaBuf, len);
    *out_w = cap->_width;
    *out_h = cap->_height;
    *out_seq = cap->_seq;
    *out_ptr = copy;
    *out_len = len;
    os_unfair_lock_unlock(&cap->_lock);
    return 1;
}

void kuku_macos_free_buffer(uint8_t *ptr) {
    if (ptr) {
        free(ptr);
    }
}

/// Returns compact `CursorShapeKind` (`0..=12`) for the current system cursor on macOS.
/// Cached & throttled to 25Hz (40ms) with precomputed reference TIFFs so cursor sync costs ~0% CPU
/// instead of re-encoding 9 NSImage TIFF streams on every server loop tick.
uint8_t kuku_macos_current_cursor_shape(void) {
    static os_unfair_lock sCursorLock = OS_UNFAIR_LOCK_INIT;
    static uint64_t sLastCheckNs = 0;
    static uint8_t sLastKind = 0;
    static uintptr_t sLastCursorPtr = 0;
    static mach_timebase_info_data_t sTimebase = { 0, 0 };
    static NSData *sRefTiffs[8] = { nil };
    static const uint8_t sRefKinds[8] = { 1, 2, 3, 4, 5, 6, 7, 10 };
    static dispatch_once_t sOnce;
    dispatch_once(&sOnce, ^{
        mach_timebase_info(&sTimebase);
        @autoreleasepool {
            NSCursor *refs[8] = {
                [NSCursor pointingHandCursor],
                [NSCursor IBeamCursor],
                [NSCursor crosshairCursor],
                [NSCursor openHandCursor],
                [NSCursor closedHandCursor],
                [NSCursor resizeLeftRightCursor],
                [NSCursor resizeUpDownCursor],
                [NSCursor operationNotAllowedCursor],
            };
            for (size_t i = 0; i < 8; i++) {
                NSImage *img = refs[i] ? refs[i].image : nil;
                sRefTiffs[i] = img ? [img TIFFRepresentation] : nil;
            }
        }
    });

    uint64_t nowTicks = mach_continuous_time();
    uint64_t nowNs = (sTimebase.denom > 0)
        ? ((nowTicks * (uint64_t)sTimebase.numer) / (uint64_t)sTimebase.denom)
        : (nowTicks * 41ULL);

    os_unfair_lock_lock(&sCursorLock);
    if (sLastCheckNs != 0 && (nowNs - sLastCheckNs) < 40000000ULL) {
        uint8_t cached = sLastKind;
        os_unfair_lock_unlock(&sCursorLock);
        return cached;
    }
    sLastCheckNs = nowNs;
    uintptr_t prevPtr = sLastCursorPtr;
    uint8_t prevKind = sLastKind;
    os_unfair_lock_unlock(&sCursorLock);

    @autoreleasepool {
        NSCursor *cur = [NSCursor currentSystemCursor];
        if (!cur) {
            os_unfair_lock_lock(&sCursorLock);
            sLastCursorPtr = 0;
            sLastKind = 0;
            os_unfair_lock_unlock(&sCursorLock);
            return 0;
        }
        uintptr_t curPtr = (uintptr_t)(__bridge void *)cur;
        if (curPtr != 0 && curPtr == prevPtr) {
            return prevKind;
        }
        uint8_t detected = 0;
        NSImage *img = cur.image;
        NSData *curTiff = img ? [img TIFFRepresentation] : nil;
        if (curTiff) {
            for (size_t i = 0; i < 8; i++) {
                if (sRefTiffs[i] && [curTiff isEqualToData:sRefTiffs[i]]) {
                    detected = sRefKinds[i];
                    break;
                }
            }
        }
        os_unfair_lock_lock(&sCursorLock);
        sLastCursorPtr = curPtr;
        sLastKind = detected;
        os_unfair_lock_unlock(&sCursorLock);
        return detected;
    }
}
