#include "screencapture_venc.h"

#include <cstring>
#include <mutex>
#include <vector>

#include "annexb_bitstream.h"

namespace kuku_ohos {
namespace {

struct CapturePipelineState {
    // Lock hierarchy: `lifecycle_mu` MUST always be acquired BEFORE `mu`.
    // NDK capture/encoder callbacks ONLY acquire `mu`, preventing AB-BA deadlocks on Stop().
    mutable std::mutex lifecycle_mu;
    mutable std::mutex mu;
    AvScreenCaptureApi cap_api;
    AvVencApi venc_api;

    OH_AVScreenCapture* capture = nullptr;
    OH_AVCodec* encoder = nullptr;
    OHNativeWindow* encoder_surface = nullptr;

    uint32_t width = 1080;
    uint32_t height = 2400;
    uint32_t fps = 60;
    uint32_t bitrate_bps = 8000000;

    bool active = false;
    bool user_canceled = false;
    bool in_private_scene = false;
    int32_t last_state_code = -1;
    int32_t last_error = 0;

    std::vector<uint8_t> cached_sps_pps;
    std::vector<uint8_t> prepend_scratch;
    uint64_t encoded_frames = 0;
    uint64_t keyframes = 0;
    uint64_t prepended_keyframes = 0;
};

CapturePipelineState& CapState() noexcept {
    static CapturePipelineState s;
    return s;
}

extern "C" int32_t OnRustRequestKeyframe() {
    return ScreenCaptureHwPipeline::Instance().RequestImmediateKeyframe();
}

void AssignNormalizedAnnexB(
    const uint8_t* payload,
    size_t payload_len,
    std::vector<uint8_t>* dst) noexcept {
    if (payload == nullptr || payload_len == 0 || dst == nullptr) {
        return;
    }
    dst->clear();
    if (payload_len >= 4 && payload[0] == 0 && payload[1] == 0 && payload[2] == 0 &&
        payload[3] == 1) {
        dst->assign(payload, payload + payload_len);
    } else if (payload_len >= 3 && payload[0] == 0 && payload[1] == 0 && payload[2] == 1) {
        dst->reserve(payload_len + 1);
        dst->push_back(0);
        dst->insert(dst->end(), payload, payload + payload_len);
    } else {
        static constexpr uint8_t kSc4[4] = {0, 0, 0, 1};
        dst->reserve(payload_len + 4);
        dst->insert(dst->end(), kSc4, kSc4 + 4);
        dst->insert(dst->end(), payload, payload + payload_len);
    }
}

}  // namespace

ScreenCaptureHwPipeline& ScreenCaptureHwPipeline::Instance() noexcept {
    static ScreenCaptureHwPipeline inst;
    return inst;
}

void ScreenCaptureHwPipeline::OverrideApisForTesting(
    const AvScreenCaptureApi& cap_api,
    const AvVencApi& venc_api) noexcept {
    auto& st = CapState();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);
    std::lock_guard<std::mutex> lock(st.mu);
    st.cap_api = cap_api;
    st.venc_api = venc_api;
}

void ScreenCaptureHwPipeline::ResetForTesting() noexcept {
    auto& st = CapState();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);
    StopUnderLifecycleLock();
    std::lock_guard<std::mutex> lock(st.mu);
    st.width = 1080;
    st.height = 2400;
    st.fps = 60;
    st.bitrate_bps = 8000000;
    st.active = false;
    st.user_canceled = false;
    st.in_private_scene = false;
    st.last_state_code = -1;
    st.last_error = 0;
    st.cached_sps_pps.clear();
    st.prepend_scratch.clear();
    st.encoded_frames = 0;
    st.keyframes = 0;
    st.prepended_keyframes = 0;
}

bool ScreenCaptureHwPipeline::ProbeSupported() noexcept {
    auto& st = CapState();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);
    bool ok = false;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        ok = GetMediaCoreApi().EnsureLoaded() && st.venc_api.EnsureLoaded() &&
             st.cap_api.EnsureLoaded();
    }
    auto& rust = GetRustBridge();
    if (rust.EnsureLoaded() && rust.update_caps != nullptr) {
        rust.update_caps(ok ? 1 : 0, -1, -1, 0, 0, 0);
    }
    return ok;
}

int32_t ScreenCaptureHwPipeline::Start(
    uint32_t width,
    uint32_t height,
    uint32_t fps,
    uint32_t bitrate_bps) noexcept {
    auto& st = CapState();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);
    StopUnderLifecycleLock();

    auto& core = GetMediaCoreApi();
    AvScreenCaptureApi cap_api;
    AvVencApi venc_api;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        if (!core.EnsureLoaded() || !st.venc_api.EnsureLoaded() || !st.cap_api.EnsureLoaded()) {
            st.last_error = -2001;
            return st.last_error;
        }
        cap_api = st.cap_api;
        venc_api = st.venc_api;
    }

    // Align dimensions to 16-pixel macroblocks for hardware H.264 encoder compatibility
    const uint32_t clean_w = ((width >= 128 ? width : 1080) + 15u) & ~15u;
    const uint32_t clean_h = ((height >= 128 ? height : 1920) + 15u) & ~15u;
    const uint32_t clean_fps = (fps >= 15 && fps <= 120) ? fps : 60;
    const uint32_t clean_bps = bitrate_bps >= 500000 ? bitrate_bps : 8000000;

    {
        std::lock_guard<std::mutex> lock(st.mu);
        st.width = clean_w;
        st.height = clean_h;
        st.fps = clean_fps;
        st.bitrate_bps = clean_bps;
        st.user_canceled = false;
        st.in_private_scene = false;
        st.cached_sps_pps.clear();
        st.prepend_scratch.reserve(64 * 1024);
    }

    // 1. Create & configure `OH_VideoEncoder` (`video/avc`) in Surface input mode
    OH_AVCodec* venc = venc_api.create_by_mime("video/avc");
    if (venc == nullptr) {
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = -2002;
        return st.last_error;
    }

    OH_AVCodecCallback venc_cb{};
    venc_cb.onError = &ScreenCaptureHwPipeline::OnVencError;
    venc_cb.onStreamChanged = &ScreenCaptureHwPipeline::OnVencStreamChanged;
    venc_cb.onNeedInputBuffer = &ScreenCaptureHwPipeline::OnVencNeedInputBuffer;
    venc_cb.onNewOutputBuffer = &ScreenCaptureHwPipeline::OnVencNewOutputBuffer;
    if (venc_api.register_callback(venc, venc_cb, nullptr) != kAvErrOk) {
        (void)venc_api.destroy(venc);
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = -2003;
        return st.last_error;
    }

    OH_AVFormat* fmt = core.format_create();
    if (fmt == nullptr) {
        (void)venc_api.destroy(venc);
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = -2004;
        return st.last_error;
    }
    (void)core.format_set_int(fmt, "width", static_cast<int32_t>(clean_w));
    (void)core.format_set_int(fmt, "height", static_cast<int32_t>(clean_h));
    (void)core.format_set_int(fmt, "pixel_format", kAvPixelFormatSurfaceFormat);
    if (core.format_set_double != nullptr) {
        (void)core.format_set_double(fmt, "frame_rate", static_cast<double>(clean_fps));
    }
    if (core.format_set_long != nullptr) {
        (void)core.format_set_long(fmt, "bitrate", static_cast<int64_t>(clean_bps));
    } else {
        (void)core.format_set_int(fmt, "bitrate", static_cast<int32_t>(clean_bps));
    }
    (void)core.format_set_int(fmt, "video_encode_bitrate_mode", kVideoEncodeBitrateModeCbr);
    (void)core.format_set_int(fmt, "i_frame_interval", 2000);

    int32_t cfg_rc = venc_api.configure(venc, fmt);
    if (cfg_rc != kAvErrOk) {
        // Fallback to RGBA pixel format if the SoC prefers `AV_PIXEL_FORMAT_RGBA` on Surface input
        (void)core.format_set_int(fmt, "pixel_format", kAvPixelFormatRgba);
        cfg_rc = venc_api.configure(venc, fmt);
    }
    core.format_destroy(fmt);
    if (cfg_rc != kAvErrOk) {
        (void)venc_api.destroy(venc);
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = cfg_rc;
        return cfg_rc;
    }

    OHNativeWindow* surface = nullptr;
    const int32_t surf_rc = venc_api.get_surface(venc, &surface);
    if (surf_rc != kAvErrOk || surface == nullptr) {
        (void)venc_api.destroy(venc);
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = surf_rc != 0 ? surf_rc : -2005;
        return st.last_error;
    }

    if (venc_api.prepare(venc) != kAvErrOk) {
        (void)venc_api.destroy(venc);
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = -2006;
        return st.last_error;
    }

    // Publish `st.encoder = venc` BEFORE `OH_VideoEncoder_Start` so an immediate `CODEC_DATA`
    // (`SPS/PPS`) output buffer callback is never dropped or leaked!
    {
        std::lock_guard<std::mutex> lock(st.mu);
        st.encoder = venc;
        st.encoder_surface = surface;
    }
    if (venc_api.start(venc) != kAvErrOk) {
        {
            std::lock_guard<std::mutex> lock(st.mu);
            st.encoder = nullptr;
            st.encoder_surface = nullptr;
            st.last_error = -2006;
        }
        (void)venc_api.destroy(venc);
        return -2006;
    }

    // 2. Create & initialize `OH_AVScreenCapture` (triggers mandatory HarmonyOS user consent dialog)
    OH_AVScreenCapture* cap = cap_api.create();
    if (cap == nullptr) {
        StopUnderLifecycleLock();
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = -2007;
        return -2007;
    }

    if (cap_api.set_mic_enabled != nullptr) {
        // Never capture microphone unprompted during remote screen assist
        (void)cap_api.set_mic_enabled(cap, false);
    }
    if (cap_api.set_state_callback != nullptr) {
        (void)cap_api.set_state_callback(cap, &ScreenCaptureHwPipeline::OnCaptureStateChange, nullptr);
    }
    if (cap_api.set_error_callback != nullptr) {
        (void)cap_api.set_error_callback(cap, &ScreenCaptureHwPipeline::OnCaptureError, nullptr);
    }

    OH_AVScreenCaptureConfig cap_cfg{};
    cap_cfg.captureMode = OH_CAPTURE_HOME_SCREEN;
    cap_cfg.dataType = OH_ORIGINAL_STREAM;
    cap_cfg.audioInfo.micCapInfo = {0, 0, OH_SOURCE_INVALID};
    cap_cfg.audioInfo.innerCapInfo = {48000, 2, OH_ALL_PLAYBACK};
    cap_cfg.videoInfo.videoCapInfo.displayId = 0;
    cap_cfg.videoInfo.videoCapInfo.missionIds = nullptr;
    cap_cfg.videoInfo.videoCapInfo.missionIdsLen = 0;
    cap_cfg.videoInfo.videoCapInfo.videoFrameWidth = static_cast<int32_t>(clean_w);
    cap_cfg.videoInfo.videoCapInfo.videoFrameHeight = static_cast<int32_t>(clean_h);
    cap_cfg.videoInfo.videoCapInfo.videoSource = OH_VIDEO_SOURCE_SURFACE_RGBA;
    cap_cfg.videoInfo.videoEncInfo.videoBitrate = static_cast<int32_t>(clean_bps);
    cap_cfg.videoInfo.videoEncInfo.videoFrameRate = static_cast<int32_t>(clean_fps);

    const int32_t init_rc = cap_api.init(cap, cap_cfg);
    if (init_rc != kAvErrOk) {
        (void)cap_api.release(cap);
        StopUnderLifecycleLock();
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = init_rc;
        return init_rc;
    }

    {
        std::lock_guard<std::mutex> lock(st.mu);
        st.capture = cap;
        st.last_error = 0;
    }

    const int32_t start_rc = cap_api.start_with_surface(cap, surface);
    if (start_rc != kAvErrOk) {
        StopUnderLifecycleLock();
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = start_rc;
        return start_rc;
    }

    auto& rust = GetRustBridge();
    if (rust.EnsureLoaded() && rust.set_keyframe_requester != nullptr) {
        rust.set_keyframe_requester(&OnRustRequestKeyframe);
    }
    return 0;
}

void ScreenCaptureHwPipeline::Stop() noexcept {
    auto& st = CapState();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);
    StopUnderLifecycleLock();
}

void ScreenCaptureHwPipeline::StopUnderLifecycleLock() noexcept {
    auto& st = CapState();
    OH_AVScreenCapture* cap = nullptr;
    OH_AVCodec* enc = nullptr;
    AvScreenCaptureApi cap_api;
    AvVencApi venc_api;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        st.active = false;
        cap = st.capture;
        enc = st.encoder;
        st.capture = nullptr;
        st.encoder = nullptr;
        st.encoder_surface = nullptr;
        cap_api = st.cap_api;
        venc_api = st.venc_api;
    }

    auto& rust = GetRustBridge();
    if (rust.EnsureLoaded()) {
        if (rust.set_keyframe_requester != nullptr) {
            rust.set_keyframe_requester(nullptr);
        }
        if (rust.update_caps != nullptr) {
            rust.update_caps(-1, 0, -1, 0, 0, 0);
        }
    }

    if (cap != nullptr) {
        if (cap_api.stop != nullptr) {
            (void)cap_api.stop(cap);
        }
        if (cap_api.release != nullptr) {
            (void)cap_api.release(cap);
        }
    }
    if (enc != nullptr) {
        if (venc_api.notify_eos != nullptr) {
            (void)venc_api.notify_eos(enc);
        }
        if (venc_api.stop != nullptr) {
            (void)venc_api.stop(enc);
        }
        if (venc_api.destroy != nullptr) {
            (void)venc_api.destroy(enc);
        }
    }
}

int32_t ScreenCaptureHwPipeline::RequestImmediateKeyframe() noexcept {
    auto& st = CapState();
    OH_AVCodec* enc = nullptr;
    FnVencSetParameter set_param_fn = nullptr;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        enc = st.encoder;
        set_param_fn = st.venc_api.set_parameter;
    }
    if (enc == nullptr || set_param_fn == nullptr) {
        return -1;
    }
    auto& core = GetMediaCoreApi();
    if (!core.EnsureLoaded()) {
        return -2;
    }
    OH_AVFormat* fmt = core.format_create();
    if (fmt == nullptr) {
        return -3;
    }
    (void)core.format_set_int(fmt, "req_i_frame", 1);
    const int32_t rc = set_param_fn(enc, fmt);
    core.format_destroy(fmt);
    return rc;
}

ScreenCaptureStats ScreenCaptureHwPipeline::GetStats() const noexcept {
    auto& st = CapState();
    std::lock_guard<std::mutex> lock(st.mu);
    ScreenCaptureStats out{};
    out.supported =
        GetMediaCoreApi().EnsureLoaded() && st.venc_api.EnsureLoaded() && st.cap_api.EnsureLoaded();
    out.active = st.active;
    out.user_canceled = st.user_canceled;
    out.in_private_scene = st.in_private_scene;
    out.codec_data_cached = !st.cached_sps_pps.empty();
    out.width = st.width;
    out.height = st.height;
    out.fps = st.fps;
    out.bitrate_bps = st.bitrate_bps;
    out.encoded_frames = st.encoded_frames;
    out.keyframes = st.keyframes;
    out.prepended_keyframes = st.prepended_keyframes;
    out.last_state_code = st.last_state_code;
    out.last_error = st.last_error;
    return out;
}

void ScreenCaptureHwPipeline::OnCaptureStateChange(
    OH_AVScreenCapture* capture,
    OH_AVScreenCaptureStateCode stateCode,
    void* /*userData*/) noexcept {
    auto& st = CapState();
    uint32_t cur_w = 0;
    uint32_t cur_h = 0;
    uint32_t cur_fps = 0;
    int32_t cap_active_report = -2;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        if (st.capture != nullptr && capture != nullptr && st.capture != capture) {
            return;
        }
        st.last_state_code = static_cast<int32_t>(stateCode);
        cur_w = st.width;
        cur_h = st.height;
        cur_fps = st.fps;

        switch (stateCode) {
            case OH_SCREEN_CAPTURE_STATE_STARTED:
                st.active = true;
                st.user_canceled = false;
                cap_active_report = 1;
                break;
            case OH_SCREEN_CAPTURE_STATE_CANCELED:
                st.active = false;
                st.user_canceled = true;
                cap_active_report = 0;
                break;
            case OH_SCREEN_CAPTURE_STATE_STOPPED_BY_USER:
            case OH_SCREEN_CAPTURE_STATE_INTERRUPTED_BY_OTHER:
            case OH_SCREEN_CAPTURE_STATE_STOPPED_BY_CALL:
                st.active = false;
                cap_active_report = 0;
                break;
            case OH_SCREEN_CAPTURE_STATE_ENTER_PRIVATE_SCENE:
                st.in_private_scene = true;
                break;
            case OH_SCREEN_CAPTURE_STATE_EXIT_PRIVATE_SCENE:
                st.in_private_scene = false;
                break;
            default:
                break;
        }
    }

    if (cap_active_report >= 0) {
        auto& rust = GetRustBridge();
        if (rust.EnsureLoaded() && rust.update_caps != nullptr) {
            if (cap_active_report > 0) {
                rust.update_caps(1, 1, -1, cur_w, cur_h, cur_fps);
            } else {
                rust.update_caps(1, 0, -1, 0, 0, 0);
            }
        }
    }
}

void ScreenCaptureHwPipeline::OnCaptureError(
    OH_AVScreenCapture* /*capture*/,
    int32_t errorCode,
    void* /*userData*/) noexcept {
    auto& st = CapState();
    std::lock_guard<std::mutex> lock(st.mu);
    st.last_error = errorCode;
}

void ScreenCaptureHwPipeline::OnVencError(
    OH_AVCodec* codec,
    int32_t errorCode,
    void* /*userData*/) noexcept {
    auto& st = CapState();
    std::lock_guard<std::mutex> lock(st.mu);
    if (st.encoder != nullptr && st.encoder != codec) {
        return;
    }
    st.last_error = errorCode;
}

void ScreenCaptureHwPipeline::OnVencStreamChanged(
    OH_AVCodec* /*codec*/,
    OH_AVFormat* /*format*/,
    void* /*userData*/) noexcept {}

void ScreenCaptureHwPipeline::OnVencNeedInputBuffer(
    OH_AVCodec* /*codec*/,
    uint32_t /*index*/,
    OH_AVBuffer* /*buffer*/,
    void* /*userData*/) noexcept {
    // Unused in Surface input mode (`OH_VideoEncoder_GetSurface`).
}

void ScreenCaptureHwPipeline::OnVencNewOutputBuffer(
    OH_AVCodec* codec,
    uint32_t index,
    OH_AVBuffer* buffer,
    void* /*userData*/) noexcept {
    auto& st = CapState();
    auto& core = GetMediaCoreApi();

    FnVencFreeOutputBuffer free_fn = nullptr;
    uint32_t cur_w = 0;
    uint32_t cur_h = 0;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        free_fn = st.venc_api.free_output;
        if (st.encoder != codec || buffer == nullptr) {
            if (free_fn != nullptr && codec != nullptr) {
                (void)free_fn(codec, index);
            }
            return;
        }
        cur_w = st.width;
        cur_h = st.height;
    }

    OH_AVCodecBufferAttr attr{};
    if (core.buffer_get_attr == nullptr || core.buffer_get_attr(buffer, &attr) != kAvErrOk ||
        attr.size <= 0 || attr.offset < 0) {
        if (free_fn != nullptr) {
            (void)free_fn(codec, index);
        }
        return;
    }
    const uint8_t* addr = core.buffer_get_addr != nullptr ? core.buffer_get_addr(buffer) : nullptr;
    if (addr == nullptr) {
        if (free_fn != nullptr) {
            (void)free_fn(codec, index);
        }
        return;
    }
    const uint8_t* payload = addr + attr.offset;
    const size_t payload_len = static_cast<size_t>(attr.size);

    std::vector<uint8_t> extracted_params;
    const AnnexBInspection info =
        InspectAndExtractAnnexB(payload, payload_len, false, &extracted_params);
    const bool is_codec_data_flag = (attr.flags & kAvCodecBufferFlagsCodecData) != 0;

    auto& rust = GetRustBridge();
    const bool rust_ok = rust.EnsureLoaded() && rust.push_frame != nullptr;

    {
        std::lock_guard<std::mutex> lock(st.mu);
        if (st.encoder != codec) {
            if (free_fn != nullptr) {
                (void)free_fn(codec, index);
            }
            return;
        }

        if (!extracted_params.empty()) {
            st.cached_sps_pps = extracted_params;
            if (info.sps_width >= 64 && info.sps_height >= 64) {
                cur_w = info.sps_width;
                cur_h = info.sps_height;
            }
        } else if (is_codec_data_flag && !info.has_vcl_slice) {
            AssignNormalizedAnnexB(payload, payload_len, &st.cached_sps_pps);
        }

        // In OpenHarmony `OH_VideoEncoder`, `SPS/PPS` is emitted in a separate
        // `AVCODEC_BUFFER_FLAGS_CODEC_DATA` buffer before the first sync frame (not repeated on
        // subsequent IDRs). Cache it and prime Rust `OhosAgentHostBackend` without emitting a fake VCL frame!
        if (is_codec_data_flag && !info.has_vcl_slice) {
            if (rust_ok && !st.cached_sps_pps.empty()) {
                (void)rust.push_frame(
                    st.cached_sps_pps.data(),
                    st.cached_sps_pps.size(),
                    cur_w,
                    cur_h,
                    0,
                    kOhosFrameFlagCodecConfig);
            }
            if (free_fn != nullptr) {
                (void)free_fn(codec, index);
            }
            return;
        }

        const bool is_idr =
            ((attr.flags & kAvCodecBufferFlagsSyncFrame) != 0) || info.has_sync_slice;
        const uint32_t frame_flags = is_idr ? kOhosFrameFlagKeyframe : 0u;

        if (rust_ok) {
            // Prepend cached `SPS/PPS` to EVERY `SYNC_FRAME` IDR that doesn't already carry
            // complete inline `SPS/PPS` so mid-stream WebCodecs controllers always configure cleanly!
            if (is_idr && !info.HasCompleteParameterSets(false) && !st.cached_sps_pps.empty()) {
                const bool needs_sc =
                    !(payload_len >= 4 && payload[0] == 0 && payload[1] == 0 && payload[2] == 0 &&
                      payload[3] == 1) &&
                    !(payload_len >= 3 && payload[0] == 0 && payload[1] == 0 && payload[2] == 1);
                st.prepend_scratch.clear();
                st.prepend_scratch.reserve(
                    st.cached_sps_pps.size() + payload_len + (needs_sc ? 4u : 0u));
                st.prepend_scratch.insert(
                    st.prepend_scratch.end(),
                    st.cached_sps_pps.begin(),
                    st.cached_sps_pps.end());
                if (needs_sc) {
                    static constexpr uint8_t kSc4[4] = {0, 0, 0, 1};
                    st.prepend_scratch.insert(st.prepend_scratch.end(), kSc4, kSc4 + 4);
                } else if (payload_len >= 3 && payload[0] == 0 && payload[1] == 0 &&
                           payload[2] == 1) {
                    // Upgrade 3-byte start code to 4-byte start code for strict decoder compatibility
                    st.prepend_scratch.push_back(0);
                }
                st.prepend_scratch.insert(
                    st.prepend_scratch.end(), payload, payload + payload_len);
                (void)rust.push_frame(
                    st.prepend_scratch.data(),
                    st.prepend_scratch.size(),
                    cur_w,
                    cur_h,
                    0,
                    frame_flags);
                ++st.prepended_keyframes;
            } else {
                (void)rust.push_frame(payload, payload_len, cur_w, cur_h, 0, frame_flags);
            }
        }

        st.active = true;
        ++st.encoded_frames;
        if (is_idr) {
            ++st.keyframes;
        }
    }

    if (free_fn != nullptr) {
        (void)free_fn(codec, index);
    }
}

}  // namespace kuku_ohos
