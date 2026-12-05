#ifndef KUKU_OHOS_VDEC_XCOMPONENT_H
#define KUKU_OHOS_VDEC_XCOMPONENT_H

#include <cstddef>
#include <cstdint>

#include "ohos_ndk_abi.h"

namespace kuku_ohos {

struct HwDecoderStats {
    bool vdec_supported = false;
    bool surface_ready = false;
    bool decoder_running = false;
    bool is_hevc = false;
    bool codec_config_cached = false;
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t target_fps = 120;
    uint64_t submitted_packets = 0;
    uint64_t rendered_frames = 0;
    uint64_t dropped_packets = 0;
    uint64_t replayed_codec_configs = 0;
    uint64_t stream_reconfigures = 0;
    int32_t last_error = 0;
};

/// H2: Zero-copy `OH_NativeXComponent` + `OH_VideoDecoder` hardware Annex-B decoder (`video/avc` / `video/hevc`).
class XComponentHwDecoder {
public:
    static XComponentHwDecoder& Instance() noexcept;

    bool ProbeVdecAvailable() noexcept;

    /// Registers `OnSurfaceCreated` / `OnSurfaceChanged` / `OnSurfaceDestroyed` + 120Hz rate range
    /// on the `OH_NativeXComponent*` unwrapped from `__OH_NATIVEXCOMPONENT_OBJ__`.
    bool AttachNativeXComponent(OH_NativeXComponent* component) noexcept;

    void OnSurfaceCreated(OH_NativeXComponent* component, OHNativeWindow* window) noexcept;
    void OnSurfaceChanged(OH_NativeXComponent* component, OHNativeWindow* window) noexcept;
    void OnSurfaceDestroyed(OH_NativeXComponent* component, OHNativeWindow* window) noexcept;

    int32_t ConfigureAndStart(uint32_t width, uint32_t height, uint32_t max_fps, bool is_hevc) noexcept;
    int32_t DecodeAnnexBPacket(
        const uint8_t* data,
        size_t len,
        int64_t pts_us,
        bool is_keyframe,
        bool is_codec_config,
        bool is_hevc) noexcept;
    void StopDecoder() noexcept;
    HwDecoderStats GetStats() const noexcept;

    /// Host-only verification hooks (`ohos/entry/src/main/cpp/host_check/`).
    void OverrideApisForTesting(const AceXComponentApi& xcomp_api, const AvVdecApi& vdec_api) noexcept;
    void ResetForTesting() noexcept;

private:
    XComponentHwDecoder() = default;
    int32_t StartOrRebindUnderLifecycleLock(bool flush_if_possible) noexcept;
    void StopAndDestroyUnderLifecycleLock() noexcept;
    int32_t PushBufferUnlocked(
        OH_AVCodec* expected_dec,
        const uint8_t* payload,
        size_t payload_len,
        int64_t pts_us,
        uint32_t flags) noexcept;
    void TryReplayCachedCodecConfigUnderLifecycleLock() noexcept;

    static void OnCodecError(OH_AVCodec* codec, int32_t errorCode, void* userData) noexcept;
    static void OnCodecStreamChanged(OH_AVCodec* codec, OH_AVFormat* format, void* userData) noexcept;
    static void OnCodecNeedInputBuffer(
        OH_AVCodec* codec,
        uint32_t index,
        OH_AVBuffer* buffer,
        void* userData) noexcept;
    static void OnCodecNewOutputBuffer(
        OH_AVCodec* codec,
        uint32_t index,
        OH_AVBuffer* buffer,
        void* userData) noexcept;
};

}  // namespace kuku_ohos

#endif  // KUKU_OHOS_VDEC_XCOMPONENT_H
