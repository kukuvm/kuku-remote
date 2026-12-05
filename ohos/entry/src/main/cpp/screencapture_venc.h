#ifndef KUKU_OHOS_SCREENCAPTURE_VENC_H
#define KUKU_OHOS_SCREENCAPTURE_VENC_H

#include <cstdint>

#include "ohos_ndk_abi.h"

namespace kuku_ohos {

struct ScreenCaptureStats {
    bool supported = false;
    bool active = false;
    bool user_canceled = false;
    bool in_private_scene = false;
    bool codec_data_cached = false;
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t fps = 60;
    uint32_t bitrate_bps = 8000000;
    uint64_t encoded_frames = 0;
    uint64_t keyframes = 0;
    uint64_t prepended_keyframes = 0;
    int32_t last_state_code = -1;
    int32_t last_error = 0;
};

/// H3: `OH_AVScreenCapture` + `OH_VideoEncoder` H.264 hardware surface encoder feeding Annex-B
/// NAL units directly into `libkuku_remote_ohos.so` (`kuku_ohos_push_captured_encoded_frame`).
class ScreenCaptureHwPipeline {
public:
    static ScreenCaptureHwPipeline& Instance() noexcept;

    bool ProbeSupported() noexcept;

    int32_t Start(uint32_t width, uint32_t height, uint32_t fps, uint32_t bitrate_bps) noexcept;
    void Stop() noexcept;
    int32_t RequestImmediateKeyframe() noexcept;
    ScreenCaptureStats GetStats() const noexcept;

    /// Host-only verification hooks (`ohos/entry/src/main/cpp/host_check/`).
    void OverrideApisForTesting(
        const AvScreenCaptureApi& cap_api,
        const AvVencApi& venc_api) noexcept;
    void ResetForTesting() noexcept;

private:
    ScreenCaptureHwPipeline() = default;
    void StopUnderLifecycleLock() noexcept;

    static void OnCaptureStateChange(
        OH_AVScreenCapture* capture,
        OH_AVScreenCaptureStateCode stateCode,
        void* userData) noexcept;
    static void OnCaptureError(
        OH_AVScreenCapture* capture,
        int32_t errorCode,
        void* userData) noexcept;

    static void OnVencError(OH_AVCodec* codec, int32_t errorCode, void* userData) noexcept;
    static void OnVencStreamChanged(OH_AVCodec* codec, OH_AVFormat* format, void* userData) noexcept;
    static void OnVencNeedInputBuffer(
        OH_AVCodec* codec,
        uint32_t index,
        OH_AVBuffer* buffer,
        void* userData) noexcept;
    static void OnVencNewOutputBuffer(
        OH_AVCodec* codec,
        uint32_t index,
        OH_AVBuffer* buffer,
        void* userData) noexcept;
};

}  // namespace kuku_ohos

#endif  // KUKU_OHOS_SCREENCAPTURE_VENC_H
