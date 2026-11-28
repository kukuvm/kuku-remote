#import <AVFoundation/AVFoundation.h>
#import <CoreGraphics/CoreGraphics.h>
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
    dispatch_async(dispatch_get_main_queue(), ^{
        rec.microphoneEnabled = NO;
        [rec startCaptureWithHandler:^(CMSampleBufferRef _Nonnull sampleBuffer, RPSampleBufferType bufferType, NSError * _Nullable error) {
            if (error || bufferType != RPSampleBufferTypeVideo || !sampleBuffer) {
                return;
            }
            CVImageBufferRef img = CMSampleBufferGetImageBuffer(sampleBuffer);
            if (!img) return;
            CVPixelBufferLockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
            OSType fmt = CVPixelBufferGetPixelFormatType(img);
            size_t w = CVPixelBufferGetWidth(img);
            size_t h = CVPixelBufferGetHeight(img);
            if (fmt == kCVPixelFormatType_32BGRA && w > 0 && h > 0) {
                size_t bpr = CVPixelBufferGetBytesPerRow(img);
                const uint8_t *base = (const uint8_t *)CVPixelBufferGetBaseAddress(img);
                if (base) {
                    size_t needed = w * h * 4;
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
            }
            CVPixelBufferUnlockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
        } completionHandler:^(NSError * _Nullable error) {
            if (!error) {
                gIosCapturing = 1;
                started = 1;
            }
            dispatch_semaphore_signal(sem);
        }];
    });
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
