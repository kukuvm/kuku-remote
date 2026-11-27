#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#include <os/lock.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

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
    SCStream *_stream;
    dispatch_queue_t _sampleQueue;
}
@end

@implementation KukuMacCaptureOutput

- (instancetype)init {
    self = [super init];
    if (self) {
        _lock = OS_UNFAIR_LOCK_INIT;
        _rgbaBuf = NULL;
        _rgbaCap = 0;
        _width = 0;
        _height = 0;
        _seq = 0;
        _active = NO;
        _displayId = 0;
        _sampleQueue = dispatch_queue_create("com.kukuvm.remote.scstream", DISPATCH_QUEUE_SERIAL);
    }
    return self;
}

- (void)dealloc {
    os_unfair_lock_lock(&_lock);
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
    if (CVPixelBufferLockBaseAddress(imageBuf, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
        return;
    }
    size_t w = CVPixelBufferGetWidth(imageBuf);
    size_t h = CVPixelBufferGetHeight(imageBuf);
    size_t bpr = CVPixelBufferGetBytesPerRow(imageBuf);
    const uint8_t *base = (const uint8_t *)CVPixelBufferGetBaseAddress(imageBuf);

    if (w > 0 && h > 0 && base != NULL && bpr >= w * 4) {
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
                const uint8_t *srcRow = base + y * bpr;
                uint8_t *dstRow = _rgbaBuf + y * w * 4;
                for (size_t x = 0; x < w; x++) {
                    size_t off = x * 4;
                    dstRow[off + 0] = srcRow[off + 2]; // R
                    dstRow[off + 1] = srcRow[off + 1]; // G
                    dstRow[off + 2] = srcRow[off + 0]; // B
                    dstRow[off + 3] = 255;             // A
                }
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

static KukuMacCaptureOutput *kuku_get_capture_singleton(void) {
    os_unfair_lock_lock(&gInitLock);
    if (!gCapture) {
        gCapture = [[KukuMacCaptureOutput alloc] init];
    }
    KukuMacCaptureOutput *inst = gCapture;
    os_unfair_lock_unlock(&gInitLock);
    return inst;
}

int kuku_macos_preflight_screen_capture(void) {
    return CGPreflightScreenCaptureAccess() ? 1 : 0;
}

int kuku_macos_request_screen_capture(void) {
    return CGRequestScreenCaptureAccess() ? 1 : 0;
}

int kuku_macos_is_accessibility_trusted(void) {
    return AXIsProcessTrusted() ? 1 : 0;
}

int kuku_macos_prompt_accessibility(void) {
    NSDictionary *opts = @{(__bridge id)kAXTrustedCheckOptionPrompt : @YES};
    return AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)opts) ? 1 : 0;
}

int kuku_macos_capture_start(uint32_t display_id, uint32_t max_w, uint32_t max_h, uint32_t fps) {
    if (!CGPreflightScreenCaptureAccess()) {
        return -1;
    }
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
    os_unfair_lock_unlock(&cap->_lock);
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
        if (clampedFps > 60) clampedFps = 60;

        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:target excludingWindows:@[]];
        SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
        cfg.width = outW;
        cfg.height = outH;
        cfg.pixelFormat = kCVPixelFormatType_32BGRA;
        cfg.showsCursor = YES;
        cfg.capturesAudio = NO;
        cfg.queueDepth = 3;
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
                os_unfair_lock_lock(&cap->_lock);
                cap->_stream = stream;
                cap->_displayId = target.displayID;
                cap->_active = YES;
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
    os_unfair_lock_unlock(&cap->_lock);
    if (oldStream) {
        [oldStream stopCaptureWithCompletionHandler:^(NSError * _Nullable err) { (void)err; }];
    }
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
uint8_t kuku_macos_current_cursor_shape(void) {
    @autoreleasepool {
        NSCursor *cur = [NSCursor currentSystemCursor];
        if (!cur) {
            return 0; // Default
        }
        NSImage *img = cur.image;
        NSData *curTiff = img ? [img TIFFRepresentation] : nil;
        if (!curTiff) {
            return 0;
        }
        struct { NSCursor *ref; uint8_t kind; } table[] = {
            { [NSCursor pointingHandCursor], 1 },
            { [NSCursor IBeamCursor], 2 },
            { [NSCursor crosshairCursor], 3 },
            { [NSCursor openHandCursor], 4 },
            { [NSCursor closedHandCursor], 5 },
            { [NSCursor resizeLeftRightCursor], 6 },
            { [NSCursor resizeUpDownCursor], 7 },
            { [NSCursor operationNotAllowedCursor], 10 },
        };
        for (size_t i = 0; i < sizeof(table) / sizeof(table[0]); i++) {
            NSImage *refImg = table[i].ref.image;
            if (!refImg) continue;
            NSData *refTiff = [refImg TIFFRepresentation];
            if (refTiff && [curTiff isEqualToData:refTiff]) {
                return table[i].kind;
            }
        }
        return 0;
    }
}
