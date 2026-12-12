#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <VideoToolbox/VideoToolbox.h>
#include <dlfcn.h>
#include <mach/mach_time.h>
#include <os/lock.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include <time.h>

extern int CGSCurrentCursorSeed(void) __attribute__((weak_import));

#define KUKU_H264_RING_CAP 96
#define KUKU_AUDIO_PCM_RING_CAP 32
#define KUKU_AUDIO_FRAME_SAMPLES 480
#define KUKU_AUDIO_PCM_LEN 960

typedef struct {
    uint8_t *data;
    size_t len;
    uint32_t width;
    uint32_t height;
    uint32_t seq;
    uint8_t isKey;
    uint8_t isHevc;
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
    uint64_t _streamGen;
    uint32_t _displayId;
    uint32_t _srcDisplayW;
    uint32_t _srcDisplayH;
    uint32_t _configuredOutW;
    uint32_t _configuredOutH;
    uint32_t _maxShortEdge;
    uint32_t _targetFps;
    BOOL _fpsExplicitlySet;
    SCStream *_stream;
    SCContentFilter *_activeFilter;
    NSSet<NSNumber *> *_excludedWindowIds;
    uint64_t _lastExclusionCheckNs;
    uint64_t _lastPollNs;
    uint64_t _rgbaSubscriberUntilNs;
    BOOL _filterRefreshPending;
    dispatch_semaphore_t _firstFrameSem;
    dispatch_queue_t _lifecycleQueue;
    dispatch_queue_t _sampleQueue;
    CVPixelBufferRef _lastPixelBuf;

    // Zero-copy SCStream CVImageBuffer -> VideoToolbox HEVC/H.264 hardware pipeline
    os_unfair_lock _vtLock;
    VTCompressionSessionRef _vtSession;
    uint32_t _vtWidth;
    uint32_t _vtHeight;
    uint32_t _vtFps;
    uint32_t _vtBitrateBps;
    uint32_t _desiredBitrateBps;
    int64_t _vtFrameIndex;
    int64_t _lastVtPtsUs;
    uint64_t _lastVtEncodeNs;
    BOOL _preferH264;
    BOOL _preferHevc;
    BOOL _vtIsHevc;
    BOOL _forceKeyframe;
    BOOL _awaitingKeyframe;
    BOOL _idrDispatchPending;
    BOOL _lastIdrIsHevc;
    uint64_t _lastIdrEmitNs;
    uint64_t _lastOverflowIdrNs;
    uint8_t _idleSettleLeft;
    CGPoint _lastCursorPt;
    int _lastCursorSeed;
    uint64_t _lastRgbaCopyTick;
    KukuH264Slot _h264Ring[KUKU_H264_RING_CAP];
    size_t _h264Head;
    size_t _h264Count;
    uint32_t _h264Seq;
    uint32_t _highestTakenSeq;

    // Virtual pre-mute digital system audio mix tap (`SCStreamOutputTypeAudio` @ 48kHz -> 24kHz stereo PCM16)
    dispatch_queue_t _audioQueue;
    int16_t _audioAccum[KUKU_AUDIO_PCM_LEN];
    size_t _audioAccumFrames;
}
- (void)clearH264RingLocked;
- (void)copyPixelBufferToRgbaCache:(CVPixelBufferRef)imageBuf;
- (void)pushVideoAnnexB:(uint8_t *)bytes len:(size_t)len width:(uint32_t)w height:(uint32_t)h isKey:(uint8_t)isKey isHevc:(uint8_t)isHevc;
- (BOOL)encodePixelBuffer:(CVPixelBufferRef)imageBuf forceKey:(BOOL)forceKey wantHevc:(BOOL)wantHevc targetFps:(uint32_t)targetFps desiredBps:(uint32_t)desiredBps;
- (void)ingestScreenSampleBuffer:(CMSampleBufferRef)sampleBuffer fromStream:(SCStream *)stream;
- (void)handleAudioSampleBuffer:(CMSampleBufferRef)sampleBuffer;
- (void)teardownVtSession;
@end

static void kuku_compute_scstream_dims(
    uint32_t srcW,
    uint32_t srcH,
    uint32_t maxShortEdge,
    BOOL preferHevc,
    uint32_t *outW,
    uint32_t *outH
) {
    (void)preferHevc;
    uint32_t w = srcW > 0 ? srcW : 1280;
    uint32_t h = srcH > 0 ? srcH : 720;
    uint32_t srcShort = w < h ? w : h;
    uint32_t srcLong = w > h ? w : h;
    // Allow full 4096-px silicon ceiling for BOTH HEVC and H.264 when `maxShortEdge == 0`
    // (`Original` / Direct LAN) so Windows & Android H.264 controllers stream native 4K Retina!
    uint32_t maxLongEdge = 4096u;
    if (maxShortEdge > 0) {
        uint32_t effShort = maxShortEdge < 720u ? 720u : (maxShortEdge > 4096u ? 4096u : maxShortEdge);
        if (effShort >= 1440u && srcShort <= 1600u && srcLong <= 2560u) {
            uint32_t preserveW = (w & ~1u);
            uint32_t preserveH = (h & ~1u);
            if (preserveW < 240u) preserveW = 240u;
            if (preserveH < 240u) preserveH = 240u;
            *outW = preserveW;
            *outH = preserveH;
            return;
        }
        uint64_t boundLong = (effShort <= 1088u)
            ? (((uint64_t)effShort * 16ULL) / 9ULL)
            : (((uint64_t)effShort * 22ULL) / 9ULL);
        if (boundLong < (uint64_t)effShort) {
            boundLong = (uint64_t)effShort;
        }
        uint64_t longCeil = (effShort <= 1088u) ? 1920ULL : 4096ULL;
        if (boundLong > longCeil) {
            boundLong = longCeil;
        }
        maxLongEdge = (uint32_t)boundLong;
        maxShortEdge = effShort;
    }
    uint32_t longEdge = w > h ? w : h;
    if (longEdge > maxLongEdge && longEdge > 0) {
        double scale = (double)maxLongEdge / (double)longEdge;
        w = (uint32_t)llround((double)w * scale);
        h = (uint32_t)llround((double)h * scale);
    }
    if (maxShortEdge > 0) {
        uint32_t shortEdge = w < h ? w : h;
        if (shortEdge > maxShortEdge && shortEdge > 0) {
            double scale = (double)maxShortEdge / (double)shortEdge;
            w = (uint32_t)llround((double)w * scale);
            h = (uint32_t)llround((double)h * scale);
        }
    }
    w = (w & ~1u);
    h = (h & ~1u);
    if (w < 240) w = 240;
    if (h < 240) h = 240;
    *outW = w;
    *outH = h;
}

static inline BOOL kuku_macos_at_least(NSInteger major) {
    NSOperatingSystemVersion v = { major, 0, 0 };
    return [[NSProcessInfo processInfo] isOperatingSystemAtLeastVersion:v];
}

static void kuku_capture_single_shot_if_available(
    SCContentFilter * _Nullable filter,
    SCStreamConfiguration * _Nullable cfg,
    void (^handler)(CMSampleBufferRef _Nullable sample, NSError * _Nullable err)
) {
    if (!filter || !cfg || !kuku_macos_at_least(14)) {
        handler(NULL, [NSError errorWithDomain:@"KuKuCapture" code:-1 userInfo:nil]);
        return;
    }
    Class shotCls = NSClassFromString(@"SCScreenshotManager");
    SEL shotSel = @selector(captureSampleBufferWithFilter:configuration:completionHandler:);
    if (shotCls != Nil && [shotCls respondsToSelector:shotSel]) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wunguarded-availability-new"
        [SCScreenshotManager captureSampleBufferWithFilter:filter configuration:cfg completionHandler:handler];
#pragma clang diagnostic pop
    } else {
        handler(NULL, [NSError errorWithDomain:@"KuKuCapture" code:-2 userInfo:nil]);
    }
}

static SCStreamConfiguration *kuku_build_scstream_config(
    uint32_t width,
    uint32_t height,
    uint32_t fps,
    BOOL showCursor
) {
    SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
    cfg.width = width;
    cfg.height = height;
    cfg.pixelFormat = kCVPixelFormatType_32BGRA;
    cfg.colorSpaceName = kCGColorSpaceSRGB;
    cfg.showsCursor = showCursor;
    if (kuku_macos_at_least(14) && [cfg respondsToSelector:@selector(setCaptureResolution:)]) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wunguarded-availability-new"
        cfg.captureResolution = SCCaptureResolutionBest;
#pragma clang diagnostic pop
    }
    // Virtual pre-mute system audio capture (macOS 13.0+; gracefully skipped on macOS 12.3–12.7 Monterey Intel/M1 Macs)
    if (@available(macOS 13.0, *)) {
        cfg.capturesAudio = YES;
        cfg.sampleRate = 48000;
        cfg.channelCount = 2;
        cfg.excludesCurrentProcessAudio = YES;
    }
    cfg.queueDepth = 5;
    cfg.minimumFrameInterval = CMTimeMake(1, (int32_t)(fps >= 10 ? fps : 60));
    return cfg;
}

static void kuku_vt_apply_bitrate(VTCompressionSessionRef session, uint32_t bps) {
    if (!session) return;
    int32_t avgBps = (int32_t)(bps > 60000000u ? 60000000u : bps);
    CFNumberRef avgNum = CFNumberCreate(NULL, kCFNumberSInt32Type, &avgBps);
    if (avgNum) {
        VTSessionSetProperty(session, kVTCompressionPropertyKey_AverageBitRate, avgNum);
        CFRelease(avgNum);
    }
    // Apple `kVTCompressionPropertyKey_DataRateLimits` takes `[bytes_per_window, window_seconds]`
    // in BYTES (never bits!): `[bitrate_bps / 8 * 1.35 * 0.5, 0.5]` bounds 500ms VBR bursts for
    // low network queuing delay while keeping Retina text and IDR keyframes razor-sharp.
    double periodSecs = 0.5;
    int64_t rawWindowBytes = (int64_t)llround(((double)bps / 8.0) * 1.35 * periodSecs);
    if (rawWindowBytes < 49152) rawWindowBytes = 49152;
    if (rawWindowBytes > 32000000) rawWindowBytes = 32000000;
    int32_t burstBytes = (int32_t)rawWindowBytes;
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

    FourCharCode subType = CMFormatDescriptionGetMediaSubType(fmt);
    uint8_t isHevc = (subType == kCMVideoCodecType_HEVC) ? 1 : 0;

    size_t paramCount = 0;
    int nalHdrLen = 4;
    OSStatus psStatus = isHevc
        ? CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fmt, 0, NULL, NULL, &paramCount, &nalHdrLen)
        : CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt, 0, NULL, NULL, &paramCount, &nalHdrLen);
    if (isKey && (psStatus != noErr || paramCount == 0)) {
        isKey = 0;
    }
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

    size_t estCap = totalLen + 320;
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
            OSStatus itemSt = isHevc
                ? CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(fmt, i, &pPtr, &pLen, NULL, NULL)
                : CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt, i, &pPtr, &pLen, NULL, NULL);
            if (itemSt == noErr && pPtr && pLen > 0) {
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

    [cap pushVideoAnnexB:annexB len:pos width:outW height:outH isKey:isKey isHevc:isHevc];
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

static atomic_bool g_shows_cursor = false;
static atomic_uint g_audio_owner_display_id = 0;
static os_unfair_lock gAudioRingLock = OS_UNFAIR_LOCK_INIT;
static int16_t gAudioRing[KUKU_AUDIO_PCM_RING_CAP][KUKU_AUDIO_PCM_LEN];
static uint32_t gAudioRingSeq[KUKU_AUDIO_PCM_RING_CAP];
static size_t gAudioHead = 0;
static size_t gAudioCount = 0;
static uint32_t gAudioSeq = 0;

static void kuku_schedule_cached_idr(KukuMacCaptureOutput *cap, uint64_t minIdrAgeNs);
static void kuku_maybe_refresh_excluded_windows_for_cap(KukuMacCaptureOutput *cap);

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
        _streamGen = 0;
        _displayId = 0;
        _srcDisplayW = 0;
        _srcDisplayH = 0;
        _configuredOutW = 0;
        _configuredOutH = 0;
        _maxShortEdge = 0;
        _targetFps = 60;
        _fpsExplicitlySet = NO;
        _stream = nil;
        _activeFilter = nil;
        _excludedWindowIds = nil;
        _lastExclusionCheckNs = 0;
        _lastPollNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        _rgbaSubscriberUntilNs = 0;
        _filterRefreshPending = NO;
        _firstFrameSem = nil;
        _lastPixelBuf = NULL;
        dispatch_queue_attr_t hiAttr = dispatch_queue_attr_make_with_qos_class(
            DISPATCH_QUEUE_SERIAL,
            QOS_CLASS_USER_INTERACTIVE,
            0
        );
        _lifecycleQueue = dispatch_queue_create("com.kukuvm.remote.sclifecycle", DISPATCH_QUEUE_SERIAL);
        _sampleQueue = dispatch_queue_create("com.kukuvm.remote.scstream", hiAttr);
        _audioQueue = dispatch_queue_create("com.kukuvm.remote.scaudio", hiAttr);
        _audioAccumFrames = 0;
        _vtSession = NULL;
        _vtWidth = 0;
        _vtHeight = 0;
        _vtFps = 60;
        _vtBitrateBps = 6000000;
        _desiredBitrateBps = 6000000;
        _vtFrameIndex = 0;
        _lastVtPtsUs = 0;
        _lastVtEncodeNs = 0;
        _preferH264 = YES;
        _preferHevc = NO;
        _vtIsHevc = NO;
        _forceKeyframe = YES;
        _awaitingKeyframe = NO;
        _idrDispatchPending = NO;
        _lastIdrIsHevc = NO;
        _lastIdrEmitNs = 0;
        _lastOverflowIdrNs = 0;
        _idleSettleLeft = 2;
        _lastCursorPt = CGPointMake(-99999.0, -99999.0);
        _lastCursorSeed = -1;
        _lastRgbaCopyTick = 0;
        memset(_h264Ring, 0, sizeof(_h264Ring));
        _h264Head = 0;
        _h264Count = 0;
        _h264Seq = 0;
        _highestTakenSeq = 0;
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
    _lastIdrEmitNs = 0;
    _lastIdrIsHevc = NO;
}

- (void)pushVideoAnnexB:(uint8_t *)bytes len:(size_t)len width:(uint32_t)w height:(uint32_t)h isKey:(uint8_t)isKey isHevc:(uint8_t)isHevc {
    uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    BOOL triggerOverflowIdr = NO;
    os_unfair_lock_lock(&_lock);
    if (isKey) {
        // Fresh IDR supersedes stale GOPs so all viewers jump cleanly to the newest keyframe
        _awaitingKeyframe = NO;
        [self clearH264RingLocked];
        _lastIdrEmitNs = nowNs;
        _lastIdrIsHevc = (isHevc != 0);
    } else if (_awaitingKeyframe) {
        // Skip trailing P-frames while waiting for a fresh live IDR catch-up keyframe
        os_unfair_lock_unlock(&_lock);
        free(bytes);
        return;
    } else {
        uint32_t unreadLag = (_highestTakenSeq > 0 && (int32_t)(_h264Seq - _highestTakenSeq) >= 0)
            ? (uint32_t)(_h264Seq - _highestTakenSeq)
            : (uint32_t)_h264Count;
        if (unreadLag >= 8) {
            // Live catch-up cap: only when ALL active viewers fall >=8 frames (>130ms) behind live
            // capture do we request an immediate fresh IDR so video never trails behind input!
            if (_lastOverflowIdrNs == 0 || (nowNs - _lastOverflowIdrNs) >= 320000000ULL) {
                _lastOverflowIdrNs = nowNs;
                _forceKeyframe = YES;
                _awaitingKeyframe = YES;
                triggerOverflowIdr = YES;
                os_unfair_lock_unlock(&_lock);
                free(bytes);
                if (triggerOverflowIdr) {
                    kuku_schedule_cached_idr(self, 30000000ULL);
                }
                return;
            }
        }
        if (_h264Count >= KUKU_H264_RING_CAP) {
            // Non-destructive circular eviction of only the single oldest slot so concurrent viewers
            // never destroy each other's in-flight P-frames!
            KukuH264Slot *oldest = &_h264Ring[_h264Head];
            if (oldest->data) {
                free(oldest->data);
                oldest->data = NULL;
                oldest->len = 0;
            }
            _h264Head = (_h264Head + 1) % KUKU_H264_RING_CAP;
            _h264Count -= 1;
        }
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
    _h264Ring[idx].isHevc = isHevc;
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
    _lastVtPtsUs = 0;
    _lastVtEncodeNs = 0;
    os_unfair_lock_unlock(&_vtLock);
    if (old) {
        VTCompressionSessionInvalidate(old);
        CFRelease(old);
    }
}

- (BOOL)ensureVtSessionForWidth:(uint32_t)w height:(uint32_t)h fps:(uint32_t)fps bitrate:(uint32_t)bps preferHevc:(BOOL)preferHevc {
    uint32_t evenW = (w & ~1u);
    uint32_t evenH = (h & ~1u);
    if (evenW < 16) evenW = 16;
    if (evenH < 16) evenH = 16;
    if (fps < 8) fps = 8;
    if (fps > 144) fps = 144;
    if (bps < 400000) bps = 400000;
    if (bps > 60000000) bps = 60000000;

    if (_vtSession && _vtWidth == evenW && _vtHeight == evenH && _vtIsHevc == preferHevc) {
        int64_t diff = (int64_t)bps - (int64_t)_vtBitrateBps;
        if (diff < 0) diff = -diff;
        if (diff >= 24000) {
            _vtBitrateBps = bps;
            kuku_vt_apply_bitrate(_vtSession, bps);
        }
        if (fps != _vtFps) {
            _vtFps = fps;
            int32_t expFps = (int32_t)fps;
            CFNumberRef fpsNum = CFNumberCreate(NULL, kCFNumberSInt32Type, &expFps);
            if (fpsNum) {
                VTSessionSetProperty(_vtSession, kVTCompressionPropertyKey_ExpectedFrameRate, fpsNum);
                CFRelease(fpsNum);
            }
        }
        return YES;
    }

    if (_vtSession) {
        VTCompressionSessionInvalidate(_vtSession);
        CFRelease(_vtSession);
        _vtSession = NULL;
    }

    VTCompressionSessionRef session = NULL;
    BOOL actualHevc = NO;
    if (preferHevc) {
        OSStatus hevcSt = VTCompressionSessionCreate(
            NULL,
            (int32_t)evenW,
            (int32_t)evenH,
            kCMVideoCodecType_HEVC,
            NULL,
            NULL,
            NULL,
            kuku_vt_output_callback,
            (__bridge void *)self,
            &session
        );
        if (hevcSt == noErr && session != NULL) {
            actualHevc = YES;
        } else {
            session = NULL;
        }
    }
    if (!session) {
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
    }

    VTSessionSetProperty(session, kVTCompressionPropertyKey_RealTime, kCFBooleanTrue);
    // Strict zero B-frames (`AllowFrameReordering = NO`) + closed-GOP IDRs (`AllowOpenGOP = NO`)
    // + zero lookahead (`MaxFrameDelayCount = 0`) + full spatial sub-pel quality for Retina text
    // + explicit ITU-R BT.709 color primaries / transfer / YCbCr matrix so Display P3 / sRGB colors
    // never wash out on Windows or Android controllers.
    VTSessionSetProperty(session, kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse);
    VTSessionSetProperty(session, kVTCompressionPropertyKey_AllowOpenGOP, kCFBooleanFalse);
    VTSessionSetProperty(session, kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality, kCFBooleanFalse);
    VTSessionSetProperty(session, kVTCompressionPropertyKey_ColorPrimaries, kCMFormatDescriptionColorPrimaries_ITU_R_709_2);
    VTSessionSetProperty(session, kVTCompressionPropertyKey_TransferFunction, kCMFormatDescriptionTransferFunction_ITU_R_709_2);
    VTSessionSetProperty(session, kVTCompressionPropertyKey_YCbCrMatrix, kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2);
    int32_t zeroFrameDelay = 0;
    CFNumberRef delayNum = CFNumberCreate(NULL, kCFNumberSInt32Type, &zeroFrameDelay);
    if (delayNum) {
        VTSessionSetProperty(session, kVTCompressionPropertyKey_MaxFrameDelayCount, delayNum);
        CFRelease(delayNum);
    }
    if (actualHevc) {
        VTSessionSetProperty(session, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_HEVC_Main_AutoLevel);
    } else {
        // High AutoLevel (CABAC + 8x8 DCT transform) with strict `AllowFrameReordering = NO` &
        // `MaxFrameDelayCount = 0` (zero B-frames, zero reorder hold) yields ~30% sharper Retina
        // UI text at equal bitrate, falling back cleanly to Main -> ConstrainedBaseline -> Baseline.
        if (VTSessionSetProperty(session, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_High_AutoLevel) != noErr) {
            if (VTSessionSetProperty(session, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_Main_AutoLevel) != noErr) {
                if (VTSessionSetProperty(session, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel) != noErr) {
                    VTSessionSetProperty(session, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_Baseline_AutoLevel);
                }
            }
        }
    }

    int32_t expFps = (int32_t)fps;
    CFNumberRef fpsNum = CFNumberCreate(NULL, kCFNumberSInt32Type, &expFps);
    if (fpsNum) {
        VTSessionSetProperty(session, kVTCompressionPropertyKey_ExpectedFrameRate, fpsNum);
        CFRelease(fpsNum);
    }
    // 12s GOP eliminates 83% of periodic IDR bandwidth spikes; instant recovery uses PLI/FIR ForceKeyFrame!
    int32_t gop = (int32_t)(fps * 12);
    if (gop < 90) gop = 90;
    if (gop > 720) gop = 720;
    CFNumberRef gopNum = CFNumberCreate(NULL, kCFNumberSInt32Type, &gop);
    if (gopNum) {
        VTSessionSetProperty(session, kVTCompressionPropertyKey_MaxKeyFrameInterval, gopNum);
        CFRelease(gopNum);
    }
    float spatialQuality = 0.90f;
    CFNumberRef qualNum = CFNumberCreate(NULL, kCFNumberFloat32Type, &spatialQuality);
    if (qualNum) {
        VTSessionSetProperty(session, kVTCompressionPropertyKey_Quality, qualNum);
        CFRelease(qualNum);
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
    _vtIsHevc = actualHevc;
    _vtFrameIndex = 0;
    return YES;
}

- (BOOL)encodePixelBuffer:(CVPixelBufferRef)imageBuf
                 forceKey:(BOOL)forceKey
                 wantHevc:(BOOL)wantHevc
                targetFps:(uint32_t)targetFps
               desiredBps:(uint32_t)desiredBps {
    if (!imageBuf) {
        return NO;
    }
    size_t w = CVPixelBufferGetWidth(imageBuf);
    size_t h = CVPixelBufferGetHeight(imageBuf);
    if (w == 0 || h == 0) {
        return NO;
    }
    uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    uint32_t effCapFps = targetFps >= 10 ? targetFps : 60;
    uint64_t minIntervalNs = 1000000000ULL / (uint64_t)(effCapFps + 2);

    BOOL encoded = NO;
    VTCompressionSessionRef sessionToFlush = NULL;
    os_unfair_lock_lock(&_vtLock);
    BOOL paceSkip = (!forceKey && _vtFrameIndex > 0 && _lastVtEncodeNs > 0 && (nowNs - _lastVtEncodeNs) < minIntervalNs);
    if (paceSkip) {
        encoded = YES;
    } else if ([self ensureVtSessionForWidth:(uint32_t)w height:(uint32_t)h fps:effCapFps bitrate:desiredBps preferHevc:wantHevc]) {
        _lastVtEncodeNs = nowNs;
        int64_t nowUs = (int64_t)(nowNs / 1000ULL);
        if (nowUs <= _lastVtPtsUs) {
            nowUs = _lastVtPtsUs + 1000;
        }
        _lastVtPtsUs = nowUs;
        // Strictly monotonic microsecond PTS (`timescale = 1,000,000`) guarantees PTS NEVER jumps
        // backwards when `_vtFps` changes dynamically (`still_fps` <-> `120fps`) or when static-screen
        // synthetic IDR keyframes are injected between `SCStream` callbacks.
        CMTime pts = CMTimeMake(nowUs, 1000000);
        CMTime dur = CMTimeMake(1, (int32_t)_vtFps);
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
            dur,
            frameProps,
            NULL,
            &infoFlags
        );
        if (frameProps) {
            CFRelease(frameProps);
        }
        if (encSt == noErr) {
            encoded = YES;
            sessionToFlush = (VTCompressionSessionRef)CFRetain(_vtSession);
        }
    }
    os_unfair_lock_unlock(&_vtLock);

    if (sessionToFlush) {
        // Immediately flush the encoded frame out of Apple Silicon Media Engine so single
        // post-keystroke / post-click / static-reconnect frames NEVER wait inside VideoToolbox!
        VTCompressionSessionCompleteFrames(sessionToFlush, kCMTimeInvalid);
        CFRelease(sessionToFlush);
    }
    return encoded;
}

- (void)copyPixelBufferToRgbaCache:(CVPixelBufferRef)imageBuf {
    if (!imageBuf) {
        return;
    }
    size_t w = CVPixelBufferGetWidth(imageBuf);
    size_t h = CVPixelBufferGetHeight(imageBuf);
    if (w == 0 || h == 0) {
        return;
    }
    if (CVPixelBufferLockBaseAddress(imageBuf, kCVPixelBufferLock_ReadOnly) == kCVReturnSuccess) {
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
}

- (void)dealloc {
    [self teardownVtSession];
    os_unfair_lock_lock(&_lock);
    CVPixelBufferRef oldPb = _lastPixelBuf;
    _lastPixelBuf = NULL;
    _excludedWindowIds = nil;
    [self clearH264RingLocked];
    if (_rgbaBuf) {
        free(_rgbaBuf);
        _rgbaBuf = NULL;
        _rgbaCap = 0;
    }
    os_unfair_lock_unlock(&_lock);
    if (oldPb) {
        CVPixelBufferRelease(oldPb);
    }
}

- (void)handleAudioSampleBuffer:(CMSampleBufferRef)sampleBuffer {
    uint32_t ownerDid = atomic_load_explicit(&g_audio_owner_display_id, memory_order_relaxed);
    if (ownerDid != 0 && ownerDid != _displayId) {
        return;
    }
    CMFormatDescriptionRef fmt = CMSampleBufferGetFormatDescription(sampleBuffer);
    if (!fmt) return;
    const AudioStreamBasicDescription *asbd = CMAudioFormatDescriptionGetStreamBasicDescription(fmt);
    if (!asbd || asbd->mChannelsPerFrame == 0) return;

    CMItemCount numFrames = CMSampleBufferGetNumSamples(sampleBuffer);
    if (numFrames <= 0 || numFrames > 16384) return;

    uint8_t ablStorage[sizeof(AudioBufferList) + 8 * sizeof(AudioBuffer)];
    memset(ablStorage, 0, sizeof(ablStorage));
    CMBlockBufferRef blockBuf = NULL;
    OSStatus st = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
        sampleBuffer,
        NULL,
        (AudioBufferList *)ablStorage,
        sizeof(ablStorage),
        NULL,
        NULL,
        kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
        &blockBuf
    );
    if (st != noErr) {
        if (blockBuf) CFRelease(blockBuf);
        return;
    }

    AudioBufferList *abl = (AudioBufferList *)ablStorage;
    BOOL isFloat = (asbd->mFormatFlags & kAudioFormatFlagIsFloat) != 0;
    BOOL nonInterleaved = (asbd->mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0;
    uint32_t ch = asbd->mChannelsPerFrame;
    double srcRate = asbd->mSampleRate > 1000.0 ? asbd->mSampleRate : 48000.0;
    size_t step = (srcRate >= 40000.0) ? 2 : 1;

    if (abl->mNumberBuffers == 0 || !abl->mBuffers[0].mData) {
        if (blockBuf) CFRelease(blockBuf);
        return;
    }

    for (size_t i = 0; i + (step - 1) < (size_t)numFrames; i += step) {
        float lSum = 0.0f;
        float rSum = 0.0f;
        for (size_t k = 0; k < step; k++) {
            size_t idx = i + k;
            float lVal = 0.0f;
            float rVal = 0.0f;
            if (isFloat && asbd->mBitsPerChannel == 32) {
                if (nonInterleaved) {
                    const float *bL = (const float *)abl->mBuffers[0].mData;
                    const float *bR = (abl->mNumberBuffers > 1 && abl->mBuffers[1].mData)
                        ? (const float *)abl->mBuffers[1].mData
                        : bL;
                    lVal = bL[idx];
                    rVal = bR[idx];
                } else {
                    const float *inter = (const float *)abl->mBuffers[0].mData;
                    lVal = inter[idx * ch];
                    rVal = ch > 1 ? inter[idx * ch + 1] : lVal;
                }
            } else if (!isFloat && asbd->mBitsPerChannel == 16) {
                if (nonInterleaved) {
                    const int16_t *bL = (const int16_t *)abl->mBuffers[0].mData;
                    const int16_t *bR = (abl->mNumberBuffers > 1 && abl->mBuffers[1].mData)
                        ? (const int16_t *)abl->mBuffers[1].mData
                        : bL;
                    lVal = (float)bL[idx] / 32768.0f;
                    rVal = (float)bR[idx] / 32768.0f;
                } else {
                    const int16_t *inter = (const int16_t *)abl->mBuffers[0].mData;
                    lVal = (float)inter[idx * ch] / 32768.0f;
                    rVal = ch > 1 ? ((float)inter[idx * ch + 1] / 32768.0f) : lVal;
                }
            }
            lSum += lVal;
            rSum += rVal;
        }
        float lAvg = (lSum / (float)step) * 32767.0f;
        float rAvg = (rSum / (float)step) * 32767.0f;
        if (lAvg > 32767.0f) lAvg = 32767.0f;
        if (lAvg < -32768.0f) lAvg = -32768.0f;
        if (rAvg > 32767.0f) rAvg = 32767.0f;
        if (rAvg < -32768.0f) rAvg = -32768.0f;

        _audioAccum[_audioAccumFrames * 2] = (int16_t)lAvg;
        _audioAccum[_audioAccumFrames * 2 + 1] = (int16_t)rAvg;
        _audioAccumFrames += 1;

        if (_audioAccumFrames >= KUKU_AUDIO_FRAME_SAMPLES) {
            os_unfair_lock_lock(&gAudioRingLock);
            gAudioSeq += 1;
            if (gAudioSeq == 0) gAudioSeq = 1;
            size_t slotIdx;
            if (gAudioCount < KUKU_AUDIO_PCM_RING_CAP) {
                slotIdx = (gAudioHead + gAudioCount) % KUKU_AUDIO_PCM_RING_CAP;
                gAudioCount += 1;
            } else {
                slotIdx = gAudioHead;
                gAudioHead = (gAudioHead + 1) % KUKU_AUDIO_PCM_RING_CAP;
            }
            memcpy(gAudioRing[slotIdx], _audioAccum, sizeof(_audioAccum));
            gAudioRingSeq[slotIdx] = gAudioSeq;
            os_unfair_lock_unlock(&gAudioRingLock);
            _audioAccumFrames = 0;
        }
    }

    if (blockBuf) {
        CFRelease(blockBuf);
    }
}

- (void)ingestScreenSampleBuffer:(CMSampleBufferRef)sampleBuffer fromStream:(SCStream *)stream {
    if (!sampleBuffer || !CMSampleBufferIsValid(sampleBuffer)) {
        return;
    }

    // Zero-Bandwidth Static Screen Skip (dirty-region inspection):
    // When ScreenCaptureKit reports `SCFrameStatusIdle` or empty `SCStreamFrameInfoDirtyRects`,
    // emit at most 1 trailing settle P-frame and then drop to TRUE 0 KB/s network & 0% encoder load!
    BOOL hasDirtyPixels = YES;
    CFArrayRef sampleAttachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, false);
    if (sampleAttachments && CFArrayGetCount(sampleAttachments) > 0) {
        NSDictionary *att = (__bridge NSDictionary *)CFArrayGetValueAtIndex(sampleAttachments, 0);
        if ([att isKindOfClass:[NSDictionary class]]) {
            NSNumber *statusNum = att[SCStreamFrameInfoStatus];
            if (statusNum != nil && [statusNum integerValue] != SCFrameStatusComplete) {
                hasDirtyPixels = NO;
            } else {
                NSArray *dirtyRects = att[SCStreamFrameInfoDirtyRects];
                if ([dirtyRects isKindOfClass:[NSArray class]] && dirtyRects.count == 0) {
                    hasDirtyPixels = NO;
                }
            }
        }
    }

    CVImageBufferRef imageBuf = CMSampleBufferGetImageBuffer(sampleBuffer);
    if (!imageBuf) {
        // `SCFrameStatusIdle` delivers `imageBuf == NULL` when the desktop has 0 dirty pixels.
        // If a viewer requested an IDR keyframe while the screen is static, immediately re-encode
        // our retained `_lastPixelBuf` so no viewer ever stalls waiting for screen motion!
        CVPixelBufferRef idleCachedPb = NULL;
        BOOL idleWantH264 = NO;
        BOOL idleWantHevc = NO;
        uint32_t idleBps = 6000000;
        uint32_t idleFps = 60;
        os_unfair_lock_lock(&_lock);
        if (_active && (stream == nil || stream == _stream) && _forceKeyframe && _preferH264 && _lastPixelBuf != NULL) {
            _forceKeyframe = NO;
            idleCachedPb = CVPixelBufferRetain(_lastPixelBuf);
            idleWantH264 = YES;
            idleWantHevc = _preferHevc;
            idleBps = _desiredBitrateBps;
            idleFps = _targetFps;
        }
        os_unfair_lock_unlock(&_lock);
        if (idleCachedPb) {
            if (idleWantH264) {
                [self encodePixelBuffer:idleCachedPb forceKey:YES wantHevc:idleWantHevc targetFps:idleFps desiredBps:idleBps];
            }
            CVPixelBufferRelease(idleCachedPb);
        }
        return;
    }
    size_t w = CVPixelBufferGetWidth(imageBuf);
    size_t h = CVPixelBufferGetHeight(imageBuf);
    if (w == 0 || h == 0) {
        return;
    }

    BOOL showCursorActive = atomic_load_explicit(&g_shows_cursor, memory_order_acquire) ? YES : NO;
    CGPoint curCursorPt = CGPointZero;
    int curCursorSeed = 0;
    if (showCursorActive) {
        CGEventRef posEv = CGEventCreate(NULL);
        if (posEv != NULL) {
            curCursorPt = CGEventGetLocation(posEv);
            CFRelease(posEv);
        }
        curCursorSeed = (CGSCurrentCursorSeed != NULL) ? CGSCurrentCursorSeed() : 0;
    }

    os_unfair_lock_lock(&_lock);
    if (!_active || (stream != nil && stream != _stream)) {
        os_unfair_lock_unlock(&_lock);
        return;
    }
    BOOL cursorMovedOrChanged = NO;
    if (showCursorActive) {
        if (fabs(curCursorPt.x - _lastCursorPt.x) >= 0.5
            || fabs(curCursorPt.y - _lastCursorPt.y) >= 0.5
            || curCursorSeed != _lastCursorSeed) {
            _lastCursorPt = curCursorPt;
            _lastCursorSeed = curCursorSeed;
            hasDirtyPixels = YES;
            cursorMovedOrChanged = YES;
        }
    }
    CVPixelBufferRef prevPb = _lastPixelBuf;
    _lastPixelBuf = CVPixelBufferRetain(imageBuf);
    BOOL wantH264 = _preferH264;
    BOOL wantHevc = _preferHevc;
    BOOL forceKey = _forceKeyframe || (_h264Count == 0 && wantH264);
    BOOL haveRgbaYet = (_seq > 0);
    if (!hasDirtyPixels && !forceKey && haveRgbaYet) {
        if (_idleSettleLeft == 0) {
            os_unfair_lock_unlock(&_lock);
            if (prevPb) {
                CVPixelBufferRelease(prevPb);
            }
            return;
        }
        _idleSettleLeft -= 1;
    } else if (hasDirtyPixels) {
        _idleSettleLeft = cursorMovedOrChanged ? 3 : (_idleSettleLeft > 2 ? _idleSettleLeft : 2);
    }
    if (forceKey) {
        _forceKeyframe = NO;
    }
    uint32_t desiredBps = _desiredBitrateBps;
    uint32_t targetFps = _targetFps;
    uint64_t rgbaSubUntilNs = _rgbaSubscriberUntilNs;
    os_unfair_lock_unlock(&_lock);
    if (prevPb) {
        CVPixelBufferRelease(prevPb);
    }

    kuku_maybe_refresh_excluded_windows_for_cap(self);

    BOOL h264Encoded = NO;
    if (wantH264) {
        h264Encoded = [self encodePixelBuffer:imageBuf forceKey:forceKey wantHevc:wantHevc targetFps:targetFps desiredBps:desiredBps];
    }

    // Zero-copy win: when hardware H.264/HEVC is active and no live RGBA subscriber (such as
    // `"desktop-all"` multi-monitor compositing or RGBA fallback) is polling, skip CPU BGRA->RGBA
    // copy on 99% of frames! Only refresh RGBA on the first frame, every ~2s for thumbnails, or
    // every frame while `_rgbaSubscriberUntilNs` is active.
    uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    uint64_t nowTick = mach_continuous_time();
    BOOL needRgbaCopy = !h264Encoded || !haveRgbaYet || (nowNs < rgbaSubUntilNs);
    if (!needRgbaCopy) {
        // Rough ~2s check (mach_continuous_time is 24MHz on Apple Silicon => ~48M ticks = 2s)
        if (nowTick - _lastRgbaCopyTick > 48000000ULL) {
            needRgbaCopy = YES;
        }
    }
    if (needRgbaCopy) {
        _lastRgbaCopyTick = nowTick;
        [self copyPixelBufferToRgbaCache:imageBuf];
    }

    dispatch_semaphore_t sigSem = nil;
    os_unfair_lock_lock(&_lock);
    if (_firstFrameSem != nil && (_h264Count > 0 || _seq > 0)) {
        sigSem = _firstFrameSem;
        _firstFrameSem = nil;
    }
    os_unfair_lock_unlock(&_lock);
    if (sigSem) {
        dispatch_semaphore_signal(sigSem);
    }
}

- (void)stream:(SCStream *)stream
didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer
        ofType:(SCStreamOutputType)type {
    if (!sampleBuffer || !CMSampleBufferIsValid(sampleBuffer)) {
        return;
    }
    if (@available(macOS 13.0, *)) {
        if (type == SCStreamOutputTypeAudio) {
            os_unfair_lock_lock(&_lock);
            BOOL validStream = (_active && stream == _stream);
            os_unfair_lock_unlock(&_lock);
            if (validStream) {
                [self handleAudioSampleBuffer:sampleBuffer];
            }
            return;
        }
    }
    if (type != SCStreamOutputTypeScreen) {
        return;
    }
    [self ingestScreenSampleBuffer:sampleBuffer fromStream:stream];
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    (void)error;
    uint32_t stoppedDid = 0;
    os_unfair_lock_lock(&_lock);
    // Only mark inactive if the stopped stream is STILL the current `_stream`!
    // Prevents an async teardown callback of a stopped stream from poisoning a newly restarted stream!
    if (stream != nil && stream == _stream) {
        _active = NO;
        _stream = nil;
        _activeFilter = nil;
        _excludedWindowIds = nil;
        stoppedDid = _displayId;
    }
    os_unfair_lock_unlock(&_lock);
    if (stoppedDid != 0) {
        uint32_t expected = stoppedDid;
        atomic_compare_exchange_strong_explicit(&g_audio_owner_display_id, &expected, 0u, memory_order_acq_rel, memory_order_relaxed);
    }
}

@end

#define KUKU_MAX_CONCURRENT_DISPLAYS 4
#define KUKU_SECONDARY_IDLE_REAP_NS (15ULL * 1000000000ULL)
#define KUKU_EXCLUSION_CHECK_INTERVAL_NS (250ULL * 1000000ULL)
#define KUKU_RGBA_SUBSCRIBER_HOLD_NS (3ULL * 1000000000ULL)

static NSMutableDictionary<NSNumber *, KukuMacCaptureOutput *> *gCapturesByDisplay = nil;
static uint32_t gPrimaryDisplayId = 0;
static BOOL gDefaultPreferH264 = YES;
static BOOL gDefaultPreferHevc = NO;
static uint32_t gDefaultBitrateBps = 6000000;
static uint32_t gDefaultMaxShortEdge = 0;
static uint32_t gDefaultTargetFps = 60;
static BOOL gDefaultFpsExplicitlySet = NO;
static dispatch_queue_t gReaperQueue = nil;
static dispatch_source_t gIdleReaperTimer = nil;

static os_unfair_lock gInitLock = OS_UNFAIR_LOCK_INIT;
static os_unfair_lock gPermProbeLock = OS_UNFAIR_LOCK_INIT;
static volatile int gScreenCaptureConfirmed = 0;
static volatile int gScreenCaptureRequested = 0;
static volatile int gLegacyDefaultsCleaned = 0;
static CFAbsoluteTime gLastA11yPromptAt = 0.0;
static CFAbsoluteTime gLastSckStartFailAt = 0.0;

static void kuku_apply_stream_output_locked(KukuMacCaptureOutput *cap, BOOL refreshImmediateFrame) {
    if (!cap || !cap->_active || cap->_stream == nil) {
        return;
    }
    uint32_t curW = 0;
    uint32_t curH = 0;
    if (cap->_srcDisplayW > 0 && cap->_srcDisplayH > 0) {
        kuku_compute_scstream_dims(cap->_srcDisplayW, cap->_srcDisplayH, cap->_maxShortEdge, cap->_preferHevc, &curW, &curH);
    } else {
        curW = cap->_vtWidth > 0 ? cap->_vtWidth : cap->_width;
        curH = cap->_vtHeight > 0 ? cap->_vtHeight : cap->_height;
    }
    if (curW < 240 || curH < 240) {
        return;
    }
    uint32_t curFps = cap->_targetFps >= 10 ? cap->_targetFps : 60;
    BOOL showCursor = atomic_load_explicit(&g_shows_cursor, memory_order_acquire) ? YES : NO;
    SCStream *activeStream = cap->_stream;
    SCContentFilter *activeFilter = cap->_activeFilter;
    uint64_t expectedGen = cap->_streamGen;
    cap->_forceKeyframe = YES;
    cap->_idleSettleLeft = 3;

    SCStreamConfiguration *cfg = kuku_build_scstream_config(curW, curH, curFps, showCursor);

    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        [activeStream updateConfiguration:cfg completionHandler:^(NSError * _Nullable err) {
            if (err) {
                return;
            }
            os_unfair_lock_lock(&cap->_lock);
            if (cap->_active && cap->_streamGen == expectedGen && cap->_stream == activeStream) {
                cap->_configuredOutW = curW;
                cap->_configuredOutH = curH;
            }
            os_unfair_lock_unlock(&cap->_lock);
            if (refreshImmediateFrame && activeFilter != nil) {
                if (kuku_macos_at_least(14)) {
                    kuku_capture_single_shot_if_available(activeFilter, cfg, ^(CMSampleBufferRef _Nullable sample, NSError * _Nullable shotErr) {
                        if (!shotErr && sample != NULL) {
                            CFRetain(sample);
                            dispatch_async(cap->_sampleQueue, ^{
                                os_unfair_lock_lock(&cap->_lock);
                                BOOL sameGen = (cap->_active && cap->_streamGen == expectedGen && cap->_stream == activeStream);
                                if (sameGen) {
                                    cap->_forceKeyframe = YES;
                                }
                                os_unfair_lock_unlock(&cap->_lock);
                                if (sameGen) {
                                    [cap ingestScreenSampleBuffer:sample fromStream:activeStream];
                                }
                                CFRelease(sample);
                            });
                        }
                    });
                }
            }
        }];
    });
}

static os_unfair_lock gBlackoutLock = OS_UNFAIR_LOCK_INIT;
static NSMutableArray<NSWindow *> *gBlackoutWindows = nil;
static NSMutableSet<NSNumber *> *gBlackoutWindowIds = nil;
static id gBlackoutGlobalMonitor = nil;
static id gBlackoutLocalMonitor = nil;
static id gBlackoutScreenObserver = nil;
static BOOL gBlackoutEnabled = NO;
static uint64_t gBlackoutGen = 0;

static inline uint32_t kuku_resolve_display_id(uint32_t display_id) {
    if (display_id != 0) {
        return display_id;
    }
    uint32_t mainId = CGMainDisplayID();
    return mainId != 0 ? mainId : 1u;
}

static void kuku_teardown_capture_instance_body(KukuMacCaptureOutput *cap) {
    if (!cap) {
        return;
    }
    SCStream *oldStream = nil;
    CVPixelBufferRef oldPb = NULL;
    dispatch_semaphore_t pendingSem = nil;
    uint32_t stoppedDid = 0;
    os_unfair_lock_lock(&cap->_lock);
    cap->_streamGen += 1;
    oldStream = cap->_stream;
    oldPb = cap->_lastPixelBuf;
    pendingSem = cap->_firstFrameSem;
    stoppedDid = cap->_displayId;
    cap->_lastPixelBuf = NULL;
    cap->_stream = nil;
    cap->_activeFilter = nil;
    cap->_excludedWindowIds = nil;
    cap->_filterRefreshPending = NO;
    cap->_firstFrameSem = nil;
    cap->_active = NO;
    cap->_configuredOutW = 0;
    cap->_configuredOutH = 0;
    cap->_forceKeyframe = YES;
    cap->_awaitingKeyframe = NO;
    cap->_idrDispatchPending = NO;
    cap->_lastOverflowIdrNs = 0;
    cap->_highestTakenSeq = 0;
    [cap clearH264RingLocked];
    os_unfair_lock_unlock(&cap->_lock);
    if (pendingSem) {
        dispatch_semaphore_signal(pendingSem);
    }
    if (oldPb) {
        CVPixelBufferRelease(oldPb);
    }
    [cap teardownVtSession];
    if (oldStream) {
        [oldStream stopCaptureWithCompletionHandler:^(NSError * _Nullable err) { (void)err; }];
    }
    if (stoppedDid != 0) {
        uint32_t replacementOwner = 0;
        os_unfair_lock_lock(&gInitLock);
        for (NSNumber *key in gCapturesByDisplay) {
            KukuMacCaptureOutput *other = gCapturesByDisplay[key];
            if (other && other != cap) {
                os_unfair_lock_lock(&other->_lock);
                BOOL otherActive = (other->_active && other->_stream != nil);
                uint32_t otherDid = other->_displayId;
                os_unfair_lock_unlock(&other->_lock);
                if (otherActive && otherDid != 0) {
                    replacementOwner = otherDid;
                    break;
                }
            }
        }
        os_unfair_lock_unlock(&gInitLock);
        uint32_t expected = stoppedDid;
        atomic_compare_exchange_strong_explicit(
            &g_audio_owner_display_id,
            &expected,
            replacementOwner,
            memory_order_acq_rel,
            memory_order_relaxed
        );
    }
}

static void kuku_reap_idle_secondary_captures(void) {
    uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    NSMutableArray<KukuMacCaptureOutput *> *toStop = [NSMutableArray array];

    os_unfair_lock_lock(&gInitLock);
    if (gCapturesByDisplay.count > 1) {
        uint32_t primaryDid = gPrimaryDisplayId;
        NSArray<NSNumber *> *keys = [gCapturesByDisplay allKeys];
        for (NSNumber *key in keys) {
            uint32_t did = [key unsignedIntValue];
            if (did == primaryDid) {
                continue;
            }
            KukuMacCaptureOutput *cap = gCapturesByDisplay[key];
            if (!cap) {
                continue;
            }
            os_unfair_lock_lock(&cap->_lock);
            uint64_t lastPoll = cap->_lastPollNs;
            BOOL isIdle = (lastPoll == 0 || (nowNs > lastPoll && (nowNs - lastPoll) > KUKU_SECONDARY_IDLE_REAP_NS));
            os_unfair_lock_unlock(&cap->_lock);
            if (isIdle) {
                [toStop addObject:cap];
                [gCapturesByDisplay removeObjectForKey:key];
            }
        }
    }
    os_unfair_lock_unlock(&gInitLock);

    for (KukuMacCaptureOutput *victim in toStop) {
        dispatch_async(victim->_lifecycleQueue, ^{
            kuku_teardown_capture_instance_body(victim);
        });
    }
}

static void kuku_ensure_capture_map_locked(void) {
    if (!gCapturesByDisplay) {
        gCapturesByDisplay = [[NSMutableDictionary alloc] initWithCapacity:KUKU_MAX_CONCURRENT_DISPLAYS];
    }
    if (!gIdleReaperTimer) {
        gReaperQueue = dispatch_queue_create("com.kukuvm.remote.screaper", DISPATCH_QUEUE_SERIAL);
        gIdleReaperTimer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, gReaperQueue);
        if (gIdleReaperTimer) {
            dispatch_source_set_timer(
                gIdleReaperTimer,
                dispatch_time(DISPATCH_TIME_NOW, (int64_t)(3 * NSEC_PER_SEC)),
                3 * NSEC_PER_SEC,
                1 * NSEC_PER_SEC
            );
            dispatch_source_set_event_handler(gIdleReaperTimer, ^{
                kuku_reap_idle_secondary_captures();
            });
            dispatch_resume(gIdleReaperTimer);
        }
    }
}

static KukuMacCaptureOutput *kuku_get_or_create_capture_for_display(uint32_t display_id, BOOL markPrimary) {
    uint32_t resolvedId = kuku_resolve_display_id(display_id);
    uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    KukuMacCaptureOutput *evicted = nil;

    os_unfair_lock_lock(&gInitLock);
    kuku_ensure_capture_map_locked();
    if (markPrimary || gPrimaryDisplayId == 0) {
        gPrimaryDisplayId = resolvedId;
    }
    NSNumber *targetKey = @(resolvedId);
    KukuMacCaptureOutput *inst = gCapturesByDisplay[targetKey];
    if (!inst) {
        if (gCapturesByDisplay.count >= KUKU_MAX_CONCURRENT_DISPLAYS) {
            NSNumber *oldestKey = nil;
            uint64_t oldestPoll = UINT64_MAX;
            BOOL foundInactive = NO;
            for (NSNumber *k in gCapturesByDisplay) {
                KukuMacCaptureOutput *cand = gCapturesByDisplay[k];
                if (!cand) continue;
                os_unfair_lock_lock(&cand->_lock);
                BOOL act = cand->_active;
                uint64_t pollNs = cand->_lastPollNs;
                os_unfair_lock_unlock(&cand->_lock);
                if (!act && !foundInactive) {
                    foundInactive = YES;
                    oldestKey = k;
                    oldestPoll = pollNs;
                } else if ((!act) == foundInactive && pollNs <= oldestPoll) {
                    oldestKey = k;
                    oldestPoll = pollNs;
                }
            }
            if (oldestKey) {
                evicted = gCapturesByDisplay[oldestKey];
                [gCapturesByDisplay removeObjectForKey:oldestKey];
            }
        }
        inst = [[KukuMacCaptureOutput alloc] init];
        inst->_displayId = resolvedId;
        inst->_preferH264 = gDefaultPreferH264;
        inst->_preferHevc = gDefaultPreferHevc;
        inst->_desiredBitrateBps = gDefaultBitrateBps;
        inst->_maxShortEdge = gDefaultMaxShortEdge;
        inst->_targetFps = gDefaultTargetFps;
        inst->_fpsExplicitlySet = gDefaultFpsExplicitlySet;
        inst->_lastPollNs = nowNs;
        gCapturesByDisplay[targetKey] = inst;
    }
    os_unfair_lock_unlock(&gInitLock);

    os_unfair_lock_lock(&inst->_lock);
    inst->_lastPollNs = nowNs;
    os_unfair_lock_unlock(&inst->_lock);

    if (evicted) {
        dispatch_async(evicted->_lifecycleQueue, ^{
            kuku_teardown_capture_instance_body(evicted);
        });
    }
    return inst;
}

static KukuMacCaptureOutput * _Nullable kuku_lookup_capture_for_display(uint32_t display_id) {
    uint32_t resolvedId = display_id;
    os_unfair_lock_lock(&gInitLock);
    if (resolvedId == 0) {
        resolvedId = gPrimaryDisplayId;
    }
    KukuMacCaptureOutput *inst = (resolvedId != 0 && gCapturesByDisplay != nil)
        ? gCapturesByDisplay[@(resolvedId)]
        : nil;
    if (!inst && display_id == 0 && gCapturesByDisplay.count > 0) {
        inst = [[gCapturesByDisplay allValues] firstObject];
    }
    os_unfair_lock_unlock(&gInitLock);
    return inst;
}

static NSArray<KukuMacCaptureOutput *> *kuku_snapshot_all_captures(void) {
    os_unfair_lock_lock(&gInitLock);
    NSArray<KukuMacCaptureOutput *> *all = gCapturesByDisplay ? [gCapturesByDisplay allValues] : @[];
    os_unfair_lock_unlock(&gInitLock);
    return all;
}

static BOOL kuku_is_own_excluded_window_title(NSString * _Nullable title) {
    if (!title || title.length == 0) {
        return NO;
    }
    return [title isEqualToString:@"KuKuPrivacyCurtain"]
        || [title isEqualToString:@"KuKu 远程安全提示"]
        || [title rangeOfString:@"KuKu 远程安全提示"].location != NSNotFound;
}

// Fast (<30 µs), 100% passive own-PID excluded window ID collector via `CGWindowListCopyWindowInfo`.
// Never queries other apps' window names and NEVER triggers any macOS TCC consent modal!
static NSSet<NSNumber *> *kuku_collect_own_excluded_cgwindow_ids(void) {
    pid_t myPid = getpid();
    os_unfair_lock_lock(&gBlackoutLock);
    NSMutableSet<NSNumber *> *ids = gBlackoutWindowIds
        ? [gBlackoutWindowIds mutableCopy]
        : [NSMutableSet set];
    os_unfair_lock_unlock(&gBlackoutLock);

    CFArrayRef list = CGWindowListCopyWindowInfo(kCGWindowListOptionAll, kCGNullWindowID);
    if (list) {
        CFIndex total = CFArrayGetCount(list);
        for (CFIndex i = 0; i < total; i++) {
            NSDictionary *w = (__bridge NSDictionary *)CFArrayGetValueAtIndex(list, i);
            if (![w isKindOfClass:[NSDictionary class]]) {
                continue;
            }
            pid_t ownerPid = [w[(__bridge id)kCGWindowOwnerPID] intValue];
            if (ownerPid != myPid) {
                continue;
            }
            NSString *title = w[(__bridge id)kCGWindowName];
            if ([title isKindOfClass:[NSString class]] && kuku_is_own_excluded_window_title(title)) {
                NSNumber *winNum = w[(__bridge id)kCGWindowNumber];
                if (winNum != nil && [winNum unsignedIntValue] > 0) {
                    [ids addObject:@([winNum unsignedIntValue])];
                }
            }
        }
        CFRelease(list);
    }
    return ids;
}

static NSArray<SCWindow *> *kuku_macos_excluded_scwindows(
    SCShareableContent *content,
    NSSet<NSNumber *> * _Nullable * _Nullable outExcludedIds
) {
    if (!content || content.windows.count == 0) {
        if (outExcludedIds) {
            *outExcludedIds = [NSSet set];
        }
        return @[];
    }
    pid_t myPid = getpid();
    NSSet<NSNumber *> *ownExcludedIds = kuku_collect_own_excluded_cgwindow_ids();

    NSMutableArray<SCWindow *> *excluded = [NSMutableArray array];
    NSMutableSet<NSNumber *> *matchedIds = [NSMutableSet set];
    for (SCWindow *w in content.windows) {
        NSNumber *widObj = @(w.windowID);
        BOOL byId = [ownExcludedIds containsObject:widObj];
        BOOL byOwnTitle = (w.owningApplication != nil
            && w.owningApplication.processID == myPid
            && kuku_is_own_excluded_window_title(w.title));
        if (byId || byOwnTitle) {
            [excluded addObject:w];
            [matchedIds addObject:widObj];
        }
    }
    if (outExcludedIds) {
        *outExcludedIds = matchedIds;
    }
    return excluded;
}

// 100% passive, zero-popup Screen Recording grant check via WindowServer metadata.
// IMPORTANT: Never call `SCShareableContent` or `CGRequestScreenCaptureAccess` in any preflight
// or polling path — `SCShareableContent` triggers a repeating macOS system consent modal whenever
// the process is unauthorized or its ad-hoc CDHash changed!
static int kuku_silent_window_list_has_screen_capture(void) {
    pid_t myPid = getpid();
    CFArrayRef list = CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly, kCGNullWindowID);
    if (!list) {
        return 0;
    }
    int granted = 0;
    CFIndex total = CFArrayGetCount(list);
    for (CFIndex i = 0; i < total; i++) {
        NSDictionary *w = (__bridge NSDictionary *)CFArrayGetValueAtIndex(list, i);
        if (![w isKindOfClass:[NSDictionary class]]) {
            continue;
        }
        int layer = [w[(__bridge id)kCGWindowLayer] intValue];
        if (layer != 0) {
            continue;
        }
        pid_t ownerPid = [w[(__bridge id)kCGWindowOwnerPID] intValue];
        if (ownerPid <= 0 || ownerPid == myPid) {
            continue;
        }
        NSString *owner = w[(__bridge id)kCGWindowOwnerName];
        if ([owner isEqualToString:@"Window Server"] || [owner isEqualToString:@"WindowManager"]) {
            continue;
        }
        NSNumber *sharing = w[(__bridge id)kCGWindowSharingState];
        NSString *name = w[(__bridge id)kCGWindowName];
        if ((sharing != nil && [sharing intValue] != kCGWindowSharingNone)
            || (name != nil && name.length > 0)) {
            granted = 1;
            break;
        }
    }
    CFRelease(list);
    return granted;
}

int kuku_macos_query_session_lock_state(int *out_logged_in, int *out_screen_locked);

int kuku_macos_preflight_screen_capture(void) {
    if (!gLegacyDefaultsCleaned) {
        gLegacyDefaultsCleaned = 1;
        [[NSUserDefaults standardUserDefaults] removeObjectForKey:@"kuku.screenCapturePromptedOnce"];
    }
    if (gScreenCaptureConfirmed) {
        return 1;
    }
    if (CGPreflightScreenCaptureAccess()) {
        gScreenCaptureConfirmed = 1;
        return 1;
    }
    if (geteuid() == 0) {
        int loggedIn = 1;
        int locked = 0;
        kuku_macos_query_session_lock_state(&loggedIn, &locked);
        if (!loggedIn) {
            // Root LoginWindow agent runs before any Aqua user TCC session is mounted.
            return 1;
        }
    }
    if (kuku_silent_window_list_has_screen_capture()) {
        gScreenCaptureConfirmed = 1;
        return 1;
    }
    return 0;
}

int kuku_macos_probe_screen_capture_live(void) {
    return kuku_macos_preflight_screen_capture();
}

int kuku_macos_request_screen_capture(void) {
    if (kuku_macos_preflight_screen_capture()) {
        return 1;
    }
    // Call `CGRequestScreenCaptureAccess()` at most ONCE per process lifetime so clicking the
    // permission button never queues multiple system dialogs.
    os_unfair_lock_lock(&gPermProbeLock);
    int alreadyRequested = gScreenCaptureRequested;
    gScreenCaptureRequested = 1;
    os_unfair_lock_unlock(&gPermProbeLock);
    if (!alreadyRequested) {
        if (CGRequestScreenCaptureAccess()) {
            gScreenCaptureConfirmed = 1;
            return 1;
        }
    }
    return kuku_macos_preflight_screen_capture();
}

int kuku_macos_is_accessibility_trusted(void) {
    if (geteuid() == 0) {
        int loggedIn = 1;
        int locked = 0;
        kuku_macos_query_session_lock_state(&loggedIn, &locked);
        if (!loggedIn) {
            return 1;
        }
    }
    NSDictionary *opts = @{(__bridge id)kAXTrustedCheckOptionPrompt : @NO};
    return AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)opts) ? 1 : 0;
}

int kuku_macos_prompt_accessibility(void) {
    if (kuku_macos_is_accessibility_trusted()) {
        return 1;
    }
    CFAbsoluteTime now = CFAbsoluteTimeGetCurrent();
    os_unfair_lock_lock(&gPermProbeLock);
    if ((now - gLastA11yPromptAt) < 10.0) {
        os_unfair_lock_unlock(&gPermProbeLock);
        return 0;
    }
    gLastA11yPromptAt = now;
    os_unfair_lock_unlock(&gPermProbeLock);
    NSDictionary *opts = @{(__bridge id)kAXTrustedCheckOptionPrompt : @YES};
    return AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)opts) ? 1 : 0;
}

static void kuku_schedule_cached_idr(KukuMacCaptureOutput *cap, uint64_t minIdrAgeNs) {
    if (!cap || !cap->_sampleQueue) {
        return;
    }
    uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    os_unfair_lock_lock(&cap->_lock);
    cap->_forceKeyframe = YES;
    cap->_idleSettleLeft = 2;
    BOOL hasFreshIdr = (minIdrAgeNs > 0
        && cap->_h264Count > 0
        && cap->_lastIdrEmitNs > 0
        && (nowNs - cap->_lastIdrEmitNs) < minIdrAgeNs
        && cap->_lastIdrIsHevc == cap->_preferHevc);
    BOOL shouldDispatch = (!hasFreshIdr
        && cap->_active
        && cap->_preferH264
        && cap->_lastPixelBuf != NULL
        && !cap->_idrDispatchPending);
    CVPixelBufferRef cachedPb = shouldDispatch ? CVPixelBufferRetain(cap->_lastPixelBuf) : NULL;
    if (cachedPb) {
        cap->_idrDispatchPending = YES;
    }
    os_unfair_lock_unlock(&cap->_lock);

    if (!cachedPb) {
        return;
    }

    // Instant Static-Desktop IDR Recovery: when macOS screen has 0 dirty rects, `SCStream` emits
    // `SCFrameStatusIdle` (`imageBuf == NULL`) or pauses callbacks altogether; immediately feeding
    // the retained `_lastPixelBuf` on serial `_sampleQueue` emits a fresh IDR in <2ms!
    dispatch_async(cap->_sampleQueue, ^{
        uint64_t checkNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        os_unfair_lock_lock(&cap->_lock);
        cap->_idrDispatchPending = NO;
        BOOL stillActive = cap->_active && cap->_preferH264;
        BOOL alreadyFresh = (minIdrAgeNs > 0
            && cap->_h264Count > 0
            && cap->_lastIdrEmitNs > 0
            && (checkNs - cap->_lastIdrEmitNs) < minIdrAgeNs
            && cap->_lastIdrIsHevc == cap->_preferHevc);
        BOOL wantHevc = cap->_preferHevc;
        uint32_t desiredBps = cap->_desiredBitrateBps;
        uint32_t targetFps = cap->_targetFps >= 10 ? cap->_targetFps : 60;
        if (stillActive && !alreadyFresh) {
            cap->_forceKeyframe = NO;
        }
        os_unfair_lock_unlock(&cap->_lock);

        if (stillActive && !alreadyFresh) {
            [cap encodePixelBuffer:cachedPb forceKey:YES wantHevc:wantHevc targetFps:targetFps desiredBps:desiredBps];
        }
        CVPixelBufferRelease(cachedPb);
    });
}

static void kuku_maybe_refresh_excluded_windows_for_cap(KukuMacCaptureOutput *cap) {
    if (!cap) {
        return;
    }
    uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    os_unfair_lock_lock(&cap->_lock);
    if (!cap->_active
        || cap->_stream == nil
        || cap->_filterRefreshPending
        || (cap->_lastExclusionCheckNs != 0 && (nowNs - cap->_lastExclusionCheckNs) < KUKU_EXCLUSION_CHECK_INTERVAL_NS)) {
        os_unfair_lock_unlock(&cap->_lock);
        return;
    }
    cap->_lastExclusionCheckNs = nowNs;
    NSSet<NSNumber *> *knownExcluded = cap->_excludedWindowIds;
    os_unfair_lock_unlock(&cap->_lock);

    NSSet<NSNumber *> *liveOwnExcluded = kuku_collect_own_excluded_cgwindow_ids();
    if (liveOwnExcluded.count == 0) {
        return;
    }
    if (knownExcluded != nil && [liveOwnExcluded isSubsetOfSet:knownExcluded]) {
        return;
    }
    if (!kuku_macos_preflight_screen_capture()) {
        return;
    }

    os_unfair_lock_lock(&cap->_lock);
    if (!cap->_active || cap->_stream == nil || cap->_filterRefreshPending) {
        os_unfair_lock_unlock(&cap->_lock);
        return;
    }
    cap->_filterRefreshPending = YES;
    SCStream *activeStream = cap->_stream;
    uint32_t activeDisplayId = cap->_displayId;
    uint64_t expectedStreamGen = cap->_streamGen;
    uint32_t curW = 0;
    uint32_t curH = 0;
    if (cap->_srcDisplayW > 0 && cap->_srcDisplayH > 0) {
        kuku_compute_scstream_dims(cap->_srcDisplayW, cap->_srcDisplayH, cap->_maxShortEdge, cap->_preferHevc, &curW, &curH);
    } else {
        curW = cap->_vtWidth > 0 ? cap->_vtWidth : cap->_width;
        curH = cap->_vtHeight > 0 ? cap->_vtHeight : cap->_height;
    }
    uint32_t curFps = cap->_targetFps >= 10 ? cap->_targetFps : 60;
    os_unfair_lock_unlock(&cap->_lock);

    [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                               onScreenWindowsOnly:NO
                                                 completionHandler:^(SCShareableContent * _Nullable content, NSError * _Nullable error) {
        if (error || !content || content.displays.count == 0) {
            os_unfair_lock_lock(&cap->_lock);
            cap->_filterRefreshPending = NO;
            os_unfair_lock_unlock(&cap->_lock);
            return;
        }
        SCDisplay *target = nil;
        for (SCDisplay *d in content.displays) {
            if (d.displayID == activeDisplayId) {
                target = d;
                break;
            }
        }
        if (!target) {
            target = content.displays.firstObject;
        }
        if (!target) {
            os_unfair_lock_lock(&cap->_lock);
            cap->_filterRefreshPending = NO;
            os_unfair_lock_unlock(&cap->_lock);
            return;
        }
        NSSet<NSNumber *> *matchedIds = nil;
        NSArray<SCWindow *> *excludedWins = kuku_macos_excluded_scwindows(content, &matchedIds);
        NSSet<NSNumber *> *mergedKnown = matchedIds
            ? [matchedIds setByAddingObjectsFromSet:liveOwnExcluded]
            : liveOwnExcluded;
        SCContentFilter *newFilter = [[SCContentFilter alloc] initWithDisplay:target excludingWindows:excludedWins];
        [activeStream updateContentFilter:newFilter completionHandler:^(NSError * _Nullable updErr) {
            BOOL sameStream = NO;
            os_unfair_lock_lock(&cap->_lock);
            cap->_filterRefreshPending = NO;
            if (!updErr && cap->_active && cap->_stream == activeStream && cap->_streamGen == expectedStreamGen) {
                cap->_activeFilter = newFilter;
                cap->_excludedWindowIds = mergedKnown;
                cap->_forceKeyframe = YES;
                cap->_idleSettleLeft = 2;
                sameStream = YES;
            }
            os_unfair_lock_unlock(&cap->_lock);

            if (sameStream && curW >= 240 && curH >= 240 && kuku_macos_at_least(14)) {
                BOOL showCursor = atomic_load_explicit(&g_shows_cursor, memory_order_acquire) ? YES : NO;
                SCStreamConfiguration *shotCfg = kuku_build_scstream_config(curW, curH, curFps, showCursor);
                kuku_capture_single_shot_if_available(newFilter, shotCfg, ^(CMSampleBufferRef _Nullable sample, NSError * _Nullable shotErr) {
                    if (!shotErr && sample != NULL) {
                        CFRetain(sample);
                        dispatch_async(cap->_sampleQueue, ^{
                            os_unfair_lock_lock(&cap->_lock);
                            BOOL stillSame = (cap->_active && cap->_streamGen == expectedStreamGen && cap->_stream == activeStream);
                            if (stillSame) {
                                cap->_forceKeyframe = YES;
                            }
                            os_unfair_lock_unlock(&cap->_lock);
                            if (stillSame) {
                                [cap ingestScreenSampleBuffer:sample fromStream:activeStream];
                            }
                            CFRelease(sample);
                        });
                    } else {
                        kuku_schedule_cached_idr(cap, 0);
                    }
                });
            } else if (sameStream) {
                kuku_schedule_cached_idr(cap, 0);
            }
        }];
    }];
}

int kuku_macos_capture_start_ex(uint32_t display_id, uint32_t max_w, uint32_t max_h, uint32_t fps, int mark_primary) {
    (void)max_w;
    (void)max_h;
    // Hard gate: never invoke `SCShareableContent` unless Screen Recording is confirmed granted,
    // preventing repeated system modal popups if permissions were revoked or binary signature changed.
    if (!kuku_macos_preflight_screen_capture()) {
        return -4;
    }

    uint32_t resolvedId = kuku_resolve_display_id(display_id);
    KukuMacCaptureOutput *cap = kuku_get_or_create_capture_for_display(resolvedId, mark_primary != 0);
    __block int finalCode = -2;

    dispatch_sync(cap->_lifecycleQueue, ^{
        uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        os_unfair_lock_lock(&cap->_lock);
        cap->_lastPollNs = nowNs;
        BOOL alreadySame = (cap->_active && cap->_stream != nil);
        os_unfair_lock_unlock(&cap->_lock);
        if (alreadySame) {
            uint32_t expectedOwner = 0;
            atomic_compare_exchange_strong_explicit(
                &g_audio_owner_display_id,
                &expectedOwner,
                resolvedId,
                memory_order_acq_rel,
                memory_order_relaxed
            );
            kuku_maybe_refresh_excluded_windows_for_cap(cap);
            // Instant 0ms display switch / secondary viewer attach: emit an immediate IDR keyframe
            // from the already-warm `SCStream` & `VTCompressionSession` without tearing down anything!
            kuku_schedule_cached_idr(cap, 15000000ULL);
            finalCode = 0;
            return;
        }

        // Only back off briefly if the PREVIOUS start attempt actually failed (never throttle normal
        // `stop_capture()` -> `ensure_capture_started()` reconnects!).
        CFAbsoluteTime now = CFAbsoluteTimeGetCurrent();
        os_unfair_lock_lock(&gPermProbeLock);
        if (gLastSckStartFailAt > 0.0 && (now - gLastSckStartFailAt) < 0.75) {
            os_unfair_lock_unlock(&gPermProbeLock);
            finalCode = -5;
            return;
        }
        os_unfair_lock_unlock(&gPermProbeLock);

        // Tear down any stale stream on THIS display's slot cleanly with generation fencing
        SCStream *oldStream = nil;
        CVPixelBufferRef oldPb = NULL;
        dispatch_semaphore_t staleSem = nil;
        os_unfair_lock_lock(&cap->_lock);
        uint64_t myGen = ++cap->_streamGen;
        oldStream = cap->_stream;
        oldPb = cap->_lastPixelBuf;
        staleSem = cap->_firstFrameSem;
        cap->_lastPixelBuf = NULL;
        cap->_stream = nil;
        cap->_activeFilter = nil;
        cap->_excludedWindowIds = nil;
        cap->_filterRefreshPending = NO;
        cap->_firstFrameSem = nil;
        cap->_active = NO;
        cap->_configuredOutW = 0;
        cap->_configuredOutH = 0;
        cap->_forceKeyframe = YES;
        cap->_awaitingKeyframe = NO;
        cap->_idrDispatchPending = NO;
        cap->_lastOverflowIdrNs = 0;
        cap->_highestTakenSeq = 0;
        cap->_idleSettleLeft = 2;
        cap->_lastCursorPt = CGPointMake(-99999.0, -99999.0);
        cap->_lastCursorSeed = -1;
        [cap clearH264RingLocked];
        os_unfair_lock_unlock(&cap->_lock);
        if (staleSem) {
            dispatch_semaphore_signal(staleSem);
        }
        if (oldPb) {
            CVPixelBufferRelease(oldPb);
        }
        [cap teardownVtSession];
        if (oldStream) {
            [oldStream stopCaptureWithCompletionHandler:^(NSError * _Nullable err) { (void)err; }];
        }

        __block int resultCode = -2;
        __block SCStream *startedStream = nil;
        __block SCContentFilter *startedFilter = nil;
        __block SCStreamConfiguration *startedCfg = nil;
        dispatch_semaphore_t firstFrameSem = dispatch_semaphore_create(0);
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);

        // Query `onScreenWindowsOnly:NO` so borderless `NSWindowSharingNone` / staged `alpha=0`
        // privacy blackout curtains (`KuKuPrivacyCurtain`) and `"KuKu 远程安全提示"` banners are
        // ALWAYS returned in `content.windows` and excluded from `SCContentFilter` right from frame 0!
        [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                                   onScreenWindowsOnly:NO
                                                     completionHandler:^(SCShareableContent * _Nullable content, NSError * _Nullable error) {
            if (error || !content || content.displays.count == 0) {
                resultCode = -3;
                dispatch_semaphore_signal(sem);
                return;
            }
            SCDisplay *target = nil;
            for (SCDisplay *d in content.displays) {
                if (d.displayID == resolvedId) {
                    target = d;
                    break;
                }
            }
            if (!target) {
                target = content.displays.firstObject;
            }

            uint32_t srcW = (uint32_t)target.width;
            uint32_t srcH = (uint32_t)target.height;
            // Query native Retina backing pixel dimensions (`2x` HiDPI) so 1280x800 / 1440x900 / 1512x982
            // Retina displays stream razor-sharp 1920x1200+ pixels instead of blurry 1x logical points.
            CGDisplayModeRef dmode = CGDisplayCopyDisplayMode(target.displayID);
            if (dmode != NULL) {
                size_t pxW = CGDisplayModeGetPixelWidth(dmode);
                size_t pxH = CGDisplayModeGetPixelHeight(dmode);
                CGDisplayModeRelease(dmode);
                if (pxW >= (size_t)srcW && pxH >= (size_t)srcH && pxW <= 16384 && pxH <= 16384) {
                    srcW = (uint32_t)pxW;
                    srcH = (uint32_t)pxH;
                }
            }
            if (srcW == 0) srcW = 1280;
            if (srcH == 0) srcH = 720;

            os_unfair_lock_lock(&cap->_lock);
            uint32_t activeShortCap = cap->_maxShortEdge;
            BOOL preferHevc = cap->_preferHevc;
            uint32_t preconfiguredFps = cap->_fpsExplicitlySet ? cap->_targetFps : 0;
            os_unfair_lock_unlock(&cap->_lock);

            uint32_t outW = srcW;
            uint32_t outH = srcH;
            kuku_compute_scstream_dims(srcW, srcH, activeShortCap, preferHevc, &outW, &outH);

            uint32_t clampedFps = preconfiguredFps >= 10 ? preconfiguredFps : fps;
            if (clampedFps < 10) clampedFps = 10;
            if (clampedFps > 144) clampedFps = 144;

            NSSet<NSNumber *> *matchedExcludedIds = nil;
            NSArray<SCWindow *> *excludedWins = kuku_macos_excluded_scwindows(content, &matchedExcludedIds);
            SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:target excludingWindows:excludedWins];
            BOOL showCursor = atomic_load_explicit(&g_shows_cursor, memory_order_acquire) ? YES : NO;
            SCStreamConfiguration *cfg = kuku_build_scstream_config(outW, outH, clampedFps, showCursor);

            SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:cfg delegate:cap];
            NSError *addErr = nil;
            if (![stream addStreamOutput:cap type:SCStreamOutputTypeScreen sampleHandlerQueue:cap->_sampleQueue error:&addErr]) {
                resultCode = -4;
                dispatch_semaphore_signal(sem);
                return;
            }
            if (@available(macOS 13.0, *)) {
                NSError *audioAddErr = nil;
                [stream addStreamOutput:cap type:SCStreamOutputTypeAudio sampleHandlerQueue:cap->_audioQueue error:&audioAddErr];
            }

            uint32_t expectedOwner = 0;
            atomic_compare_exchange_strong_explicit(
                &g_audio_owner_display_id,
                &expectedOwner,
                target.displayID,
                memory_order_acq_rel,
                memory_order_relaxed
            );

            // Pre-arm stream state BEFORE `startCaptureWithCompletionHandler:` so if `SCStream` delivers
            // its very first `CMSampleBuffer` on `_sampleQueue` microseconds before the completion block
            // runs, `ingestScreenSampleBuffer:fromStream:` accepts and encodes it immediately!
            os_unfair_lock_lock(&cap->_lock);
            if (cap->_streamGen == myGen) {
                cap->_stream = stream;
                cap->_activeFilter = filter;
                cap->_excludedWindowIds = matchedExcludedIds;
                cap->_lastExclusionCheckNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
                cap->_firstFrameSem = firstFrameSem;
                cap->_displayId = target.displayID;
                cap->_srcDisplayW = srcW;
                cap->_srcDisplayH = srcH;
                cap->_configuredOutW = outW;
                cap->_configuredOutH = outH;
                if (!cap->_fpsExplicitlySet) {
                    cap->_targetFps = clampedFps;
                }
                cap->_active = YES;
                cap->_forceKeyframe = YES;
                cap->_idleSettleLeft = 2;
            }
            os_unfair_lock_unlock(&cap->_lock);

            [stream startCaptureWithCompletionHandler:^(NSError * _Nullable startErr) {
                if (startErr) {
                    os_unfair_lock_lock(&cap->_lock);
                    if (cap->_streamGen == myGen) {
                        cap->_active = NO;
                        cap->_stream = nil;
                        cap->_activeFilter = nil;
                        cap->_excludedWindowIds = nil;
                        cap->_firstFrameSem = nil;
                    }
                    os_unfair_lock_unlock(&cap->_lock);
                    resultCode = -5;
                } else {
                    gScreenCaptureConfirmed = 1;
                    BOOL superseded = NO;
                    os_unfair_lock_lock(&cap->_lock);
                    if (cap->_streamGen != myGen) {
                        superseded = YES;
                    }
                    os_unfair_lock_unlock(&cap->_lock);
                    if (superseded) {
                        [stream stopCaptureWithCompletionHandler:^(NSError * _Nullable e) { (void)e; }];
                        resultCode = -5;
                    } else {
                        startedStream = stream;
                        startedFilter = filter;
                        startedCfg = cfg;
                        resultCode = 0;
                    }
                }
                dispatch_semaphore_signal(sem);
            }];
        }];

        dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(3 * NSEC_PER_SEC)));
        if (resultCode != 0) {
            os_unfair_lock_lock(&gPermProbeLock);
            gLastSckStartFailAt = CFAbsoluteTimeGetCurrent();
            os_unfair_lock_unlock(&gPermProbeLock);
            finalCode = resultCode;
            return;
        }

        os_unfair_lock_lock(&gPermProbeLock);
        gLastSckStartFailAt = 0.0;
        os_unfair_lock_unlock(&gPermProbeLock);

        // Wait up to 35ms for `SCStream` to deliver & hardware-encode its initial IDR frame.
        // If the macOS desktop is 100% motionless (`SCFrameStatusIdle` / 0 dirty rects), fall back
        // immediately to `SCScreenshotManager` so reconnects ALWAYS emit an initial IDR in <50ms!
        long gotInitial = dispatch_semaphore_wait(
            firstFrameSem,
            dispatch_time(DISPATCH_TIME_NOW, (int64_t)(35 * NSEC_PER_MSEC))
        );
        if (gotInitial != 0 && startedFilter != nil && startedCfg != nil && startedStream != nil) {
            os_unfair_lock_lock(&cap->_lock);
            if (cap->_firstFrameSem == firstFrameSem) {
                cap->_firstFrameSem = nil;
            }
            BOOL needShot = (cap->_active && cap->_streamGen == myGen && cap->_lastPixelBuf == NULL);
            os_unfair_lock_unlock(&cap->_lock);

            if (needShot) {
                if (kuku_macos_at_least(14)) {
                    dispatch_semaphore_t shotSem = dispatch_semaphore_create(0);
                    kuku_capture_single_shot_if_available(startedFilter, startedCfg, ^(CMSampleBufferRef _Nullable sample, NSError * _Nullable shotErr) {
                        if (!shotErr && sample != NULL) {
                            CFRetain(sample);
                            dispatch_sync(cap->_sampleQueue, ^{
                                [cap ingestScreenSampleBuffer:sample fromStream:startedStream];
                            });
                            CFRelease(sample);
                        }
                        dispatch_semaphore_signal(shotSem);
                    });
                    dispatch_semaphore_wait(shotSem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(120 * NSEC_PER_MSEC)));
                }
            }
        }

        finalCode = 0;
    });

    return finalCode;
}

int kuku_macos_capture_start(uint32_t display_id, uint32_t max_w, uint32_t max_h, uint32_t fps) {
    return kuku_macos_capture_start_ex(display_id, max_w, max_h, fps, 1);
}

void kuku_macos_capture_stop(void) {
    os_unfair_lock_lock(&gInitLock);
    NSArray<KukuMacCaptureOutput *> *allCaps = gCapturesByDisplay ? [gCapturesByDisplay allValues] : @[];
    [gCapturesByDisplay removeAllObjects];
    gPrimaryDisplayId = 0;
    os_unfair_lock_unlock(&gInitLock);

    atomic_store_explicit(&g_audio_owner_display_id, 0u, memory_order_release);
    os_unfair_lock_lock(&gAudioRingLock);
    gAudioHead = 0;
    gAudioCount = 0;
    os_unfair_lock_unlock(&gAudioRingLock);

    os_unfair_lock_lock(&gPermProbeLock);
    gLastSckStartFailAt = 0.0;
    os_unfair_lock_unlock(&gPermProbeLock);

    for (KukuMacCaptureOutput *cap in allCaps) {
        dispatch_sync(cap->_lifecycleQueue, ^{
            kuku_teardown_capture_instance_body(cap);
        });
    }
}

void kuku_macos_capture_set_h264_mode(int enabled) {
    BOOL next = (enabled != 0);
    os_unfair_lock_lock(&gInitLock);
    gDefaultPreferH264 = next;
    NSArray<KukuMacCaptureOutput *> *allCaps = gCapturesByDisplay ? [gCapturesByDisplay allValues] : @[];
    os_unfair_lock_unlock(&gInitLock);

    for (KukuMacCaptureOutput *cap in allCaps) {
        BOOL scheduleIdr = NO;
        os_unfair_lock_lock(&cap->_lock);
        if (cap->_preferH264 != next) {
            cap->_preferH264 = next;
            cap->_forceKeyframe = YES;
            if (!next) {
                [cap clearH264RingLocked];
            } else {
                scheduleIdr = YES;
            }
        }
        os_unfair_lock_unlock(&cap->_lock);
        if (scheduleIdr) {
            kuku_schedule_cached_idr(cap, 0);
        }
    }
}

void kuku_macos_capture_set_hevc_mode(int enabled) {
    BOOL next = (enabled != 0);
    os_unfair_lock_lock(&gInitLock);
    gDefaultPreferHevc = next;
    NSArray<KukuMacCaptureOutput *> *allCaps = gCapturesByDisplay ? [gCapturesByDisplay allValues] : @[];
    os_unfair_lock_unlock(&gInitLock);

    for (KukuMacCaptureOutput *cap in allCaps) {
        BOOL codecChanged = NO;
        os_unfair_lock_lock(&cap->_lock);
        uint32_t outW = cap->_configuredOutW;
        uint32_t outH = cap->_configuredOutH;
        BOOL dimsChanged = NO;
        if (cap->_active && cap->_stream != nil && cap->_srcDisplayW > 0 && cap->_srcDisplayH > 0) {
            kuku_compute_scstream_dims(cap->_srcDisplayW, cap->_srcDisplayH, cap->_maxShortEdge, next, &outW, &outH);
            dimsChanged = (outW != cap->_configuredOutW || outH != cap->_configuredOutH);
        }
        if (cap->_preferHevc != next || dimsChanged) {
            codecChanged = (cap->_preferHevc != next);
            cap->_preferHevc = next;
            cap->_forceKeyframe = YES;
            if (codecChanged) {
                [cap clearH264RingLocked];
            }
            kuku_apply_stream_output_locked(cap, dimsChanged);
        }
        os_unfair_lock_unlock(&cap->_lock);
        if (codecChanged) {
            kuku_schedule_cached_idr(cap, 0);
        }
    }
}

void kuku_macos_capture_set_h264_bitrate(uint32_t bitrate_bps) {
    if (bitrate_bps < 100000) bitrate_bps = 100000;
    if (bitrate_bps > 60000000) bitrate_bps = 60000000;
    os_unfair_lock_lock(&gInitLock);
    gDefaultBitrateBps = bitrate_bps;
    NSArray<KukuMacCaptureOutput *> *allCaps = gCapturesByDisplay ? [gCapturesByDisplay allValues] : @[];
    os_unfair_lock_unlock(&gInitLock);

    for (KukuMacCaptureOutput *cap in allCaps) {
        os_unfair_lock_lock(&cap->_lock);
        cap->_desiredBitrateBps = bitrate_bps;
        os_unfair_lock_unlock(&cap->_lock);
    }
}

void kuku_macos_capture_set_max_height(uint32_t max_h) {
    if (max_h > 0 && max_h < 720) max_h = 720;
    os_unfair_lock_lock(&gInitLock);
    gDefaultMaxShortEdge = max_h;
    NSArray<KukuMacCaptureOutput *> *allCaps = gCapturesByDisplay ? [gCapturesByDisplay allValues] : @[];
    os_unfair_lock_unlock(&gInitLock);

    for (KukuMacCaptureOutput *cap in allCaps) {
        SCStream *activeStream = nil;
        SCContentFilter *activeFilter = nil;
        uint64_t expectedGen = 0;
        uint32_t targetW = 0;
        uint32_t targetH = 0;
        uint32_t curFps = 60;
        os_unfair_lock_lock(&cap->_lock);
        uint32_t outW = cap->_configuredOutW;
        uint32_t outH = cap->_configuredOutH;
        BOOL hasActiveStream = (cap->_active && cap->_stream != nil && cap->_srcDisplayW > 0 && cap->_srcDisplayH > 0);
        if (hasActiveStream) {
            kuku_compute_scstream_dims(cap->_srcDisplayW, cap->_srcDisplayH, max_h, cap->_preferHevc, &outW, &outH);
        }
        if (cap->_maxShortEdge != max_h || (hasActiveStream && (outW != cap->_configuredOutW || outH != cap->_configuredOutH))) {
            cap->_maxShortEdge = max_h;
            cap->_forceKeyframe = YES;
            cap->_idleSettleLeft = 2;
            if (hasActiveStream && (outW != cap->_configuredOutW || outH != cap->_configuredOutH)) {
                activeStream = cap->_stream;
                activeFilter = cap->_activeFilter;
                expectedGen = cap->_streamGen;
                curFps = cap->_targetFps >= 10 ? cap->_targetFps : 60;
                targetW = outW;
                targetH = outH;
            }
        }
        os_unfair_lock_unlock(&cap->_lock);
        if (activeStream && targetW >= 240 && targetH >= 240) {
            BOOL showCursor = atomic_load_explicit(&g_shows_cursor, memory_order_acquire) ? YES : NO;
            SCStreamConfiguration *cfg = kuku_build_scstream_config(targetW, targetH, curFps, showCursor);
            [activeStream updateConfiguration:cfg completionHandler:^(NSError * _Nullable err) {
                if (!err) {
                    os_unfair_lock_lock(&cap->_lock);
                    if (cap->_active && cap->_streamGen == expectedGen && cap->_stream == activeStream) {
                        cap->_configuredOutW = targetW;
                        cap->_configuredOutH = targetH;
                    }
                    os_unfair_lock_unlock(&cap->_lock);
                    if (activeFilter != nil && kuku_macos_at_least(14)) {
                        kuku_capture_single_shot_if_available(activeFilter, cfg, ^(CMSampleBufferRef _Nullable sample, NSError * _Nullable shotErr) {
                            if (!shotErr && sample != NULL) {
                                CFRetain(sample);
                                dispatch_async(cap->_sampleQueue, ^{
                                    os_unfair_lock_lock(&cap->_lock);
                                    BOOL sameGen = (cap->_active && cap->_streamGen == expectedGen && cap->_stream == activeStream);
                                    if (sameGen) {
                                        cap->_forceKeyframe = YES;
                                    }
                                    os_unfair_lock_unlock(&cap->_lock);
                                    if (sameGen) {
                                        [cap ingestScreenSampleBuffer:sample fromStream:activeStream];
                                    }
                                    CFRelease(sample);
                                });
                            }
                        });
                    }
                }
            }];
        }
    }
}

void kuku_macos_capture_set_fps(uint32_t fps) {
    if (fps < 10) fps = 10;
    if (fps > 144) fps = 144;
    os_unfair_lock_lock(&gInitLock);
    gDefaultTargetFps = fps;
    gDefaultFpsExplicitlySet = YES;
    NSArray<KukuMacCaptureOutput *> *allCaps = gCapturesByDisplay ? [gCapturesByDisplay allValues] : @[];
    os_unfair_lock_unlock(&gInitLock);

    for (KukuMacCaptureOutput *cap in allCaps) {
        SCStream *activeStream = nil;
        uint32_t curW = 0;
        uint32_t curH = 0;
        os_unfair_lock_lock(&cap->_lock);
        cap->_fpsExplicitlySet = YES;
        if (cap->_targetFps != fps) {
            cap->_targetFps = fps;
            if (cap->_active && cap->_stream != nil) {
                activeStream = cap->_stream;
                if (cap->_srcDisplayW > 0 && cap->_srcDisplayH > 0) {
                    kuku_compute_scstream_dims(cap->_srcDisplayW, cap->_srcDisplayH, cap->_maxShortEdge, cap->_preferHevc, &curW, &curH);
                } else {
                    curW = cap->_vtWidth > 0 ? cap->_vtWidth : cap->_width;
                    curH = cap->_vtHeight > 0 ? cap->_vtHeight : cap->_height;
                }
            }
        }
        os_unfair_lock_unlock(&cap->_lock);
        if (activeStream && curW >= 240 && curH >= 240) {
            BOOL showCursor = atomic_load_explicit(&g_shows_cursor, memory_order_acquire) ? YES : NO;
            SCStreamConfiguration *cfg = kuku_build_scstream_config(curW, curH, fps, showCursor);
            [activeStream updateConfiguration:cfg completionHandler:^(NSError * _Nullable err) { (void)err; }];
        }
    }
}

void kuku_macos_set_shows_cursor(bool show) {
    bool prev = atomic_exchange_explicit(&g_shows_cursor, show, memory_order_acq_rel);
    if (prev == show) {
        return;
    }
    NSArray<KukuMacCaptureOutput *> *allCaps = kuku_snapshot_all_captures();
    for (KukuMacCaptureOutput *cap in allCaps) {
        os_unfair_lock_lock(&cap->_lock);
        if (cap->_lastPixelBuf) {
            CVPixelBufferRelease(cap->_lastPixelBuf);
            cap->_lastPixelBuf = NULL;
        }
        cap->_lastCursorPt = CGPointMake(-99999.0, -99999.0);
        cap->_lastCursorSeed = -1;
        // Refresh an immediate single-shot IDR frame on BOTH `NO -> YES` and `YES -> NO` transitions
        // and invalidate `_lastPixelBuf` so static desktops immediately show/remove the OS cursor
        // without ever re-encoding a stale cursorless or cursor-bearing cached buffer!
        kuku_apply_stream_output_locked(cap, YES);
        os_unfair_lock_unlock(&cap->_lock);
    }
}

void kuku_macos_capture_request_h264_keyframe_for_display(uint32_t display_id) {
    KukuMacCaptureOutput *cap = kuku_lookup_capture_for_display(display_id);
    if (cap) {
        uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        os_unfair_lock_lock(&cap->_lock);
        cap->_lastPollNs = nowNs;
        os_unfair_lock_unlock(&cap->_lock);
        kuku_schedule_cached_idr(cap, 30000000ULL);
    }
}

void kuku_macos_capture_request_h264_keyframe(void) {
    NSArray<KukuMacCaptureOutput *> *allCaps = kuku_snapshot_all_captures();
    for (KukuMacCaptureOutput *cap in allCaps) {
        kuku_schedule_cached_idr(cap, 30000000ULL);
    }
}

void kuku_macos_capture_wake(uint32_t wake_fps) {
    if (wake_fps < 15) wake_fps = 15;
    if (wake_fps > 144) wake_fps = 144;
    NSArray<KukuMacCaptureOutput *> *allCaps = kuku_snapshot_all_captures();
    for (KukuMacCaptureOutput *cap in allCaps) {
        SCStream *activeStream = nil;
        uint32_t curW = 0;
        uint32_t curH = 0;
        os_unfair_lock_lock(&cap->_lock);
        cap->_idleSettleLeft = 2;
        if (cap->_active && cap->_stream != nil && cap->_targetFps < wake_fps) {
            cap->_targetFps = wake_fps;
            activeStream = cap->_stream;
            if (cap->_srcDisplayW > 0 && cap->_srcDisplayH > 0) {
                kuku_compute_scstream_dims(cap->_srcDisplayW, cap->_srcDisplayH, cap->_maxShortEdge, cap->_preferHevc, &curW, &curH);
            } else {
                curW = cap->_vtWidth > 0 ? cap->_vtWidth : cap->_width;
                curH = cap->_vtHeight > 0 ? cap->_vtHeight : cap->_height;
            }
        }
        os_unfair_lock_unlock(&cap->_lock);
        os_unfair_lock_lock(&cap->_vtLock);
        cap->_lastVtEncodeNs = 0;
        os_unfair_lock_unlock(&cap->_vtLock);
        if (activeStream && curW >= 240 && curH >= 240) {
            BOOL showCursor = atomic_load_explicit(&g_shows_cursor, memory_order_acquire) ? YES : NO;
            SCStreamConfiguration *cfg = kuku_build_scstream_config(curW, curH, wake_fps, showCursor);
            [activeStream updateConfiguration:cfg completionHandler:^(NSError * _Nullable err) { (void)err; }];
        }
    }
}

void kuku_macos_sync_blackout_screen_geometry(void);

void kuku_macos_capture_notify_display_resized(uint32_t display_id) {
    kuku_macos_sync_blackout_screen_geometry();
    NSArray<KukuMacCaptureOutput *> *allCaps = kuku_snapshot_all_captures();
    for (KukuMacCaptureOutput *cap in allCaps) {
        BOOL refreshed = NO;
        os_unfair_lock_lock(&cap->_lock);
        if (cap->_active && cap->_stream != nil && (display_id == 0 || cap->_displayId == display_id)) {
            uint32_t did = cap->_displayId;
            CGRect bounds = CGDisplayBounds(did);
            uint32_t srcW = bounds.size.width >= 64.0 ? (uint32_t)llround(bounds.size.width) : 0;
            uint32_t srcH = bounds.size.height >= 64.0 ? (uint32_t)llround(bounds.size.height) : 0;
            CGDisplayModeRef dmode = CGDisplayCopyDisplayMode(did);
            if (dmode != NULL) {
                size_t pxW = CGDisplayModeGetPixelWidth(dmode);
                size_t pxH = CGDisplayModeGetPixelHeight(dmode);
                CGDisplayModeRelease(dmode);
                if (pxW >= (size_t)srcW && pxH >= (size_t)srcH && pxW <= 16384 && pxH <= 16384) {
                    srcW = (uint32_t)pxW;
                    srcH = (uint32_t)pxH;
                }
            }
            if (srcW >= 240 && srcH >= 240 && (srcW != cap->_srcDisplayW || srcH != cap->_srcDisplayH)) {
                cap->_srcDisplayW = srcW;
                cap->_srcDisplayH = srcH;
            }
            kuku_apply_stream_output_locked(cap, NO);
            refreshed = YES;
        }
        os_unfair_lock_unlock(&cap->_lock);
        if (refreshed) {
            kuku_schedule_cached_idr(cap, 0);
        }
    }
}

const void *kuku_macos_copy_all_display_modes(uint32_t display_id) {
    @autoreleasepool {
        NSDictionary *opts = @{ (__bridge id)kCGDisplayShowDuplicateLowResolutionModes : @YES };
        CFArrayRef arr = CGDisplayCopyAllDisplayModes(display_id, (__bridge CFDictionaryRef)opts);
        if (!arr) {
            arr = CGDisplayCopyAllDisplayModes(display_id, NULL);
        }
        return (const void *)arr;
    }
}

int kuku_macos_capture_take_audio_pcm24k(
    uint32_t after_seq,
    uint32_t *out_seq,
    int16_t *out_pcm960
) {
    if (!out_seq || !out_pcm960) return 0;
    os_unfair_lock_lock(&gAudioRingLock);
    if (gAudioCount == 0) {
        os_unfair_lock_unlock(&gAudioRingLock);
        return 0;
    }
    size_t chosenOffset = gAudioCount;
    if (after_seq == 0) {
        chosenOffset = gAudioCount - 1;
    } else {
        for (size_t i = 0; i < gAudioCount; i++) {
            size_t idx = (gAudioHead + i) % KUKU_AUDIO_PCM_RING_CAP;
            if ((int32_t)(gAudioRingSeq[idx] - after_seq) > 0) {
                chosenOffset = i;
                break;
            }
        }
    }
    if (chosenOffset >= gAudioCount) {
        os_unfair_lock_unlock(&gAudioRingLock);
        return 0;
    }
    size_t slotIdx = (gAudioHead + chosenOffset) % KUKU_AUDIO_PCM_RING_CAP;
    *out_seq = gAudioRingSeq[slotIdx];
    memcpy(out_pcm960, gAudioRing[slotIdx], sizeof(int16_t) * KUKU_AUDIO_PCM_LEN);
    os_unfair_lock_unlock(&gAudioRingLock);
    return 1;
}

int kuku_macos_capture_take_video_for_display(
    uint32_t display_id,
    uint32_t after_seq,
    uint32_t *out_w,
    uint32_t *out_h,
    uint32_t *out_seq,
    uint8_t *out_is_key,
    uint8_t *out_is_hevc,
    uint8_t **out_ptr,
    size_t *out_len
) {
    KukuMacCaptureOutput *cap = kuku_lookup_capture_for_display(display_id);
    if (!cap) {
        return 0;
    }
    kuku_maybe_refresh_excluded_windows_for_cap(cap);
    uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    os_unfair_lock_lock(&cap->_lock);
    cap->_lastPollNs = nowNs;
    if (cap->_h264Count == 0) {
        BOOL needIdr = (after_seq == 0 && cap->_active && cap->_preferH264 && cap->_lastPixelBuf != NULL);
        if (after_seq == 0) {
            cap->_forceKeyframe = YES;
        }
        os_unfair_lock_unlock(&cap->_lock);
        if (needIdr) {
            kuku_schedule_cached_idr(cap, 30000000ULL);
        }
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
            BOOL canSchedule = (cap->_active && cap->_preferH264 && cap->_lastPixelBuf != NULL);
            cap->_forceKeyframe = YES;
            os_unfair_lock_unlock(&cap->_lock);
            if (canSchedule) {
                kuku_schedule_cached_idr(cap, 0);
            }
            return 0;
        }
    } else {
        // If `after_seq` fell completely behind the 96-slot circular ring, request a fresh IDR
        KukuH264Slot *oldest = &cap->_h264Ring[cap->_h264Head];
        bool gapDetected = ((int32_t)(oldest->seq - after_seq) > 1);

        // Fast catch-up: if a newer IDR keyframe exists after `after_seq`, jump straight to it
        for (size_t i = cap->_h264Count; i > 0; i--) {
            size_t idx = (cap->_h264Head + i - 1) % KUKU_H264_RING_CAP;
            KukuH264Slot *s = &cap->_h264Ring[idx];
            if ((int32_t)(s->seq - after_seq) > 0 && s->isKey && s->data && s->len > 0) {
                chosen = s;
                break;
            }
        }
        if (!chosen) {
            if (gapDetected) {
                BOOL canSchedule = (cap->_active && cap->_preferH264 && cap->_lastPixelBuf != NULL);
                cap->_forceKeyframe = YES;
                os_unfair_lock_unlock(&cap->_lock);
                if (canSchedule) {
                    kuku_schedule_cached_idr(cap, 30000000ULL);
                }
                return 0;
            }
            for (size_t i = 0; i < cap->_h264Count; i++) {
                size_t idx = (cap->_h264Head + i) % KUKU_H264_RING_CAP;
                KukuH264Slot *s = &cap->_h264Ring[idx];
                if ((int32_t)(s->seq - after_seq) > 0 && s->data && s->len > 0) {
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
    if (cap->_highestTakenSeq == 0 || (int32_t)(chosen->seq - cap->_highestTakenSeq) > 0) {
        cap->_highestTakenSeq = chosen->seq;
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
    if (out_is_hevc) {
        *out_is_hevc = chosen->isHevc;
    }
    *out_ptr = copy;
    *out_len = chosen->len;
    os_unfair_lock_unlock(&cap->_lock);
    return 1;
}

int kuku_macos_capture_take_video(
    uint32_t after_seq,
    uint32_t *out_w,
    uint32_t *out_h,
    uint32_t *out_seq,
    uint8_t *out_is_key,
    uint8_t *out_is_hevc,
    uint8_t **out_ptr,
    size_t *out_len
) {
    return kuku_macos_capture_take_video_for_display(0, after_seq, out_w, out_h, out_seq, out_is_key, out_is_hevc, out_ptr, out_len);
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
    uint8_t is_hevc = 0;
    return kuku_macos_capture_take_video_for_display(0, after_seq, out_w, out_h, out_seq, out_is_key, &is_hevc, out_ptr, out_len);
}

int kuku_macos_capture_is_active_for_display(uint32_t display_id) {
    KukuMacCaptureOutput *cap = kuku_lookup_capture_for_display(display_id);
    if (!cap) {
        return 0;
    }
    os_unfair_lock_lock(&cap->_lock);
    int act = (cap->_active && cap->_stream != nil) ? 1 : 0;
    os_unfair_lock_unlock(&cap->_lock);
    return act;
}

int kuku_macos_capture_is_active(void) {
    NSArray<KukuMacCaptureOutput *> *allCaps = kuku_snapshot_all_captures();
    for (KukuMacCaptureOutput *cap in allCaps) {
        os_unfair_lock_lock(&cap->_lock);
        BOOL act = (cap->_active && cap->_stream != nil);
        os_unfair_lock_unlock(&cap->_lock);
        if (act) {
            return 1;
        }
    }
    return 0;
}

uint32_t kuku_macos_capture_latest_seq_for_display(uint32_t display_id) {
    KukuMacCaptureOutput *cap = kuku_lookup_capture_for_display(display_id);
    if (!cap) {
        return 0;
    }
    uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    CVPixelBufferRef seedPb = NULL;
    os_unfair_lock_lock(&cap->_lock);
    BOOL wasInactiveRgbaSub = (cap->_rgbaSubscriberUntilNs <= nowNs);
    cap->_lastPollNs = nowNs;
    cap->_rgbaSubscriberUntilNs = nowNs + KUKU_RGBA_SUBSCRIBER_HOLD_NS;
    if ((wasInactiveRgbaSub || cap->_seq == 0 || cap->_rgbaBuf == NULL) && cap->_lastPixelBuf != NULL) {
        seedPb = CVPixelBufferRetain(cap->_lastPixelBuf);
    }
    uint32_t seq = cap->_seq;
    os_unfair_lock_unlock(&cap->_lock);
    if (seedPb) {
        [cap copyPixelBufferToRgbaCache:seedPb];
        CVPixelBufferRelease(seedPb);
        os_unfair_lock_lock(&cap->_lock);
        seq = cap->_seq;
        os_unfair_lock_unlock(&cap->_lock);
    }
    return seq;
}

uint32_t kuku_macos_capture_latest_seq(void) {
    return kuku_macos_capture_latest_seq_for_display(0);
}

uint32_t kuku_macos_capture_latest_h264_seq_for_display(uint32_t display_id) {
    KukuMacCaptureOutput *cap = kuku_lookup_capture_for_display(display_id);
    if (!cap) {
        return 0;
    }
    uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    os_unfair_lock_lock(&cap->_lock);
    cap->_lastPollNs = nowNs;
    uint32_t seq = cap->_h264Seq;
    os_unfair_lock_unlock(&cap->_lock);
    return seq;
}

uint32_t kuku_macos_capture_latest_h264_seq(void) {
    return kuku_macos_capture_latest_h264_seq_for_display(0);
}

/// Copies the latest captured RGBA frame for `display_id` (`0` = primary active stream) into a newly
/// malloc'd buffer returned via `*out_ptr`. Caller MUST free `*out_ptr` via `kuku_macos_free_buffer`.
int kuku_macos_capture_take_rgba_for_display(
    uint32_t display_id,
    uint32_t since_seq,
    uint32_t *out_w,
    uint32_t *out_h,
    uint32_t *out_seq,
    uint8_t **out_ptr,
    size_t *out_len
) {
    KukuMacCaptureOutput *cap = kuku_lookup_capture_for_display(display_id);
    if (!cap) {
        return 0;
    }
    kuku_maybe_refresh_excluded_windows_for_cap(cap);
    uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    CVPixelBufferRef seedPb = NULL;
    os_unfair_lock_lock(&cap->_lock);
    BOOL wasInactiveRgbaSub = (cap->_rgbaSubscriberUntilNs <= nowNs);
    cap->_lastPollNs = nowNs;
    cap->_rgbaSubscriberUntilNs = nowNs + KUKU_RGBA_SUBSCRIBER_HOLD_NS;
    if ((wasInactiveRgbaSub || cap->_seq == 0 || cap->_rgbaBuf == NULL) && cap->_lastPixelBuf != NULL) {
        seedPb = CVPixelBufferRetain(cap->_lastPixelBuf);
    }
    os_unfair_lock_unlock(&cap->_lock);
    if (seedPb) {
        [cap copyPixelBufferToRgbaCache:seedPb];
        CVPixelBufferRelease(seedPb);
    }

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

int kuku_macos_capture_take_rgba(
    uint32_t since_seq,
    uint32_t *out_w,
    uint32_t *out_h,
    uint32_t *out_seq,
    uint8_t **out_ptr,
    size_t *out_len
) {
    return kuku_macos_capture_take_rgba_for_display(0, since_seq, out_w, out_h, out_seq, out_ptr, out_len);
}

#include <dlfcn.h>

int kuku_macos_trigger_dock_action(int kind) {
    typedef int (*CoreDockSendNotificationFn)(CFStringRef notification, void *unused);
    static CoreDockSendNotificationFn sDockSend = NULL;
    static dispatch_once_t sDockOnce;
    dispatch_once(&sDockOnce, ^{
        sDockSend = (CoreDockSendNotificationFn)dlsym(RTLD_DEFAULT, "CoreDockSendNotification");
    });

    CFStringRef notif = NULL;
    if (kind == 1) {
        notif = CFSTR("com.apple.expose.awake");
    } else if (kind == 2) {
        notif = CFSTR("com.apple.showdesktop.awake");
    } else if (kind == 3) {
        notif = CFSTR("com.apple.expose.front.awake");
    } else if (kind == 4) {
        notif = CFSTR("com.apple.launchpad.toggle");
    }

    if (sDockSend != NULL && notif != NULL) {
        int rc = sDockSend(notif, NULL);
        if (rc == 0) {
            return 1;
        }
    }

    @autoreleasepool {
        NSTask *task = [[NSTask alloc] init];
        task.launchPath = @"/usr/bin/open";
        if (kind == 2) {
            task.arguments = @[ @"-a", @"/System/Applications/Mission Control.app", @"--args", @"1" ];
        } else {
            task.arguments = @[ @"-a", @"/System/Applications/Mission Control.app" ];
        }
        @try {
            [task launch];
            return 1;
        } @catch (NSException *ex) {
            (void)ex;
            return 0;
        }
    }
}

// Tag stamped onto `kCGEventSourceUserData` (`42`) of every `CGEvent` injected by `KuKu Remote`
// so the local controller `CGEventTap` never re-captures self-injected input during loopback tests.
#define KUKU_SYNTHETIC_EVENT_MAGIC 0x4B554B55524D5431LL

static uint32_t kuku_map_gesture_phase_to_cg(uint8_t krp_phase) {
    switch (krp_phase) {
        case 1: return kCGScrollPhaseBegan;     // 1
        case 2: return kCGScrollPhaseChanged;   // 2
        case 3: return kCGScrollPhaseEnded;     // 4
        case 4: return kCGScrollPhaseCancelled; // 8
        case 5: return kCGScrollPhaseMayBegin;  // 128
        default: return kCGScrollPhaseChanged;  // 2
    }
}

static void kuku_post_cg_gesture_bracket(
    CGEventSourceRef src,
    CGPoint pt,
    int64_t hid_type,
    uint64_t cg_flags
) {
    CGEventRef ev = CGEventCreate(src);
    if (!ev) return;
    CGEventSetType(ev, (CGEventType)29); // kCGEventGesture
    CGEventSetLocation(ev, pt);
    CGEventSetIntegerValueField(ev, (CGEventField)110, hid_type);
    CGEventSetIntegerValueField(ev, kCGEventSourceUserData, KUKU_SYNTHETIC_EVENT_MAGIC);
    if (cg_flags != 0) {
        CGEventSetFlags(ev, cg_flags);
    }
    CGEventPost(kCGHIDEventTap, ev);
    CFRelease(ev);
}

void kuku_macos_post_media_key(int nx_key_type, int is_down) {
    if (nx_key_type < 0 || nx_key_type > 31) return;
    @autoreleasepool {
        NSEventModifierFlags flags = is_down ? 0xa00 : 0xb00;
        NSInteger data1 = ((NSInteger)nx_key_type << 16) | ((is_down ? 0x0a : 0x0b) << 8);
        NSEvent *nsEv = [NSEvent otherEventWithType:NSEventTypeSystemDefined
                                           location:NSZeroPoint
                                      modifierFlags:flags
                                          timestamp:0
                                       windowNumber:0
                                            context:nil
                                            subtype:8
                                              data1:data1
                                              data2:-1];
        if (!nsEv) return;
        CGEventRef cgEv = [nsEv CGEvent];
        if (!cgEv) return;
        CGEventRef copyEv = CGEventCreateCopy(cgEv);
        if (!copyEv) return;
        CGEventSetIntegerValueField(copyEv, kCGEventSourceUserData, KUKU_SYNTHETIC_EVENT_MAGIC);
        CGEventPost(kCGHIDEventTap, copyEv);
        CFRelease(copyEv);
    }
}

void kuku_macos_post_trackpad_gesture(
    uint8_t kind,
    uint8_t phase,
    float val,
    float aux,
    double qx,
    double qy,
    uint64_t cg_flags
) {
    CGEventSourceRef src = CGEventSourceCreate(kCGEventSourceStateHIDSystemState);
    CGPoint pt = CGPointMake(qx, qy);
    uint32_t cgPhase = kuku_map_gesture_phase_to_cg(phase);

    if (kind == 1) {
        // Magnify (two-finger pinch-to-zoom -> `NSEventTypeMagnify = 30`, hidType = 8, field 113)
        if (phase == 1) {
            kuku_post_cg_gesture_bracket(src, pt, 61, cg_flags); // NSEventTypeBeginGesture
        }
        CGEventRef ev = CGEventCreate(src);
        if (ev) {
            CGEventSetType(ev, (CGEventType)29);
            CGEventSetLocation(ev, pt);
            CGEventSetIntegerValueField(ev, (CGEventField)110, 8);
            CGEventSetDoubleValueField(ev, (CGEventField)113, (double)val);
            CGEventSetIntegerValueField(ev, (CGEventField)132, (int64_t)cgPhase);
            CGEventSetIntegerValueField(ev, kCGEventSourceUserData, KUKU_SYNTHETIC_EVENT_MAGIC);
            if (cg_flags != 0) {
                CGEventSetFlags(ev, cg_flags);
            }
            CGEventPost(kCGHIDEventTap, ev);
            CFRelease(ev);
        }
        if (phase == 3 || phase == 4) {
            kuku_post_cg_gesture_bracket(src, pt, 62, cg_flags); // NSEventTypeEndGesture
        }
    } else if (kind == 2) {
        // Rotate (two-finger rotate -> `NSEventTypeRotate = 18`, hidType = 5, field 114)
        if (phase == 1) {
            kuku_post_cg_gesture_bracket(src, pt, 61, cg_flags);
        }
        CGEventRef ev = CGEventCreate(src);
        if (ev) {
            CGEventSetType(ev, (CGEventType)29);
            CGEventSetLocation(ev, pt);
            CGEventSetIntegerValueField(ev, (CGEventField)110, 5);
            CGEventSetDoubleValueField(ev, (CGEventField)114, (double)val);
            CGEventSetIntegerValueField(ev, (CGEventField)132, (int64_t)cgPhase);
            CGEventSetIntegerValueField(ev, kCGEventSourceUserData, KUKU_SYNTHETIC_EVENT_MAGIC);
            if (cg_flags != 0) {
                CGEventSetFlags(ev, cg_flags);
            }
            CGEventPost(kCGHIDEventTap, ev);
            CFRelease(ev);
        }
        if (phase == 3 || phase == 4) {
            kuku_post_cg_gesture_bracket(src, pt, 62, cg_flags);
        }
    } else if (kind == 3) {
        // SmartMagnify (two-finger double-tap -> `NSEventTypeSmartMagnify = 32`, hidType = 22)
        kuku_post_cg_gesture_bracket(src, pt, 61, cg_flags);
        CGEventRef ev = CGEventCreate(src);
        if (ev) {
            CGEventSetType(ev, (CGEventType)29);
            CGEventSetLocation(ev, pt);
            CGEventSetIntegerValueField(ev, (CGEventField)110, 22);
            CGEventSetIntegerValueField(ev, kCGEventSourceUserData, KUKU_SYNTHETIC_EVENT_MAGIC);
            if (cg_flags != 0) {
                CGEventSetFlags(ev, cg_flags);
            }
            CGEventPost(kCGHIDEventTap, ev);
            CFRelease(ev);
        }
        kuku_post_cg_gesture_bracket(src, pt, 62, cg_flags);
    } else if (kind == 4) {
        // SwipeNav (three-finger app swipe -> `NSEventTypeSwipe = 31`, hidType = 16, field 115)
        // Field 115 direction bits verified via `[NSEvent eventWithCGEvent:]`:
        //   1 -> deltaY = +1.0 (Up), 2 -> deltaY = -1.0 (Down),
        //   4 -> deltaX = +1.0 (Left / Back), 8 -> deltaX = -1.0 (Right / Forward)
        int64_t dirMask = 0;
        if (fabsf(val) >= fabsf(aux)) {
            if (val < -0.05f) dirMask = 4;
            else if (val > 0.05f) dirMask = 8;
        } else {
            if (aux > 0.05f) dirMask = 1;
            else if (aux < -0.05f) dirMask = 2;
        }
        if (dirMask != 0) {
            kuku_post_cg_gesture_bracket(src, pt, 61, cg_flags);
            CGEventRef ev = CGEventCreate(src);
            if (ev) {
                CGEventSetType(ev, (CGEventType)29);
                CGEventSetLocation(ev, pt);
                CGEventSetIntegerValueField(ev, (CGEventField)110, 16);
                CGEventSetIntegerValueField(ev, (CGEventField)115, dirMask);
                CGEventSetIntegerValueField(ev, kCGEventSourceUserData, KUKU_SYNTHETIC_EVENT_MAGIC);
                if (cg_flags != 0) {
                    CGEventSetFlags(ev, cg_flags);
                }
                CGEventPost(kCGHIDEventTap, ev);
                CFRelease(ev);
            }
            kuku_post_cg_gesture_bracket(src, pt, 62, cg_flags);
        }
    }

    if (src) {
        CFRelease(src);
    }
}

void kuku_macos_free_buffer(uint8_t *ptr) {
    if (ptr) {
        free(ptr);
    }
}

typedef struct {
    uint64_t hash64;
    uint8_t kind;
} KukuCursorRefEntry;

#define KUKU_CURSOR_MASK_DIM 32
#define KUKU_MAX_CURSOR_REFS 96

static BOOL kuku_rasterize_cursor_32x32(
    NSCursor *cursor,
    uint8_t outMask[KUKU_CURSOR_MASK_DIM * KUKU_CURSOR_MASK_DIM],
    uint64_t *outHash64,
    uint16_t *outHotX,
    uint16_t *outHotY,
    int32_t *outMaskHx,
    int32_t *outMaskHy,
    size_t *outVisCount
) {
    if (!cursor) {
        return NO;
    }
    NSImage *img = cursor.image;
    if (!img) {
        return NO;
    }
    NSSize sz = img.size;
    if (sz.width < 1.0 || sz.height < 1.0) {
        return NO;
    }
    NSPoint hs = cursor.hotSpot;
    double clampedHx = hs.x < 0.0 ? 0.0 : (hs.x > sz.width ? sz.width : hs.x);
    double clampedHy = hs.y < 0.0 ? 0.0 : (hs.y > sz.height ? sz.height : hs.y);
    if (outHotX) *outHotX = (uint16_t)llround(clampedHx);
    if (outHotY) *outHotY = (uint16_t)llround(clampedHy);
    if (outMaskHx) {
        int32_t mhx = (int32_t)llround((clampedHx * (double)(KUKU_CURSOR_MASK_DIM - 1)) / sz.width);
        if (mhx < 0) mhx = 0;
        if (mhx >= KUKU_CURSOR_MASK_DIM) mhx = KUKU_CURSOR_MASK_DIM - 1;
        *outMaskHx = mhx;
    }
    if (outMaskHy) {
        int32_t mhy = (int32_t)llround((clampedHy * (double)(KUKU_CURSOR_MASK_DIM - 1)) / sz.height);
        if (mhy < 0) mhy = 0;
        if (mhy >= KUKU_CURSOR_MASK_DIM) mhy = KUKU_CURSOR_MASK_DIM - 1;
        *outMaskHy = mhy;
    }

    NSRect propRect = NSMakeRect(0.0, 0.0, KUKU_CURSOR_MASK_DIM, KUKU_CURSOR_MASK_DIM);
    CGImageRef cgImg = [img CGImageForProposedRect:&propRect context:nil hints:nil];
    if (!cgImg) {
        return NO;
    }

    uint8_t rgba[KUKU_CURSOR_MASK_DIM * KUKU_CURSOR_MASK_DIM * 4];
    memset(rgba, 0, sizeof(rgba));
    CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    if (!cs) {
        return NO;
    }
    CGContextRef ctx = CGBitmapContextCreate(
        rgba,
        KUKU_CURSOR_MASK_DIM,
        KUKU_CURSOR_MASK_DIM,
        8,
        KUKU_CURSOR_MASK_DIM * 4,
        cs,
        kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big
    );
    CGColorSpaceRelease(cs);
    if (!ctx) {
        return NO;
    }
    CGContextSetInterpolationQuality(ctx, kCGInterpolationMedium);
    CGContextDrawImage(ctx, CGRectMake(0.0, 0.0, KUKU_CURSOR_MASK_DIM, KUKU_CURSOR_MASK_DIM), cgImg);
    CGContextRelease(ctx);

    uint64_t h64 = 14695981039346656037ULL;
    size_t visCount = 0;
    for (size_t i = 0; i < KUKU_CURSOR_MASK_DIM * KUKU_CURSOR_MASK_DIM; i++) {
        uint8_t r = rgba[i * 4 + 0];
        uint8_t g = rgba[i * 4 + 1];
        uint8_t b = rgba[i * 4 + 2];
        uint8_t a = rgba[i * 4 + 3];
        uint8_t on = (a >= 40) ? 1 : 0;
        if (outMask) {
            outMask[i] = on;
        }
        if (a >= 32) {
            visCount += 1;
        }
        // Quantize top 4 bits of RGBA so minor Retina/color-space rounding still hashes identically
        uint8_t q = (uint8_t)(((a & 0xC0u)) | ((r & 0xC0u) >> 2) | ((g & 0xC0u) >> 4) | ((b & 0xC0u) >> 6));
        h64 ^= (uint64_t)q;
        h64 *= 1099511628211ULL;
    }
    if (outHash64) *outHash64 = h64;
    if (outVisCount) *outVisCount = visCount;
    return YES;
}

static void kuku_register_cursor_ref(
    KukuCursorRefEntry *table,
    size_t *ioCount,
    NSCursor *cursor,
    uint8_t kind
) {
    if (!cursor || !table || !ioCount || *ioCount >= KUKU_MAX_CURSOR_REFS) {
        return;
    }
    uint64_t h64 = 0;
    size_t vis = 0;
    if (!kuku_rasterize_cursor_32x32(cursor, NULL, &h64, NULL, NULL, NULL, NULL, &vis) || vis == 0) {
        return;
    }
    for (size_t i = 0; i < *ioCount; i++) {
        if (table[i].hash64 == h64) {
            return;
        }
    }
    table[*ioCount].hash64 = h64;
    table[*ioCount].kind = kind;
    *ioCount += 1;
}

static void kuku_register_private_cursor_sel(
    KukuCursorRefEntry *table,
    size_t *ioCount,
    NSString *selName,
    uint8_t kind
) {
    SEL sel = NSSelectorFromString(selName);
    Class cls = [NSCursor class];
    if (!sel || ![cls respondsToSelector:sel]) {
        return;
    }
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Warc-performSelector-leaks"
    id obj = [cls performSelector:sel];
#pragma clang diagnostic pop
    if ([obj isKindOfClass:[NSCursor class]]) {
        kuku_register_cursor_ref(table, ioCount, (NSCursor *)obj, kind);
    }
}

static uint8_t kuku_fallback_cursor_shape_at_point(CGPoint pt) {
    // 1. Check topmost visible normal window border/corner resize band (`±5pt`)
    CFArrayRef winList = CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID
    );
    if (winList) {
        CFIndex total = CFArrayGetCount(winList);
        for (CFIndex i = 0; i < total; i++) {
            NSDictionary *info = (__bridge NSDictionary *)CFArrayGetValueAtIndex(winList, i);
            if (![info isKindOfClass:[NSDictionary class]]) continue;
            if ([info[(__bridge id)kCGWindowLayer] intValue] != 0) continue;
            NSDictionary *bdict = info[(__bridge id)kCGWindowBounds];
            CGRect r = CGRectZero;
            if (!bdict || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bdict, &r)) {
                continue;
            }
            if (r.size.width < 80.0 || r.size.height < 60.0) continue;
            CGRect outer = CGRectInset(r, -5.0, -5.0);
            if (!CGRectContainsPoint(outer, pt)) {
                continue;
            }
            BOOL nearLeft = fabs(pt.x - CGRectGetMinX(r)) <= 5.0;
            BOOL nearRight = fabs(pt.x - CGRectGetMaxX(r)) <= 5.0;
            BOOL nearTop = fabs(pt.y - CGRectGetMinY(r)) <= 5.0;
            BOOL nearBottom = fabs(pt.y - CGRectGetMaxY(r)) <= 5.0;
            if ((nearTop && nearLeft) || (nearBottom && nearRight)) {
                CFRelease(winList);
                return 8; // NwseResize
            }
            if ((nearTop && nearRight) || (nearBottom && nearLeft)) {
                CFRelease(winList);
                return 9; // NeswResize
            }
            if (nearLeft || nearRight) {
                CFRelease(winList);
                return 6; // EwResize
            }
            if (nearTop || nearBottom) {
                CFRelease(winList);
                return 7; // NsResize
            }
            // Inside the topmost window's interior — stop scanning lower occluded windows!
            break;
        }
        CFRelease(winList);
    }

    // 2. Semantic AX element hit-test (`AXLink`, `AXTextField`, `AXTextArea`, `AXSplitter`)
    if (AXIsProcessTrusted()) {
        AXUIElementRef sys = AXUIElementCreateSystemWide();
        if (sys) {
            AXUIElementSetMessagingTimeout(sys, 0.015f);
            AXUIElementRef hit = NULL;
            if (AXUIElementCopyElementAtPosition(sys, (float)pt.x, (float)pt.y, &hit) == kAXErrorSuccess && hit) {
                AXUIElementSetMessagingTimeout(hit, 0.015f);
                CFTypeRef roleRef = NULL;
                uint8_t axKind = 0;
                if (AXUIElementCopyAttributeValue(hit, kAXRoleAttribute, &roleRef) == kAXErrorSuccess && roleRef) {
                    if (CFGetTypeID(roleRef) == CFStringGetTypeID()) {
                        NSString *role = (__bridge NSString *)roleRef;
                        if ([role isEqualToString:@"AXLink"]) {
                            axKind = 1; // Pointer
                        } else if ([role isEqualToString:@"AXTextField"]
                            || [role isEqualToString:@"AXTextArea"]
                            || [role isEqualToString:@"AXSecureTextField"]
                            || [role isEqualToString:@"AXComboBox"]) {
                            axKind = 2; // Text
                        } else if ([role isEqualToString:@"AXSplitter"]) {
                            CFTypeRef orientRef = NULL;
                            axKind = 6; // Default vertical divider -> EwResize
                            if (AXUIElementCopyAttributeValue(hit, kAXOrientationAttribute, &orientRef) == kAXErrorSuccess && orientRef) {
                                if (CFGetTypeID(orientRef) == CFStringGetTypeID()
                                    && [(__bridge NSString *)orientRef isEqualToString:@"AXHorizontalOrientation"]) {
                                    axKind = 7; // NsResize
                                }
                                CFRelease(orientRef);
                            }
                        }
                    }
                    CFRelease(roleRef);
                }
                CFRelease(hit);
                CFRelease(sys);
                return axKind;
            }
            CFRelease(sys);
        }
    }
    return 0;
}

static os_unfair_lock gCursorCacheLock = OS_UNFAIR_LOCK_INIT;
static uint8_t gCursorCachedKind = 0;

/// Queries the current macOS system cursor shape cleanly with `0%` idle CPU overhead:
/// - Returns `1` when resolved directly (`*out_kind` in `0..=12`, `*out_hot_x`, `*out_hot_y`),
/// - Returns `2` when an unrecognized custom app cursor bitmap was rasterized into `out_mask32`
///   (`32x32` visibility booleans + scaled `out_mask_hx` / `out_mask_hy`) for Rust geometric
///   classification (`classify_custom_cursor_mask`), after which caller caches via `kuku_macos_cache_custom_cursor_kind`.
int kuku_macos_query_cursor_state(
    uint8_t *out_kind,
    uint16_t *out_hot_x,
    uint16_t *out_hot_y,
    uint8_t *out_mask32,
    int32_t *out_mask_hx,
    int32_t *out_mask_hy
) {
    if (out_kind) *out_kind = 0;
    if (out_hot_x) *out_hot_x = 0;
    if (out_hot_y) *out_hot_y = 0;
    if (out_mask_hx) *out_mask_hx = 0;
    if (out_mask_hy) *out_mask_hy = 0;

    static KukuCursorRefEntry sRefs[KUKU_MAX_CURSOR_REFS];
    static size_t sRefCount = 0;
    static BOOL sHasSeedCache = NO;
    static int sLastSeed = -1;
    static uint64_t sLastHash64 = 0;
    static uint64_t sLastCheckNs = 0;
    static uint16_t sCachedHotX = 0;
    static uint16_t sCachedHotY = 0;
    static CGPoint sLastFallbackPt = { -99999.0, -99999.0 };
    static dispatch_once_t sOnce;

    dispatch_once(&sOnce, ^{
        @autoreleasepool {
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor arrowCursor], 0);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor pointingHandCursor], 1);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor contextualMenuCursor], 1);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor IBeamCursor], 2);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor IBeamCursorForVerticalLayout], 2);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor crosshairCursor], 3);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor openHandCursor], 4);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor closedHandCursor], 5);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor dragCopyCursor], 5);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor dragLinkCursor], 5);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor operationNotAllowedCursor], 10);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor disappearingItemCursor], 10);

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor resizeLeftRightCursor], 6);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor resizeLeftCursor], 6);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor resizeRightCursor], 6);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor resizeUpDownCursor], 7);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor resizeUpCursor], 7);
            kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor resizeDownCursor], 7);
#pragma clang diagnostic pop

            if (kuku_macos_at_least(15) && [NSCursor respondsToSelector:@selector(frameResizeCursorFromPosition:inDirections:)]) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wunguarded-availability-new"
                kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor columnResizeCursor], 6);
                kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor columnResizeCursorInDirections:NSHorizontalDirectionsLeft], 6);
                kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor columnResizeCursorInDirections:NSHorizontalDirectionsRight], 6);
                kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor columnResizeCursorInDirections:NSHorizontalDirectionsAll], 6);
                kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor rowResizeCursor], 7);
                kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor rowResizeCursorInDirections:NSVerticalDirectionsUp], 7);
                kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor rowResizeCursorInDirections:NSVerticalDirectionsDown], 7);
                kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor rowResizeCursorInDirections:NSVerticalDirectionsAll], 7);

                const NSCursorFrameResizeDirections dirs[3] = {
                    NSCursorFrameResizeDirectionsAll,
                    NSCursorFrameResizeDirectionsInward,
                    NSCursorFrameResizeDirectionsOutward,
                };
                for (size_t d = 0; d < 3; d++) {
                    kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionLeft inDirections:dirs[d]], 6);
                    kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionRight inDirections:dirs[d]], 6);
                    kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionTop inDirections:dirs[d]], 7);
                    kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionBottom inDirections:dirs[d]], 7);
                    kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionTopLeft inDirections:dirs[d]], 8);
                    kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionBottomRight inDirections:dirs[d]], 8);
                    kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionTopRight inDirections:dirs[d]], 9);
                    kuku_register_cursor_ref(sRefs, &sRefCount, [NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionBottomLeft inDirections:dirs[d]], 9);
                }
#pragma clang diagnostic pop
            }

            // Pre-macOS 15 AppKit / HIServices window frame resize & wait cursor selectors
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"_windowResizeEastWestCursor", 6);
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"_windowResizeEastCursor", 6);
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"_windowResizeWestCursor", 6);
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"_windowResizeNorthSouthCursor", 7);
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"_windowResizeNorthCursor", 7);
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"_windowResizeSouthCursor", 7);
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"_windowResizeNorthWestSouthEastCursor", 8);
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"_windowResizeNorthWestCursor", 8);
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"_windowResizeSouthEastCursor", 8);
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"_windowResizeNorthEastSouthWestCursor", 9);
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"_windowResizeNorthEastCursor", 9);
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"_windowResizeSouthWestCursor", 9);
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"_waitCursor", 11);
            kuku_register_private_cursor_sel(sRefs, &sRefCount, @"busyButClickableCursor", 11);
        }
    });

    BOOL leftDown = CGEventSourceButtonState(kCGEventSourceStateCombinedSessionState, kCGMouseButtonLeft) ? YES : NO;
    BOOL haveSeedFn = (CGSCurrentCursorSeed != NULL);
    int curSeed = haveSeedFn ? CGSCurrentCursorSeed() : 0;
    uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);

    os_unfair_lock_lock(&gCursorCacheLock);
    if (haveSeedFn && sHasSeedCache && curSeed == sLastSeed) {
        uint8_t k = (gCursorCachedKind == 4 && leftDown) ? 5 : gCursorCachedKind;
        if (out_kind) *out_kind = k;
        if (out_hot_x) *out_hot_x = sCachedHotX;
        if (out_hot_y) *out_hot_y = sCachedHotY;
        os_unfair_lock_unlock(&gCursorCacheLock);
        return 1;
    }
    if (!haveSeedFn && sLastCheckNs != 0 && (nowNs - sLastCheckNs) < 12000000ULL) {
        uint8_t k = (gCursorCachedKind == 4 && leftDown) ? 5 : gCursorCachedKind;
        if (out_kind) *out_kind = k;
        if (out_hot_x) *out_hot_x = sCachedHotX;
        if (out_hot_y) *out_hot_y = sCachedHotY;
        os_unfair_lock_unlock(&gCursorCacheLock);
        return 1;
    }
    sLastCheckNs = nowNs;
    int prevSeed = sLastSeed;
    uint64_t prevHash64 = sLastHash64;
    uint8_t prevKind = gCursorCachedKind;
    uint16_t prevHotX = sCachedHotX;
    uint16_t prevHotY = sCachedHotY;
    CGPoint prevPt = sLastFallbackPt;
    os_unfair_lock_unlock(&gCursorCacheLock);

    @autoreleasepool {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        NSCursor *cur = [NSCursor currentSystemCursor];
#pragma clang diagnostic pop
        if (cur != nil) {
            uint8_t localMask[KUKU_CURSOR_MASK_DIM * KUKU_CURSOR_MASK_DIM];
            uint64_t h64 = 0;
            uint16_t hotX = 0;
            uint16_t hotY = 0;
            int32_t mhx = 0;
            int32_t mhy = 0;
            size_t visCount = 0;
            if (kuku_rasterize_cursor_32x32(cur, localMask, &h64, &hotX, &hotY, &mhx, &mhy, &visCount)
                && visCount > 0) {
                if (prevHash64 != 0 && h64 == prevHash64 && prevKind != 12) {
                    os_unfair_lock_lock(&gCursorCacheLock);
                    sHasSeedCache = haveSeedFn;
                    sLastSeed = curSeed;
                    os_unfair_lock_unlock(&gCursorCacheLock);
                    uint8_t k = (prevKind == 4 && leftDown) ? 5 : prevKind;
                    if (out_kind) *out_kind = k;
                    if (out_hot_x) *out_hot_x = prevHotX;
                    if (out_hot_y) *out_hot_y = prevHotY;
                    return 1;
                }
                for (size_t i = 0; i < sRefCount; i++) {
                    if (sRefs[i].hash64 == h64) {
                        uint8_t matched = sRefs[i].kind;
                        os_unfair_lock_lock(&gCursorCacheLock);
                        sHasSeedCache = haveSeedFn;
                        sLastSeed = curSeed;
                        sLastHash64 = h64;
                        gCursorCachedKind = matched;
                        sCachedHotX = hotX;
                        sCachedHotY = hotY;
                        os_unfair_lock_unlock(&gCursorCacheLock);
                        if (out_kind) *out_kind = (matched == 4 && leftDown) ? 5 : matched;
                        if (out_hot_x) *out_hot_x = hotX;
                        if (out_hot_y) *out_hot_y = hotY;
                        return 1;
                    }
                }
                if (out_mask32) {
                    memcpy(out_mask32, localMask, sizeof(localMask));
                    if (out_hot_x) *out_hot_x = hotX;
                    if (out_hot_y) *out_hot_y = hotY;
                    if (out_mask_hx) *out_mask_hx = mhx;
                    if (out_mask_hy) *out_mask_hy = mhy;
                    os_unfair_lock_lock(&gCursorCacheLock);
                    sHasSeedCache = haveSeedFn;
                    sLastSeed = curSeed;
                    sLastHash64 = h64;
                    sCachedHotX = hotX;
                    sCachedHotY = hotY;
                    os_unfair_lock_unlock(&gCursorCacheLock);
                    return 2;
                }
            }
        }

        // Fallback when `currentSystemCursor` returns `nil` or rasterizes `visCount == 0`
        // (e.g. off-main-thread AppKit image fallback): inspect topmost window resize perimeter +
        // semantic AX element under the Quartz cursor without poisoning `sLastSeed` with `Hidden (12)`.
        CGEventRef posEv = CGEventCreate(NULL);
        CGPoint pt = posEv ? CGEventGetLocation(posEv) : CGPointZero;
        if (posEv) CFRelease(posEv);

        uint8_t fbKind = (prevKind == 12) ? 0 : prevKind;
        if (hypot(pt.x - prevPt.x, pt.y - prevPt.y) >= 1.0 || curSeed != prevSeed) {
            fbKind = kuku_fallback_cursor_shape_at_point(pt);
        }
        os_unfair_lock_lock(&gCursorCacheLock);
        sHasSeedCache = NO;
        sLastSeed = curSeed;
        sLastFallbackPt = pt;
        gCursorCachedKind = fbKind;
        sCachedHotX = 0;
        sCachedHotY = 0;
        os_unfair_lock_unlock(&gCursorCacheLock);
        if (out_kind) *out_kind = (fbKind == 4 && leftDown) ? 5 : fbKind;
        return 1;
    }
}

void kuku_macos_cache_custom_cursor_kind(uint8_t classified_kind) {
    os_unfair_lock_lock(&gCursorCacheLock);
    gCursorCachedKind = classified_kind;
    os_unfair_lock_unlock(&gCursorCacheLock);
}

uint8_t kuku_macos_current_cursor_shape(void) {
    uint8_t kind = 0;
    uint16_t hx = 0;
    uint16_t hy = 0;
    kuku_macos_query_cursor_state(&kind, &hx, &hy, NULL, NULL, NULL);
    return kind;
}

static os_unfair_lock sControllerNapLock = OS_UNFAIR_LOCK_INIT;
static id<NSObject> sControllerNapToken = nil;
static int sControllerNapActive = 0;

void kuku_macos_set_controller_app_nap_disabled(int active) {
    int want = (active != 0) ? 1 : 0;
    os_unfair_lock_lock(&sControllerNapLock);
    if (want == sControllerNapActive) {
        os_unfair_lock_unlock(&sControllerNapLock);
        return;
    }
    id<NSObject> oldToken = sControllerNapToken;
    sControllerNapToken = nil;
    sControllerNapActive = want;
    os_unfair_lock_unlock(&sControllerNapLock);

    @autoreleasepool {
        if (oldToken != nil) {
            [[NSProcessInfo processInfo] endActivity:oldToken];
        }
        if (want > 0) {
            id<NSObject> newToken = [[NSProcessInfo processInfo]
                beginActivityWithOptions:NSActivityUserInitiatedAllowingIdleSystemSleep
                                  reason:@"KuKu Remote active outbound controller session"];
            os_unfair_lock_lock(&sControllerNapLock);
            if (sControllerNapActive == want && sControllerNapToken == nil) {
                sControllerNapToken = newToken;
                newToken = nil;
            }
            os_unfair_lock_unlock(&sControllerNapLock);
            if (newToken != nil) {
                [[NSProcessInfo processInfo] endActivity:newToken];
            }
        }
    }
}

void kuku_macos_sync_power_assertion(int listening, int active_controllers) {
    static os_unfair_lock sPowerLock = OS_UNFAIR_LOCK_INIT;
    static id<NSObject> sActivityToken = nil;
    static int sCurrentTier = 0; // 0 = idle, 1 = standby (App Nap + system sleep disabled), 2 = active stream (+ display sleep disabled)

    int desiredTier = (active_controllers > 0) ? 2 : (listening != 0 ? 1 : 0);

    os_unfair_lock_lock(&sPowerLock);
    if (desiredTier == sCurrentTier) {
        os_unfair_lock_unlock(&sPowerLock);
        return;
    }
    id<NSObject> oldToken = sActivityToken;
    sActivityToken = nil;
    sCurrentTier = desiredTier;
    os_unfair_lock_unlock(&sPowerLock);

    @autoreleasepool {
        if (oldToken != nil) {
            [[NSProcessInfo processInfo] endActivity:oldToken];
        }
        if (desiredTier > 0) {
            NSActivityOptions opts = (desiredTier >= 2)
                ? (NSActivityLatencyCritical
                    | NSActivityUserInitiated
                    | NSActivityIdleSystemSleepDisabled
                    | NSActivityIdleDisplaySleepDisabled)
                : (NSActivityUserInitiated | NSActivityIdleSystemSleepDisabled);
            NSString *reason = (desiredTier >= 2)
                ? @"KuKu Remote active desktop stream"
                : @"KuKu Remote standby host listener";
            id<NSObject> newToken = [[NSProcessInfo processInfo] beginActivityWithOptions:opts reason:reason];
            os_unfair_lock_lock(&sPowerLock);
            if (sCurrentTier == desiredTier && sActivityToken == nil) {
                sActivityToken = newToken;
                newToken = nil;
            }
            os_unfair_lock_unlock(&sPowerLock);
            if (newToken != nil) {
                [[NSProcessInfo processInfo] endActivity:newToken];
            }
        }
    }
}

@interface KukuPrivacyCurtainWindow : NSWindow
@property (nonatomic, assign) uint32_t targetDisplayId;
@property (nonatomic, weak) NSTextField *hintLabel;
@end

@implementation KukuPrivacyCurtainWindow
- (BOOL)canBecomeKeyWindow { return NO; }
- (BOOL)canBecomeMainWindow { return NO; }
- (BOOL)acceptsFirstResponder { return NO; }
@end

int kuku_macos_is_virtual_display(uint32_t displayId);
void kuku_macos_set_privacy_blackout(int enabled);
static void kuku_macos_apply_blackout_on_main(BOOL enable);

static void kuku_macos_reveal_curtains_for_gen_on_main(uint64_t expectedGen) {
    if (![NSThread isMainThread]) {
        dispatch_async(dispatch_get_main_queue(), ^{
            kuku_macos_reveal_curtains_for_gen_on_main(expectedGen);
        });
        return;
    }
    os_unfair_lock_lock(&gBlackoutLock);
    BOOL valid = (gBlackoutEnabled && gBlackoutGen == expectedGen);
    NSArray<NSWindow *> *wins = valid ? [gBlackoutWindows copy] : nil;
    os_unfair_lock_unlock(&gBlackoutLock);
    if (!wins) {
        return;
    }
    for (NSWindow *w in wins) {
        if (w.alphaValue < 1.0) {
            w.alphaValue = 1.0;
            [w displayIfNeeded];
        }
    }
}

static void kuku_macos_layout_curtain_window(KukuPrivacyCurtainWindow *win, NSRect frame) {
    if (!win) {
        return;
    }
    NSView *root = win.contentView;
    if (root) {
        root.frame = NSMakeRect(0, 0, frame.size.width, frame.size.height);
    }
    NSTextField *hint = win.hintLabel;
    if (hint) {
        [hint sizeToFit];
        CGFloat hx = (frame.size.width - hint.frame.size.width) * 0.5;
        if (hx < 16.0) hx = 16.0;
        hint.frame = NSMakeRect(hx, 36.0, hint.frame.size.width, hint.frame.size.height);
    }
    [win setFrame:frame display:YES];
}

static NSArray<NSScreen *> *kuku_macos_physical_screens_for_curtain(void) {
    NSArray<NSScreen *> *allScreens = [NSScreen screens];
    if (allScreens.count == 0) {
        return @[];
    }
    NSMutableArray<NSScreen *> *physical = [NSMutableArray arrayWithCapacity:allScreens.count];
    for (NSScreen *scr in allScreens) {
        NSNumber *scrNum = scr.deviceDescription[@"NSScreenNumber"];
        uint32_t did = scrNum ? [scrNum unsignedIntValue] : 0;
        if (did == 0 || kuku_macos_is_virtual_display(did) == 0) {
            [physical addObject:scr];
        }
    }
    return physical;
}

static void kuku_macos_sync_blackout_screen_geometry_on_main(void) {
    os_unfair_lock_lock(&gBlackoutLock);
    BOOL enabled = gBlackoutEnabled;
    NSArray<NSWindow *> *existing = enabled ? [gBlackoutWindows copy] : nil;
    os_unfair_lock_unlock(&gBlackoutLock);
    if (!enabled) {
        return;
    }
    NSArray<NSScreen *> *physical = kuku_macos_physical_screens_for_curtain();
    if (!existing || existing.count != physical.count) {
        kuku_macos_apply_blackout_on_main(YES);
        return;
    }
    BOOL allMatched = YES;
    for (NSScreen *scr in physical) {
        NSNumber *scrNum = scr.deviceDescription[@"NSScreenNumber"];
        uint32_t did = scrNum ? [scrNum unsignedIntValue] : 0;
        KukuPrivacyCurtainWindow *matched = nil;
        for (NSWindow *w in existing) {
            if ([w isKindOfClass:[KukuPrivacyCurtainWindow class]]) {
                KukuPrivacyCurtainWindow *cw = (KukuPrivacyCurtainWindow *)w;
                if (cw.targetDisplayId == did && did != 0) {
                    matched = cw;
                    break;
                }
            }
        }
        if (!matched) {
            allMatched = NO;
            break;
        }
        kuku_macos_layout_curtain_window(matched, scr.frame);
    }
    if (!allMatched) {
        kuku_macos_apply_blackout_on_main(YES);
    }
}

void kuku_macos_sync_blackout_screen_geometry(void) {
    os_unfair_lock_lock(&gBlackoutLock);
    BOOL enabled = gBlackoutEnabled;
    os_unfair_lock_unlock(&gBlackoutLock);
    if (!enabled) {
        return;
    }
    if ([NSThread isMainThread]) {
        kuku_macos_sync_blackout_screen_geometry_on_main();
    } else {
        dispatch_async(dispatch_get_main_queue(), ^{
            kuku_macos_sync_blackout_screen_geometry_on_main();
        });
    }
}

static void kuku_macos_refresh_stream_filter_for_blackout(uint64_t blackoutGen, BOOL revealCurtainsOnDone) {
    if (!kuku_macos_preflight_screen_capture()) {
        if (revealCurtainsOnDone) {
            kuku_macos_reveal_curtains_for_gen_on_main(blackoutGen);
        }
        return;
    }
    NSArray<KukuMacCaptureOutput *> *allCaps = kuku_snapshot_all_captures();
    NSMutableArray<KukuMacCaptureOutput *> *activeCaps = [NSMutableArray arrayWithCapacity:allCaps.count];
    for (KukuMacCaptureOutput *cap in allCaps) {
        os_unfair_lock_lock(&cap->_lock);
        BOOL isAct = (cap->_active && cap->_stream != nil);
        os_unfair_lock_unlock(&cap->_lock);
        if (isAct) {
            [activeCaps addObject:cap];
        }
    }
    if (activeCaps.count == 0) {
        if (revealCurtainsOnDone) {
            kuku_macos_reveal_curtains_for_gen_on_main(blackoutGen);
        }
        return;
    }

    if (revealCurtainsOnDone) {
        // Bounded safety watchdog: even if `SCShareableContent` or `updateContentFilter:` is delayed,
        // guarantee physical Mac displays transition to pitch black within <=140ms.
        dispatch_after(
            dispatch_time(DISPATCH_TIME_NOW, (int64_t)(140 * NSEC_PER_MSEC)),
            dispatch_get_main_queue(),
            ^{
                kuku_macos_reveal_curtains_for_gen_on_main(blackoutGen);
            }
        );
    }

    [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                               onScreenWindowsOnly:NO
                                                 completionHandler:^(SCShareableContent * _Nullable content, NSError * _Nullable error) {
        if (error || !content || content.displays.count == 0) {
            if (revealCurtainsOnDone) {
                kuku_macos_reveal_curtains_for_gen_on_main(blackoutGen);
            }
            return;
        }
        NSSet<NSNumber *> *matchedIds = nil;
        NSArray<SCWindow *> *excludedWins = kuku_macos_excluded_scwindows(content, &matchedIds);
        dispatch_group_t grp = dispatch_group_create();

        for (KukuMacCaptureOutput *cap in activeCaps) {
            os_unfair_lock_lock(&cap->_lock);
            SCStream *activeStream = cap->_stream;
            uint32_t activeDisplayId = cap->_displayId;
            uint64_t expectedStreamGen = cap->_streamGen;
            BOOL isActive = (cap->_active && activeStream != nil);
            uint32_t curW = 0;
            uint32_t curH = 0;
            if (cap->_srcDisplayW > 0 && cap->_srcDisplayH > 0) {
                kuku_compute_scstream_dims(cap->_srcDisplayW, cap->_srcDisplayH, cap->_maxShortEdge, cap->_preferHevc, &curW, &curH);
            } else {
                curW = cap->_vtWidth > 0 ? cap->_vtWidth : cap->_width;
                curH = cap->_vtHeight > 0 ? cap->_vtHeight : cap->_height;
            }
            uint32_t curFps = cap->_targetFps >= 10 ? cap->_targetFps : 60;
            os_unfair_lock_unlock(&cap->_lock);
            if (!isActive || !activeStream) {
                continue;
            }

            SCDisplay *target = nil;
            for (SCDisplay *d in content.displays) {
                if (d.displayID == activeDisplayId) {
                    target = d;
                    break;
                }
            }
            if (!target) {
                target = content.displays.firstObject;
            }
            if (!target) {
                continue;
            }

            SCContentFilter *newFilter = [[SCContentFilter alloc] initWithDisplay:target excludingWindows:excludedWins];
            dispatch_group_enter(grp);
            [activeStream updateContentFilter:newFilter completionHandler:^(NSError * _Nullable updErr) {
                BOOL sameStream = NO;
                os_unfair_lock_lock(&cap->_lock);
                if (cap->_active && cap->_stream == activeStream && cap->_streamGen == expectedStreamGen) {
                    cap->_activeFilter = newFilter;
                    cap->_excludedWindowIds = matchedIds;
                    sameStream = YES;
                }
                cap->_forceKeyframe = YES;
                cap->_idleSettleLeft = 2;
                os_unfair_lock_unlock(&cap->_lock);

                dispatch_group_leave(grp);

                if (!updErr && sameStream && curW >= 240 && curH >= 240 && kuku_macos_at_least(14)) {
                    BOOL showCursor = atomic_load_explicit(&g_shows_cursor, memory_order_acquire) ? YES : NO;
                    SCStreamConfiguration *shotCfg = kuku_build_scstream_config(curW, curH, curFps, showCursor);
                    kuku_capture_single_shot_if_available(newFilter, shotCfg, ^(CMSampleBufferRef _Nullable sample, NSError * _Nullable shotErr) {
                        if (!shotErr && sample != NULL) {
                            CFRetain(sample);
                            dispatch_async(cap->_sampleQueue, ^{
                                os_unfair_lock_lock(&cap->_lock);
                                BOOL stillSame = (cap->_active && cap->_streamGen == expectedStreamGen && cap->_stream == activeStream);
                                if (stillSame) {
                                    cap->_forceKeyframe = YES;
                                }
                                os_unfair_lock_unlock(&cap->_lock);
                                if (stillSame) {
                                    [cap ingestScreenSampleBuffer:sample fromStream:activeStream];
                                }
                                CFRelease(sample);
                            });
                        } else {
                            kuku_schedule_cached_idr(cap, 0);
                        }
                    });
                } else if (sameStream) {
                    kuku_schedule_cached_idr(cap, 0);
                }
            }];
        }

        if (revealCurtainsOnDone) {
            dispatch_group_notify(grp, dispatch_get_main_queue(), ^{
                kuku_macos_reveal_curtains_for_gen_on_main(blackoutGen);
            });
        }
    }];
}

static void kuku_macos_apply_blackout_on_main(BOOL enable) {
    @autoreleasepool {
        os_unfair_lock_lock(&gBlackoutLock);
        BOOL wasEnabled = gBlackoutEnabled;
        gBlackoutEnabled = enable;
        uint64_t myBlackoutGen = ++gBlackoutGen;
        if (!gBlackoutWindows) {
            gBlackoutWindows = [[NSMutableArray alloc] init];
        }
        if (!gBlackoutWindowIds) {
            gBlackoutWindowIds = [[NSMutableSet alloc] init];
        }
        NSArray<NSWindow *> *existing = [gBlackoutWindows copy];
        [gBlackoutWindows removeAllObjects];
        [gBlackoutWindowIds removeAllObjects];
        id oldGlobalMon = gBlackoutGlobalMonitor;
        id oldLocalMon = gBlackoutLocalMonitor;
        id oldScreenObs = gBlackoutScreenObserver;
        gBlackoutGlobalMonitor = nil;
        gBlackoutLocalMonitor = nil;
        gBlackoutScreenObserver = nil;
        os_unfair_lock_unlock(&gBlackoutLock);

        if (oldGlobalMon) {
            [NSEvent removeMonitor:oldGlobalMon];
        }
        if (oldLocalMon) {
            [NSEvent removeMonitor:oldLocalMon];
        }
        if (oldScreenObs) {
            [[NSNotificationCenter defaultCenter] removeObserver:oldScreenObs];
        }
        for (NSWindow *w in existing) {
            [w orderOut:nil];
            [w close];
        }

        if (!enable) {
            if (wasEnabled || existing.count > 0) {
                kuku_macos_refresh_stream_filter_for_blackout(myBlackoutGen, NO);
            }
            return;
        }

        BOOL streamCurrentlyActive = (kuku_macos_capture_is_active() != 0);
        NSArray<NSScreen *> *screens = kuku_macos_physical_screens_for_curtain();
        NSMutableArray<NSWindow *> *created = [NSMutableArray arrayWithCapacity:screens.count];
        NSMutableSet<NSNumber *> *createdIds = [NSMutableSet setWithCapacity:screens.count];

        for (NSScreen *scr in screens) {
            NSRect frame = scr.frame;
            NSNumber *scrNum = scr.deviceDescription[@"NSScreenNumber"];
            uint32_t scrDid = scrNum ? [scrNum unsignedIntValue] : 0;

            KukuPrivacyCurtainWindow *win = [[KukuPrivacyCurtainWindow alloc]
                initWithContentRect:frame
                          styleMask:NSWindowStyleMaskBorderless
                            backing:NSBackingStoreBuffered
                              defer:NO
                             screen:scr];
            win.targetDisplayId = scrDid;
            win.releasedWhenClosed = NO;
            win.hidesOnDeactivate = NO;
            win.preventsApplicationTerminationWhenModal = NO;
            win.title = @"KuKuPrivacyCurtain";
            win.backgroundColor = [NSColor blackColor];
            win.opaque = YES;
            win.hasShadow = NO;
            // Click-through + non-key borderless subclass: remote mouse clicks, drags, scrolls, and
            // AX hit-testing pass 100% straight through to macOS apps underneath!
            win.ignoresMouseEvents = YES;
            win.sharingType = NSWindowSharingNone;
            // Stage at `alphaValue = 0.0` while an `SCStream` is actively capturing so WindowServer
            // assigns `windowNumber` immediately without compositing a single black pixel onto the
            // remote video stream before `[SCStream updateContentFilter:]` excludes `win`!
            win.alphaValue = streamCurrentlyActive ? 0.0 : 1.0;
            win.level = NSScreenSaverWindowLevel + 1;
            win.collectionBehavior = (NSWindowCollectionBehaviorCanJoinAllSpaces
                | NSWindowCollectionBehaviorStationary
                | NSWindowCollectionBehaviorFullScreenAuxiliary
                | NSWindowCollectionBehaviorIgnoresCycle);

            NSView *root = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, frame.size.width, frame.size.height)];
            root.wantsLayer = YES;
            root.layer.backgroundColor = CGColorGetConstantColor(kCGColorBlack);

            NSTextField *hint = [NSTextField labelWithString:@"KuKu 远程防窥黑屏保护中  ·  按 Ctrl+Option+Cmd+B 或断开远控立即恢复屏幕"];
            hint.textColor = [NSColor colorWithWhite:1.0 alpha:0.22];
            hint.font = [NSFont systemFontOfSize:13.0 weight:NSFontWeightMedium];
            hint.alignment = NSTextAlignmentCenter;
            win.hintLabel = hint;
            [root addSubview:hint];

            win.contentView = root;
            kuku_macos_layout_curtain_window(win, frame);
            [win orderFrontRegardless];

            NSInteger num = win.windowNumber;
            if (num > 0) {
                [createdIds addObject:@((uint32_t)num)];
            }
            [created addObject:win];
        }

        NSEventModifierFlags cmdEscapeMods = (NSEventModifierFlagControl | NSEventModifierFlagOption | NSEventModifierFlagCommand);
        NSEventModifierFlags shiftEscapeMods = (NSEventModifierFlagControl | NSEventModifierFlagOption | NSEventModifierFlagShift);
        BOOL (^isExitShortcut)(NSEvent *) = ^BOOL(NSEvent *ev) {
            if (!ev || ev.keyCode != 11) {
                return NO;
            }
            NSEventModifierFlags flags = (ev.modifierFlags & NSEventModifierFlagDeviceIndependentFlagsMask);
            return ((flags & cmdEscapeMods) == cmdEscapeMods) || ((flags & shiftEscapeMods) == shiftEscapeMods);
        };
        id gMon = [NSEvent addGlobalMonitorForEventsMatchingMask:NSEventMaskKeyDown handler:^(NSEvent * _Nonnull ev) {
            if (isExitShortcut(ev)) {
                kuku_macos_set_privacy_blackout(0);
            }
        }];
        id lMon = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown handler:^NSEvent * _Nullable(NSEvent * _Nonnull ev) {
            if (isExitShortcut(ev)) {
                kuku_macos_set_privacy_blackout(0);
                return nil;
            }
            return ev;
        }];
        id scrObs = [[NSNotificationCenter defaultCenter]
            addObserverForName:NSApplicationDidChangeScreenParametersNotification
                        object:nil
                         queue:[NSOperationQueue mainQueue]
                    usingBlock:^(__unused NSNotification * _Nonnull note) {
                        kuku_macos_sync_blackout_screen_geometry_on_main();
                    }];

        os_unfair_lock_lock(&gBlackoutLock);
        [gBlackoutWindows setArray:created];
        [gBlackoutWindowIds setSet:createdIds];
        gBlackoutGlobalMonitor = gMon;
        gBlackoutLocalMonitor = lMon;
        gBlackoutScreenObserver = scrObs;
        os_unfair_lock_unlock(&gBlackoutLock);

        kuku_macos_refresh_stream_filter_for_blackout(myBlackoutGen, streamCurrentlyActive);
    }
}

void kuku_macos_set_privacy_blackout(int enabled) {
    BOOL flag = (enabled != 0);
    if ([NSThread isMainThread]) {
        kuku_macos_apply_blackout_on_main(flag);
    } else {
        dispatch_async(dispatch_get_main_queue(), ^{
            kuku_macos_apply_blackout_on_main(flag);
        });
    }
}

// ============================================================================
// Dynamic Virtual Display (`CGVirtualDisplay`) & Lock-Screen Session Probe
// ============================================================================

@interface NSObject (KukuCGVirtualDisplayRuntime)
- (void)setMaxPixelsWide:(uint32_t)w;
- (void)setMaxPixelsHigh:(uint32_t)h;
- (void)setSizeInMillimeters:(CGSize)sz;
- (void)setProductID:(uint32_t)pid;
- (void)setVendorID:(uint32_t)vid;
- (void)setSerialNum:(uint32_t)sn;
- (void)setQueue:(dispatch_queue_t)q;
- (instancetype)initWithWidth:(uint32_t)w height:(uint32_t)h refreshRate:(double)hz;
- (void)setHiDPI:(uint32_t)hiDpi;
- (void)setModes:(NSArray *)modes;
- (instancetype)initWithDescriptor:(id)descriptor;
- (BOOL)applySettings:(id)settings;
- (uint32_t)displayID;
@end

static os_unfair_lock gVirtualDisplayLock = OS_UNFAIR_LOCK_INIT;
static NSMutableDictionary<NSNumber *, id> *gVirtualDisplays = nil;
static uint32_t gNextVirtualSerial = 1;

static dispatch_queue_t kuku_virtual_display_queue(void) {
    static dispatch_queue_t q = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        q = dispatch_queue_create("com.kukuvm.virtualdisplay", DISPATCH_QUEUE_SERIAL);
    });
    return q;
}

int kuku_macos_is_virtual_display(uint32_t displayId) {
    if (displayId == 0) return 0;
    os_unfair_lock_lock(&gVirtualDisplayLock);
    BOOL found = (gVirtualDisplays != nil && gVirtualDisplays[@(displayId)] != nil);
    os_unfair_lock_unlock(&gVirtualDisplayLock);
    return found ? 1 : 0;
}

static void kuku_append_virtual_mode_unique(
    NSMutableArray *modes,
    Class modeCls,
    uint32_t mw,
    uint32_t mh,
    double mhz,
    uint32_t maxW,
    uint32_t maxH
) {
    mw &= ~1u;
    mh &= ~1u;
    if (mw < 800 || mh < 600 || mw > maxW || mh > maxH) {
        return;
    }
    for (id existing in modes) {
        if ([existing respondsToSelector:@selector(width)] && [existing respondsToSelector:@selector(height)]) {
            uint32_t ew = (uint32_t)[[existing valueForKey:@"width"] unsignedIntValue];
            uint32_t eh = (uint32_t)[[existing valueForKey:@"height"] unsignedIntValue];
            if (ew == mw && eh == mh) {
                return;
            }
        }
    }
    id m = [[modeCls alloc] initWithWidth:mw height:mh refreshRate:mhz];
    if (m) {
        [modes addObject:m];
    }
}

static id kuku_build_virtual_display_settings(
    Class modeCls,
    Class settingsCls,
    uint32_t w,
    uint32_t h,
    double hz,
    BOOL useHiDpi,
    uint32_t maxW,
    uint32_t maxH
) {
    NSMutableArray *modes = [NSMutableArray arrayWithCapacity:10];
    kuku_append_virtual_mode_unique(modes, modeCls, w, h, hz, maxW, maxH);
    if (useHiDpi) {
        if (w * 2 <= maxW && h * 2 <= maxH) {
            kuku_append_virtual_mode_unique(modes, modeCls, w * 2, h * 2, hz, maxW, maxH);
        }
        if ((w / 2) >= 800 && (h / 2) >= 600) {
            kuku_append_virtual_mode_unique(modes, modeCls, w / 2, h / 2, hz, maxW, maxH);
        }
    }
    const uint32_t extraRes[7][2] = {
        {1280, 720},
        {1440, 900},
        {1600, 900},
        {1920, 1080},
        {2560, 1440},
        {3840, 2160},
        {5120, 2880},
    };
    for (size_t i = 0; i < 7; i++) {
        kuku_append_virtual_mode_unique(modes, modeCls, extraRes[i][0], extraRes[i][1], hz, maxW, maxH);
    }

    id settings = [[settingsCls alloc] init];
    if (!settings) return nil;
    if ([settings respondsToSelector:@selector(setHiDPI:)]) {
        [settings setHiDPI:(useHiDpi ? 1 : 0)];
    }
    if ([settings respondsToSelector:@selector(setModes:)]) {
        [settings setModes:modes];
    }
    return settings;
}

int kuku_macos_update_virtual_display_hidpi(
    uint32_t displayId,
    uint32_t width,
    uint32_t height,
    uint32_t refreshRate,
    int hiDpi
) {
    if (displayId == 0) return -1;
    Class modeCls = NSClassFromString(@"CGVirtualDisplayMode");
    Class settingsCls = NSClassFromString(@"CGVirtualDisplaySettings");
    if (!modeCls || !settingsCls) return -1;

    uint32_t w = width >= 800 ? (width & ~1u) : 1920;
    uint32_t h = height >= 600 ? (height & ~1u) : 1080;
    double hz = (refreshRate >= 30 && refreshRate <= 144) ? (double)refreshRate : 60.0;
    BOOL useHiDpi = (hiDpi != 0);
    uint32_t maxW = (w * 2 > 5120) ? (w * 2 <= 6144 ? w * 2 : 6144) : 5120;
    uint32_t maxH = (h * 2 > 2880) ? (h * 2 <= 3456 ? h * 2 : 3456) : 2880;

    __block BOOL applied = NO;
    dispatch_sync(kuku_virtual_display_queue(), ^{
        @autoreleasepool {
            os_unfair_lock_lock(&gVirtualDisplayLock);
            id vdisp = gVirtualDisplays ? gVirtualDisplays[@(displayId)] : nil;
            os_unfair_lock_unlock(&gVirtualDisplayLock);
            if (!vdisp) return;
            id settings = kuku_build_virtual_display_settings(modeCls, settingsCls, w, h, hz, useHiDpi, maxW, maxH);
            if (settings && [vdisp respondsToSelector:@selector(applySettings:)]) {
                applied = [vdisp applySettings:settings];
            }
        }
    });
    if (applied) {
        struct timespec ts = { 0, 35 * 1000 * 1000 };
        nanosleep(&ts, NULL);
        return 0;
    }
    return -2;
}

int kuku_macos_create_virtual_display(
    uint32_t width,
    uint32_t height,
    uint32_t refreshRate,
    int hiDpi,
    const char *customName,
    uint32_t *outDisplayId
) {
    if (outDisplayId) *outDisplayId = 0;
    Class descCls = NSClassFromString(@"CGVirtualDisplayDescriptor");
    Class modeCls = NSClassFromString(@"CGVirtualDisplayMode");
    Class settingsCls = NSClassFromString(@"CGVirtualDisplaySettings");
    Class dispCls = NSClassFromString(@"CGVirtualDisplay");
    if (!descCls || !modeCls || !settingsCls || !dispCls) {
        return -1;
    }

    os_unfair_lock_lock(&gVirtualDisplayLock);
    NSUInteger curCount = gVirtualDisplays ? gVirtualDisplays.count : 0;
    os_unfair_lock_unlock(&gVirtualDisplayLock);
    if (curCount >= 4) {
        return -2;
    }

    uint32_t w = width >= 800 ? (width & ~1u) : 1920;
    uint32_t h = height >= 600 ? (height & ~1u) : 1080;
    double hz = (refreshRate >= 30 && refreshRate <= 144) ? (double)refreshRate : 60.0;
    BOOL useHiDpi = (hiDpi != 0);
    NSString *dispName = (customName && customName[0] != '\0')
        ? [NSString stringWithUTF8String:customName]
        : [NSString stringWithFormat:@"KuKu Virtual Display %lu", (unsigned long)(curCount + 1)];

    __block uint32_t createdId = 0;
    void (^createBlock)(void) = ^{
        @autoreleasepool {
            os_unfair_lock_lock(&gVirtualDisplayLock);
            uint32_t serial = gNextVirtualSerial++;
            os_unfair_lock_unlock(&gVirtualDisplayLock);

            id desc = [[descCls alloc] init];
            if (!desc) return;
            if ([desc respondsToSelector:@selector(setName:)]) {
                [desc setValue:dispName forKey:@"name"];
            }
            // Reserve up to 5K (`5120x2880`) backing capability on descriptor so HiDPI (`setHiDPI:1`)
            // can be toggled dynamically in-session via `applySettings:` without recreating the display.
            uint32_t maxW = (w * 2 > 5120) ? (w * 2 <= 6144 ? w * 2 : 6144) : 5120;
            uint32_t maxH = (h * 2 > 2880) ? (h * 2 <= 3456 ? h * 2 : 3456) : 2880;
            if ([desc respondsToSelector:@selector(setMaxPixelsWide:)]) [desc setMaxPixelsWide:maxW];
            if ([desc respondsToSelector:@selector(setMaxPixelsHigh:)]) [desc setMaxPixelsHigh:maxH];
            if ([desc respondsToSelector:@selector(setSizeInMillimeters:)]) {
                [desc setSizeInMillimeters:CGSizeMake(600.0, 338.0)];
            }
            if ([desc respondsToSelector:@selector(setVendorID:)]) [desc setVendorID:0x4B55];
            if ([desc respondsToSelector:@selector(setProductID:)]) [desc setProductID:(0x5600 + serial)];
            if ([desc respondsToSelector:@selector(setSerialNum:)]) [desc setSerialNum:serial];
            if ([desc respondsToSelector:@selector(setQueue:)]) [desc setQueue:kuku_virtual_display_queue()];

            id settings = kuku_build_virtual_display_settings(modeCls, settingsCls, w, h, hz, useHiDpi, maxW, maxH);

            id vdisp = [[dispCls alloc] initWithDescriptor:desc];
            if (!vdisp) return;
            if (settings && [vdisp respondsToSelector:@selector(applySettings:)]) {
                [vdisp applySettings:settings];
            }
            uint32_t did = [vdisp respondsToSelector:@selector(displayID)] ? [vdisp displayID] : 0;
            if (did != 0) {
                os_unfair_lock_lock(&gVirtualDisplayLock);
                if (!gVirtualDisplays) {
                    gVirtualDisplays = [[NSMutableDictionary alloc] init];
                }
                gVirtualDisplays[@(did)] = vdisp;
                os_unfair_lock_unlock(&gVirtualDisplayLock);
                createdId = did;
            }
        }
    };

    dispatch_sync(kuku_virtual_display_queue(), createBlock);

    if (createdId == 0) {
        return -3;
    }

    // Wait up to 500ms for WindowServer to activate the new CGDirectDisplayID in CGGetActiveDisplayList
    for (int i = 0; i < 20; i++) {
        uint32_t activeIds[16] = {0};
        uint32_t count = 0;
        if (CGGetActiveDisplayList(16, activeIds, &count) == kCGErrorSuccess) {
            BOOL online = NO;
            for (uint32_t j = 0; j < count; j++) {
                if (activeIds[j] == createdId) {
                    online = YES;
                    break;
                }
            }
            if (online) break;
        }
        struct timespec ts = { 0, 25 * 1000 * 1000 };
        nanosleep(&ts, NULL);
    }

    // Confirm ScreenCaptureKit shareable content enumerates the new virtual display before returning
    for (int attempt = 0; attempt < 4; attempt++) {
        __block BOOL sckSeen = NO;
        dispatch_semaphore_t sckSem = dispatch_semaphore_create(0);
        [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                                   onScreenWindowsOnly:NO
                                                     completionHandler:^(SCShareableContent * _Nullable content, NSError * _Nullable error) {
            if (!error && content) {
                for (SCDisplay *d in content.displays) {
                    if (d.displayID == createdId) {
                        sckSeen = YES;
                        break;
                    }
                }
            }
            dispatch_semaphore_signal(sckSem);
        }];
        dispatch_semaphore_wait(sckSem, dispatch_time(DISPATCH_TIME_NOW, 350LL * 1000 * 1000));
        if (sckSeen) {
            break;
        }
        struct timespec ts = { 0, 40 * 1000 * 1000 };
        nanosleep(&ts, NULL);
    }
    kuku_macos_capture_notify_display_resized(0);

    if (outDisplayId) *outDisplayId = createdId;
    return 0;
}

int kuku_macos_remove_virtual_display(uint32_t displayId) {
    os_unfair_lock_lock(&gVirtualDisplayLock);
    BOOL isEmpty = (gVirtualDisplays == nil || gVirtualDisplays.count == 0);
    os_unfair_lock_unlock(&gVirtualDisplayLock);
    if (isEmpty) {
        return -1;
    }

    __block int removedCount = 0;
    dispatch_sync(kuku_virtual_display_queue(), ^{
        @autoreleasepool {
            os_unfair_lock_lock(&gVirtualDisplayLock);
            if (gVirtualDisplays) {
                if (displayId == 0) {
                    removedCount = (int)gVirtualDisplays.count;
                    [gVirtualDisplays removeAllObjects];
                } else if (gVirtualDisplays[@(displayId)] != nil) {
                    [gVirtualDisplays removeObjectForKey:@(displayId)];
                    removedCount = 1;
                }
            }
            os_unfair_lock_unlock(&gVirtualDisplayLock);
        }
    });
    if (removedCount > 0) {
        kuku_macos_capture_notify_display_resized(0);
    }
    return removedCount > 0 ? 0 : -1;
}

extern CFDictionaryRef CGSessionCopyCurrentDictionary(void) __attribute__((weak_import));

int kuku_macos_query_session_lock_state(int *outLoggedIn, int *outScreenLocked) {
    if (outLoggedIn) *outLoggedIn = 1;
    if (outScreenLocked) *outScreenLocked = 0;
    if (CGSessionCopyCurrentDictionary == NULL) {
        return 0;
    }
    CFDictionaryRef dict = CGSessionCopyCurrentDictionary();
    if (!dict) {
        if (outLoggedIn) *outLoggedIn = 0;
        return 0;
    }
    CFBooleanRef onConsole = (CFBooleanRef)CFDictionaryGetValue(dict, CFSTR("kCGSSessionOnConsoleKey"));
    if (onConsole && CFGetTypeID(onConsole) == CFBooleanGetTypeID()) {
        if (!CFBooleanGetValue(onConsole) && outLoggedIn) {
            *outLoggedIn = 0;
        }
    }
    CFBooleanRef locked = (CFBooleanRef)CFDictionaryGetValue(dict, CFSTR("CGSSessionScreenIsLocked"));
    if (locked && CFGetTypeID(locked) == CFBooleanGetTypeID()) {
        if (CFBooleanGetValue(locked) && outScreenLocked) {
            *outScreenLocked = 1;
        }
    }
    CFRelease(dict);
    return 0;
}

static NSString *kuku_ax_copy_string(AXUIElementRef el, CFStringRef attr, NSUInteger maxChars) {
    CFTypeRef val = NULL;
    if (AXUIElementCopyAttributeValue(el, attr, &val) != kAXErrorSuccess || !val) {
        return @"";
    }
    NSString *out = @"";
    if (CFGetTypeID(val) == CFStringGetTypeID()) {
        NSString *s = (__bridge NSString *)val;
        if (s.length > maxChars) {
            out = [[s substringToIndex:maxChars] copy];
        } else {
            out = [s copy];
        }
    } else if (CFGetTypeID(val) == CFNumberGetTypeID()) {
        out = [(__bridge NSNumber *)val stringValue] ?: @"";
    }
    CFRelease(val);
    return out;
}

static BOOL kuku_ax_copy_bool(AXUIElementRef el, CFStringRef attr, BOOL defaultVal) {
    CFTypeRef val = NULL;
    if (AXUIElementCopyAttributeValue(el, attr, &val) != kAXErrorSuccess || !val) {
        return defaultVal;
    }
    BOOL res = defaultVal;
    if (CFGetTypeID(val) == CFBooleanGetTypeID()) {
        res = CFBooleanGetValue((CFBooleanRef)val) ? YES : NO;
    }
    CFRelease(val);
    return res;
}

static BOOL kuku_ax_copy_frame(AXUIElementRef el, CGRect *outRect) {
    CFTypeRef posRef = NULL;
    CFTypeRef sizeRef = NULL;
    CGPoint pt = CGPointZero;
    CGSize sz = CGSizeZero;
    BOOL okPos = (AXUIElementCopyAttributeValue(el, kAXPositionAttribute, &posRef) == kAXErrorSuccess && posRef);
    BOOL okSize = (AXUIElementCopyAttributeValue(el, kAXSizeAttribute, &sizeRef) == kAXErrorSuccess && sizeRef);
    if (okPos && CFGetTypeID(posRef) == AXValueGetTypeID()) {
        AXValueGetValue((AXValueRef)posRef, kAXValueCGPointType, &pt);
    } else {
        okPos = NO;
    }
    if (okSize && CFGetTypeID(sizeRef) == AXValueGetTypeID()) {
        AXValueGetValue((AXValueRef)sizeRef, kAXValueCGSizeType, &sz);
    } else {
        okSize = NO;
    }
    if (posRef) CFRelease(posRef);
    if (sizeRef) CFRelease(sizeRef);
    if (!okPos || !okSize) {
        return NO;
    }
    *outRect = CGRectMake(pt.x, pt.y, sz.width, sz.height);
    return YES;
}

static BOOL kuku_ax_role_is_clickable(NSString *role) {
    static NSSet<NSString *> *sRoles = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        sRoles = [NSSet setWithArray:@[
            @"AXButton", @"AXLink", @"AXMenuItem", @"AXMenuBarItem",
            @"AXPopUpButton", @"AXCheckBox", @"AXRadioButton", @"AXTab",
            @"AXTextField", @"AXSecureTextField", @"AXTextArea", @"AXComboBox",
            @"AXSlider", @"AXDisclosureTriangle", @"AXCell", @"AXRow"
        ]];
    });
    return role != nil && [sRoles containsObject:role];
}

static void kuku_ax_walk_element(
    AXUIElementRef el,
    uint8_t depth,
    uint8_t maxDepth,
    uint16_t maxNodes,
    BOOL clickableOnly,
    int32_t monOriginX,
    int32_t monOriginY,
    uint32_t monW,
    uint32_t monH,
    NSMutableArray<NSDictionary *> *nodes,
    BOOL *outTruncated
) {
    if (!el || *outTruncated) return;
    if (nodes.count >= (NSUInteger)maxNodes) {
        *outTruncated = YES;
        return;
    }
    AXUIElementSetMessagingTimeout(el, 0.12f);

    NSString *role = kuku_ax_copy_string(el, kAXRoleAttribute, 48);
    if (role.length == 0) role = @"AXElement";
    NSString *subrole = kuku_ax_copy_string(el, kAXSubroleAttribute, 48);
    BOOL isSecure = [role isEqualToString:@"AXSecureTextField"] || [subrole isEqualToString:@"AXSecureTextField"];

    NSString *title = kuku_ax_copy_string(el, kAXTitleAttribute, 160);
    if (title.length == 0) {
        title = kuku_ax_copy_string(el, kAXDescriptionAttribute, 160);
    }
    NSString *valStr = isSecure ? @"[REDACTED]" : kuku_ax_copy_string(el, kAXValueAttribute, 160);
    BOOL enabled = kuku_ax_copy_bool(el, kAXEnabledAttribute, YES);
    BOOL focused = kuku_ax_copy_bool(el, kAXFocusedAttribute, NO);
    BOOL clickable = kuku_ax_role_is_clickable(role);

    CGRect frame = CGRectZero;
    BOOL hasFrame = kuku_ax_copy_frame(el, &frame);
    if (hasFrame && frame.size.width >= 2.0 && frame.size.height >= 2.0) {
        int32_t lx = (int32_t)llround(frame.origin.x) - monOriginX;
        int32_t ly = (int32_t)llround(frame.origin.y) - monOriginY;
        int32_t lw = (int32_t)llround(frame.size.width);
        int32_t lh = (int32_t)llround(frame.size.height);
        BOOL intersects = (lx + lw > 0) && (ly + lh > 0) && (lx < (int32_t)monW) && (ly < (int32_t)monH);
        BOOL keep = intersects && (!clickableOnly || clickable || title.length > 0 || isSecure);
        if (keep) {
            NSString *nodeId = [NSString stringWithFormat:@"ax_%lu", (unsigned long)nodes.count];
            [nodes addObject:@{
                @"id": nodeId,
                @"role": role,
                @"title": title ?: @"",
                @"value": valStr ?: @"",
                @"bounds": @[@(lx), @(ly), @(lw), @(lh)],
                @"enabled": @(enabled),
                @"focused": @(focused),
                @"clickable": @(clickable),
                @"depth": @(depth)
            }];
            if (nodes.count >= (NSUInteger)maxNodes) {
                *outTruncated = YES;
                return;
            }
        }
    }

    if (depth >= maxDepth) {
        return;
    }

    CFTypeRef childrenRef = NULL;
    if (AXUIElementCopyAttributeValue(el, kAXChildrenAttribute, &childrenRef) == kAXErrorSuccess && childrenRef) {
        if (CFGetTypeID(childrenRef) == CFArrayGetTypeID()) {
            CFArrayRef arr = (CFArrayRef)childrenRef;
            CFIndex cnt = CFArrayGetCount(arr);
            CFIndex cap = cnt > 96 ? 96 : cnt;
            for (CFIndex i = 0; i < cap; i++) {
                if (*outTruncated) break;
                AXUIElementRef child = (AXUIElementRef)CFArrayGetValueAtIndex(arr, i);
                if (child && CFGetTypeID(child) == AXUIElementGetTypeID()) {
                    kuku_ax_walk_element(
                        child,
                        depth + 1,
                        maxDepth,
                        maxNodes,
                        clickableOnly,
                        monOriginX,
                        monOriginY,
                        monW,
                        monH,
                        nodes,
                        outTruncated
                    );
                }
            }
            if (cnt > cap) {
                *outTruncated = YES;
            }
        }
        CFRelease(childrenRef);
    }
}

char *kuku_macos_inspect_ui_tree_json(
    int32_t monOriginX,
    int32_t monOriginY,
    uint32_t monW,
    uint32_t monH,
    uint8_t maxDepth,
    uint16_t maxNodes,
    uint8_t clickableOnly
) {
    if (!AXIsProcessTrusted()) {
        return NULL;
    }
    @autoreleasepool {
        NSMutableArray<NSDictionary *> *nodes = [NSMutableArray arrayWithCapacity:64];
        BOOL truncated = NO;
        NSString *rootTitle = @"macOS Desktop";

        NSRunningApplication *frontApp = [[NSWorkspace sharedWorkspace] frontmostApplication];
        AXUIElementRef appEl = NULL;
        if (frontApp && frontApp.processIdentifier > 0) {
            if (frontApp.localizedName.length > 0) {
                rootTitle = frontApp.localizedName;
            }
            appEl = AXUIElementCreateApplication(frontApp.processIdentifier);
        } else {
            AXUIElementRef sys = AXUIElementCreateSystemWide();
            if (sys) {
                AXUIElementSetMessagingTimeout(sys, 0.15f);
                CFTypeRef focusedApp = NULL;
                if (AXUIElementCopyAttributeValue(sys, kAXFocusedApplicationAttribute, &focusedApp) == kAXErrorSuccess && focusedApp) {
                    if (CFGetTypeID(focusedApp) == AXUIElementGetTypeID()) {
                        appEl = (AXUIElementRef)focusedApp;
                    } else {
                        CFRelease(focusedApp);
                    }
                }
                CFRelease(sys);
            }
        }

        if (appEl) {
            AXUIElementSetMessagingTimeout(appEl, 0.15f);
            CFTypeRef focusedWin = NULL;
            if (AXUIElementCopyAttributeValue(appEl, kAXFocusedWindowAttribute, &focusedWin) == kAXErrorSuccess && focusedWin) {
                if (CFGetTypeID(focusedWin) == AXUIElementGetTypeID()) {
                    NSString *wt = kuku_ax_copy_string((AXUIElementRef)focusedWin, kAXTitleAttribute, 160);
                    if (wt.length > 0) {
                        rootTitle = [NSString stringWithFormat:@"%@ — %@", rootTitle, wt];
                    }
                    kuku_ax_walk_element(
                        (AXUIElementRef)focusedWin,
                        0,
                        maxDepth,
                        maxNodes,
                        clickableOnly != 0,
                        monOriginX,
                        monOriginY,
                        monW,
                        monH,
                        nodes,
                        &truncated
                    );
                }
                CFRelease(focusedWin);
            }
            if (nodes.count == 0) {
                CFTypeRef winsRef = NULL;
                if (AXUIElementCopyAttributeValue(appEl, kAXWindowsAttribute, &winsRef) == kAXErrorSuccess && winsRef) {
                    if (CFGetTypeID(winsRef) == CFArrayGetTypeID()) {
                        CFArrayRef warr = (CFArrayRef)winsRef;
                        CFIndex wcnt = CFArrayGetCount(warr);
                        for (CFIndex i = 0; i < wcnt && !truncated; i++) {
                            AXUIElementRef w = (AXUIElementRef)CFArrayGetValueAtIndex(warr, i);
                            if (w && CFGetTypeID(w) == AXUIElementGetTypeID()) {
                                kuku_ax_walk_element(
                                    w,
                                    0,
                                    maxDepth,
                                    maxNodes,
                                    clickableOnly != 0,
                                    monOriginX,
                                    monOriginY,
                                    monW,
                                    monH,
                                    nodes,
                                    &truncated
                                );
                            }
                        }
                    }
                    CFRelease(winsRef);
                }
            }
            CFRelease(appEl);
        }

        // Fallback to CoreGraphics visible window bounds when the focused app exposes no AX window tree.
        if (nodes.count == 0) {
            CFArrayRef winList = CGWindowListCopyWindowInfo(
                kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
                kCGNullWindowID
            );
            if (winList) {
                CFIndex count = CFArrayGetCount(winList);
                for (CFIndex i = 0; i < count; i++) {
                    if (nodes.count >= (NSUInteger)maxNodes) {
                        truncated = YES;
                        break;
                    }
                    NSDictionary *info = (__bridge NSDictionary *)CFArrayGetValueAtIndex(winList, i);
                    int layer = [info[(id)kCGWindowLayer] intValue];
                    if (layer != 0) continue;
                    NSDictionary *bdict = info[(id)kCGWindowBounds];
                    CGRect rect = CGRectZero;
                    if (!bdict || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bdict, &rect)) {
                        continue;
                    }
                    if (rect.size.width < 16.0 || rect.size.height < 16.0) continue;
                    int32_t lx = (int32_t)llround(rect.origin.x) - monOriginX;
                    int32_t ly = (int32_t)llround(rect.origin.y) - monOriginY;
                    int32_t lw = (int32_t)llround(rect.size.width);
                    int32_t lh = (int32_t)llround(rect.size.height);
                    if (lx + lw <= 0 || ly + lh <= 0 || lx >= (int32_t)monW || ly >= (int32_t)monH) {
                        continue;
                    }
                    NSString *owner = info[(id)kCGWindowOwnerName] ?: @"";
                    NSString *wname = info[(id)kCGWindowName] ?: @"";
                    NSString *label = wname.length > 0
                        ? [NSString stringWithFormat:@"%@ — %@", owner, wname]
                        : owner;
                    [nodes addObject:@{
                        @"id": [NSString stringWithFormat:@"win_%lu", (unsigned long)nodes.count],
                        @"role": @"AXWindow",
                        @"title": label ?: @"",
                        @"value": @"",
                        @"bounds": @[@(lx), @(ly), @(lw), @(lh)],
                        @"enabled": @YES,
                        @"focused": @(nodes.count == 0),
                        @"clickable": @YES,
                        @"depth": @0
                    }];
                }
                CFRelease(winList);
            }
        }

        NSDictionary *payload = @{
            @"root_window": rootTitle ?: @"macOS Desktop",
            @"truncated": @(truncated),
            @"nodes": nodes
        };
        NSData *jsonData = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
        if (!jsonData || jsonData.length == 0) {
            return NULL;
        }
        char *buf = (char *)malloc(jsonData.length + 1);
        if (!buf) {
            return NULL;
        }
        memcpy(buf, jsonData.bytes, jsonData.length);
        buf[jsonData.length] = '\0';
        return buf;
    }
}

typedef uint32_t KukuCGSConnectionID;
typedef KukuCGSConnectionID (*KukuCGSMainConnectionIDFn)(void);
typedef CGError (*KukuCGSSetConnectionPropertyFn)(
    KukuCGSConnectionID cid,
    KukuCGSConnectionID targetCid,
    CFStringRef key,
    CFTypeRef value
);

static bool s_cursor_hidden_by_kuku = false;

static dispatch_queue_t kuku_cursor_cloak_queue(void) {
    static dispatch_queue_t q = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        q = dispatch_queue_create("com.kukuvm.cursorcloak", DISPATCH_QUEUE_SERIAL);
    });
    return q;
}

static void kuku_macos_enable_background_cursor_control(void) {
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        void *cgHandle = dlopen("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics", RTLD_LAZY);
        if (!cgHandle) {
            cgHandle = RTLD_DEFAULT;
        }
        KukuCGSMainConnectionIDFn mainConnFn =
            (KukuCGSMainConnectionIDFn)dlsym(cgHandle, "CGSMainConnectionID");
        KukuCGSSetConnectionPropertyFn setPropFn =
            (KukuCGSSetConnectionPropertyFn)dlsym(cgHandle, "CGSSetConnectionProperty");
        if (mainConnFn != NULL && setPropFn != NULL) {
            KukuCGSConnectionID cid = mainConnFn();
            if (cid != 0) {
                setPropFn(cid, cid, (__bridge CFStringRef)@"SetsCursorInBackground", kCFBooleanTrue);
            }
        }
    });
}

int kuku_macos_set_host_cursor_hidden(int hidden);

static void kuku_macos_cursor_cloak_atexit(void) {
    if (s_cursor_hidden_by_kuku) {
        (void)kuku_macos_set_host_cursor_hidden(0);
    }
}

int kuku_macos_set_host_cursor_hidden(int hidden) {
    static dispatch_once_t atexitOnce;
    dispatch_once(&atexitOnce, ^{
        atexit(kuku_macos_cursor_cloak_atexit);
    });

    __block int rc = 0;
    dispatch_sync(kuku_cursor_cloak_queue(), ^{
        @autoreleasepool {
            if (hidden != 0) {
                if (!s_cursor_hidden_by_kuku) {
                    kuku_macos_enable_background_cursor_control();
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
                    CGError err = CGDisplayHideCursor(kCGNullDirectDisplay);
#pragma clang diagnostic pop
                    if (err == kCGErrorSuccess) {
                        s_cursor_hidden_by_kuku = true;
                    } else {
                        rc = (int)err;
                    }
                }
            } else {
                if (s_cursor_hidden_by_kuku) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
                    CGError err = CGDisplayShowCursor(kCGNullDirectDisplay);
#pragma clang diagnostic pop
                    if (err == kCGErrorSuccess) {
                        s_cursor_hidden_by_kuku = false;
                    } else {
                        // Force-clear flag on cleanup even if CG returned an error so we never loop
                        s_cursor_hidden_by_kuku = false;
                        rc = (int)err;
                    }
                }
            }
        }
    });
    return rc;
}

char *kuku_macos_read_clipboard_bundle_json(void) {
    @autoreleasepool {
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        NSInteger cc = [pb changeCount];
        uint64_t seq = (cc >= 0) ? (uint64_t)cc : 0;

        NSMutableArray<NSString *> *paths = [NSMutableArray array];
        NSMutableSet<NSString *> *seen = [NSMutableSet set];
        NSDictionary *opts = @{ NSPasteboardURLReadingFileURLsOnlyKey : @YES };
        NSArray *urls = [pb readObjectsForClasses:@[[NSURL class]] options:opts];
        NSFileManager *fm = [NSFileManager defaultManager];
        for (id obj in urls) {
            if (![obj isKindOfClass:[NSURL class]]) continue;
            NSURL *u = (NSURL *)obj;
            if (![u isFileURL]) continue;
            NSString *p = u.path;
            if (p.length == 0 || [seen containsObject:p]) continue;
            if (![fm fileExistsAtPath:p]) continue;
            [seen addObject:p];
            [paths addObject:p];
            if (paths.count >= 64) break;
        }

        NSString *text = @"";
        if (paths.count == 0) {
            NSString *s = [pb stringForType:NSPasteboardTypeString];
            if (!s) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
                s = [pb stringForType:NSStringPboardType];
#pragma clang diagnostic pop
            }
            if (s.length > 0) {
                if (s.length > 2 * 1024 * 1024) {
                    text = [s substringToIndex:(2 * 1024 * 1024)];
                } else {
                    text = s;
                }
            }
        }

        NSDictionary *payload = @{
            @"seq": @(seq),
            @"paths": paths,
            @"text": text ?: @""
        };
        NSData *jsonData = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
        if (!jsonData || jsonData.length == 0) {
            return NULL;
        }
        char *buf = (char *)malloc(jsonData.length + 1);
        if (!buf) {
            return NULL;
        }
        memcpy(buf, jsonData.bytes, jsonData.length);
        buf[jsonData.length] = '\0';
        return buf;
    }
}

int kuku_macos_write_clipboard_files(
    const char * const *paths,
    size_t count,
    uint64_t *out_seq
) {
    if (out_seq) *out_seq = 0;
    if (!paths || count == 0) {
        return -1;
    }
    @autoreleasepool {
        NSMutableArray<NSURL *> *urls = [NSMutableArray arrayWithCapacity:count];
        NSFileManager *fm = [NSFileManager defaultManager];
        for (size_t i = 0; i < count && urls.count < 64; i++) {
            const char *raw = paths[i];
            if (!raw || raw[0] == '\0') continue;
            NSString *nsPath = [NSString stringWithUTF8String:raw];
            if (nsPath.length == 0) continue;
            BOOL isDir = NO;
            if (![fm fileExistsAtPath:nsPath isDirectory:&isDir]) continue;
            NSURL *u = [NSURL fileURLWithPath:nsPath isDirectory:isDir];
            if (u) {
                [urls addObject:u];
            }
        }
        if (urls.count == 0) {
            return -2;
        }
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        [pb clearContents];
        BOOL ok = [pb writeObjects:urls];
        NSInteger cc = [pb changeCount];
        if (out_seq) *out_seq = (cc >= 0) ? (uint64_t)cc : 0;
        return ok ? 0 : -3;
    }
}

static atomic_uint_fast64_t s_drag_pb_baseline_seq = 0;
static atomic_bool s_remote_left_btn_down = false;

void kuku_macos_notify_left_button_state(int pressed) {
    @autoreleasepool {
        if (pressed != 0) {
            NSPasteboard *dragPb = [NSPasteboard pasteboardWithName:NSPasteboardNameDrag];
            NSInteger cc = dragPb ? [dragPb changeCount] : 0;
            atomic_store(&s_drag_pb_baseline_seq, (cc >= 0) ? (uint64_t)cc : 0);
            atomic_store(&s_remote_left_btn_down, true);
        } else {
            atomic_store(&s_remote_left_btn_down, false);
        }
    }
}

char *kuku_macos_read_active_drag_bundle_json(void) {
    @autoreleasepool {
        bool remote_down = atomic_load(&s_remote_left_btn_down);
        bool hw_down = CGEventSourceButtonState(
            kCGEventSourceStateCombinedSessionState,
            kCGMouseButtonLeft
        );
        if (!remote_down && !hw_down) {
            return NULL;
        }
        NSPasteboard *dragPb = [NSPasteboard pasteboardWithName:NSPasteboardNameDrag];
        if (!dragPb) {
            return NULL;
        }
        NSInteger cc = [dragPb changeCount];
        uint64_t seq = (cc >= 0) ? (uint64_t)cc : 0;
        uint64_t baseline = atomic_load(&s_drag_pb_baseline_seq);
        if (seq == 0 || seq == baseline) {
            return NULL;
        }

        NSMutableArray<NSString *> *paths = [NSMutableArray array];
        NSMutableSet<NSString *> *seen = [NSMutableSet set];
        NSDictionary *opts = @{ NSPasteboardURLReadingFileURLsOnlyKey : @YES };
        NSArray *urls = [dragPb readObjectsForClasses:@[[NSURL class]] options:opts];
        NSFileManager *fm = [NSFileManager defaultManager];
        for (id obj in urls) {
            if (![obj isKindOfClass:[NSURL class]]) continue;
            NSURL *u = (NSURL *)obj;
            if (![u isFileURL]) continue;
            NSString *p = u.path;
            if (p.length == 0 || [seen containsObject:p]) continue;
            if (![fm fileExistsAtPath:p]) continue;
            [seen addObject:p];
            [paths addObject:p];
            if (paths.count >= 64) break;
        }
        if (paths.count == 0) {
            return NULL;
        }

        NSDictionary *payload = @{
            @"seq": @(seq),
            @"paths": paths
        };
        NSData *jsonData = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
        if (!jsonData || jsonData.length == 0) {
            return NULL;
        }
        char *buf = (char *)malloc(jsonData.length + 1);
        if (!buf) {
            return NULL;
        }
        memcpy(buf, jsonData.bytes, jsonData.length);
        buf[jsonData.length] = '\0';
        return buf;
    }
}

char *kuku_macos_resolve_drop_target_json(double qx, double qy) {
    @autoreleasepool {
        CGPoint pt = CGPointMake(qx, qy);
        CFArrayRef winList = CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
            kCGNullWindowID
        );
        NSString *hitOwner = nil;
        CGRect hitBounds = CGRectZero;
        pid_t selfPid = getpid();

        if (winList) {
            CFIndex count = CFArrayGetCount(winList);
            for (CFIndex i = 0; i < count; i++) {
                NSDictionary *info = (__bridge NSDictionary *)CFArrayGetValueAtIndex(winList, i);
                if (![info isKindOfClass:[NSDictionary class]]) continue;
                NSNumber *layerNum = info[(__bridge NSString *)kCGWindowLayer];
                if (!layerNum || [layerNum intValue] != 0) continue;
                NSNumber *alphaNum = info[(__bridge NSString *)kCGWindowAlpha];
                if (alphaNum && [alphaNum doubleValue] < 0.05) continue;
                NSNumber *ownerPidNum = info[(__bridge NSString *)kCGWindowOwnerPID];
                if (ownerPidNum && [ownerPidNum intValue] == (int)selfPid) continue;
                NSDictionary *boundsDict = info[(__bridge NSString *)kCGWindowBounds];
                if (!boundsDict) continue;
                CGRect bounds = CGRectZero;
                if (!CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)boundsDict, &bounds)) {
                    continue;
                }
                if (bounds.size.width < 40.0 || bounds.size.height < 40.0) continue;
                if (CGRectContainsPoint(bounds, pt)) {
                    hitOwner = info[(__bridge NSString *)kCGWindowOwnerName] ?: @"";
                    hitBounds = bounds;
                    break;
                }
            }
            CFRelease(winList);
        }

        NSString *kind = @"desktop";
        NSString *dir = @"";
        NSString *label = @"Desktop";
        BOOL preferPaste = NO;

        if (!hitOwner) {
            NSString *desk = [NSSearchPathForDirectoriesInDomains(NSDesktopDirectory, NSUserDomainMask, YES) firstObject];
            if (desk.length > 0) {
                dir = desk;
            }
        } else if ([hitOwner isEqualToString:@"Finder"]) {
            kind = @"finder";
            label = @"Finder";
        } else {
            kind = @"app_window";
            label = hitOwner;
            preferPaste = YES;
        }

        NSDictionary *payload = @{
            @"kind": kind,
            @"dir": dir,
            @"label": label,
            @"prefer_paste": @(preferPaste),
            @"win_x": @((int)hitBounds.origin.x),
            @"win_y": @((int)hitBounds.origin.y),
            @"win_w": @((int)hitBounds.size.width),
            @"win_h": @((int)hitBounds.size.height)
        };
        NSData *jsonData = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
        if (!jsonData || jsonData.length == 0) {
            return NULL;
        }
        char *buf = (char *)malloc(jsonData.length + 1);
        if (!buf) {
            return NULL;
        }
        memcpy(buf, jsonData.bytes, jsonData.length);
        buf[jsonData.length] = '\0';
        return buf;
    }
}

@interface KukuMacOutboundDragSource : NSObject <NSDraggingSource>
@end

@implementation KukuMacOutboundDragSource
- (NSDragOperation)draggingSession:(NSDraggingSession *)session
    sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    (void)session;
    (void)context;
    return NSDragOperationCopy;
}
@end

static KukuMacOutboundDragSource *kuku_shared_outbound_drag_source(void) {
    static KukuMacOutboundDragSource *s_src = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        s_src = [[KukuMacOutboundDragSource alloc] init];
    });
    return s_src;
}

int kuku_macos_start_outbound_file_drag(
    void *ns_window_ptr,
    const char * const *paths,
    size_t count
) {
    if (!ns_window_ptr || !paths || count == 0) {
        return -1;
    }
    @autoreleasepool {
        NSWindow *win = (__bridge NSWindow *)ns_window_ptr;
        NSView *view = [win contentView];
        if (!win || !view) {
            return -2;
        }
        NSPoint locInWin = [win mouseLocationOutsideOfEventStream];
        NSPoint locInView = [view convertPoint:locInWin fromView:nil];
        NSMutableArray<NSDraggingItem *> *items = [NSMutableArray arrayWithCapacity:count];
        NSFileManager *fm = [NSFileManager defaultManager];
        NSWorkspace *ws = [NSWorkspace sharedWorkspace];

        for (size_t i = 0; i < count && items.count < 64; i++) {
            const char *raw = paths[i];
            if (!raw || raw[0] == '\0') continue;
            NSString *nsPath = [NSString stringWithUTF8String:raw];
            if (nsPath.length == 0) continue;
            BOOL isDir = NO;
            if (![fm fileExistsAtPath:nsPath isDirectory:&isDir]) continue;
            NSURL *fileUrl = [NSURL fileURLWithPath:nsPath isDirectory:isDir];
            if (!fileUrl) continue;

            NSDraggingItem *dragItem = [[NSDraggingItem alloc] initWithPasteboardWriter:fileUrl];
            NSImage *icon = [ws iconForFile:nsPath];
            NSSize iconSize = NSMakeSize(36.0, 36.0);
            CGFloat offset = (CGFloat)(items.count * 6);
            NSRect frame = NSMakeRect(
                locInView.x - 18.0 + offset,
                locInView.y - 18.0 - offset,
                iconSize.width,
                iconSize.height
            );
            [dragItem setDraggingFrame:frame contents:icon];
            [items addObject:dragItem];
        }
        if (items.count == 0) {
            return -3;
        }

        NSEvent *curEv = [win currentEvent];
        NSEvent *dragEv = nil;
        if (curEv && curEv.window == win &&
            (curEv.type == NSEventTypeLeftMouseDown || curEv.type == NSEventTypeLeftMouseDragged)) {
            dragEv = curEv;
        } else {
            dragEv = [NSEvent mouseEventWithType:NSEventTypeLeftMouseDown
                                        location:locInWin
                                   modifierFlags:0
                                       timestamp:[NSProcessInfo processInfo].systemUptime
                                    windowNumber:win.windowNumber
                                         context:nil
                                     eventNumber:0
                                      clickCount:1
                                        pressure:1.0f];
        }
        if (!dragEv) {
            return -4;
        }

        [view beginDraggingSessionWithItems:items
                                      event:dragEv
                                     source:kuku_shared_outbound_drag_source()];
        return 0;
    }
}

// ============================================================================
// Controller-Side Native Trackpad Gesture & Apple Magic Keyboard Hook
// (`system_key_hook.rs` macOS backend — zero idle overhead, zero self-loopback)
// ============================================================================

#include <pthread.h>
#include <stdatomic.h>

typedef int (*KukuMacKeyHookCallback)(
    uintptr_t ns_window_ptr,
    uint16_t mac_keycode,
    int is_down,
    int is_repeat,
    uint64_t cg_modifier_flags,
    int from_cgevent_tap
);

typedef void (*KukuMacMediaKeyHookCallback)(
    uintptr_t ns_window_ptr,
    int nx_key_type,
    int is_down
);

typedef void (*KukuMacTrackpadHookCallback)(
    uintptr_t ns_window_ptr,
    uint8_t kind,
    uint8_t phase_or_flags,
    float value,
    float aux_value,
    int alt_held,
    double client_x,
    double client_y
);

#define KUKU_MAC_MAX_ARMED_WINDOWS 16

typedef struct {
    uintptr_t win_ptr;
    int sys_keys;
    int trackpad;
} KukuMacArmedWindowSlot;

static os_unfair_lock gMacHookTableLock = OS_UNFAIR_LOCK_INIT;
static KukuMacArmedWindowSlot gMacArmedWindows[KUKU_MAC_MAX_ARMED_WINDOWS];
static _Atomic(int) gMacSysKeyArmedCount = 0;
static _Atomic(int) gMacTrackpadArmedCount = 0;
static _Atomic(int) gMacAppIsActive = 0;
static _Atomic(uintptr_t) gMacKeyWindowPtr = 0;
static _Atomic(uintptr_t) gMacLastSysKeyWindowPtr = 0;
static _Atomic(int) gMacCgTapActive = 0;

static KukuMacKeyHookCallback gMacKeyCb = NULL;
static KukuMacMediaKeyHookCallback gMacMediaCb = NULL;
static KukuMacTrackpadHookCallback gMacTrackpadCb = NULL;

static id gMacLocalEventMonitor = nil;
static id gMacDidBecomeActiveObs = nil;
static id gMacDidResignActiveObs = nil;
static id gMacWinDidBecomeKeyObs = nil;
static id gMacWinDidResignKeyObs = nil;

static CFMachPortRef gMacCgEventTap = NULL;
static CFRunLoopRef gMacCgTapRunLoop = NULL;
static pthread_mutex_t gMacCgTapThreadMutex = PTHREAD_MUTEX_INITIALIZER;
static int gMacCgTapThreadStarted = 0;

// Multi-finger (3/4-finger) indirect NSTouch gesture recognizer state (main thread only)
typedef struct {
    uintptr_t identity_hash;
    double start_x;
    double start_y;
    double cur_x;
    double cur_y;
} KukuIndirectTouchTrack;

#define KUKU_MAX_INDIRECT_TOUCHES 8
static KukuIndirectTouchTrack gIndirectTouches[KUKU_MAX_INDIRECT_TOUCHES];
static int gIndirectTouchCount = 0;
static int gIndirectPeakFingers = 0;
static BOOL gIndirectGestureFired = NO;
static NSInteger gPrevForceTouchStage = 0;

static void kuku_mac_lookup_window_flags(uintptr_t win_ptr, int *out_sys_keys, int *out_trackpad) {
    int sk = 0;
    int tp = 0;
    if (win_ptr != 0) {
        os_unfair_lock_lock(&gMacHookTableLock);
        for (int i = 0; i < KUKU_MAC_MAX_ARMED_WINDOWS; i++) {
            if (gMacArmedWindows[i].win_ptr == win_ptr) {
                sk = gMacArmedWindows[i].sys_keys;
                tp = gMacArmedWindows[i].trackpad;
                break;
            }
        }
        os_unfair_lock_unlock(&gMacHookTableLock);
    }
    if (out_sys_keys) *out_sys_keys = sk;
    if (out_trackpad) *out_trackpad = tp;
}

static void kuku_mac_recompute_armed_counts_locked(int *out_sys_count, int *out_tp_count) {
    int sk = 0;
    int tp = 0;
    for (int i = 0; i < KUKU_MAC_MAX_ARMED_WINDOWS; i++) {
        if (gMacArmedWindows[i].win_ptr != 0) {
            if (gMacArmedWindows[i].sys_keys) sk++;
            if (gMacArmedWindows[i].trackpad) tp++;
        }
    }
    atomic_store_explicit(&gMacSysKeyArmedCount, sk, memory_order_release);
    atomic_store_explicit(&gMacTrackpadArmedCount, tp, memory_order_release);
    if (out_sys_count) *out_sys_count = sk;
    if (out_tp_count) *out_tp_count = tp;
}

static int kuku_mac_flags_changed_is_down(uint16_t keycode, uint64_t flags) {
    switch (keycode) {
        case 0x3B: // Left Control
            return ((flags & 0x00000001ULL) != 0)
                ? 1
                : (((flags & kCGEventFlagMaskControl) != 0 && (flags & 0x00002000ULL) == 0) ? 1 : 0);
        case 0x3E: // Right Control
            return ((flags & 0x00002000ULL) != 0) ? 1 : 0;
        case 0x38: // Left Shift
            return ((flags & 0x00000002ULL) != 0)
                ? 1
                : (((flags & kCGEventFlagMaskShift) != 0 && (flags & 0x00000004ULL) == 0) ? 1 : 0);
        case 0x3C: // Right Shift
            return ((flags & 0x00000004ULL) != 0) ? 1 : 0;
        case 0x37: // Left Command
            return ((flags & 0x00000008ULL) != 0)
                ? 1
                : (((flags & kCGEventFlagMaskCommand) != 0 && (flags & 0x00000010ULL) == 0) ? 1 : 0);
        case 0x36: // Right Command
            return ((flags & 0x00000010ULL) != 0) ? 1 : 0;
        case 0x3A: // Left Option
            return ((flags & 0x00000020ULL) != 0)
                ? 1
                : (((flags & kCGEventFlagMaskAlternate) != 0 && (flags & 0x00000040ULL) == 0) ? 1 : 0);
        case 0x3D: // Right Option
            return ((flags & 0x00000040ULL) != 0) ? 1 : 0;
        case 0x39: // Caps Lock
            return ((flags & kCGEventFlagMaskAlphaShift) != 0) ? 1 : 0;
        case 0x3F: // Fn / Globe
            return ((flags & kCGEventFlagMaskSecondaryFn) != 0) ? 1 : 0;
        default:
            return 0;
    }
}

static uint8_t kuku_map_ns_phase_to_krp(NSEventPhase phase) {
    if ((phase & NSEventPhaseBegan) != 0) return 1;
    if ((phase & (NSEventPhaseChanged | NSEventPhaseStationary)) != 0) return 2;
    if ((phase & NSEventPhaseEnded) != 0) return 3;
    if ((phase & NSEventPhaseCancelled) != 0) return 4;
    if ((phase & NSEventPhaseMayBegin) != 0) return 5;
    return 0;
}

static uint8_t kuku_pack_ns_scroll_phases(NSEventPhase phase, NSEventPhase momentum) {
    uint8_t low = kuku_map_ns_phase_to_krp(phase);
    uint8_t high = 0;
    if ((momentum & NSEventPhaseBegan) != 0) {
        high = 1;
    } else if ((momentum & (NSEventPhaseChanged | NSEventPhaseStationary)) != 0) {
        high = 2;
    } else if ((momentum & (NSEventPhaseEnded | NSEventPhaseCancelled)) != 0) {
        high = 3;
    }
    return (uint8_t)((low & 0x0F) | ((high & 0x0F) << 4));
}

static void kuku_mac_event_client_xy(NSWindow *win, NSEvent *ev, double *out_x, double *out_y) {
    double cx = 0.0;
    double cy = 0.0;
    if (win) {
        NSPoint locInWin = ev ? [ev locationInWindow] : [win mouseLocationOutsideOfEventStream];
        NSView *cv = [win contentView];
        if (cv) {
            NSPoint pt = [cv convertPoint:locInWin fromView:nil];
            NSRect b = [cv bounds];
            cx = pt.x;
            cy = [cv isFlipped] ? pt.y : (b.size.height - pt.y);
        } else {
            NSRect f = [win frame];
            cx = locInWin.x;
            cy = f.size.height - locInWin.y;
        }
    }
    if (out_x) *out_x = cx;
    if (out_y) *out_y = cy;
}

static void kuku_mac_apply_indirect_touches_recursive(NSView *view, BOOL enabled) {
    if (!view) return;
    NSTouchTypeMask cur = [view allowedTouchTypes];
    if (enabled) {
        [view setAllowedTouchTypes:(cur | NSTouchTypeMaskIndirect)];
    } else {
        [view setAllowedTouchTypes:(cur & ~NSTouchTypeMaskIndirect)];
    }
    for (NSView *sub in [view subviews]) {
        kuku_mac_apply_indirect_touches_recursive(sub, enabled);
    }
}

static void kuku_mac_reset_indirect_touches(void) {
    gIndirectTouchCount = 0;
    gIndirectPeakFingers = 0;
    gIndirectGestureFired = NO;
}

static void kuku_mac_process_indirect_gesture_event(
    NSWindow *win,
    uintptr_t win_ptr,
    NSEvent *ev,
    int alt_held,
    double client_x,
    double client_y
) {
    if (!win || !ev || !gMacTrackpadCb) return;
    if (ev.type == NSEventTypeEndGesture) {
        kuku_mac_reset_indirect_touches();
        return;
    }
    NSView *cv = [win contentView];
    NSSet<NSTouch *> *touching = [ev touchesMatchingPhase:NSTouchPhaseTouching inView:cv];
    NSUInteger activeCount = touching.count;
    if (activeCount < 3) {
        if (activeCount == 0) {
            kuku_mac_reset_indirect_touches();
        } else if (activeCount <= 2 && gIndirectGestureFired) {
            // Keep latch until fingers lift below 2 or EndGesture arrives.
            gIndirectTouchCount = 0;
        }
        return;
    }
    if (gIndirectGestureFired) {
        return;
    }

    // Reconcile active touch identities (3 or 4+ fingers)
    KukuIndirectTouchTrack updated[KUKU_MAX_INDIRECT_TOUCHES];
    int updatedCount = 0;
    for (NSTouch *t in touching) {
        if (updatedCount >= KUKU_MAX_INDIRECT_TOUCHES) break;
        uintptr_t idHash = (uintptr_t)[t.identity hash];
        NSPoint np = t.normalizedPosition;
        int foundIdx = -1;
        for (int i = 0; i < gIndirectTouchCount; i++) {
            if (gIndirectTouches[i].identity_hash == idHash) {
                foundIdx = i;
                break;
            }
        }
        if (foundIdx >= 0 && gIndirectPeakFingers == (int)activeCount) {
            updated[updatedCount] = gIndirectTouches[foundIdx];
            updated[updatedCount].cur_x = np.x;
            updated[updatedCount].cur_y = np.y;
        } else {
            // Re-baseline start coordinates whenever finger count transitions (e.g. 3 -> 4)
            updated[updatedCount].identity_hash = idHash;
            updated[updatedCount].start_x = np.x;
            updated[updatedCount].start_y = np.y;
            updated[updatedCount].cur_x = np.x;
            updated[updatedCount].cur_y = np.y;
        }
        updatedCount++;
    }

    memcpy(gIndirectTouches, updated, sizeof(KukuIndirectTouchTrack) * (size_t)updatedCount);
    gIndirectTouchCount = updatedCount;
    if (updatedCount > gIndirectPeakFingers) {
        gIndirectPeakFingers = updatedCount;
    }
    if (updatedCount < 3) {
        return;
    }

    double sx = 0.0, sy = 0.0, cx = 0.0, cy = 0.0;
    for (int i = 0; i < updatedCount; i++) {
        sx += gIndirectTouches[i].start_x;
        sy += gIndirectTouches[i].start_y;
        cx += gIndirectTouches[i].cur_x;
        cy += gIndirectTouches[i].cur_y;
    }
    sx /= (double)updatedCount;
    sy /= (double)updatedCount;
    cx /= (double)updatedCount;
    cy /= (double)updatedCount;

    double dx = cx - sx;
    double dy = cy - sy;

    if (updatedCount >= 4) {
        double rStart = 0.0;
        double rCur = 0.0;
        for (int i = 0; i < updatedCount; i++) {
            double dsx = gIndirectTouches[i].start_x - sx;
            double dsy = gIndirectTouches[i].start_y - sy;
            double dcx = gIndirectTouches[i].cur_x - cx;
            double dcy = gIndirectTouches[i].cur_y - cy;
            rStart += sqrt(dsx * dsx + dsy * dsy);
            rCur += sqrt(dcx * dcx + dcy * dcy);
        }
        rStart /= (double)updatedCount;
        rCur /= (double)updatedCount;
        double dr = rCur - rStart;
        double centroidMove = sqrt(dx * dx + dy * dy);
        if (fabs(dr) >= 0.075 && fabs(dr) > centroidMove * 1.15) {
            gIndirectGestureFired = YES;
            // 4-finger pinch in -> Launchpad (8); 4-finger spread out -> ShowDesktop (9)
            uint8_t kind = (dr < 0.0) ? 8 : 9;
            gMacTrackpadCb(win_ptr, kind, 0, (float)dr, 0.0f, alt_held, client_x, client_y);
            return;
        }
    }

    if (fabs(dx) >= 0.115 && fabs(dx) > fabs(dy) * 1.35) {
        gIndirectGestureFired = YES;
        // Natural Mac Spaces swipe: fingers swipe Left (`dx < 0`) -> Next Space (`+1.0`),
        // fingers swipe Right (`dx > 0`) -> Previous Space (`-1.0`).
        float spaceDir = (dx < 0.0) ? 1.0f : -1.0f;
        gMacTrackpadCb(win_ptr, 7 /* SwitchSpace */, 0, spaceDir, 0.0f, alt_held, client_x, client_y);
        return;
    }

    if (fabs(dy) >= 0.12 && fabs(dy) > fabs(dx) * 1.35) {
        gIndirectGestureFired = YES;
        // Trackpad normalized Y is 0 at bottom, 1 at top:
        // fingers swipe Up (`dy > 0`) -> MissionControl (5), Down (`dy < 0`) -> AppExpose (6).
        uint8_t kind = (dy > 0.0) ? 5 : 6;
        gMacTrackpadCb(win_ptr, kind, 0, (float)dy, 0.0f, alt_held, client_x, client_y);
    }
}

static CGEventRef kuku_mac_cgevent_tap_callback(
    CGEventTapProxy proxy,
    CGEventType type,
    CGEventRef event,
    void *refcon
) {
    (void)proxy;
    (void)refcon;

    if (type == kCGEventTapDisabledByTimeout || type == kCGEventTapDisabledByUserInput) {
        if (gMacCgEventTap != NULL &&
            atomic_load_explicit(&gMacSysKeyArmedCount, memory_order_acquire) > 0) {
            CGEventTapEnable(gMacCgEventTap, true);
            atomic_store_explicit(&gMacCgTapActive, 1, memory_order_release);
        } else {
            atomic_store_explicit(&gMacCgTapActive, 0, memory_order_release);
        }
        return event;
    }

    if (!event) {
        return event;
    }

    // Never re-capture synthetic events injected by our own host backend on the same Mac.
    if (CGEventGetIntegerValueField(event, kCGEventSourceUserData) == KUKU_SYNTHETIC_EVENT_MAGIC) {
        return event;
    }

    // System-defined media / brightness / volume keys (`NX_SYSDEFINED = 14`)
    if ((uint32_t)type == 14) {
        if (atomic_load_explicit(&gMacAppIsActive, memory_order_acquire) == 0 ||
            atomic_load_explicit(&gMacSysKeyArmedCount, memory_order_acquire) <= 0 ||
            gMacMediaCb == NULL) {
            return event;
        }
        uintptr_t keyWin = atomic_load_explicit(&gMacKeyWindowPtr, memory_order_acquire);
        int sysKeys = 0;
        kuku_mac_lookup_window_flags(keyWin, &sysKeys, NULL);
        if (!sysKeys) {
            return event;
        }
        @autoreleasepool {
            NSEvent *nsEv = [NSEvent eventWithCGEvent:event];
            if (nsEv && nsEv.type == NSEventTypeSystemDefined && nsEv.subtype == 8) {
                int nxKey = (int)((nsEv.data1 & 0xFFFF0000) >> 16);
                int keyState = (int)((nsEv.data1 & 0x0000FF00) >> 8);
                if (keyState == 0x0A || keyState == 0x0B) {
                    switch (nxKey) {
                        case 0:  // SOUND_UP
                        case 1:  // SOUND_DOWN
                        case 2:  // BRIGHTNESS_UP
                        case 3:  // BRIGHTNESS_DOWN
                        case 7:  // MUTE
                        case 14: // EJECT
                        case 16: // PLAY
                        case 17: // NEXT
                        case 18: // PREVIOUS
                        case 19: // FAST
                        case 20: // REWIND
                            gMacMediaCb(keyWin, nxKey, keyState == 0x0A ? 1 : 0);
                            return NULL;
                        default:
                            break;
                    }
                }
            }
        }
        return event;
    }

    if (type != kCGEventKeyDown && type != kCGEventKeyUp && type != kCGEventFlagsChanged) {
        return event;
    }

    KukuMacKeyHookCallback keyCb = gMacKeyCb;
    if (!keyCb) {
        return event;
    }

    uint16_t keycode = (uint16_t)CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode);
    uint64_t flags = (uint64_t)CGEventGetFlags(event);
    int isDown = 0;
    int isRepeat = 0;
    if (type == kCGEventKeyDown) {
        isDown = 1;
        isRepeat = CGEventGetIntegerValueField(event, kCGKeyboardEventAutorepeat) != 0 ? 1 : 0;
    } else if (type == kCGEventKeyUp) {
        isDown = 0;
    } else {
        isDown = kuku_mac_flags_changed_is_down(keycode, flags);
    }

    int appActive = atomic_load_explicit(&gMacAppIsActive, memory_order_acquire);
    uintptr_t keyWin = atomic_load_explicit(&gMacKeyWindowPtr, memory_order_acquire);
    int sysKeys = 0;
    if (appActive && keyWin != 0) {
        kuku_mac_lookup_window_flags(keyWin, &sysKeys, NULL);
    }

    uintptr_t targetWin = 0;
    if (sysKeys && keyWin != 0) {
        targetWin = keyWin;
        atomic_store_explicit(&gMacLastSysKeyWindowPtr, keyWin, memory_order_release);
    } else if (!isDown) {
        // Allow keyUp cleanup for keys swallowed immediately prior to focus change.
        targetWin = atomic_load_explicit(&gMacLastSysKeyWindowPtr, memory_order_acquire);
    }

    int swallowed = keyCb(
        sysKeys ? targetWin : (isDown ? 0 : targetWin),
        keycode,
        isDown,
        isRepeat,
        flags,
        1
    );
    return swallowed ? NULL : event;
}

static void *kuku_mac_cgevent_tap_thread_main(void *arg) {
    (void)arg;
    @autoreleasepool {
        // Tap keyDown, keyUp, flagsChanged, and NX_SYSDEFINED (bit 14) at session level.
        CGEventMask mask = CGEventMaskBit(kCGEventKeyDown)
                         | CGEventMaskBit(kCGEventKeyUp)
                         | CGEventMaskBit(kCGEventFlagsChanged)
                         | (1ULL << 14);
        CFMachPortRef tap = CGEventTapCreate(
            kCGSessionEventTap,
            kCGHeadInsertEventTap,
            kCGEventTapOptionDefault,
            mask,
            kuku_mac_cgevent_tap_callback,
            NULL
        );
        if (!tap) {
            atomic_store_explicit(&gMacCgTapActive, 0, memory_order_release);
            pthread_mutex_lock(&gMacCgTapThreadMutex);
            gMacCgTapThreadStarted = 0;
            pthread_mutex_unlock(&gMacCgTapThreadMutex);
            return NULL;
        }

        CFRunLoopSourceRef src = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0);
        CFRunLoopRef rl = CFRunLoopGetCurrent();

        pthread_mutex_lock(&gMacCgTapThreadMutex);
        gMacCgEventTap = tap;
        gMacCgTapRunLoop = rl;
        int wantEnable = atomic_load_explicit(&gMacSysKeyArmedCount, memory_order_acquire) > 0;
        CGEventTapEnable(tap, wantEnable ? true : false);
        atomic_store_explicit(&gMacCgTapActive, wantEnable ? 1 : 0, memory_order_release);
        pthread_mutex_unlock(&gMacCgTapThreadMutex);

        if (src) {
            CFRunLoopAddSource(rl, src, kCFRunLoopCommonModes);
            CFRelease(src);
        }
        CFRunLoopRun();

        pthread_mutex_lock(&gMacCgTapThreadMutex);
        gMacCgTapRunLoop = NULL;
        gMacCgEventTap = NULL;
        gMacCgTapThreadStarted = 0;
        atomic_store_explicit(&gMacCgTapActive, 0, memory_order_release);
        pthread_mutex_unlock(&gMacCgTapThreadMutex);
        CFRelease(tap);
    }
    return NULL;
}

static void kuku_mac_sync_cgevent_tap_state(int sys_key_armed_count) {
    if (sys_key_armed_count > 0 && AXIsProcessTrusted()) {
        pthread_mutex_lock(&gMacCgTapThreadMutex);
        if (gMacCgEventTap != NULL) {
            CGEventTapEnable(gMacCgEventTap, true);
            atomic_store_explicit(&gMacCgTapActive, 1, memory_order_release);
            pthread_mutex_unlock(&gMacCgTapThreadMutex);
            return;
        }
        if (!gMacCgTapThreadStarted) {
            gMacCgTapThreadStarted = 1;
            pthread_t tid;
            pthread_attr_t attr;
            pthread_attr_init(&attr);
            pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
            if (pthread_create(&tid, &attr, kuku_mac_cgevent_tap_thread_main, NULL) != 0) {
                gMacCgTapThreadStarted = 0;
            }
            pthread_attr_destroy(&attr);
        }
        pthread_mutex_unlock(&gMacCgTapThreadMutex);
    } else {
        pthread_mutex_lock(&gMacCgTapThreadMutex);
        if (gMacCgEventTap != NULL) {
            CGEventTapEnable(gMacCgEventTap, false);
        }
        atomic_store_explicit(&gMacCgTapActive, 0, memory_order_release);
        pthread_mutex_unlock(&gMacCgTapThreadMutex);
    }
}

static void kuku_mac_ensure_appkit_monitors_on_main(void) {
    if (!gMacDidBecomeActiveObs) {
        NSNotificationCenter *nc = [NSNotificationCenter defaultCenter];
        atomic_store_explicit(&gMacAppIsActive, [NSApp isActive] ? 1 : 0, memory_order_release);
        NSWindow *kw = [NSApp keyWindow];
        atomic_store_explicit(&gMacKeyWindowPtr, (uintptr_t)(__bridge void *)kw, memory_order_release);

        gMacDidBecomeActiveObs = [nc addObserverForName:NSApplicationDidBecomeActiveNotification
                                                 object:nil
                                                  queue:[NSOperationQueue mainQueue]
                                             usingBlock:^(__unused NSNotification *note) {
            atomic_store_explicit(&gMacAppIsActive, 1, memory_order_release);
            NSWindow *curKw = [NSApp keyWindow];
            atomic_store_explicit(&gMacKeyWindowPtr, (uintptr_t)(__bridge void *)curKw, memory_order_release);
            int sk = atomic_load_explicit(&gMacSysKeyArmedCount, memory_order_acquire);
            if (sk > 0) {
                kuku_mac_sync_cgevent_tap_state(sk);
            }
        }];

        gMacDidResignActiveObs = [nc addObserverForName:NSApplicationDidResignActiveNotification
                                                 object:nil
                                                  queue:[NSOperationQueue mainQueue]
                                             usingBlock:^(__unused NSNotification *note) {
            atomic_store_explicit(&gMacAppIsActive, 0, memory_order_release);
            atomic_store_explicit(&gMacKeyWindowPtr, 0, memory_order_release);
            kuku_mac_reset_indirect_touches();
        }];

        gMacWinDidBecomeKeyObs = [nc addObserverForName:NSWindowDidBecomeKeyNotification
                                                 object:nil
                                                  queue:[NSOperationQueue mainQueue]
                                             usingBlock:^(NSNotification *note) {
            atomic_store_explicit(&gMacKeyWindowPtr, (uintptr_t)(__bridge void *)note.object, memory_order_release);
        }];

        gMacWinDidResignKeyObs = [nc addObserverForName:NSWindowDidResignKeyNotification
                                                 object:nil
                                                  queue:[NSOperationQueue mainQueue]
                                             usingBlock:^(NSNotification *note) {
            uintptr_t resigned = (uintptr_t)(__bridge void *)note.object;
            uintptr_t expected = resigned;
            atomic_compare_exchange_strong(&gMacKeyWindowPtr, &expected, (uintptr_t)(__bridge void *)[NSApp keyWindow]);
            kuku_mac_reset_indirect_touches();
        }];
    }

    if (gMacLocalEventMonitor) {
        return;
    }

    NSEventMask mask = NSEventMaskMagnify
                     | NSEventMaskRotate
                     | NSEventMaskSwipe
                     | NSEventMaskSmartMagnify
                     | NSEventMaskPressure
                     | NSEventMaskScrollWheel
                     | NSEventMaskGesture
                     | NSEventMaskBeginGesture
                     | NSEventMaskEndGesture
                     | NSEventMaskKeyDown
                     | NSEventMaskKeyUp
                     | NSEventMaskFlagsChanged
                     | NSEventMaskSystemDefined;

    gMacLocalEventMonitor = [NSEvent addLocalMonitorForEventsMatchingMask:mask
                                                                  handler:^NSEvent * _Nullable(NSEvent *ev) {
        if (!ev) return ev;

        int totalSys = atomic_load_explicit(&gMacSysKeyArmedCount, memory_order_acquire);
        int totalTp = atomic_load_explicit(&gMacTrackpadArmedCount, memory_order_acquire);
        if (totalSys <= 0 && totalTp <= 0) {
            return ev;
        }

        CGEventRef cgRef = [ev CGEvent];
        if (cgRef && CGEventGetIntegerValueField(cgRef, kCGEventSourceUserData) == KUKU_SYNTHETIC_EVENT_MAGIC) {
            return ev;
        }

        NSWindow *win = [ev window];
        if (!win) {
            win = [NSApp keyWindow];
        }
        uintptr_t winPtr = (uintptr_t)(__bridge void *)win;
        int sysKeys = 0;
        int trackpad = 0;
        kuku_mac_lookup_window_flags(winPtr, &sysKeys, &trackpad);

        NSEventType evType = [ev type];
        NSEventModifierFlags modFlags = [ev modifierFlags];
        int altHeld = ((modFlags & NSEventModifierFlagOption) != 0) ? 1 : 0;

        // 1. Trackpad gestures & phased continuous scrolling
        if (trackpad && gMacTrackpadCb != NULL && win != nil && [win isKeyWindow]) {
            double clientX = 0.0;
            double clientY = 0.0;
            switch (evType) {
                case NSEventTypeScrollWheel: {
                    if ([ev hasPreciseScrollingDeltas]) {
                        uint8_t packed = kuku_pack_ns_scroll_phases([ev phase], [ev momentumPhase]);
                        if (packed != 0) {
                            kuku_mac_event_client_xy(win, ev, &clientX, &clientY);
                            gMacTrackpadCb(
                                winPtr,
                                0, // ScrollPhase
                                packed,
                                (float)[ev scrollingDeltaX],
                                (float)[ev scrollingDeltaY],
                                altHeld,
                                clientX,
                                clientY
                            );
                        }
                    }
                    return ev;
                }
                case NSEventTypeMagnify: {
                    kuku_mac_event_client_xy(win, ev, &clientX, &clientY);
                    uint8_t ph = kuku_map_ns_phase_to_krp([ev phase]);
                    gMacTrackpadCb(winPtr, 1, ph, (float)[ev magnification], 0.0f, altHeld, clientX, clientY);
                    return nil;
                }
                case NSEventTypeRotate: {
                    kuku_mac_event_client_xy(win, ev, &clientX, &clientY);
                    uint8_t ph = kuku_map_ns_phase_to_krp([ev phase]);
                    gMacTrackpadCb(winPtr, 2, ph, (float)[ev rotation], 0.0f, altHeld, clientX, clientY);
                    return nil;
                }
                case NSEventTypeSmartMagnify: {
                    kuku_mac_event_client_xy(win, ev, &clientX, &clientY);
                    gMacTrackpadCb(winPtr, 3, 0, 0.0f, 0.0f, altHeld, clientX, clientY);
                    return nil;
                }
                case NSEventTypeSwipe: {
                    kuku_mac_event_client_xy(win, ev, &clientX, &clientY);
                    CGFloat dx = [ev deltaX];
                    CGFloat dy = [ev deltaY];
                    if (fabs(dx) >= fabs(dy) && dx != 0.0) {
                        float navVal = (dx > 0.0) ? -1.0f : 1.0f;
                        gMacTrackpadCb(winPtr, 4, 0, navVal, (float)(-dy), altHeld, clientX, clientY);
                    } else if (dy != 0.0) {
                        gMacTrackpadCb(winPtr, (dy > 0.0) ? 5 : 6, 0, (float)dy, 0.0f, altHeld, clientX, clientY);
                    }
                    return nil;
                }
                case NSEventTypePressure: {
                    NSInteger stage = [ev stage];
                    if (stage >= 2 && gPrevForceTouchStage < 2) {
                        kuku_mac_event_client_xy(win, ev, &clientX, &clientY);
                        gMacTrackpadCb(winPtr, 10, 0, [ev pressure], 0.0f, altHeld, clientX, clientY);
                    }
                    gPrevForceTouchStage = stage;
                    return ev;
                }
                case NSEventTypeBeginGesture:
                case NSEventTypeGesture:
                case NSEventTypeEndGesture: {
                    kuku_mac_event_client_xy(win, ev, &clientX, &clientY);
                    kuku_mac_process_indirect_gesture_event(win, winPtr, ev, altHeld, clientX, clientY);
                    return ev;
                }
                default:
                    break;
            }
        }

        // 2. Fallback in-app Magic Keyboard & media-key interception when `CGEventTap` is inactive
        //    (zero TCC / Accessibility permission required for `Cmd+Q/W/H/M/,/\``, `Fn/Globe`, Media keys!)
        if (atomic_load_explicit(&gMacCgTapActive, memory_order_acquire) == 0) {
            if (evType == NSEventTypeSystemDefined && [ev subtype] == 8 && sysKeys && gMacMediaCb != NULL) {
                int nxKey = (int)(([ev data1] & 0xFFFF0000) >> 16);
                int keyState = (int)(([ev data1] & 0x0000FF00) >> 8);
                if (keyState == 0x0A || keyState == 0x0B) {
                    switch (nxKey) {
                        case 0:
                        case 1:
                        case 2:
                        case 3:
                        case 7:
                        case 14:
                        case 16:
                        case 17:
                        case 18:
                        case 19:
                        case 20:
                            gMacMediaCb(winPtr, nxKey, keyState == 0x0A ? 1 : 0);
                            return nil;
                        default:
                            break;
                    }
                }
            }

            if ((evType == NSEventTypeKeyDown || evType == NSEventTypeKeyUp || evType == NSEventTypeFlagsChanged) &&
                gMacKeyCb != NULL) {
                uint16_t keycode = [ev keyCode];
                uint64_t flags = cgRef ? (uint64_t)CGEventGetFlags(cgRef) : (uint64_t)modFlags;
                int isDown = 0;
                int isRepeat = 0;
                if (evType == NSEventTypeKeyDown) {
                    isDown = 1;
                    isRepeat = [ev isARepeat] ? 1 : 0;
                } else if (evType == NSEventTypeKeyUp) {
                    isDown = 0;
                } else {
                    isDown = kuku_mac_flags_changed_is_down(keycode, flags);
                }
                uintptr_t targetWin = 0;
                if (sysKeys && win != nil && [win isKeyWindow]) {
                    targetWin = winPtr;
                    atomic_store_explicit(&gMacLastSysKeyWindowPtr, winPtr, memory_order_release);
                } else if (!isDown) {
                    targetWin = atomic_load_explicit(&gMacLastSysKeyWindowPtr, memory_order_acquire);
                }
                int swallowed = gMacKeyCb(
                    (sysKeys && win != nil && [win isKeyWindow]) ? targetWin : (isDown ? 0 : targetWin),
                    keycode,
                    isDown,
                    isRepeat,
                    flags,
                    0
                );
                if (swallowed) {
                    return nil;
                }
            }
        }

        return ev;
    }];
}

void kuku_macos_register_controller_input_callbacks(
    KukuMacKeyHookCallback key_cb,
    KukuMacMediaKeyHookCallback media_cb,
    KukuMacTrackpadHookCallback trackpad_cb
) {
    gMacKeyCb = key_cb;
    gMacMediaCb = media_cb;
    gMacTrackpadCb = trackpad_cb;
}

void kuku_macos_set_window_input_capture(
    uintptr_t ns_window_ptr,
    int system_keys_enabled,
    int trackpad_enabled
) {
    if (ns_window_ptr == 0) return;

    int sysCount = 0;
    int tpCount = 0;
    os_unfair_lock_lock(&gMacHookTableLock);
    int foundIdx = -1;
    int freeIdx = -1;
    for (int i = 0; i < KUKU_MAC_MAX_ARMED_WINDOWS; i++) {
        if (gMacArmedWindows[i].win_ptr == ns_window_ptr) {
            foundIdx = i;
            break;
        }
        if (freeIdx < 0 && gMacArmedWindows[i].win_ptr == 0) {
            freeIdx = i;
        }
    }
    int slotIdx = (foundIdx >= 0) ? foundIdx : freeIdx;
    if (slotIdx >= 0) {
        if (!system_keys_enabled && !trackpad_enabled) {
            gMacArmedWindows[slotIdx].win_ptr = 0;
            gMacArmedWindows[slotIdx].sys_keys = 0;
            gMacArmedWindows[slotIdx].trackpad = 0;
        } else {
            gMacArmedWindows[slotIdx].win_ptr = ns_window_ptr;
            gMacArmedWindows[slotIdx].sys_keys = system_keys_enabled ? 1 : 0;
            gMacArmedWindows[slotIdx].trackpad = trackpad_enabled ? 1 : 0;
        }
    }
    kuku_mac_recompute_armed_counts_locked(&sysCount, &tpCount);
    os_unfair_lock_unlock(&gMacHookTableLock);

    kuku_mac_sync_cgevent_tap_state(sysCount);

    dispatch_block_t uiBlock = ^{
        @autoreleasepool {
            if (sysCount > 0 || tpCount > 0) {
                kuku_mac_ensure_appkit_monitors_on_main();
            }
            // Verify window pointer still exists in `[NSApp windows]` before dereferencing!
            for (NSWindow *candidate in [NSApp windows]) {
                if ((uintptr_t)(__bridge void *)candidate == ns_window_ptr) {
                    kuku_mac_apply_indirect_touches_recursive(
                        [candidate contentView],
                        trackpad_enabled != 0 ? YES : NO
                    );
                    if ([candidate isKeyWindow]) {
                        atomic_store_explicit(&gMacKeyWindowPtr, ns_window_ptr, memory_order_release);
                    }
                    break;
                }
            }
        }
    };

    if ([NSThread isMainThread]) {
        uiBlock();
    } else {
        dispatch_async(dispatch_get_main_queue(), uiBlock);
    }
}

void kuku_macos_clear_window_input_capture(uintptr_t ns_window_ptr) {
    if (ns_window_ptr == 0) return;
    int sysCount = 0;
    os_unfair_lock_lock(&gMacHookTableLock);
    for (int i = 0; i < KUKU_MAC_MAX_ARMED_WINDOWS; i++) {
        if (gMacArmedWindows[i].win_ptr == ns_window_ptr) {
            gMacArmedWindows[i].win_ptr = 0;
            gMacArmedWindows[i].sys_keys = 0;
            gMacArmedWindows[i].trackpad = 0;
        }
    }
    kuku_mac_recompute_armed_counts_locked(&sysCount, NULL);
    os_unfair_lock_unlock(&gMacHookTableLock);

    uintptr_t expectedKey = ns_window_ptr;
    atomic_compare_exchange_strong(&gMacKeyWindowPtr, &expectedKey, 0);
    uintptr_t expectedLast = ns_window_ptr;
    atomic_compare_exchange_strong(&gMacLastSysKeyWindowPtr, &expectedLast, 0);

    kuku_mac_sync_cgevent_tap_state(sysCount);
}
