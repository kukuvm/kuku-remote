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

#include <time.h>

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
    uint32_t _displayId;
    uint32_t _srcDisplayW;
    uint32_t _srcDisplayH;
    uint32_t _maxShortEdge;
    uint32_t _targetFps;
    BOOL _fpsExplicitlySet;
    SCStream *_stream;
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
    uint64_t _lastVtEncodeNs;
    BOOL _preferH264;
    BOOL _preferHevc;
    BOOL _vtIsHevc;
    BOOL _forceKeyframe;
    BOOL _awaitingKeyframe;
    uint64_t _lastOverflowIdrNs;
    uint8_t _idleSettleLeft;
    uint64_t _lastRgbaCopyTick;
    KukuH264Slot _h264Ring[KUKU_H264_RING_CAP];
    size_t _h264Head;
    size_t _h264Count;
    uint32_t _h264Seq;
    uint32_t _highestTakenSeq;

    // Virtual pre-mute digital system audio mix tap (`SCStreamOutputTypeAudio` @ 48kHz -> 24kHz stereo PCM16)
    dispatch_queue_t _audioQueue;
    os_unfair_lock _audioLock;
    int16_t _audioAccum[KUKU_AUDIO_PCM_LEN];
    size_t _audioAccumFrames;
    int16_t _audioRing[KUKU_AUDIO_PCM_RING_CAP][KUKU_AUDIO_PCM_LEN];
    uint32_t _audioRingSeq[KUKU_AUDIO_PCM_RING_CAP];
    size_t _audioHead;
    size_t _audioCount;
    uint32_t _audioSeq;
}
- (void)clearH264RingLocked;
- (void)pushVideoAnnexB:(uint8_t *)bytes len:(size_t)len width:(uint32_t)w height:(uint32_t)h isKey:(uint8_t)isKey isHevc:(uint8_t)isHevc;
- (void)handleAudioSampleBuffer:(CMSampleBufferRef)sampleBuffer;
- (void)teardownVtSession;
@end

static void kuku_compute_scstream_dims(
    uint32_t srcW,
    uint32_t srcH,
    uint32_t maxShortEdge,
    uint32_t *outW,
    uint32_t *outH
) {
    uint32_t w = srcW > 0 ? srcW : 1280;
    uint32_t h = srcH > 0 ? srcH : 720;
    // Default max long-edge cap 1920 for crisp 1080p/1200p without wasting 4K/5K Retina bandwidth
    uint32_t longEdge = w > h ? w : h;
    if (longEdge > 1920) {
        double scale = 1920.0 / (double)longEdge;
        w = (uint32_t)((double)w * scale);
        h = (uint32_t)((double)h * scale);
    }
    if (maxShortEdge > 0) {
        uint32_t shortEdge = w < h ? w : h;
        if (shortEdge > maxShortEdge) {
            double scale = (double)maxShortEdge / (double)shortEdge;
            w = (uint32_t)((double)w * scale);
            h = (uint32_t)((double)h * scale);
        }
    }
    w = (w & ~1u);
    h = (h & ~1u);
    if (w < 240) w = 240;
    if (h < 240) h = 240;
    *outW = w;
    *outH = h;
}

static void kuku_vt_apply_bitrate(VTCompressionSessionRef session, uint32_t bps) {
    if (!session) return;
    int32_t avgBps = (int32_t)bps;
    CFNumberRef avgNum = CFNumberCreate(NULL, kCFNumberSInt32Type, &avgBps);
    if (avgNum) {
        VTSessionSetProperty(session, kVTCompressionPropertyKey_AverageBitRate, avgNum);
        CFRelease(avgNum);
    }
    // 3.6x 1-second peak burst allowance (`45 / 100` bytes/sec, floor 192 KB/s) so IDR keyframes and
    // window/cursor motion never hit a hard rate cliff or blur trailing P-frames into high-QP blocks.
    int32_t burstBytes = (int32_t)(((uint64_t)bps * 45ULL) / 100ULL);
    if (burstBytes < 196608) burstBytes = 196608;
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
        _srcDisplayW = 0;
        _srcDisplayH = 0;
        _maxShortEdge = 0;
        _targetFps = 60;
        _fpsExplicitlySet = NO;
        _lastPixelBuf = NULL;
        _sampleQueue = dispatch_queue_create("com.kukuvm.remote.scstream", DISPATCH_QUEUE_SERIAL);
        dispatch_queue_attr_t audioAttr = dispatch_queue_attr_make_with_qos_class(
            DISPATCH_QUEUE_SERIAL,
            QOS_CLASS_USER_INTERACTIVE,
            0
        );
        _audioQueue = dispatch_queue_create("com.kukuvm.remote.scaudio", audioAttr);
        _audioLock = OS_UNFAIR_LOCK_INIT;
        _audioAccumFrames = 0;
        _audioHead = 0;
        _audioCount = 0;
        _audioSeq = 0;
        _vtSession = NULL;
        _vtWidth = 0;
        _vtHeight = 0;
        _vtFps = 60;
        _vtBitrateBps = 4500000;
        _desiredBitrateBps = 4500000;
        _vtFrameIndex = 0;
        _lastVtEncodeNs = 0;
        _preferH264 = YES;
        _preferHevc = NO;
        _vtIsHevc = NO;
        _forceKeyframe = YES;
        _awaitingKeyframe = NO;
        _lastOverflowIdrNs = 0;
        _idleSettleLeft = 2;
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

- (void)pushVideoAnnexB:(uint8_t *)bytes len:(size_t)len width:(uint32_t)w height:(uint32_t)h isKey:(uint8_t)isKey isHevc:(uint8_t)isHevc {
    os_unfair_lock_lock(&_lock);
    if (isKey) {
        // Fresh IDR supersedes stale GOPs so all viewers jump cleanly to the newest keyframe
        _awaitingKeyframe = NO;
        [self clearH264RingLocked];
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
            uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
            if (_lastOverflowIdrNs == 0 || (nowNs - _lastOverflowIdrNs) >= 320000000ULL) {
                _lastOverflowIdrNs = nowNs;
                _forceKeyframe = YES;
                _awaitingKeyframe = YES;
                os_unfair_lock_unlock(&_lock);
                free(bytes);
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
    if (bps < 2000000) bps = 2000000;
    if (bps > 40000000) bps = 40000000;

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
    // + zero lookahead (`MaxFrameDelayCount = 0`) + explicit ITU-R BT.709 color tags!
    VTSessionSetProperty(session, kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse);
    VTSessionSetProperty(session, kVTCompressionPropertyKey_AllowOpenGOP, kCFBooleanFalse);
    VTSessionSetProperty(session, kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality, kCFBooleanTrue);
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
        // CRITICAL ANDROID/MOBILE ZERO-DELAY RULE:
        // Android System WebView (`MediaCodecVideoDecoder`) opens standard `c2.qti.avc.decoder` /
        // `c2.mtk.avc.decoder` (not `.low_latency`), whose hardware firmware reserves an 8-16 frame
        // DPB reorder queue whenever `profile_idc` is High (100) or Main (77) (~220-730ms hold -> 2-4 FPS!).
        // Encoding H.264 as Constrained Baseline / Baseline (`profile_idc = 66`) mathematically forbids
        // B-slices in the H.264 spec, forcing EVERY mobile & desktop hardware decoder into <2.5ms
        // immediate 0-reorder output while macOS<->macOS/iOS continues using HEVC Main!
        if (VTSessionSetProperty(session, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_ConstrainedBaseline_AutoLevel) != noErr) {
            if (VTSessionSetProperty(session, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_Baseline_AutoLevel) != noErr) {
                VTSessionSetProperty(session, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_Main_AutoLevel);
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
    float spatialQuality = 0.86f;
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

- (void)dealloc {
    [self teardownVtSession];
    os_unfair_lock_lock(&_lock);
    CVPixelBufferRef oldPb = _lastPixelBuf;
    _lastPixelBuf = NULL;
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
            os_unfair_lock_lock(&_audioLock);
            _audioSeq += 1;
            if (_audioSeq == 0) _audioSeq = 1;
            size_t slotIdx;
            if (_audioCount < KUKU_AUDIO_PCM_RING_CAP) {
                slotIdx = (_audioHead + _audioCount) % KUKU_AUDIO_PCM_RING_CAP;
                _audioCount += 1;
            } else {
                slotIdx = _audioHead;
                _audioHead = (_audioHead + 1) % KUKU_AUDIO_PCM_RING_CAP;
            }
            memcpy(_audioRing[slotIdx], _audioAccum, sizeof(_audioAccum));
            _audioRingSeq[slotIdx] = _audioSeq;
            os_unfair_lock_unlock(&_audioLock);
            _audioAccumFrames = 0;
        }
    }

    if (blockBuf) {
        CFRelease(blockBuf);
    }
}

- (void)stream:(SCStream *)stream
didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer
        ofType:(SCStreamOutputType)type {
    (void)stream;
    if (!sampleBuffer || !CMSampleBufferIsValid(sampleBuffer)) {
        return;
    }
    if (type == SCStreamOutputTypeAudio) {
        [self handleAudioSampleBuffer:sampleBuffer];
        return;
    }
    if (type != SCStreamOutputTypeScreen) {
        return;
    }

    // Zero-Bandwidth Static Screen Skip (RustDesk-style dirty-region inspection):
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
        return;
    }
    size_t w = CVPixelBufferGetWidth(imageBuf);
    size_t h = CVPixelBufferGetHeight(imageBuf);
    if (w == 0 || h == 0) {
        return;
    }

    os_unfair_lock_lock(&_lock);
    CVPixelBufferRef prevPb = _lastPixelBuf;
    _lastPixelBuf = CVPixelBufferRetain(imageBuf);
    BOOL wantH264 = _preferH264;
    BOOL wantHevc = _preferHevc;
    BOOL forceKey = _forceKeyframe;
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
        _idleSettleLeft = 2;
    }
    if (forceKey) {
        _forceKeyframe = NO;
    }
    uint32_t desiredBps = _desiredBitrateBps;
    uint32_t targetFps = _targetFps;
    os_unfair_lock_unlock(&_lock);
    if (prevPb) {
        CVPixelBufferRelease(prevPb);
    }

    BOOL h264Encoded = NO;
    if (wantH264) {
        uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        uint32_t effCapFps = targetFps >= 10 ? targetFps : 30;
        uint64_t minIntervalNs = 1000000000ULL / (uint64_t)(effCapFps + 2);
        os_unfair_lock_lock(&_vtLock);
        VTCompressionSessionRef sessionToFlush = NULL;
        BOOL paceSkip = (!forceKey && _vtFrameIndex > 0 && _lastVtEncodeNs > 0 && (nowNs - _lastVtEncodeNs) < minIntervalNs);
        if (paceSkip) {
            h264Encoded = YES;
        } else if ([self ensureVtSessionForWidth:(uint32_t)w height:(uint32_t)h fps:targetFps bitrate:desiredBps preferHevc:wantHevc]) {
            _lastVtEncodeNs = nowNs;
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
                sessionToFlush = (VTCompressionSessionRef)CFRetain(_vtSession);
            }
        }
        os_unfair_lock_unlock(&_vtLock);
        if (sessionToFlush) {
            // Immediately flush the encoded frame out of Apple Silicon Media Engine so single
            // post-keystroke / post-click dirty frames NEVER wait inside VideoToolbox for a next frame!
            VTCompressionSessionCompleteFrames(sessionToFlush, kCMTimeInvalid);
            CFRelease(sessionToFlush);
        }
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
static volatile int gLegacyDefaultsCleaned = 0;
static CFAbsoluteTime gLastA11yPromptAt = 0.0;
static CFAbsoluteTime gLastSckStartAttemptAt = 0.0;

static os_unfair_lock gBlackoutLock = OS_UNFAIR_LOCK_INIT;
static NSMutableArray<NSWindow *> *gBlackoutWindows = nil;
static NSMutableSet<NSNumber *> *gBlackoutWindowIds = nil;
static id gBlackoutGlobalMonitor = nil;
static id gBlackoutLocalMonitor = nil;

static KukuMacCaptureOutput *kuku_get_capture_singleton(void) {
    os_unfair_lock_lock(&gInitLock);
    if (!gCapture) {
        gCapture = [[KukuMacCaptureOutput alloc] init];
    }
    KukuMacCaptureOutput *inst = gCapture;
    os_unfair_lock_unlock(&gInitLock);
    return inst;
}

static NSArray<SCWindow *> *kuku_macos_excluded_scwindows(SCShareableContent *content) {
    if (!content || content.windows.count == 0) {
        return @[];
    }
    pid_t myPid = getpid();
    os_unfair_lock_lock(&gBlackoutLock);
    NSSet<NSNumber *> *curtainIds = gBlackoutWindowIds ? [gBlackoutWindowIds copy] : [NSSet set];
    os_unfair_lock_unlock(&gBlackoutLock);

    NSMutableArray<SCWindow *> *excluded = [NSMutableArray array];
    for (SCWindow *w in content.windows) {
        BOOL isCurtainId = [curtainIds containsObject:@(w.windowID)];
        BOOL isOwnCurtainTitle = (w.owningApplication != nil
            && w.owningApplication.processID == myPid
            && [w.title isEqualToString:@"KuKuPrivacyCurtain"]);
        if (isCurtainId || isOwnCurtainTitle) {
            [excluded addObject:w];
        }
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

int kuku_macos_capture_start(uint32_t display_id, uint32_t max_w, uint32_t max_h, uint32_t fps) {
    // Hard gate: never invoke `SCShareableContent` unless Screen Recording is confirmed granted,
    // preventing repeated system modal popups if permissions were revoked or binary signature changed.
    if (!kuku_macos_preflight_screen_capture()) {
        return -4;
    }

    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_lock);
    BOOL alreadySame = cap->_active && cap->_displayId == display_id && cap->_stream != nil;
    os_unfair_lock_unlock(&cap->_lock);
    if (alreadySame) {
        return 0;
    }

    CFAbsoluteTime now = CFAbsoluteTimeGetCurrent();
    os_unfair_lock_lock(&gPermProbeLock);
    if ((now - gLastSckStartAttemptAt) < 2.5) {
        os_unfair_lock_unlock(&gPermProbeLock);
        return -5;
    }
    gLastSckStartAttemptAt = now;
    os_unfair_lock_unlock(&gPermProbeLock);

    // Stop previous stream cleanly if switching monitors
    SCStream *oldStream = nil;
    CVPixelBufferRef oldPb = NULL;
    os_unfair_lock_lock(&cap->_lock);
    oldStream = cap->_stream;
    oldPb = cap->_lastPixelBuf;
    cap->_lastPixelBuf = NULL;
    cap->_stream = nil;
    cap->_active = NO;
    cap->_forceKeyframe = YES;
    [cap clearH264RingLocked];
    os_unfair_lock_unlock(&cap->_lock);
    if (oldPb) {
        CVPixelBufferRelease(oldPb);
    }
    os_unfair_lock_lock(&cap->_audioLock);
    cap->_audioHead = 0;
    cap->_audioCount = 0;
    os_unfair_lock_unlock(&cap->_audioLock);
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

        os_unfair_lock_lock(&cap->_lock);
        uint32_t activeShortCap = cap->_maxShortEdge;
        uint32_t preconfiguredFps = cap->_fpsExplicitlySet ? cap->_targetFps : 0;
        os_unfair_lock_unlock(&cap->_lock);

        uint32_t outW = srcW;
        uint32_t outH = srcH;
        if (activeShortCap > 0) {
            kuku_compute_scstream_dims(srcW, srcH, activeShortCap, &outW, &outH);
        } else {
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
            if (outW < 240) outW = 240;
            if (outH < 240) outH = 240;
        }

        uint32_t clampedFps = preconfiguredFps >= 10 ? preconfiguredFps : fps;
        if (clampedFps < 10) clampedFps = 10;
        if (clampedFps > 144) clampedFps = 144;

        NSArray<SCWindow *> *excludedWins = kuku_macos_excluded_scwindows(content);
        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:target excludingWindows:excludedWins];
        SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
        cfg.width = outW;
        cfg.height = outH;
        cfg.pixelFormat = kCVPixelFormatType_32BGRA;
        cfg.colorSpaceName = kCGColorSpaceSRGB;
        // Never bake the host OS cursor into the video stream: clients render their own 0ms local
        // cursor (native CSS cursor on desktop, single virtual cursor on mobile) via OP_CURSOR_SHAPE_SYNC.
        cfg.showsCursor = NO;
        // Virtual pre-mute system audio capture (unaffected by macOS output mute / speaker volume!)
        cfg.capturesAudio = YES;
        cfg.sampleRate = 48000;
        cfg.channelCount = 2;
        cfg.excludesCurrentProcessAudio = YES;
        cfg.queueDepth = 5;
        cfg.minimumFrameInterval = CMTimeMake(1, (int32_t)clampedFps);

        SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:cfg delegate:cap];
        NSError *addErr = nil;
        if (![stream addStreamOutput:cap type:SCStreamOutputTypeScreen sampleHandlerQueue:cap->_sampleQueue error:&addErr]) {
            resultCode = -4;
            dispatch_semaphore_signal(sem);
            return;
        }
        NSError *audioAddErr = nil;
        [stream addStreamOutput:cap type:SCStreamOutputTypeAudio sampleHandlerQueue:cap->_audioQueue error:&audioAddErr];

        [stream startCaptureWithCompletionHandler:^(NSError * _Nullable startErr) {
            if (startErr) {
                resultCode = -5;
            } else {
                gScreenCaptureConfirmed = 1;
                os_unfair_lock_lock(&cap->_lock);
                cap->_stream = stream;
                cap->_displayId = target.displayID;
                cap->_srcDisplayW = srcW;
                cap->_srcDisplayH = srcH;
                if (!cap->_fpsExplicitlySet) {
                    cap->_targetFps = clampedFps;
                }
                cap->_active = YES;
                cap->_forceKeyframe = YES;
                cap->_idleSettleLeft = 1;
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
    CVPixelBufferRef oldPb = NULL;
    os_unfair_lock_lock(&cap->_lock);
    oldStream = cap->_stream;
    oldPb = cap->_lastPixelBuf;
    cap->_lastPixelBuf = NULL;
    cap->_stream = nil;
    cap->_active = NO;
    [cap clearH264RingLocked];
    os_unfair_lock_unlock(&cap->_lock);
    if (oldPb) {
        CVPixelBufferRelease(oldPb);
    }
    os_unfair_lock_lock(&cap->_audioLock);
    cap->_audioHead = 0;
    cap->_audioCount = 0;
    os_unfair_lock_unlock(&cap->_audioLock);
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

void kuku_macos_capture_set_hevc_mode(int enabled) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_lock);
    BOOL next = (enabled != 0);
    if (cap->_preferHevc != next) {
        cap->_preferHevc = next;
        cap->_forceKeyframe = YES;
        [cap clearH264RingLocked];
    }
    os_unfair_lock_unlock(&cap->_lock);
}

void kuku_macos_capture_set_h264_bitrate(uint32_t bitrate_bps) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    if (bitrate_bps < 100000) bitrate_bps = 100000;
    if (bitrate_bps > 40000000) bitrate_bps = 40000000;
    os_unfair_lock_lock(&cap->_lock);
    cap->_desiredBitrateBps = bitrate_bps;
    os_unfair_lock_unlock(&cap->_lock);
}

void kuku_macos_capture_set_max_height(uint32_t max_h) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    if (max_h > 0 && max_h < 240) max_h = 240;
    SCStream *activeStream = nil;
    uint32_t targetW = 0;
    uint32_t targetH = 0;
    uint32_t curFps = 60;
    os_unfair_lock_lock(&cap->_lock);
    if (cap->_maxShortEdge != max_h) {
        cap->_maxShortEdge = max_h;
        cap->_forceKeyframe = YES;
        cap->_idleSettleLeft = 1;
        if (cap->_active && cap->_stream != nil && cap->_srcDisplayW > 0 && cap->_srcDisplayH > 0) {
            activeStream = cap->_stream;
            curFps = cap->_targetFps >= 10 ? cap->_targetFps : 60;
            kuku_compute_scstream_dims(cap->_srcDisplayW, cap->_srcDisplayH, max_h, &targetW, &targetH);
        }
    }
    os_unfair_lock_unlock(&cap->_lock);
    if (activeStream && targetW >= 240 && targetH >= 240) {
        SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
        cfg.width = targetW;
        cfg.height = targetH;
        cfg.pixelFormat = kCVPixelFormatType_32BGRA;
        cfg.colorSpaceName = kCGColorSpaceSRGB;
        cfg.showsCursor = NO;
        cfg.capturesAudio = YES;
        cfg.sampleRate = 48000;
        cfg.channelCount = 2;
        cfg.excludesCurrentProcessAudio = YES;
        cfg.queueDepth = 5;
        cfg.minimumFrameInterval = CMTimeMake(1, (int32_t)curFps);
        [activeStream updateConfiguration:cfg completionHandler:^(NSError * _Nullable err) { (void)err; }];
    }
}

void kuku_macos_capture_set_fps(uint32_t fps) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    if (fps < 10) fps = 10;
    if (fps > 144) fps = 144;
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
                kuku_compute_scstream_dims(cap->_srcDisplayW, cap->_srcDisplayH, cap->_maxShortEdge, &curW, &curH);
            } else {
                curW = cap->_vtWidth > 0 ? cap->_vtWidth : cap->_width;
                curH = cap->_vtHeight > 0 ? cap->_vtHeight : cap->_height;
            }
        }
    }
    os_unfair_lock_unlock(&cap->_lock);
    if (activeStream && curW >= 240 && curH >= 240) {
        SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
        cfg.width = curW;
        cfg.height = curH;
        cfg.pixelFormat = kCVPixelFormatType_32BGRA;
        cfg.colorSpaceName = kCGColorSpaceSRGB;
        cfg.showsCursor = NO;
        cfg.capturesAudio = YES;
        cfg.sampleRate = 48000;
        cfg.channelCount = 2;
        cfg.excludesCurrentProcessAudio = YES;
        cfg.queueDepth = 5;
        cfg.minimumFrameInterval = CMTimeMake(1, (int32_t)fps);
        [activeStream updateConfiguration:cfg completionHandler:^(NSError * _Nullable err) { (void)err; }];
    }
}

void kuku_macos_capture_request_h264_keyframe(void) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_lock);
    cap->_forceKeyframe = YES;
    cap->_idleSettleLeft = 2;
    CVPixelBufferRef cachedPb = cap->_lastPixelBuf ? CVPixelBufferRetain(cap->_lastPixelBuf) : NULL;
    BOOL isAct = cap->_active && cap->_preferH264;
    BOOL wantHevc = cap->_preferHevc;
    uint32_t desiredBps = cap->_desiredBitrateBps;
    uint32_t targetFps = cap->_targetFps >= 10 ? cap->_targetFps : 60;
    os_unfair_lock_unlock(&cap->_lock);

    // Instant Static-Desktop IDR Recovery: when macOS screen has 0 dirty rects, `SCStream` pauses
    // sample callbacks; immediately re-encoding `_lastPixelBuf` on `_sampleQueue` delivers a fresh
    // IDR keyframe in <2ms so mobile/desktop viewers never stall waiting for screen motion!
    if (cachedPb && isAct && cap->_sampleQueue) {
        dispatch_async(cap->_sampleQueue, ^{
            size_t pw = CVPixelBufferGetWidth(cachedPb);
            size_t ph = CVPixelBufferGetHeight(cachedPb);
            if (pw > 0 && ph > 0) {
                uint64_t nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
                VTCompressionSessionRef sessionToFlush = NULL;
                os_unfair_lock_lock(&cap->_vtLock);
                BOOL recentEncode = (cap->_lastVtEncodeNs > 0 && (nowNs - cap->_lastVtEncodeNs) < 20000000ULL);
                if (!recentEncode && [cap ensureVtSessionForWidth:(uint32_t)pw height:(uint32_t)ph fps:targetFps bitrate:desiredBps preferHevc:wantHevc]) {
                    os_unfair_lock_lock(&cap->_lock);
                    cap->_forceKeyframe = NO;
                    os_unfair_lock_unlock(&cap->_lock);
                    cap->_lastVtEncodeNs = nowNs;
                    CMTime pts = CMTimeMake(cap->_vtFrameIndex, (int32_t)cap->_vtFps);
                    cap->_vtFrameIndex += 1;
                    const void *keys[1] = { kVTEncodeFrameOptionKey_ForceKeyFrame };
                    const void *vals[1] = { kCFBooleanTrue };
                    CFDictionaryRef frameProps = CFDictionaryCreate(
                        NULL, keys, vals, 1,
                        &kCFTypeDictionaryKeyCallBacks,
                        &kCFTypeDictionaryValueCallBacks
                    );
                    VTEncodeInfoFlags infoFlags = 0;
                    OSStatus encSt = VTCompressionSessionEncodeFrame(
                        cap->_vtSession,
                        cachedPb,
                        pts,
                        kCMTimeInvalid,
                        frameProps,
                        NULL,
                        &infoFlags
                    );
                    if (frameProps) CFRelease(frameProps);
                    if (encSt == noErr) {
                        sessionToFlush = (VTCompressionSessionRef)CFRetain(cap->_vtSession);
                    }
                }
                os_unfair_lock_unlock(&cap->_vtLock);
                if (sessionToFlush) {
                    VTCompressionSessionCompleteFrames(sessionToFlush, kCMTimeInvalid);
                    CFRelease(sessionToFlush);
                }
            }
            CVPixelBufferRelease(cachedPb);
        });
    } else if (cachedPb) {
        CVPixelBufferRelease(cachedPb);
    }
}

void kuku_macos_capture_wake(uint32_t wake_fps) {
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    if (wake_fps < 15) wake_fps = 15;
    if (wake_fps > 144) wake_fps = 144;
    SCStream *activeStream = nil;
    uint32_t curW = 0;
    uint32_t curH = 0;
    os_unfair_lock_lock(&cap->_lock);
    cap->_idleSettleLeft = 2;
    if (cap->_active && cap->_stream != nil && cap->_targetFps < wake_fps) {
        cap->_targetFps = wake_fps;
        activeStream = cap->_stream;
        if (cap->_srcDisplayW > 0 && cap->_srcDisplayH > 0) {
            kuku_compute_scstream_dims(cap->_srcDisplayW, cap->_srcDisplayH, cap->_maxShortEdge, &curW, &curH);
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
        SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
        cfg.width = curW;
        cfg.height = curH;
        cfg.pixelFormat = kCVPixelFormatType_32BGRA;
        cfg.colorSpaceName = kCGColorSpaceSRGB;
        cfg.showsCursor = NO;
        cfg.capturesAudio = YES;
        cfg.sampleRate = 48000;
        cfg.channelCount = 2;
        cfg.excludesCurrentProcessAudio = YES;
        cfg.queueDepth = 5;
        cfg.minimumFrameInterval = CMTimeMake(1, (int32_t)wake_fps);
        [activeStream updateConfiguration:cfg completionHandler:^(NSError * _Nullable err) { (void)err; }];
    }
}

int kuku_macos_capture_take_audio_pcm24k(
    uint32_t after_seq,
    uint32_t *out_seq,
    int16_t *out_pcm960
) {
    if (!out_seq || !out_pcm960) return 0;
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_audioLock);
    if (cap->_audioCount == 0) {
        os_unfair_lock_unlock(&cap->_audioLock);
        return 0;
    }
    size_t chosenOffset = cap->_audioCount;
    if (after_seq == 0) {
        chosenOffset = cap->_audioCount - 1;
    } else {
        for (size_t i = 0; i < cap->_audioCount; i++) {
            size_t idx = (cap->_audioHead + i) % KUKU_AUDIO_PCM_RING_CAP;
            if ((int32_t)(cap->_audioRingSeq[idx] - after_seq) > 0) {
                chosenOffset = i;
                break;
            }
        }
    }
    if (chosenOffset >= cap->_audioCount) {
        os_unfair_lock_unlock(&cap->_audioLock);
        return 0;
    }
    size_t slotIdx = (cap->_audioHead + chosenOffset) % KUKU_AUDIO_PCM_RING_CAP;
    *out_seq = cap->_audioRingSeq[slotIdx];
    memcpy(out_pcm960, cap->_audioRing[slotIdx], sizeof(int16_t) * KUKU_AUDIO_PCM_LEN);
    os_unfair_lock_unlock(&cap->_audioLock);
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
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_lock);
    if (cap->_h264Count == 0) {
        if (after_seq == 0) {
            cap->_forceKeyframe = YES;
        }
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
                cap->_forceKeyframe = YES;
                os_unfair_lock_unlock(&cap->_lock);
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
    return kuku_macos_capture_take_video(after_seq, out_w, out_h, out_seq, out_is_key, &is_hevc, out_ptr, out_len);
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

static void kuku_macos_refresh_stream_filter_for_blackout(void) {
    if (!kuku_macos_preflight_screen_capture()) {
        return;
    }
    KukuMacCaptureOutput *cap = kuku_get_capture_singleton();
    os_unfair_lock_lock(&cap->_lock);
    SCStream *activeStream = cap->_stream;
    uint32_t activeDisplayId = cap->_displayId;
    BOOL isActive = cap->_active && activeStream != nil;
    os_unfair_lock_unlock(&cap->_lock);
    if (!isActive || !activeStream) {
        return;
    }

    [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                               onScreenWindowsOnly:NO
                                                 completionHandler:^(SCShareableContent * _Nullable content, NSError * _Nullable error) {
        if (error || !content || content.displays.count == 0) {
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
            return;
        }
        NSArray<SCWindow *> *excludedWins = kuku_macos_excluded_scwindows(content);
        SCContentFilter *newFilter = [[SCContentFilter alloc] initWithDisplay:target excludingWindows:excludedWins];
        [activeStream updateContentFilter:newFilter completionHandler:^(NSError * _Nullable updErr) {
            (void)updErr;
            os_unfair_lock_lock(&cap->_lock);
            cap->_forceKeyframe = YES;
            cap->_idleSettleLeft = 2;
            os_unfair_lock_unlock(&cap->_lock);
        }];
    }];
}

void kuku_macos_set_privacy_blackout(int enabled);

static void kuku_macos_apply_blackout_on_main(BOOL enable) {
    @autoreleasepool {
        os_unfair_lock_lock(&gBlackoutLock);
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
        gBlackoutGlobalMonitor = nil;
        gBlackoutLocalMonitor = nil;
        os_unfair_lock_unlock(&gBlackoutLock);

        if (oldGlobalMon) {
            [NSEvent removeMonitor:oldGlobalMon];
        }
        if (oldLocalMon) {
            [NSEvent removeMonitor:oldLocalMon];
        }
        for (NSWindow *w in existing) {
            [w orderOut:nil];
            [w close];
        }

        if (!enable) {
            kuku_macos_refresh_stream_filter_for_blackout();
            return;
        }

        NSArray<NSScreen *> *screens = [NSScreen screens];
        NSMutableArray<NSWindow *> *created = [NSMutableArray arrayWithCapacity:screens.count];
        NSMutableSet<NSNumber *> *createdIds = [NSMutableSet setWithCapacity:screens.count];

        for (NSScreen *scr in screens) {
            NSRect frame = scr.frame;
            NSWindow *win = [[NSWindow alloc] initWithContentRect:frame
                                                        styleMask:NSWindowStyleMaskBorderless
                                                          backing:NSBackingStoreBuffered
                                                            defer:NO
                                                           screen:scr];
            win.releasedWhenClosed = NO;
            win.title = @"KuKuPrivacyCurtain";
            win.backgroundColor = [NSColor blackColor];
            win.opaque = YES;
            win.hasShadow = NO;
            win.ignoresMouseEvents = YES;
            win.sharingType = NSWindowSharingNone;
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
            [hint sizeToFit];
            CGFloat hx = (frame.size.width - hint.frame.size.width) * 0.5;
            if (hx < 16.0) hx = 16.0;
            hint.frame = NSMakeRect(hx, 36.0, hint.frame.size.width, hint.frame.size.height);
            [root addSubview:hint];

            win.contentView = root;
            [win setFrame:frame display:YES];
            [win orderFrontRegardless];

            NSInteger num = win.windowNumber;
            if (num > 0) {
                [createdIds addObject:@((uint32_t)num)];
            }
            [created addObject:win];
        }

        NSEventModifierFlags reqMods = (NSEventModifierFlagControl | NSEventModifierFlagOption | NSEventModifierFlagCommand);
        id gMon = [NSEvent addGlobalMonitorForEventsMatchingMask:NSEventMaskKeyDown handler:^(NSEvent * _Nonnull ev) {
            if (((ev.modifierFlags & reqMods) == reqMods) && ev.keyCode == 11) {
                kuku_macos_set_privacy_blackout(0);
            }
        }];
        id lMon = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown handler:^NSEvent * _Nullable(NSEvent * _Nonnull ev) {
            if (((ev.modifierFlags & reqMods) == reqMods) && ev.keyCode == 11) {
                kuku_macos_set_privacy_blackout(0);
                return nil;
            }
            return ev;
        }];

        os_unfair_lock_lock(&gBlackoutLock);
        [gBlackoutWindows setArray:created];
        [gBlackoutWindowIds setSet:createdIds];
        gBlackoutGlobalMonitor = gMon;
        gBlackoutLocalMonitor = lMon;
        os_unfair_lock_unlock(&gBlackoutLock);

        kuku_macos_refresh_stream_filter_for_blackout();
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
            uint32_t maxW = useHiDpi ? (w * 2 > 3840 ? w * 2 : 3840) : (w > 3840 ? w : 3840);
            uint32_t maxH = useHiDpi ? (h * 2 > 2160 ? h * 2 : 2160) : (h > 2160 ? h : 2160);
            if ([desc respondsToSelector:@selector(setMaxPixelsWide:)]) [desc setMaxPixelsWide:maxW];
            if ([desc respondsToSelector:@selector(setMaxPixelsHigh:)]) [desc setMaxPixelsHigh:maxH];
            if ([desc respondsToSelector:@selector(setSizeInMillimeters:)]) {
                [desc setSizeInMillimeters:CGSizeMake(600.0, 338.0)];
            }
            if ([desc respondsToSelector:@selector(setVendorID:)]) [desc setVendorID:0x4B55];
            if ([desc respondsToSelector:@selector(setProductID:)]) [desc setProductID:(0x5600 + serial)];
            if ([desc respondsToSelector:@selector(setSerialNum:)]) [desc setSerialNum:serial];
            if ([desc respondsToSelector:@selector(setQueue:)]) [desc setQueue:kuku_virtual_display_queue()];

            NSMutableArray *modes = [NSMutableArray arrayWithCapacity:6];
            id primaryMode = [[modeCls alloc] initWithWidth:w height:h refreshRate:hz];
            if (primaryMode) [modes addObject:primaryMode];
            if (useHiDpi) {
                id retinaMode = [[modeCls alloc] initWithWidth:(w * 2) height:(h * 2) refreshRate:hz];
                if (retinaMode) [modes addObject:retinaMode];
            }
            const uint32_t extraRes[3][2] = { {1920, 1080}, {2560, 1440}, {3840, 2160} };
            for (size_t i = 0; i < 3; i++) {
                uint32_t ew = extraRes[i][0];
                uint32_t eh = extraRes[i][1];
                if ((ew != w || eh != h) && ew <= maxW && eh <= maxH) {
                    id m = [[modeCls alloc] initWithWidth:ew height:eh refreshRate:60.0];
                    if (m) [modes addObject:m];
                }
            }

            id settings = [[settingsCls alloc] init];
            if ([settings respondsToSelector:@selector(setHiDPI:)]) {
                [settings setHiDPI:(useHiDpi ? 1 : 0)];
            }
            if ([settings respondsToSelector:@selector(setModes:)]) {
                [settings setModes:modes];
            }

            id vdisp = [[dispCls alloc] initWithDescriptor:desc];
            if (!vdisp) return;
            if ([vdisp respondsToSelector:@selector(applySettings:)]) {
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

    // Wait up to 350ms for WindowServer to activate the new CGDirectDisplayID in CGGetActiveDisplayList
    for (int i = 0; i < 14; i++) {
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
