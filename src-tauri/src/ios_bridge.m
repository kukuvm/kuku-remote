#import <AVFoundation/AVFoundation.h>
#import <CoreFoundation/CoreFoundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreImage/CoreImage.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <LocalAuthentication/LocalAuthentication.h>
#import <ReplayKit/ReplayKit.h>
#import <UIKit/UIKit.h>
#include <fcntl.h>
#include <os/lock.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#include "../../plugins/tauri-plugin-kuku-ios/CSources/include/kuku_ios_ring.h"

/*
 * Commercial-grade iOS native bridge (`ios_bridge.m`) for `KuKu Remote` (`docs/08` §2.2, §4.3):
 * - Lock-free Shared App Group IPC (`group.com.kukuvm.remote`) with `KukuReplayKitBroadcastHandler`
 *   Broadcast Upload Extension + automatic in-app `RPScreenRecorder` fallback.
 * - Deterministic `> 3,000 ms` stale-heartbeat cutoff so Jetsam kills or Control Center stops
 *   transition `kuku_ios_is_capturing()` to `0` truthfully instead of hanging in "Sharing".
 * - `< 1 ms` cached `SPS/PPS(/VPS) + IDR` Annex-B delivery + `< 25 ms` Darwin-notified forced IDR
 *   re-encode when a controller reconnects while the iPhone/iPad screen is static.
 * - iOS 16+ `UIPasteboard.changeCount` + `hasStrings` + foreground gating so background/idle polls
 *   never trigger spurious system `"Allow Paste"` permission banners.
 * - Deadlock-free main-thread execution (`dispatch_async` + bounded semaphore waits; zero
 *   unbounded `dispatch_sync(main_queue)`) for `idleTimerDisabled`, pre-prepared Taptic Engine
 *   `UIImpactFeedbackGenerator`s, and `LAContext` FaceID/TouchID authentication.
 */

#define KUKU_IOS_INAPP_MAX_LONG_EDGE 1920u

static os_unfair_lock gIosCaptureLock = OS_UNFAIR_LOCK_INIT;
static uint8_t *gIosRgbaBuf = NULL;
static size_t gIosRgbaCap = 0;
static uint32_t gIosWidth = 0;
static uint32_t gIosHeight = 0;
static uint32_t gIosSeq = 0;
static uint32_t gInAppCapturing = 0;
static uint64_t gInAppHeartbeatMs = 0;
static dispatch_source_t gInAppHeartbeatTimer = nil;

static os_unfair_lock gIosRingMapLock = OS_UNFAIR_LOCK_INIT;
static KukuRpSharedRegion *gSharedRingPtr = NULL;
static size_t gSharedRingLen = 0;
static uint64_t gLastRingOpenAttemptMs = 0;

static os_unfair_lock gIosClipboardLock = OS_UNFAIR_LOCK_INIT;
static NSInteger gLastPasteboardChangeCount = -1;
static char *gCachedClipboardUtf8 = NULL;

static int gDesiredKeepScreenAwake = 0;

// MARK: - Deadlock-Free Main Thread Execution Helpers

static void kuku_run_on_main_async(dispatch_block_t block) {
    if (!block) return;
    if ([NSThread isMainThread]) {
        @autoreleasepool {
            block();
        }
    } else {
        dispatch_async(dispatch_get_main_queue(), ^{
            @autoreleasepool {
                block();
            }
        });
    }
}

static BOOL kuku_run_on_main_bounded(uint64_t timeout_ms, dispatch_block_t block) {
    if (!block) return NO;
    if ([NSThread isMainThread]) {
        @autoreleasepool {
            block();
        }
        return YES;
    }
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            block();
        }
        dispatch_semaphore_signal(done);
    });
    dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)timeout_ms * (int64_t)NSEC_PER_MSEC);
    return dispatch_semaphore_wait(done, deadline) == 0 ? YES : NO;
}

static void kuku_post_darwin_notification(CFStringRef name) {
    if (!name) return;
    CFNotificationCenterRef center = CFNotificationCenterGetDarwinNotifyCenter();
    if (center) {
        CFNotificationCenterPostNotification(center, name, NULL, NULL, TRUE);
    }
}

// MARK: - Shared App Group Ring Mapping (`group.com.kukuvm.remote`)

static KukuRpSharedRegion *kuku_ios_shared_ring(void) {
    os_unfair_lock_lock(&gIosRingMapLock);
    if (gSharedRingPtr != NULL) {
        KukuRpSharedRegion *existing = gSharedRingPtr;
        os_unfair_lock_unlock(&gIosRingMapLock);
        return existing;
    }

    uint64_t now_ms = kuku_rp_monotonic_ms();
    if (gLastRingOpenAttemptMs != 0ULL && now_ms < gLastRingOpenAttemptMs + 2000ULL) {
        os_unfair_lock_unlock(&gIosRingMapLock);
        return NULL;
    }
    gLastRingOpenAttemptMs = now_ms;
    os_unfair_lock_unlock(&gIosRingMapLock);

    KukuRpSharedRegion *mapped = NULL;
    size_t region_len = sizeof(KukuRpSharedRegion);

    @autoreleasepool {
        NSURL *groupUrl = [[NSFileManager defaultManager]
            containerURLForSecurityApplicationGroupIdentifier:@KUKU_RP_APP_GROUP_ID];
        if (groupUrl) {
            NSURL *cachesDir = [groupUrl URLByAppendingPathComponent:@"Library/Caches" isDirectory:YES];
            [[NSFileManager defaultManager] createDirectoryAtURL:cachesDir
                                     withIntermediateDirectories:YES
                                                      attributes:nil
                                                           error:nil];
            NSURL *ringUrl = [groupUrl URLByAppendingPathComponent:@KUKU_RP_RING_REL_PATH isDirectory:NO];
            const char *path = [ringUrl fileSystemRepresentation];
            if (path) {
                int fd = open(path, O_RDWR | O_CREAT, (mode_t)0600);
                if (fd >= 0) {
                    struct stat st;
                    BOOL sizeOk = NO;
                    if (fstat(fd, &st) == 0 && (size_t)st.st_size >= region_len) {
                        sizeOk = YES;
                    } else if (ftruncate(fd, (off_t)region_len) == 0) {
                        sizeOk = YES;
                    }
                    if (sizeOk) {
                        void *raw = mmap(NULL, region_len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
                        if (raw != MAP_FAILED && raw != NULL) {
                            mapped = (KukuRpSharedRegion *)raw;
                            kuku_rp_region_init(mapped);
                        }
                    }
                    close(fd);
                }
            }
        }
    }

    if (!mapped) {
        return NULL;
    }

    os_unfair_lock_lock(&gIosRingMapLock);
    if (gSharedRingPtr == NULL) {
        gSharedRingPtr = mapped;
        gSharedRingLen = region_len;
    } else {
        munmap((void *)mapped, region_len);
        mapped = gSharedRingPtr;
    }
    os_unfair_lock_unlock(&gIosRingMapLock);
    return mapped;
}

void kuku_ios_release_shared_ring(void) {
    os_unfair_lock_lock(&gIosRingMapLock);
    void *ptr = (void *)gSharedRingPtr;
    size_t len = gSharedRingLen;
    gSharedRingPtr = NULL;
    gSharedRingLen = 0;
    gLastRingOpenAttemptMs = 0;
    os_unfair_lock_unlock(&gIosRingMapLock);
    if (ptr && len > 0) {
        munmap(ptr, len);
    }
}

// MARK: - In-App `RPScreenRecorder` Delegate & Heartbeat Watchdog

static void kuku_ios_clear_inapp_capture_state(BOOL freeBuffer) {
    os_unfair_lock_lock(&gIosCaptureLock);
    __atomic_store_n(&gInAppCapturing, 0u, __ATOMIC_RELEASE);
    __atomic_store_n(&gInAppHeartbeatMs, 0ULL, __ATOMIC_RELEASE);
    if (gInAppHeartbeatTimer) {
        dispatch_source_cancel(gInAppHeartbeatTimer);
        gInAppHeartbeatTimer = nil;
    }
    if (freeBuffer && gIosRgbaBuf) {
        free(gIosRgbaBuf);
        gIosRgbaBuf = NULL;
        gIosRgbaCap = 0;
        gIosWidth = 0;
        gIosHeight = 0;
    }
    os_unfair_lock_unlock(&gIosCaptureLock);
}

@interface KukuIosRecorderDelegate : NSObject <RPScreenRecorderDelegate>
@end

@implementation KukuIosRecorderDelegate

- (void)screenRecorder:(RPScreenRecorder *)screenRecorder
    didStopRecordingWithPreviewViewController:(RPPreviewViewController *)previewViewController
                                        error:(NSError *)error {
    (void)screenRecorder;
    (void)previewViewController;
    (void)error;
    kuku_ios_clear_inapp_capture_state(NO);
}

- (void)screenRecorderDidChangeAvailability:(RPScreenRecorder *)screenRecorder {
    if (!screenRecorder || !screenRecorder.isAvailable) {
        kuku_ios_clear_inapp_capture_state(NO);
    }
}

@end

static KukuIosRecorderDelegate *kuku_ios_recorder_delegate(void) {
    static KukuIosRecorderDelegate *sDelegate = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        sDelegate = [[KukuIosRecorderDelegate alloc] init];
    });
    return sDelegate;
}

static void kuku_ios_start_inapp_heartbeat_timer(void) {
    static dispatch_queue_t sHbQueue = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        sHbQueue = dispatch_queue_create("com.kukuvm.remote.ios.inapp-hb", DISPATCH_QUEUE_SERIAL);
    });

    os_unfair_lock_lock(&gIosCaptureLock);
    if (gInAppHeartbeatTimer) {
        dispatch_source_cancel(gInAppHeartbeatTimer);
        gInAppHeartbeatTimer = nil;
    }
    dispatch_source_t timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, sHbQueue);
    if (timer) {
        dispatch_source_set_timer(
            timer,
            dispatch_time(DISPATCH_TIME_NOW, 500 * (int64_t)NSEC_PER_MSEC),
            500 * NSEC_PER_MSEC,
            50 * NSEC_PER_MSEC
        );
        dispatch_source_set_event_handler(timer, ^{
            if (__atomic_load_n(&gInAppCapturing, __ATOMIC_ACQUIRE) == 0u) {
                return;
            }
            dispatch_async(dispatch_get_main_queue(), ^{
                @autoreleasepool {
                    RPScreenRecorder *rec = [RPScreenRecorder sharedRecorder];
                    if (rec && rec.isRecording) {
                        __atomic_store_n(&gInAppHeartbeatMs, kuku_rp_monotonic_ms(), __ATOMIC_RELEASE);
                    } else if (__atomic_load_n(&gInAppCapturing, __ATOMIC_ACQUIRE) != 0u) {
                        kuku_ios_clear_inapp_capture_state(NO);
                    }
                }
            });
        });
        gInAppHeartbeatTimer = timer;
        dispatch_resume(timer);
    }
    os_unfair_lock_unlock(&gIosCaptureLock);
}

// MARK: - Capture & ReplayKit Shared Ring FFI

int kuku_ios_is_screen_capture_available(void) {
    __block int avail = 0;
    if (kuku_run_on_main_bounded(800, ^{
        RPScreenRecorder *rec = [RPScreenRecorder sharedRecorder];
        avail = (rec != nil && rec.isAvailable) ? 1 : 0;
    })) {
        return avail;
    }
    RPScreenRecorder *rec = [RPScreenRecorder sharedRecorder];
    return (rec != nil && rec.isAvailable) ? 1 : 0;
}

int kuku_ios_is_capturing(void) {
    uint64_t now_ms = kuku_rp_monotonic_ms();

    /* 1. Out-of-process ReplayKit Broadcast Upload Extension (`> 3,000 ms` stale-heartbeat check). */
    KukuRpSharedRegion *reg = kuku_ios_shared_ring();
    if (reg && kuku_rp_is_extension_alive(reg, now_ms)) {
        return 1;
    }

    /* 2. In-app `RPScreenRecorder` fallback (`> 3,000 ms` stale-heartbeat check). */
    if (__atomic_load_n(&gInAppCapturing, __ATOMIC_ACQUIRE) != 0u) {
        uint64_t hb = __atomic_load_n(&gInAppHeartbeatMs, __ATOMIC_ACQUIRE);
        if (hb != 0ULL && (now_ms <= hb || (now_ms - hb) <= KUKU_RP_STALE_HEARTBEAT_MS)) {
            return 1;
        }
        kuku_ios_clear_inapp_capture_state(NO);
    }
    return 0;
}

void kuku_ios_request_keyframe(void) {
    KukuRpSharedRegion *reg = kuku_ios_shared_ring();
    if (reg) {
        (void)kuku_rp_request_idr(reg);
        kuku_post_darwin_notification((__bridge CFStringRef)@KUKU_RP_DARWIN_NOTIFY_REQ_IDR);
    }
}

void kuku_ios_set_video_stream_hints(uint32_t bitrate_bps, uint32_t max_fps, int prefer_hevc) {
    KukuRpSharedRegion *reg = kuku_ios_shared_ring();
    if (!reg) return;
    kuku_rp_region_init(reg);
    __atomic_store_n(&reg->header.target_bitrate_bps, bitrate_bps, __ATOMIC_RELEASE);
    __atomic_store_n(&reg->header.target_max_fps, max_fps, __ATOMIC_RELEASE);
    __atomic_store_n(&reg->header.prefer_hevc, prefer_hevc ? 1u : 0u, __ATOMIC_RELEASE);
}

static RPSystemBroadcastPickerView *sActiveBroadcastPicker = nil;

void kuku_ios_present_broadcast_picker(const char *extension_bundle_id_utf8) {
    NSString *extId = nil;
    if (extension_bundle_id_utf8 && extension_bundle_id_utf8[0] != '\0') {
        extId = [NSString stringWithUTF8String:extension_bundle_id_utf8];
    }
    kuku_run_on_main_async(^{
        RPSystemBroadcastPickerView *picker =
            [[RPSystemBroadcastPickerView alloc] initWithFrame:CGRectMake(0, 0, 44, 44)];
        picker.showsMicrophoneButton = NO;
        if (extId && extId.length > 0) {
            picker.preferredExtension = extId;
        }
        // Retain `picker` across the async XPC presentation so ARC never deallocates the internal
        // broadcast picker controller before SpringBoard presents the ReplayKit sheet!
        sActiveBroadcastPicker = picker;
        for (UIView *sub in picker.subviews) {
            if ([sub isKindOfClass:[UIButton class]]) {
                UIButton *btn = (UIButton *)sub;
                UIControlEvents evs = btn.allControlEvents;
                if ((evs & UIControlEventTouchUpInside) != 0) {
                    [btn sendActionsForControlEvents:UIControlEventTouchUpInside];
                } else if ((evs & UIControlEventTouchDown) != 0) {
                    [btn sendActionsForControlEvents:UIControlEventTouchDown];
                } else {
                    [btn sendActionsForControlEvents:UIControlEventAllTouchEvents];
                }
                break;
            }
        }
    });
}

uint32_t kuku_ios_latest_video_seq(void) {
    uint64_t now_ms = kuku_rp_monotonic_ms();
    KukuRpSharedRegion *reg = kuku_ios_shared_ring();
    if (reg && kuku_rp_is_extension_alive(reg, now_ms)) {
        return kuku_rp_latest_video_seq(reg);
    }
    return 0u;
}

int kuku_ios_take_video_frame(
    uint32_t after_seq,
    uint32_t *out_w,
    uint32_t *out_h,
    uint32_t *out_seq,
    uint16_t *out_rotation_deg,
    uint8_t *out_is_keyframe,
    uint8_t *out_is_hevc,
    uint8_t **out_ptr,
    size_t *out_len
) {
    if (!out_w || !out_h || !out_seq || !out_ptr || !out_len) {
        return 0;
    }
    *out_ptr = NULL;
    *out_len = 0;

    uint64_t now_ms = kuku_rp_monotonic_ms();
    KukuRpSharedRegion *reg = kuku_ios_shared_ring();
    if (!reg || !kuku_rp_is_extension_alive(reg, now_ms)) {
        return 0;
    }

    KukuRpSlotMeta meta;
    uint8_t *bytes = NULL;
    int triggered_idr = 0;
    int got = kuku_rp_read_next_annexb(reg, after_seq, &meta, &bytes, &triggered_idr);
    if (triggered_idr) {
        kuku_post_darwin_notification((__bridge CFStringRef)@KUKU_RP_DARWIN_NOTIFY_REQ_IDR);
    }
    if (!got || !bytes || meta.payload_len == 0u) {
        if (bytes) free(bytes);
        return 0;
    }

    *out_w = meta.width;
    *out_h = meta.height;
    *out_seq = meta.seq;
    if (out_rotation_deg) *out_rotation_deg = (uint16_t)(meta.rotation_deg % 360u);
    if (out_is_keyframe) *out_is_keyframe = meta.is_keyframe ? 1u : 0u;
    if (out_is_hevc) *out_is_hevc = (meta.codec == KUKU_RP_CODEC_HEVC) ? 1u : 0u;
    *out_ptr = bytes;
    *out_len = (size_t)meta.payload_len;
    return 1;
}

uint32_t kuku_ios_latest_capture_seq(void) {
    uint64_t now_ms = kuku_rp_monotonic_ms();
    KukuRpSharedRegion *reg = kuku_ios_shared_ring();
    if (reg && kuku_rp_is_extension_alive(reg, now_ms)) {
        uint32_t pseq = kuku_rp_latest_preview_seq(reg);
        if (pseq > 0u) {
            return pseq;
        }
    }
    os_unfair_lock_lock(&gIosCaptureLock);
    uint32_t s = gIosSeq;
    os_unfair_lock_unlock(&gIosCaptureLock);
    return s;
}

static void kuku_ios_compute_bounded_dims(
    size_t src_w,
    size_t src_h,
    uint32_t *out_w,
    uint32_t *out_h
) {
    double w = (double)src_w;
    double h = (double)src_h;
    double long_edge = w > h ? w : h;
    if (long_edge > (double)KUKU_IOS_INAPP_MAX_LONG_EDGE) {
        double scale = (double)KUKU_IOS_INAPP_MAX_LONG_EDGE / long_edge;
        w *= scale;
        h *= scale;
    }
    uint32_t dw = ((uint32_t)(w + 0.5)) & ~1u;
    uint32_t dh = ((uint32_t)(h + 0.5)) & ~1u;
    if (dw < 16u) dw = 16u;
    if (dh < 16u) dh = 16u;
    *out_w = dw;
    *out_h = dh;
}

static uint32_t kuku_ios_extract_sample_orientation(CMSampleBufferRef sampleBuffer) {
    if (!sampleBuffer) {
        return 1u;
    }
    CFTypeRef raw = CMGetAttachment(sampleBuffer, (__bridge CFStringRef)RPVideoSampleOrientationKey, NULL);
    if (raw && CFGetTypeID(raw) == CFNumberGetTypeID()) {
        int32_t val = 1;
        if (CFNumberGetValue((CFNumberRef)raw, kCFNumberSInt32Type, &val) && val >= 1 && val <= 8) {
            return (uint32_t)val;
        }
    }
    return 1u;
}

static inline void kuku_ios_map_upright_to_source(
    uint32_t cg_orient,
    size_t ux,
    size_t uy,
    size_t src_w,
    size_t src_h,
    size_t *out_sx,
    size_t *out_sy
) {
    switch (cg_orient) {
        case 2u: // UpMirrored
            *out_sx = (src_w - 1u) - ux;
            *out_sy = uy;
            break;
        case 3u: // Down (180 deg)
            *out_sx = (src_w - 1u) - ux;
            *out_sy = (src_h - 1u) - uy;
            break;
        case 4u: // DownMirrored
            *out_sx = ux;
            *out_sy = (src_h - 1u) - uy;
            break;
        case 5u: // LeftMirrored
            *out_sx = uy;
            *out_sy = ux;
            break;
        case 6u: // Right (90 deg CW upright)
            *out_sx = uy;
            *out_sy = (src_h - 1u) - ux;
            break;
        case 7u: // RightMirrored
            *out_sx = (src_w - 1u) - uy;
            *out_sy = (src_h - 1u) - ux;
            break;
        case 8u: // Left (270 deg CW / 90 deg CCW upright)
            *out_sx = (src_w - 1u) - uy;
            *out_sy = ux;
            break;
        default: // 1u = Up
            *out_sx = ux;
            *out_sy = uy;
            break;
    }
}

static void kuku_ios_ingest_pixel_buffer(CVImageBufferRef img, uint32_t cg_orient) {
    if (!img) return;
    @autoreleasepool {
        if (CVPixelBufferLockBaseAddress(img, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
            return;
        }
        OSType fmt = CVPixelBufferGetPixelFormatType(img);
        size_t src_w = CVPixelBufferGetWidth(img);
        size_t src_h = CVPixelBufferGetHeight(img);
        if (src_w < 2 || src_h < 2) {
            CVPixelBufferUnlockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
            return;
        }

        __atomic_store_n(&gInAppHeartbeatMs, kuku_rp_monotonic_ms(), __ATOMIC_RELEASE);

        if (cg_orient < 1u || cg_orient > 8u) {
            cg_orient = 1u;
        }
        BOOL swaps_axes = (cg_orient >= 5u && cg_orient <= 8u);
        size_t upright_w = swaps_axes ? src_h : src_w;
        size_t upright_h = swaps_axes ? src_w : src_h;

        uint32_t dst_w = 0;
        uint32_t dst_h = 0;
        kuku_ios_compute_bounded_dims(upright_w, upright_h, &dst_w, &dst_h);
        size_t needed = (size_t)dst_w * (size_t)dst_h * 4u;

        uint32_t ux_map[KUKU_IOS_INAPP_MAX_LONG_EDGE];
        uint32_t uy_map[KUKU_IOS_INAPP_MAX_LONG_EDGE];
        for (uint32_t x = 0; x < dst_w; x++) {
            size_t ux = ((size_t)x * upright_w) / (size_t)dst_w;
            if (ux >= upright_w) ux = upright_w - 1u;
            ux_map[x] = (uint32_t)ux;
        }
        for (uint32_t y = 0; y < dst_h; y++) {
            size_t uy = ((size_t)y * upright_h) / (size_t)dst_h;
            if (uy >= upright_h) uy = upright_h - 1u;
            uy_map[y] = (uint32_t)uy;
        }

        if (fmt == kCVPixelFormatType_32BGRA) {
            size_t bpr = CVPixelBufferGetBytesPerRow(img);
            const uint8_t *base = (const uint8_t *)CVPixelBufferGetBaseAddress(img);
            if (base) {
                os_unfair_lock_lock(&gIosCaptureLock);
                if (gIosRgbaCap < needed) {
                    uint8_t *nb = (uint8_t *)realloc(gIosRgbaBuf, needed);
                    if (nb) {
                        gIosRgbaBuf = nb;
                        gIosRgbaCap = needed;
                    }
                }
                if (gIosRgbaBuf && gIosRgbaCap >= needed) {
                    if (cg_orient == 1u && (size_t)dst_w == src_w && (size_t)dst_h == src_h) {
                        for (uint32_t y = 0; y < dst_h; y++) {
                            const uint32_t *srcRow = (const uint32_t *)(base + (size_t)y * bpr);
                            uint32_t *dstRow = (uint32_t *)(gIosRgbaBuf + (size_t)y * dst_w * 4u);
                            for (uint32_t x = 0; x < dst_w; x++) {
                                uint32_t px = srcRow[x];
                                dstRow[x] = ((px & 0x000000FFu) << 16)
                                    | (px & 0x0000FF00u)
                                    | ((px >> 16) & 0x000000FFu)
                                    | 0xFF000000u;
                            }
                        }
                    } else {
                        for (uint32_t y = 0; y < dst_h; y++) {
                            size_t uy = (size_t)uy_map[y];
                            uint32_t *dstRow = (uint32_t *)(gIosRgbaBuf + (size_t)y * dst_w * 4u);
                            for (uint32_t x = 0; x < dst_w; x++) {
                                size_t sx = 0;
                                size_t sy = 0;
                                kuku_ios_map_upright_to_source(
                                    cg_orient, (size_t)ux_map[x], uy, src_w, src_h, &sx, &sy
                                );
                                const uint32_t *srcRow = (const uint32_t *)(base + sy * bpr);
                                uint32_t px = srcRow[sx];
                                dstRow[x] = ((px & 0x000000FFu) << 16)
                                    | (px & 0x0000FF00u)
                                    | ((px >> 16) & 0x000000FFu)
                                    | 0xFF000000u;
                            }
                        }
                    }
                    gIosWidth = dst_w;
                    gIosHeight = dst_h;
                    gIosSeq += 1u;
                    if (gIosSeq == 0u) gIosSeq = 1u;
                }
                os_unfair_lock_unlock(&gIosCaptureLock);
            }
        } else if (
            fmt == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange ||
            fmt == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        ) {
            const uint8_t *yPlane = (const uint8_t *)CVPixelBufferGetBaseAddressOfPlane(img, 0);
            const uint8_t *uvPlane = (const uint8_t *)CVPixelBufferGetBaseAddressOfPlane(img, 1);
            size_t yStride = CVPixelBufferGetBytesPerRowOfPlane(img, 0);
            size_t uvStride = CVPixelBufferGetBytesPerRowOfPlane(img, 1);
            int fullRange = (fmt == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange) ? 1 : 0;
            size_t maxUvRow = (src_h >= 2u) ? ((src_h / 2u) - 1u) : 0u;
            size_t maxUvCol = (src_w >= 2u) ? ((src_w & ~(size_t)1u) - 2u) : 0u;
            if (yPlane && uvPlane) {
                os_unfair_lock_lock(&gIosCaptureLock);
                if (gIosRgbaCap < needed) {
                    uint8_t *nb = (uint8_t *)realloc(gIosRgbaBuf, needed);
                    if (nb) {
                        gIosRgbaBuf = nb;
                        gIosRgbaCap = needed;
                    }
                }
                if (gIosRgbaBuf && gIosRgbaCap >= needed) {
                    for (uint32_t y = 0; y < dst_h; y++) {
                        size_t uy = (size_t)uy_map[y];
                        uint8_t *dstRow = gIosRgbaBuf + (size_t)y * dst_w * 4u;
                        for (uint32_t x = 0; x < dst_w; x++) {
                            size_t sx = 0;
                            size_t sy = 0;
                            kuku_ios_map_upright_to_source(
                                cg_orient, (size_t)ux_map[x], uy, src_w, src_h, &sx, &sy
                            );
                            size_t uvRowIdx = (sy >> 1) <= maxUvRow ? (sy >> 1) : maxUvRow;
                            size_t uvIdx = (sx & ~(size_t)1u) <= maxUvCol ? (sx & ~(size_t)1u) : maxUvCol;
                            int32_t yy = (int32_t)yPlane[sy * yStride + sx];
                            const uint8_t *uvRow = uvPlane + uvRowIdx * uvStride;
                            int32_t cb = (int32_t)uvRow[uvIdx] - 128;
                            int32_t cr = (int32_t)uvRow[uvIdx + 1u] - 128;
                            int32_t c = fullRange ? (yy * 256) : ((yy - 16) * 298);
                            int32_t r = (c + 409 * cr + 128) >> 8;
                            int32_t g = (c - 100 * cb - 208 * cr + 128) >> 8;
                            int32_t b = (c + 516 * cb + 128) >> 8;
                            dstRow[x * 4u + 0u] = kuku_rp_clamp_u8(r);
                            dstRow[x * 4u + 1u] = kuku_rp_clamp_u8(g);
                            dstRow[x * 4u + 2u] = kuku_rp_clamp_u8(b);
                            dstRow[x * 4u + 3u] = 255u;
                        }
                    }
                    gIosWidth = dst_w;
                    gIosHeight = dst_h;
                    gIosSeq += 1u;
                    if (gIosSeq == 0u) gIosSeq = 1u;
                }
                os_unfair_lock_unlock(&gIosCaptureLock);
            }
        }
        CVPixelBufferUnlockBaseAddress(img, kCVPixelBufferLock_ReadOnly);
    }
}

int kuku_ios_start_screen_capture(void) {
    if (kuku_ios_is_capturing()) {
        kuku_ios_request_keyframe();
        return 1;
    }

    __block int started = 0;
    __block int finished = 0;
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);

    dispatch_block_t launchBlock = ^{
        @autoreleasepool {
            RPScreenRecorder *rec = [RPScreenRecorder sharedRecorder];
            if (!rec || !rec.isAvailable) {
                __atomic_store_n(&finished, 1, __ATOMIC_RELEASE);
                dispatch_semaphore_signal(sem);
                return;
            }
            rec.delegate = kuku_ios_recorder_delegate();
            rec.microphoneEnabled = NO;
            [rec startCaptureWithHandler:^(
                CMSampleBufferRef _Nonnull sampleBuffer,
                RPSampleBufferType bufferType,
                NSError * _Nullable error
            ) {
                if (error) {
                    kuku_ios_clear_inapp_capture_state(NO);
                    return;
                }
                if (bufferType != RPSampleBufferTypeVideo || !sampleBuffer) {
                    return;
                }
                if (!CMSampleBufferDataIsReady(sampleBuffer)) {
                    return;
                }
                CVImageBufferRef img = CMSampleBufferGetImageBuffer(sampleBuffer);
                uint32_t cg_orient = kuku_ios_extract_sample_orientation(sampleBuffer);
                kuku_ios_ingest_pixel_buffer(img, cg_orient);
            } completionHandler:^(NSError * _Nullable error) {
                if (!error) {
                    __atomic_store_n(&gInAppHeartbeatMs, kuku_rp_monotonic_ms(), __ATOMIC_RELEASE);
                    __atomic_store_n(&gInAppCapturing, 1u, __ATOMIC_RELEASE);
                    kuku_ios_start_inapp_heartbeat_timer();
                    started = 1;
                } else {
                    kuku_ios_clear_inapp_capture_state(NO);
                }
                __atomic_store_n(&finished, 1, __ATOMIC_RELEASE);
                dispatch_semaphore_signal(sem);
            }];
        }
    };

    if ([NSThread isMainThread]) {
        launchBlock();
        CFTimeInterval deadline = CFAbsoluteTimeGetCurrent() + 15.0;
        while (__atomic_load_n(&finished, __ATOMIC_ACQUIRE) == 0 && CFAbsoluteTimeGetCurrent() < deadline) {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.02, true);
        }
        return started;
    }

    dispatch_async(dispatch_get_main_queue(), launchBlock);
    dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 15000 * (int64_t)NSEC_PER_MSEC));
    return started;
}

void kuku_ios_stop_screen_capture(void) {
    KukuRpSharedRegion *reg = kuku_ios_shared_ring();
    if (reg) {
        kuku_rp_request_stop(reg);
        kuku_post_darwin_notification((__bridge CFStringRef)@KUKU_RP_DARWIN_NOTIFY_REQ_STOP);
    }

    kuku_ios_clear_inapp_capture_state(YES);

    kuku_run_on_main_async(^{
        RPScreenRecorder *rec = [RPScreenRecorder sharedRecorder];
        if (rec && rec.isRecording) {
            [rec stopCaptureWithHandler:^(NSError * _Nullable error) {
                (void)error;
            }];
        }
    });
}

int kuku_ios_take_rgba_frame(
    uint32_t after_seq,
    uint32_t *out_w,
    uint32_t *out_h,
    uint32_t *out_seq,
    uint8_t **out_ptr,
    size_t *out_len
) {
    if (!out_w || !out_h || !out_seq || !out_ptr || !out_len) {
        return 0;
    }
    *out_ptr = NULL;
    *out_len = 0;

    uint64_t now_ms = kuku_rp_monotonic_ms();
    KukuRpSharedRegion *reg = kuku_ios_shared_ring();
    if (reg && kuku_rp_is_extension_alive(reg, now_ms)) {
        if (after_seq == 0u) {
            (void)kuku_rp_request_idr(reg);
            kuku_post_darwin_notification((__bridge CFStringRef)@KUKU_RP_DARWIN_NOTIFY_REQ_IDR);
        }
        if (kuku_rp_read_preview_rgba(reg, after_seq, out_w, out_h, out_seq, out_ptr, out_len)) {
            return 1;
        }
    }

    os_unfair_lock_lock(&gIosCaptureLock);
    if (!gIosRgbaBuf || gIosSeq == 0u || (after_seq != 0u && gIosSeq <= after_seq) ||
        gIosWidth == 0u || gIosHeight == 0u) {
        os_unfair_lock_unlock(&gIosCaptureLock);
        return 0;
    }
    size_t len = (size_t)gIosWidth * (size_t)gIosHeight * 4u;
    uint8_t *copy = (uint8_t *)malloc(len);
    if (!copy) {
        os_unfair_lock_unlock(&gIosCaptureLock);
        return 0;
    }
    memcpy(copy, gIosRgbaBuf, len);
    *out_w = gIosWidth;
    *out_h = gIosHeight;
    *out_seq = gIosSeq;
    *out_ptr = copy;
    *out_len = len;
    os_unfair_lock_unlock(&gIosCaptureLock);
    return 1;
}

void kuku_ios_free_buf(uint8_t *ptr) {
    if (ptr) free(ptr);
}

void kuku_ios_free_str(char *ptr) {
    if (ptr) free(ptr);
}

// MARK: - Audio Session, Device Identity, Clipboard & Lifecycle Hygiene

static void kuku_ios_register_lifecycle_observers_on_main(void);

void kuku_ios_configure_audio_session(void) {
    @autoreleasepool {
        AVAudioSession *session = [AVAudioSession sharedInstance];
        NSError *err = nil;
        [session setCategory:AVAudioSessionCategoryPlayback
                 withOptions:AVAudioSessionCategoryOptionMixWithOthers
                       error:&err];
        [session setActive:YES error:&err];
    }
    kuku_run_on_main_async(^{
        kuku_ios_register_lifecycle_observers_on_main();
    });
}

char *kuku_ios_get_device_name(void) {
    __block char *out = NULL;
    if (!kuku_run_on_main_bounded(1000, ^{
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
    })) {
        out = strdup("iPhone (iOS)");
    }
    return out;
}

static void kuku_ios_update_cached_clipboard_locked(NSInteger changeCount, const char *utf8_or_null) {
    gLastPasteboardChangeCount = changeCount;
    if (gCachedClipboardUtf8) {
        free(gCachedClipboardUtf8);
        gCachedClipboardUtf8 = NULL;
    }
    if (utf8_or_null && utf8_or_null[0] != '\0') {
        gCachedClipboardUtf8 = strdup(utf8_or_null);
    }
}

static char *kuku_ios_dup_cached_clipboard(void) {
    char *dup = NULL;
    os_unfair_lock_lock(&gIosClipboardLock);
    if (gCachedClipboardUtf8) {
        dup = strdup(gCachedClipboardUtf8);
    }
    os_unfair_lock_unlock(&gIosClipboardLock);
    return dup;
}

char *kuku_ios_get_clipboard(void) {
    __block char *out = NULL;
    BOOL ran = kuku_run_on_main_bounded(1000, ^{
        /*
         * iOS 16+ Pasteboard Privacy Hygiene:
         * 1. Never read `UIPasteboard.string` when backgrounded/inactive (avoids background paste
         *    denials and spurious system banners).
         * 2. Check lightweight metadata `changeCount` and `hasStrings` FIRST before touching
         *    `.string`. If `changeCount` matches `gLastPasteboardChangeCount`, return our cached
         *    copy with ZERO touches to `.string` so idle/periodic sync never prompts "Allow Paste"!
         */
        UIApplication *app = [UIApplication sharedApplication];
        if (app && app.applicationState != UIApplicationStateActive) {
            out = kuku_ios_dup_cached_clipboard();
            return;
        }

        UIPasteboard *pb = [UIPasteboard generalPasteboard];
        if (!pb) {
            return;
        }
        NSInteger cc = pb.changeCount;

        os_unfair_lock_lock(&gIosClipboardLock);
        if (cc == gLastPasteboardChangeCount) {
            if (gCachedClipboardUtf8) {
                out = strdup(gCachedClipboardUtf8);
            }
            os_unfair_lock_unlock(&gIosClipboardLock);
            return;
        }
        os_unfair_lock_unlock(&gIosClipboardLock);

        if (!pb.hasStrings) {
            os_unfair_lock_lock(&gIosClipboardLock);
            kuku_ios_update_cached_clipboard_locked(cc, NULL);
            os_unfair_lock_unlock(&gIosClipboardLock);
            return;
        }

        NSString *str = pb.string;
        const char *utf8 = (str && str.length > 0) ? [str UTF8String] : NULL;
        os_unfair_lock_lock(&gIosClipboardLock);
        kuku_ios_update_cached_clipboard_locked(cc, utf8);
        if (gCachedClipboardUtf8) {
            out = strdup(gCachedClipboardUtf8);
        }
        os_unfair_lock_unlock(&gIosClipboardLock);
    });

    if (!ran) {
        return kuku_ios_dup_cached_clipboard();
    }
    return out;
}

int kuku_ios_set_clipboard(const char *utf8) {
    if (!utf8) return 0;
    NSString *str = [NSString stringWithUTF8String:utf8];
    if (!str) return 0;

    os_unfair_lock_lock(&gIosClipboardLock);
    if (gCachedClipboardUtf8) {
        free(gCachedClipboardUtf8);
        gCachedClipboardUtf8 = NULL;
    }
    if (utf8[0] != '\0') {
        gCachedClipboardUtf8 = strdup(utf8);
    }
    os_unfair_lock_unlock(&gIosClipboardLock);

    dispatch_block_t writeBlock = ^{
        UIPasteboard *pb = [UIPasteboard generalPasteboard];
        if (pb) {
            pb.string = str;
            NSInteger newCc = pb.changeCount;
            os_unfair_lock_lock(&gIosClipboardLock);
            gLastPasteboardChangeCount = newCc;
            os_unfair_lock_unlock(&gIosClipboardLock);
        }
    };

    if ([NSThread isMainThread]) {
        @autoreleasepool {
            writeBlock();
        }
    } else if (!kuku_run_on_main_bounded(800, writeBlock)) {
        kuku_run_on_main_async(writeBlock);
    }
    return 1;
}

int kuku_ios_open_external_url(const char *url_utf8) {
    if (!url_utf8) return 0;
    NSString *raw = [NSString stringWithUTF8String:url_utf8];
    if (!raw || raw.length == 0) return 0;
    NSURL *url = [NSURL URLWithString:raw];
    if (!url) return 0;
    kuku_run_on_main_async(^{
        UIApplication *app = [UIApplication sharedApplication];
        [app openURL:url options:@{} completionHandler:nil];
    });
    return 1;
}

// MARK: - Keep-Screen-Awake & Pre-Prepared Zero-Latency Haptics (Main Thread Strictly)

static UIImpactFeedbackGenerator *sHapticLight = nil;
static UIImpactFeedbackGenerator *sHapticMedium = nil;
static UIImpactFeedbackGenerator *sHapticRigid = nil;

static void kuku_ios_ensure_haptic_generators_on_main(void) {
    if (!sHapticLight) {
        sHapticLight = [[UIImpactFeedbackGenerator alloc] initWithStyle:UIImpactFeedbackStyleLight];
        [sHapticLight prepare];
    }
    if (!sHapticMedium) {
        sHapticMedium = [[UIImpactFeedbackGenerator alloc] initWithStyle:UIImpactFeedbackStyleMedium];
        [sHapticMedium prepare];
    }
    if (!sHapticRigid) {
        sHapticRigid = [[UIImpactFeedbackGenerator alloc] initWithStyle:UIImpactFeedbackStyleRigid];
        [sHapticRigid prepare];
    }
}

static void kuku_ios_register_lifecycle_observers_on_main(void) {
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        NSNotificationCenter *nc = [NSNotificationCenter defaultCenter];
        [nc addObserverForName:UIApplicationDidBecomeActiveNotification
                        object:nil
                         queue:[NSOperationQueue mainQueue]
                    usingBlock:^(__unused NSNotification *note) {
                        int wantAwake = __atomic_load_n(&gDesiredKeepScreenAwake, __ATOMIC_ACQUIRE);
                        [UIApplication sharedApplication].idleTimerDisabled = (wantAwake != 0) ? YES : NO;
                        AVAudioSession *session = [AVAudioSession sharedInstance];
                        NSError *audioErr = nil;
                        [session setActive:YES error:&audioErr];
                        if (sHapticLight) [sHapticLight prepare];
                        if (sHapticMedium) [sHapticMedium prepare];
                        if (sHapticRigid) [sHapticRigid prepare];
                    }];
        [nc addObserverForName:UIApplicationDidReceiveMemoryWarningNotification
                        object:nil
                         queue:[NSOperationQueue mainQueue]
                    usingBlock:^(__unused NSNotification *note) {
                        if (__atomic_load_n(&gInAppCapturing, __ATOMIC_ACQUIRE) == 0u) {
                            os_unfair_lock_lock(&gIosCaptureLock);
                            if (__atomic_load_n(&gInAppCapturing, __ATOMIC_ACQUIRE) == 0u && gIosRgbaBuf) {
                                free(gIosRgbaBuf);
                                gIosRgbaBuf = NULL;
                                gIosRgbaCap = 0;
                                gIosWidth = 0;
                                gIosHeight = 0;
                            }
                            os_unfair_lock_unlock(&gIosCaptureLock);
                        }
                    }];
    });
}

void kuku_ios_set_keep_screen_awake(int enabled) {
    int normalized = (enabled != 0) ? 1 : 0;
    __atomic_store_n(&gDesiredKeepScreenAwake, normalized, __ATOMIC_RELEASE);
    kuku_run_on_main_async(^{
        kuku_ios_register_lifecycle_observers_on_main();
        int latest = __atomic_load_n(&gDesiredKeepScreenAwake, __ATOMIC_ACQUIRE);
        [UIApplication sharedApplication].idleTimerDisabled = (latest != 0) ? YES : NO;
    });
}

void kuku_ios_haptic_tap(int style) {
    kuku_run_on_main_async(^{
        kuku_ios_register_lifecycle_observers_on_main();
        kuku_ios_ensure_haptic_generators_on_main();
        UIImpactFeedbackGenerator *gen = sHapticLight;
        if (style == 1) {
            gen = sHapticMedium;
        } else if (style >= 2) {
            gen = sHapticRigid;
        }
        [gen impactOccurred];
        /* Immediately re-arm Taptic Engine for 0-latency subsequent 120Hz taps/key repeats. */
        [gen prepare];
    });
}

// MARK: - Zero-Leak CoreImage QR Decoder

char *kuku_ios_decode_qr_rgba(const uint8_t *rgba, uint32_t width, uint32_t height) {
    if (!rgba || width == 0u || height == 0u || width > 4096u || height > 4096u) {
        return NULL;
    }
    @autoreleasepool {
        size_t bytesPerRow = (size_t)width * 4u;
        size_t bytesLen = bytesPerRow * (size_t)height;
        CGColorSpaceRef cs = CGColorSpaceCreateDeviceRGB();
        if (!cs) {
            return NULL;
        }
        CGDataProviderRef provider = CGDataProviderCreateWithData(NULL, rgba, bytesLen, NULL);
        if (!provider) {
            CGColorSpaceRelease(cs);
            return NULL;
        }
        CGImageRef cgImg = CGImageCreate(
            (size_t)width,
            (size_t)height,
            8,
            32,
            bytesPerRow,
            cs,
            (CGBitmapInfo)kCGImageAlphaLast | kCGBitmapByteOrderDefault,
            provider,
            NULL,
            false,
            kCGRenderingIntentDefault
        );
        CGDataProviderRelease(provider);
        CGColorSpaceRelease(cs);
        if (!cgImg) {
            return NULL;
        }

        CIImage *ci = [CIImage imageWithCGImage:cgImg];
        CGImageRelease(cgImg);
        if (!ci) {
            return NULL;
        }

        static CIDetector *sDetector = nil;
        static dispatch_once_t onceToken;
        dispatch_once(&onceToken, ^{
            CIContext *ctx = [CIContext contextWithOptions:@{
                kCIContextCacheIntermediates: @NO
            }];
            sDetector = [CIDetector detectorOfType:CIDetectorTypeQRCode
                                           context:ctx
                                           options:@{CIDetectorAccuracy: CIDetectorAccuracyHigh}];
        });
        if (!sDetector) {
            return NULL;
        }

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

// MARK: - FaceID / TouchID Biometrics (Strictly Main-Thread Initiated, Deadlock-Free)

int kuku_ios_biometric_available(void) {
    __block int avail = 0;
    (void)kuku_run_on_main_bounded(1500, ^{
        LAContext *ctx = [[LAContext alloc] init];
        NSError *err = nil;
        avail = [ctx canEvaluatePolicy:LAPolicyDeviceOwnerAuthenticationWithBiometrics error:&err] ? 1 : 0;
        [ctx invalidate];
    });
    return avail;
}

int kuku_ios_authenticate_biometric(const char *reason_utf8) {
    NSString *reason = reason_utf8
        ? [NSString stringWithUTF8String:reason_utf8]
        : @"验证面容 ID 或触控 ID 以解锁 KuKu 远程";
    if (!reason || reason.length == 0) {
        reason = @"验证面容 ID 或触控 ID 以解锁 KuKu 远程";
    }

    __block int ok = 0;
    __block int done = 0;
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);

    dispatch_block_t evaluateOnMain = ^{
        @autoreleasepool {
            LAContext *ctx = [[LAContext alloc] init];
            NSError *err = nil;
            if (![ctx canEvaluatePolicy:LAPolicyDeviceOwnerAuthenticationWithBiometrics error:&err]) {
                [ctx invalidate];
                __atomic_store_n(&done, 1, __ATOMIC_RELEASE);
                dispatch_semaphore_signal(sem);
                return;
            }
            [ctx evaluatePolicy:LAPolicyDeviceOwnerAuthenticationWithBiometrics
                localizedReason:reason
                          reply:^(BOOL success, NSError * _Nullable error) {
                (void)error;
                ok = success ? 1 : 0;
                [ctx invalidate];
                __atomic_store_n(&done, 1, __ATOMIC_RELEASE);
                dispatch_semaphore_signal(sem);
            }];
        }
    };

    if ([NSThread isMainThread]) {
        evaluateOnMain();
        CFTimeInterval deadline = CFAbsoluteTimeGetCurrent() + 45.0;
        while (__atomic_load_n(&done, __ATOMIC_ACQUIRE) == 0 && CFAbsoluteTimeGetCurrent() < deadline) {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.02, true);
        }
        return ok;
    }

    dispatch_async(dispatch_get_main_queue(), evaluateOnMain);
    dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 45000 * (int64_t)NSEC_PER_MSEC));
    return ok;
}

int kuku_ios_ensure_camera_permission(void) {
    AVAuthorizationStatus st = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo];
    if (st == AVAuthorizationStatusAuthorized) {
        return 1;
    }
    if (st == AVAuthorizationStatusNotDetermined) {
        __block int granted = 0;
        __block int done = 0;
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        dispatch_block_t reqBlock = ^{
            [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo completionHandler:^(BOOL ok) {
                granted = ok ? 1 : 0;
                __atomic_store_n(&done, 1, __ATOMIC_RELEASE);
                dispatch_semaphore_signal(sem);
            }];
        };
        if ([NSThread isMainThread]) {
            reqBlock();
            CFTimeInterval deadline = CFAbsoluteTimeGetCurrent() + 15.0;
            while (__atomic_load_n(&done, __ATOMIC_ACQUIRE) == 0 && CFAbsoluteTimeGetCurrent() < deadline) {
                CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.02, true);
            }
            return granted;
        }
        dispatch_async(dispatch_get_main_queue(), reqBlock);
        dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 15000 * (int64_t)NSEC_PER_MSEC));
        return granted;
    }
    return 0;
}
