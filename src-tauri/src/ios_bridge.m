#import <AVFoundation/AVFoundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreImage/CoreImage.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <LocalAuthentication/LocalAuthentication.h>
#import <ReplayKit/ReplayKit.h>
#import <UIKit/UIKit.h>
#include <os/lock.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

static os_unfair_lock gIosLock = OS_UNFAIR_LOCK_INIT;
static uint8_t *gIosRgbaBuf = NULL;
static size_t gIosRgbaCap = 0;
static uint32_t gIosWidth = 0;
static uint32_t gIosHeight = 0;
static uint32_t gIosSeq = 0;
static volatile int gIosCapturing = 0;

static void run_on_main_sync(dispatch_block_t block) {
    if ([NSThread isMainThread]) {
        block();
    } else {
        dispatch_sync(dispatch_get_main_queue(), block);
    }
}

static inline uint8_t clamp_u8_i32(int32_t v) {
    return (uint8_t)(v < 0 ? 0 : (v > 255 ? 255 : v));
}

int kuku_ios_is_screen_capture_available(void) {
    RPScreenRecorder *rec = [RPScreenRecorder sharedRecorder];
    return (rec != nil && rec.isAvailable) ? 1 : 0;
}

int kuku_ios_is_capturing(void) {
    RPScreenRecorder *rec = [RPScreenRecorder sharedRecorder];
    return (gIosCapturing != 0 || (rec != nil && rec.isRecording)) ? 1 : 0;
}

uint32_t kuku_ios_latest_capture_seq(void) {
    os_unfair_lock_lock(&gIosLock);
    uint32_t s = gIosSeq;
    os_unfair_lock_unlock(&gIosLock);
    return s;
}

static void kuku_ios_ingest_pixel_buffer(CVImageBufferRef img) {
    if (!img) return;
    CVPixelBufferLockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
    OSType fmt = CVPixelBufferGetPixelFormatType(img);
    size_t w = CVPixelBufferGetWidth(img);
    size_t h = CVPixelBufferGetHeight(img);
    if (w == 0 || h == 0) {
        CVPixelBufferUnlockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
        return;
    }

    size_t needed = w * h * 4;
    if (fmt == kCVPixelFormatType_32BGRA) {
        size_t bpr = CVPixelBufferGetBytesPerRow(img);
        const uint8_t *base = (const uint8_t *)CVPixelBufferGetBaseAddress(img);
        if (base) {
            os_unfair_lock_lock(&gIosLock);
            if (gIosRgbaCap < needed) {
                uint8_t *nb = (uint8_t *)realloc(gIosRgbaBuf, needed);
                if (nb) {
                    gIosRgbaBuf = nb;
                    gIosRgbaCap = needed;
                }
            }
            if (gIosRgbaBuf && gIosRgbaCap >= needed) {
                for (size_t y = 0; y < h; y++) {
                    const uint32_t *srcRow = (const uint32_t *)(base + y * bpr);
                    uint32_t *dstRow = (uint32_t *)(gIosRgbaBuf + y * w * 4);
                    for (size_t x = 0; x < w; x++) {
                        uint32_t px = srcRow[x];
                        dstRow[x] = ((px & 0x000000FFu) << 16)
                            | (px & 0x0000FF00u)
                            | ((px >> 16) & 0x000000FFu)
                            | 0xFF000000u;
                    }
                }
                gIosWidth = (uint32_t)w;
                gIosHeight = (uint32_t)h;
                gIosSeq += 1;
                if (gIosSeq == 0) gIosSeq = 1;
            }
            os_unfair_lock_unlock(&gIosLock);
        }
    } else if (
        fmt == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange ||
        fmt == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
    ) {
        // Real iPhone/iPad ReplayKit delivers NV12 ('420f' or '420v') bi-planar buffers.
        const uint8_t *yPlane = (const uint8_t *)CVPixelBufferGetBaseAddressOfPlane(img, 0);
        const uint8_t *uvPlane = (const uint8_t *)CVPixelBufferGetBaseAddressOfPlane(img, 1);
        size_t yStride = CVPixelBufferGetBytesPerRowOfPlane(img, 0);
        size_t uvStride = CVPixelBufferGetBytesPerRowOfPlane(img, 1);
        int fullRange = (fmt == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange) ? 1 : 0;
        if (yPlane && uvPlane) {
            os_unfair_lock_lock(&gIosLock);
            if (gIosRgbaCap < needed) {
                uint8_t *nb = (uint8_t *)realloc(gIosRgbaBuf, needed);
                if (nb) {
                    gIosRgbaBuf = nb;
                    gIosRgbaCap = needed;
                }
            }
            if (gIosRgbaBuf && gIosRgbaCap >= needed) {
                for (size_t y = 0; y < h; y++) {
                    const uint8_t *yRow = yPlane + y * yStride;
                    const uint8_t *uvRow = uvPlane + (y >> 1) * uvStride;
                    uint8_t *dstRow = gIosRgbaBuf + y * w * 4;
                    for (size_t x = 0; x < w; x++) {
                        int32_t yy = (int32_t)yRow[x];
                        size_t uvIdx = (x & ~(size_t)1);
                        int32_t cb = (int32_t)uvRow[uvIdx] - 128;
                        int32_t cr = (int32_t)uvRow[uvIdx + 1] - 128;
                        int32_t c = fullRange ? (yy * 256) : ((yy - 16) * 298);
                        int32_t r = (c + 409 * cr + 128) >> 8;
                        int32_t g = (c - 100 * cb - 208 * cr + 128) >> 8;
                        int32_t b = (c + 516 * cb + 128) >> 8;
                        dstRow[x * 4 + 0] = clamp_u8_i32(r);
                        dstRow[x * 4 + 1] = clamp_u8_i32(g);
                        dstRow[x * 4 + 2] = clamp_u8_i32(b);
                        dstRow[x * 4 + 3] = 255;
                    }
                }
                gIosWidth = (uint32_t)w;
                gIosHeight = (uint32_t)h;
                gIosSeq += 1;
                if (gIosSeq == 0) gIosSeq = 1;
            }
            os_unfair_lock_unlock(&gIosLock);
        }
    }
    CVPixelBufferUnlockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
}

int kuku_ios_start_screen_capture(void) {
    if (kuku_ios_is_capturing()) {
        return 1;
    }
    RPScreenRecorder *rec = [RPScreenRecorder sharedRecorder];
    if (!rec || !rec.isAvailable) {
        return 0;
    }
    __block int started = 0;
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    dispatch_block_t launchBlock = ^{
        rec.microphoneEnabled = NO;
        [rec startCaptureWithHandler:^(CMSampleBufferRef _Nonnull sampleBuffer, RPSampleBufferType bufferType, NSError * _Nullable error) {
            if (error || bufferType != RPSampleBufferTypeVideo || !sampleBuffer) {
                return;
            }
            CVImageBufferRef img = CMSampleBufferGetImageBuffer(sampleBuffer);
            kuku_ios_ingest_pixel_buffer(img);
        } completionHandler:^(NSError * _Nullable error) {
            if (!error) {
                gIosCapturing = 1;
                started = 1;
            }
            dispatch_semaphore_signal(sem);
        }];
    };
    if ([NSThread isMainThread]) {
        launchBlock();
        return 1;
    }
    dispatch_async(dispatch_get_main_queue(), launchBlock);
    dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)15000 * NSEC_PER_MSEC));
    return started;
}

void kuku_ios_stop_screen_capture(void) {
    gIosCapturing = 0;
    RPScreenRecorder *rec = [RPScreenRecorder sharedRecorder];
    if (rec && rec.isRecording) {
        dispatch_async(dispatch_get_main_queue(), ^{
            [rec stopCaptureWithHandler:^(NSError * _Nullable error) { (void)error; }];
        });
    }
}

int kuku_ios_take_rgba_frame(
    uint32_t after_seq,
    uint32_t *out_w,
    uint32_t *out_h,
    uint32_t *out_seq,
    uint8_t **out_ptr,
    size_t *out_len
) {
    os_unfair_lock_lock(&gIosLock);
    if (!gIosRgbaBuf || gIosSeq == 0 || gIosSeq <= after_seq || gIosWidth == 0 || gIosHeight == 0) {
        os_unfair_lock_unlock(&gIosLock);
        return 0;
    }
    size_t len = (size_t)gIosWidth * (size_t)gIosHeight * 4;
    uint8_t *copy = (uint8_t *)malloc(len);
    if (!copy) {
        os_unfair_lock_unlock(&gIosLock);
        return 0;
    }
    memcpy(copy, gIosRgbaBuf, len);
    *out_w = gIosWidth;
    *out_h = gIosHeight;
    *out_seq = gIosSeq;
    *out_ptr = copy;
    *out_len = len;
    os_unfair_lock_unlock(&gIosLock);
    return 1;
}

void kuku_ios_free_buf(uint8_t *ptr) {
    if (ptr) free(ptr);
}

void kuku_ios_free_str(char *ptr) {
    if (ptr) free(ptr);
}

void kuku_ios_configure_audio_session(void) {
    @autoreleasepool {
        AVAudioSession *session = [AVAudioSession sharedInstance];
        NSError *err = nil;
        [session setCategory:AVAudioSessionCategoryPlayback
                 withOptions:AVAudioSessionCategoryOptionMixWithOthers
                       error:&err];
        [session setActive:YES error:&err];
    }
}

char *kuku_ios_get_device_name(void) {
    __block char *out = NULL;
    run_on_main_sync(^{
        @autoreleasepool {
            UIDevice *dev = [UIDevice currentDevice];
            NSString *name = dev.name;
            NSString *model = dev.model ?: @"iPhone";
            NSString *sysName = dev.systemName ?: @"iOS";
            NSString *sysVer = dev.systemVersion ?: @"";
            NSString *label = nil;
            if (name && name.length > 0 && ![name isEqualToString:@"iPhone"] && ![name isEqualToString:@"iPad"]) {
                label = sysVer.length > 0
                    ? [NSString stringWithFormat:@"%@ (%@ %@)", name, sysName, sysVer]
                    : name;
            } else {
                label = sysVer.length > 0
                    ? [NSString stringWithFormat:@"%@ (%@ %@)", model, sysName, sysVer]
                    : model;
            }
            const char *utf8 = [label UTF8String];
            if (utf8) {
                out = strdup(utf8);
            }
        }
    });
    return out;
}

char *kuku_ios_get_clipboard(void) {
    __block char *out = NULL;
    run_on_main_sync(^{
        @autoreleasepool {
            NSString *str = [UIPasteboard generalPasteboard].string;
            if (str && str.length > 0) {
                const char *utf8 = [str UTF8String];
                if (utf8) {
                    out = strdup(utf8);
                }
            }
        }
    });
    return out;
}

int kuku_ios_set_clipboard(const char *utf8) {
    if (!utf8) return 0;
    NSString *str = [NSString stringWithUTF8String:utf8];
    if (!str) return 0;
    run_on_main_sync(^{
        @autoreleasepool {
            [UIPasteboard generalPasteboard].string = str;
        }
    });
    return 1;
}

int kuku_ios_open_external_url(const char *url_utf8) {
    if (!url_utf8) return 0;
    NSString *raw = [NSString stringWithUTF8String:url_utf8];
    if (!raw || raw.length == 0) return 0;
    NSURL *url = [NSURL URLWithString:raw];
    if (!url) return 0;
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            UIApplication *app = [UIApplication sharedApplication];
            [app openURL:url options:@{} completionHandler:nil];
        }
    });
    return 1;
}

void kuku_ios_set_keep_screen_awake(int enabled) {
    BOOL disableIdle = (enabled != 0) ? YES : NO;
    dispatch_async(dispatch_get_main_queue(), ^{
        [UIApplication sharedApplication].idleTimerDisabled = disableIdle;
    });
}

void kuku_ios_haptic_tap(int style) {
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            UIImpactFeedbackStyle s = UIImpactFeedbackStyleLight;
            if (style == 1) {
                s = UIImpactFeedbackStyleMedium;
            } else if (style >= 2) {
                s = UIImpactFeedbackStyleRigid;
            }
            UIImpactFeedbackGenerator *gen = [[UIImpactFeedbackGenerator alloc] initWithStyle:s];
            [gen prepare];
            [gen impactOccurred];
        }
    });
}

char *kuku_ios_decode_qr_rgba(const uint8_t *rgba, uint32_t width, uint32_t height) {
    if (!rgba || width == 0 || height == 0 || width > 4096 || height > 4096) {
        return NULL;
    }
    @autoreleasepool {
        size_t bytesLen = (size_t)width * (size_t)height * 4;
        NSData *data = [NSData dataWithBytes:rgba length:bytesLen];
        CGColorSpaceRef cs = CGColorSpaceCreateDeviceRGB();
        if (!cs) return NULL;
        CIImage *ci = [CIImage imageWithBitmapData:data
                                       bytesPerRow:(size_t)width * 4
                                              size:CGSizeMake((CGFloat)width, (CGFloat)height)
                                            format:kCIFormatRGBA8
                                        colorSpace:cs];
        CGColorSpaceRelease(cs);
        if (!ci) return NULL;

        static CIDetector *sDetector = nil;
        static dispatch_once_t onceToken;
        dispatch_once(&onceToken, ^{
            sDetector = [CIDetector detectorOfType:CIDetectorTypeQRCode
                                           context:nil
                                           options:@{CIDetectorAccuracy: CIDetectorAccuracyHigh}];
        });
        if (!sDetector) return NULL;

        NSArray<CIFeature *> *features = [sDetector featuresInImage:ci];
        for (CIFeature *feat in features) {
            if ([feat isKindOfClass:[CIQRCodeFeature class]]) {
                NSString *msg = ((CIQRCodeFeature *)feat).messageString;
                if (msg && msg.length > 0) {
                    const char *utf8 = [msg UTF8String];
                    if (utf8) {
                        return strdup(utf8);
                    }
                }
            }
        }
    }
    return NULL;
}

int kuku_ios_biometric_available(void) {
    LAContext *ctx = [[LAContext alloc] init];
    NSError *err = nil;
    return [ctx canEvaluatePolicy:LAPolicyDeviceOwnerAuthenticationWithBiometrics error:&err] ? 1 : 0;
}

int kuku_ios_authenticate_biometric(const char *reason_utf8) {
    LAContext *ctx = [[LAContext alloc] init];
    NSError *err = nil;
    if (![ctx canEvaluatePolicy:LAPolicyDeviceOwnerAuthenticationWithBiometrics error:&err]) {
        return 0;
    }
    NSString *reason = reason_utf8
        ? [NSString stringWithUTF8String:reason_utf8]
        : @"验证面容 ID 或触控 ID 以解锁 KuKu 远程";
    if (!reason || reason.length == 0) {
        reason = @"验证面容 ID 或触控 ID 以解锁 KuKu 远程";
    }
    __block int ok = 0;
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    [ctx evaluatePolicy:LAPolicyDeviceOwnerAuthenticationWithBiometrics
        localizedReason:reason
                  reply:^(BOOL success, NSError * _Nullable error) {
        (void)error;
        ok = success ? 1 : 0;
        dispatch_semaphore_signal(sem);
    }];
    dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)30000 * NSEC_PER_MSEC));
    return ok;
}

int kuku_ios_ensure_camera_permission(void) {
    AVAuthorizationStatus st = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo];
    if (st == AVAuthorizationStatusAuthorized) {
        return 1;
    }
    if (st == AVAuthorizationStatusNotDetermined) {
        __block int granted = 0;
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo completionHandler:^(BOOL ok) {
            granted = ok ? 1 : 0;
            dispatch_semaphore_signal(sem);
        }];
        dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)15000 * NSEC_PER_MSEC));
        return granted;
    }
    return 0;
}
