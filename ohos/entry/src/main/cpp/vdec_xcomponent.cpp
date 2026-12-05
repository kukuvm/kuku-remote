#include "vdec_xcomponent.h"

#include <chrono>
#include <condition_variable>
#include <cstring>
#include <deque>
#include <mutex>
#include <vector>

#include "annexb_bitstream.h"

namespace kuku_ohos {
namespace {

struct FreeInputSlot {
    uint32_t index = 0;
    OH_AVBuffer* buffer = nullptr;
};

struct DecoderInternalState {
    // Lock hierarchy: `lifecycle_mu` MUST always be acquired BEFORE `mu`.
    // AVCodec worker callbacks ONLY acquire `mu` (never `lifecycle_mu`), eliminating AB-BA deadlocks.
    mutable std::mutex lifecycle_mu;
    mutable std::mutex mu;
    std::condition_variable input_cv;

    AceXComponentApi xcomp_api;
    AvVdecApi vdec_api;
    OH_NativeXComponent_Callback xcomp_cb{};

    OH_NativeXComponent* component = nullptr;
    OHNativeWindow* native_window = nullptr;
    OH_AVCodec* decoder = nullptr;

    uint32_t surface_width = 0;
    uint32_t surface_height = 0;
    uint32_t configured_width = 1920;
    uint32_t configured_height = 1080;
    uint32_t allocated_width = 0;
    uint32_t allocated_height = 0;
    uint32_t stream_width = 0;
    uint32_t stream_height = 0;
    uint32_t configured_fps = 120;
    bool configured_hevc = false;
    bool want_running = false;
    bool running = false;
    bool needs_config_replay = false;
    bool waiting_for_sync_frame = true;

    std::vector<uint8_t> cached_avc_config;
    std::vector<uint8_t> cached_hevc_config;
    std::deque<FreeInputSlot> free_inputs;

    uint64_t submitted_packets = 0;
    uint64_t rendered_frames = 0;
    uint64_t dropped_packets = 0;
    uint64_t replayed_codec_configs = 0;
    uint64_t stream_reconfigures = 0;
    int32_t last_error = 0;
};

DecoderInternalState& State() noexcept {
    static DecoderInternalState s;
    return s;
}

extern "C" void BridgeSurfaceCreated(OH_NativeXComponent* comp, void* win) {
    XComponentHwDecoder::Instance().OnSurfaceCreated(comp, win);
}

extern "C" void BridgeSurfaceChanged(OH_NativeXComponent* comp, void* win) {
    XComponentHwDecoder::Instance().OnSurfaceChanged(comp, win);
}

extern "C" void BridgeSurfaceDestroyed(OH_NativeXComponent* comp, void* win) {
    XComponentHwDecoder::Instance().OnSurfaceDestroyed(comp, win);
}

extern "C" void BridgeDispatchTouch(OH_NativeXComponent* /*comp*/, void* /*win*/) {}

void NormalizeAnnexBConfigFallback(
    const uint8_t* data,
    size_t len,
    std::vector<uint8_t>* dst) noexcept {
    if (data == nullptr || len == 0 || dst == nullptr) {
        return;
    }
    dst->clear();
    if (len >= 4 && data[0] == 0 && data[1] == 0 && data[2] == 0 && data[3] == 1) {
        dst->assign(data, data + len);
    } else if (len >= 3 && data[0] == 0 && data[1] == 0 && data[2] == 1) {
        dst->reserve(len + 1);
        dst->push_back(0);
        dst->insert(dst->end(), data, data + len);
    } else {
        static constexpr uint8_t kSc[4] = {0, 0, 0, 1};
        dst->reserve(len + 4);
        dst->insert(dst->end(), kSc, kSc + 4);
        dst->insert(dst->end(), data, data + len);
    }
}

}  // namespace

XComponentHwDecoder& XComponentHwDecoder::Instance() noexcept {
    static XComponentHwDecoder inst;
    return inst;
}

void XComponentHwDecoder::OverrideApisForTesting(
    const AceXComponentApi& xcomp_api,
    const AvVdecApi& vdec_api) noexcept {
    auto& st = State();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);
    std::lock_guard<std::mutex> lock(st.mu);
    st.xcomp_api = xcomp_api;
    st.vdec_api = vdec_api;
}

void XComponentHwDecoder::ResetForTesting() noexcept {
    auto& st = State();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);
    StopAndDestroyUnderLifecycleLock();
    std::lock_guard<std::mutex> lock(st.mu);
    st.component = nullptr;
    st.native_window = nullptr;
    st.surface_width = 0;
    st.surface_height = 0;
    st.configured_width = 1920;
    st.configured_height = 1080;
    st.allocated_width = 0;
    st.allocated_height = 0;
    st.stream_width = 0;
    st.stream_height = 0;
    st.configured_fps = 120;
    st.configured_hevc = false;
    st.want_running = false;
    st.running = false;
    st.needs_config_replay = false;
    st.waiting_for_sync_frame = true;
    st.cached_avc_config.clear();
    st.cached_hevc_config.clear();
    st.free_inputs.clear();
    st.submitted_packets = 0;
    st.rendered_frames = 0;
    st.dropped_packets = 0;
    st.replayed_codec_configs = 0;
    st.stream_reconfigures = 0;
    st.last_error = 0;
}

bool XComponentHwDecoder::ProbeVdecAvailable() noexcept {
    auto& st = State();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);
    std::lock_guard<std::mutex> lock(st.mu);
    return GetMediaCoreApi().EnsureLoaded() && st.vdec_api.EnsureLoaded();
}

bool XComponentHwDecoder::AttachNativeXComponent(OH_NativeXComponent* component) noexcept {
    if (component == nullptr) {
        return false;
    }
    auto& st = State();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);
    AceXComponentApi xapi;
    OH_NativeXComponent_Callback* cb_ptr = nullptr;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        if (!st.xcomp_api.EnsureLoaded()) {
            return false;
        }
        st.component = component;
        st.xcomp_cb.OnSurfaceCreated = BridgeSurfaceCreated;
        st.xcomp_cb.OnSurfaceChanged = BridgeSurfaceChanged;
        st.xcomp_cb.OnSurfaceDestroyed = BridgeSurfaceDestroyed;
        st.xcomp_cb.DispatchTouchEvent = BridgeDispatchTouch;
        xapi = st.xcomp_api;
        cb_ptr = &st.xcomp_cb;
    }

    if (xapi.set_expected_rate_range != nullptr) {
        OH_NativeXComponent_ExpectedRateRange rate{60, 120, 120};
        (void)xapi.set_expected_rate_range(component, &rate);
    }
    return xapi.register_callback(component, cb_ptr) == kOhNatXComponentResultSuccess;
}

void XComponentHwDecoder::OnSurfaceCreated(
    OH_NativeXComponent* component,
    OHNativeWindow* window) noexcept {
    auto& st = State();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);

    uint64_t w = 0;
    uint64_t h = 0;
    FnXCompGetSize get_size_fn = nullptr;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        get_size_fn = st.xcomp_api.get_size;
    }
    if (component != nullptr && window != nullptr && get_size_fn != nullptr) {
        (void)get_size_fn(component, window, &w, &h);
    }

    bool should_start = false;
    bool try_hot_surface_switch = false;
    OH_AVCodec* active_dec = nullptr;
    FnVdecSetSurface set_surface_fn = nullptr;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        const OHNativeWindow* prev_win = st.native_window;
        st.component = component;
        st.native_window = window;
        if (w > 0 && h > 0) {
            st.surface_width = static_cast<uint32_t>(w);
            st.surface_height = static_cast<uint32_t>(h);
        }
        if (st.want_running && window != nullptr) {
            if (st.running && st.decoder != nullptr && window != prev_win &&
                st.vdec_api.set_surface != nullptr) {
                try_hot_surface_switch = true;
                active_dec = st.decoder;
                set_surface_fn = st.vdec_api.set_surface;
            } else if (!st.running || st.decoder == nullptr) {
                should_start = true;
            }
        }
    }

    if (try_hot_surface_switch && active_dec != nullptr && set_surface_fn != nullptr) {
        if (set_surface_fn(active_dec, window) == kAvErrOk) {
            return;
        }
        should_start = true;
    }
    if (should_start) {
        (void)StartOrRebindUnderLifecycleLock(false);
    }
}

void XComponentHwDecoder::OnSurfaceChanged(
    OH_NativeXComponent* component,
    OHNativeWindow* window) noexcept {
    auto& st = State();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);

    uint64_t w = 0;
    uint64_t h = 0;
    FnXCompGetSize get_size_fn = nullptr;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        get_size_fn = st.xcomp_api.get_size;
    }
    if (component != nullptr && window != nullptr && get_size_fn != nullptr) {
        (void)get_size_fn(component, window, &w, &h);
    }

    OH_AVCodec* active_dec = nullptr;
    FnVdecSetSurface set_surface_fn = nullptr;
    bool need_rebind = false;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        const OHNativeWindow* prev_win = st.native_window;
        st.component = component;
        if (window != nullptr) {
            st.native_window = window;
        }
        if (w > 0 && h > 0) {
            st.surface_width = static_cast<uint32_t>(w);
            st.surface_height = static_cast<uint32_t>(h);
        }
        if (window != nullptr && window != prev_win && st.want_running) {
            if (st.running && st.decoder != nullptr && st.vdec_api.set_surface != nullptr) {
                active_dec = st.decoder;
                set_surface_fn = st.vdec_api.set_surface;
            } else {
                need_rebind = true;
            }
        }
    }

    if (active_dec != nullptr && set_surface_fn != nullptr) {
        if (set_surface_fn(active_dec, window) != kAvErrOk) {
            need_rebind = true;
        }
    }
    if (need_rebind) {
        (void)StartOrRebindUnderLifecycleLock(false);
    }
}

void XComponentHwDecoder::OnSurfaceDestroyed(
    OH_NativeXComponent* /*component*/,
    OHNativeWindow* window) noexcept {
    auto& st = State();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);
    {
        std::lock_guard<std::mutex> lock(st.mu);
        // Ignore late destroy callbacks from an older surface after a fold/split-screen swap.
        if (window != nullptr && st.native_window != nullptr && window != st.native_window) {
            return;
        }
        st.native_window = nullptr;
        st.surface_width = 0;
        st.surface_height = 0;
        st.needs_config_replay = true;
        st.waiting_for_sync_frame = true;
    }
    // Detach and destroy decoder BEFORE returning to ArkUI so `OHNativeWindow*` is never UAF'd!
    StopAndDestroyUnderLifecycleLock();
}

int32_t XComponentHwDecoder::ConfigureAndStart(
    uint32_t width,
    uint32_t height,
    uint32_t max_fps,
    bool is_hevc) noexcept {
    auto& st = State();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);

    const uint32_t clean_w = width >= 64 ? width : 1920;
    const uint32_t clean_h = height >= 64 ? height : 1080;
    const uint32_t clean_fps = (max_fps >= 24 && max_fps <= 144) ? max_fps : 120;

    OH_NativeXComponent* comp = nullptr;
    FnXCompSetExpectedRateRange set_rate_fn = nullptr;
    bool codec_unchanged = false;
    bool has_window = false;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        if (st.running && st.configured_width == clean_w && st.configured_height == clean_h &&
            st.configured_hevc == is_hevc) {
            return 0;
        }
        codec_unchanged = st.running && (st.configured_hevc == is_hevc);
        st.configured_width = clean_w;
        st.configured_height = clean_h;
        st.configured_fps = clean_fps;
        st.configured_hevc = is_hevc;
        st.want_running = true;
        comp = st.component;
        set_rate_fn = st.xcomp_api.set_expected_rate_range;
        has_window = (st.native_window != nullptr);
    }

    if (comp != nullptr && set_rate_fn != nullptr) {
        const int32_t target = static_cast<int32_t>(clean_fps > 120 ? 120 : clean_fps);
        OH_NativeXComponent_ExpectedRateRange rate{60, 120, target};
        (void)set_rate_fn(comp, &rate);
    }

    if (!has_window) {
        // Surface not yet created by ArkUI; `OnSurfaceCreated` will start the decoder automatically.
        return 0;
    }
    return StartOrRebindUnderLifecycleLock(codec_unchanged);
}

int32_t XComponentHwDecoder::StartOrRebindUnderLifecycleLock(bool flush_if_possible) noexcept {
    auto& st = State();
    auto& core = GetMediaCoreApi();

    AvVdecApi vdec_api;
    OHNativeWindow* win = nullptr;
    uint32_t cfg_w = 1920;
    uint32_t cfg_h = 1080;
    uint32_t alloc_w = 0;
    uint32_t alloc_h = 0;
    uint32_t cfg_fps = 120;
    bool is_hevc = false;
    OH_AVCodec* existing_dec = nullptr;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        if (!core.EnsureLoaded() || !st.vdec_api.EnsureLoaded()) {
            st.last_error = -1001;
            return st.last_error;
        }
        if (st.native_window == nullptr) {
            st.last_error = -1002;
            return st.last_error;
        }
        vdec_api = st.vdec_api;
        win = st.native_window;
        cfg_w = st.configured_width;
        cfg_h = st.configured_height;
        alloc_w = st.allocated_width;
        alloc_h = st.allocated_height;
        cfg_fps = st.configured_fps;
        is_hevc = st.configured_hevc;
        if (flush_if_possible && st.running && st.decoder != nullptr) {
            existing_dec = st.decoder;
        }
    }

    auto populate_format = [&](OH_AVFormat* fmt) {
        (void)core.format_set_int(fmt, "width", static_cast<int32_t>(cfg_w));
        (void)core.format_set_int(fmt, "height", static_cast<int32_t>(cfg_h));
        (void)core.format_set_int(fmt, "pixel_format", kAvPixelFormatNv12);
        if (core.format_set_double != nullptr) {
            (void)core.format_set_double(fmt, "frame_rate", static_cast<double>(cfg_fps));
        }
        (void)core.format_set_int(fmt, "video_decoder_low_latency", 1);
    };

    // Fast path 1: Same codec & within allocated stride -> `OH_VideoDecoder_Flush` + `Start`.
    if (existing_dec != nullptr && vdec_api.flush != nullptr && cfg_w <= alloc_w &&
        cfg_h <= alloc_h) {
        {
            std::lock_guard<std::mutex> lock(st.mu);
            st.free_inputs.clear();
            st.needs_config_replay = true;
            st.waiting_for_sync_frame = true;
            st.input_cv.notify_all();
        }
        if (vdec_api.flush(existing_dec) == kAvErrOk &&
            vdec_api.start(existing_dec) == kAvErrOk) {
            TryReplayCachedCodecConfigUnderLifecycleLock();
            return 0;
        }
    }

    // Fast path 2: Same codec & resolution grew/rotated -> `OH_VideoDecoder_Reset` + `Configure`.
    if (existing_dec != nullptr && vdec_api.reset != nullptr) {
        {
            std::lock_guard<std::mutex> lock(st.mu);
            st.running = false;
            st.free_inputs.clear();
            st.input_cv.notify_all();
        }
        if (vdec_api.reset(existing_dec) == kAvErrOk) {
            OH_AVFormat* fmt = core.format_create();
            if (fmt != nullptr) {
                populate_format(fmt);
                const int32_t cfg_rc = vdec_api.configure(existing_dec, fmt);
                core.format_destroy(fmt);
                if (cfg_rc == kAvErrOk && vdec_api.set_surface(existing_dec, win) == kAvErrOk &&
                    vdec_api.prepare(existing_dec) == kAvErrOk) {
                    {
                        std::lock_guard<std::mutex> lock(st.mu);
                        st.decoder = existing_dec;
                        st.running = true;
                        st.allocated_width = cfg_w;
                        st.allocated_height = cfg_h;
                        st.needs_config_replay = true;
                        st.waiting_for_sync_frame = true;
                        st.last_error = 0;
                    }
                    if (vdec_api.start(existing_dec) == kAvErrOk) {
                        TryReplayCachedCodecConfigUnderLifecycleLock();
                        return 0;
                    }
                }
            }
        }
    }

    // Clean full recreate (stops & destroys any previous decoder outside `st.mu`)
    StopAndDestroyUnderLifecycleLock();

    const char* mime = is_hevc ? "video/hevc" : "video/avc";
    OH_AVCodec* dec = vdec_api.create_by_mime(mime);
    if (dec == nullptr) {
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = -1003;
        return st.last_error;
    }

    OH_AVCodecCallback cb{};
    cb.onError = &XComponentHwDecoder::OnCodecError;
    cb.onStreamChanged = &XComponentHwDecoder::OnCodecStreamChanged;
    cb.onNeedInputBuffer = &XComponentHwDecoder::OnCodecNeedInputBuffer;
    cb.onNewOutputBuffer = &XComponentHwDecoder::OnCodecNewOutputBuffer;
    if (vdec_api.register_callback(dec, cb, nullptr) != kAvErrOk) {
        (void)vdec_api.destroy(dec);
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = -1004;
        return st.last_error;
    }

    OH_AVFormat* fmt = core.format_create();
    if (fmt == nullptr) {
        (void)vdec_api.destroy(dec);
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = -1005;
        return st.last_error;
    }
    populate_format(fmt);
    const int32_t cfg_rc = vdec_api.configure(dec, fmt);
    core.format_destroy(fmt);
    if (cfg_rc != kAvErrOk) {
        (void)vdec_api.destroy(dec);
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = cfg_rc;
        return cfg_rc;
    }

    const int32_t surf_rc = vdec_api.set_surface(dec, win);
    if (surf_rc != kAvErrOk) {
        (void)vdec_api.destroy(dec);
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = surf_rc;
        return surf_rc;
    }

    const int32_t prep_rc = vdec_api.prepare(dec);
    if (prep_rc != kAvErrOk) {
        (void)vdec_api.destroy(dec);
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = prep_rc;
        return prep_rc;
    }

    // Publish `st.decoder` and `st.running = true` BEFORE `OH_VideoDecoder_Start` so synchronous
    // or immediate worker-thread `OnCodecNeedInputBuffer` callbacks never drop initial slots!
    {
        std::lock_guard<std::mutex> lock(st.mu);
        if (st.native_window != win || st.native_window == nullptr) {
            // Surface changed/destroyed concurrently; abort cleanly.
            win = nullptr;
        } else {
            st.free_inputs.clear();
            st.decoder = dec;
            st.running = true;
            st.allocated_width = cfg_w;
            st.allocated_height = cfg_h;
            st.needs_config_replay = true;
            st.waiting_for_sync_frame = true;
            st.last_error = 0;
        }
    }
    if (win == nullptr) {
        (void)vdec_api.destroy(dec);
        return -1002;
    }

    const int32_t start_rc = vdec_api.start(dec);
    if (start_rc != kAvErrOk) {
        {
            std::lock_guard<std::mutex> lock(st.mu);
            if (st.decoder == dec) {
                st.decoder = nullptr;
                st.running = false;
                st.free_inputs.clear();
                st.input_cv.notify_all();
            }
            st.last_error = start_rc;
        }
        (void)vdec_api.destroy(dec);
        return start_rc;
    }

    TryReplayCachedCodecConfigUnderLifecycleLock();
    return 0;
}

void XComponentHwDecoder::StopAndDestroyUnderLifecycleLock() noexcept {
    auto& st = State();
    OH_AVCodec* dec = nullptr;
    FnVdecStop stop_fn = nullptr;
    FnVdecDestroy destroy_fn = nullptr;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        st.running = false;
        st.free_inputs.clear();
        dec = st.decoder;
        st.decoder = nullptr;
        stop_fn = st.vdec_api.stop;
        destroy_fn = st.vdec_api.destroy;
        st.input_cv.notify_all();
    }
    if (dec != nullptr) {
        if (stop_fn != nullptr) {
            (void)stop_fn(dec);
        }
        if (destroy_fn != nullptr) {
            (void)destroy_fn(dec);
        }
    }
}

int32_t XComponentHwDecoder::PushBufferUnlocked(
    OH_AVCodec* expected_dec,
    const uint8_t* payload,
    size_t payload_len,
    int64_t pts_us,
    uint32_t flags) noexcept {
    auto& st = State();
    auto& core = GetMediaCoreApi();

    FreeInputSlot slot{};
    FnVdecPushInputBuffer push_fn = nullptr;
    {
        std::unique_lock<std::mutex> lock(st.mu);
        if (st.free_inputs.empty() && st.running && st.decoder == expected_dec) {
            st.input_cv.wait_for(
                lock,
                std::chrono::milliseconds(8),
                [&] { return !st.free_inputs.empty() || !st.running || st.decoder != expected_dec; });
        }
        if (!st.running || st.decoder != expected_dec || st.free_inputs.empty()) {
            return -2;
        }
        slot = st.free_inputs.front();
        st.free_inputs.pop_front();
        push_fn = st.vdec_api.push_input;
    }

    uint8_t* dst = core.buffer_get_addr(slot.buffer);
    const int32_t cap = core.buffer_get_capacity != nullptr
                            ? core.buffer_get_capacity(slot.buffer)
                            : static_cast<int32_t>(payload_len);
    if (dst == nullptr || cap <= 0 || static_cast<size_t>(cap) < payload_len) {
        // Return unused slot to front of queue if payload exceeded buffer capacity
        std::lock_guard<std::mutex> lock(st.mu);
        if (st.running && st.decoder == expected_dec) {
            st.free_inputs.push_front(slot);
        }
        return -3;
    }

    std::memcpy(dst, payload, payload_len);
    OH_AVCodecBufferAttr attr{};
    attr.pts = pts_us;
    attr.size = static_cast<int32_t>(payload_len);
    attr.offset = 0;
    attr.flags = flags;
    (void)core.buffer_set_attr(slot.buffer, &attr);

    const int32_t push_rc = push_fn(expected_dec, slot.index);
    if (push_rc != kAvErrOk) {
        std::lock_guard<std::mutex> lock(st.mu);
        st.last_error = push_rc;
        return push_rc;
    }
    return 0;
}

void XComponentHwDecoder::TryReplayCachedCodecConfigUnderLifecycleLock() noexcept {
    auto& st = State();
    OH_AVCodec* dec = nullptr;
    std::vector<uint8_t> cfg_copy;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        if (!st.running || st.decoder == nullptr || !st.needs_config_replay ||
            st.free_inputs.empty()) {
            return;
        }
        const auto& src = st.configured_hevc ? st.cached_hevc_config : st.cached_avc_config;
        if (src.empty()) {
            return;
        }
        dec = st.decoder;
        cfg_copy = src;
    }

    if (PushBufferUnlocked(dec, cfg_copy.data(), cfg_copy.size(), 0, kAvCodecBufferFlagsCodecData) ==
        0) {
        std::lock_guard<std::mutex> lock(st.mu);
        if (st.decoder == dec) {
            st.needs_config_replay = false;
            ++st.replayed_codec_configs;
            ++st.submitted_packets;
        }
    }
}

int32_t XComponentHwDecoder::DecodeAnnexBPacket(
    const uint8_t* data,
    size_t len,
    int64_t pts_us,
    bool is_keyframe,
    bool is_codec_config,
    bool is_hevc) noexcept {
    if (data == nullptr || len == 0) {
        return -1;
    }

    std::vector<uint8_t> extracted_params;
    const AnnexBInspection info = InspectAndExtractAnnexB(data, len, is_hevc, &extracted_params);
    if (is_codec_config && extracted_params.empty() && !info.has_vcl_slice) {
        NormalizeAnnexBConfigFallback(data, len, &extracted_params);
    }

    auto& st = State();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);

    bool need_rebind = false;
    bool flush_same_codec = false;
    bool surface_available = false;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        st.want_running = true;
        if (!extracted_params.empty()) {
            auto& cache_dst = is_hevc ? st.cached_hevc_config : st.cached_avc_config;
            if (cache_dst != extracted_params) {
                cache_dst = extracted_params;
            }
        }
        surface_available = (st.native_window != nullptr);

        if (st.configured_hevc != is_hevc) {
            st.configured_hevc = is_hevc;
            need_rebind = true;
            flush_same_codec = false;
        }
        if (info.sps_width >= 64 && info.sps_height >= 64 &&
            (info.sps_width != st.configured_width || info.sps_height != st.configured_height)) {
            const bool was_running = st.running && (st.decoder != nullptr);
            st.configured_width = info.sps_width;
            st.configured_height = info.sps_height;
            if (was_running) {
                ++st.stream_reconfigures;
                need_rebind = true;
                flush_same_codec = !need_rebind || (st.configured_hevc == is_hevc);
            }
        }
        if (!st.running || st.decoder == nullptr) {
            need_rebind = true;
        }
    }

    // Pure `CODEC_DATA` while surface is temporarily destroyed (e.g., fold transition): cached
    // parameter sets are safely stored and will be replayed as soon as `OnSurfaceCreated` fires!
    if (!surface_available) {
        if (is_codec_config && !info.has_vcl_slice) {
            return 0;
        }
        std::lock_guard<std::mutex> lock(st.mu);
        ++st.dropped_packets;
        return -1002;
    }

    if (need_rebind) {
        const int32_t rc = StartOrRebindUnderLifecycleLock(flush_same_codec);
        if (rc != 0) {
            std::lock_guard<std::mutex> lock(st.mu);
            ++st.dropped_packets;
            return rc;
        }
    }

    // If this packet is pure parameter sets (`CODEC_DATA`), push it directly and clear replay flag.
    if (is_codec_config && !info.has_vcl_slice) {
        OH_AVCodec* dec = nullptr;
        {
            std::lock_guard<std::mutex> lock(st.mu);
            dec = st.decoder;
        }
        const int32_t rc = PushBufferUnlocked(dec, data, len, pts_us, kAvCodecBufferFlagsCodecData);
        std::lock_guard<std::mutex> lock(st.mu);
        if (rc == 0) {
            st.needs_config_replay = false;
            ++st.submitted_packets;
        } else {
            ++st.dropped_packets;
        }
        return rc;
    }

    const bool effective_key = is_keyframe || info.has_sync_slice;
    OH_AVCodec* active_dec = nullptr;
    std::vector<uint8_t> replay_cfg;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        if (st.waiting_for_sync_frame && !effective_key) {
            // Drop orphan P-frames after surface recreate until a sync frame arrives.
            ++st.dropped_packets;
            return -4;
        }
        active_dec = st.decoder;
        if (st.needs_config_replay) {
            const auto& cached = is_hevc ? st.cached_hevc_config : st.cached_avc_config;
            if (!cached.empty()) {
                replay_cfg = cached;
            }
        }
    }

    // Ensure cached `SPS/PPS` (`VPS/SPS/PPS`) is fed BEFORE the first IDR after surface recreate!
    if (!replay_cfg.empty()) {
        if (PushBufferUnlocked(
                active_dec,
                replay_cfg.data(),
                replay_cfg.size(),
                pts_us,
                kAvCodecBufferFlagsCodecData) == 0) {
            std::lock_guard<std::mutex> lock(st.mu);
            if (st.decoder == active_dec) {
                st.needs_config_replay = false;
                ++st.replayed_codec_configs;
                ++st.submitted_packets;
            }
        }
    }

    uint32_t attr_flags = kAvCodecBufferFlagsNone;
    if (effective_key) {
        attr_flags |= kAvCodecBufferFlagsSyncFrame;
    }
    if (is_codec_config) {
        attr_flags |= kAvCodecBufferFlagsCodecData;
    }

    const int32_t push_rc = PushBufferUnlocked(active_dec, data, len, pts_us, attr_flags);
    {
        std::lock_guard<std::mutex> lock(st.mu);
        if (push_rc != 0) {
            ++st.dropped_packets;
            return push_rc;
        }
        if (effective_key) {
            st.waiting_for_sync_frame = false;
            if (info.HasCompleteParameterSets(is_hevc)) {
                st.needs_config_replay = false;
            }
        }
        ++st.submitted_packets;
    }
    return 0;
}

void XComponentHwDecoder::StopDecoder() noexcept {
    auto& st = State();
    std::lock_guard<std::mutex> life_lock(st.lifecycle_mu);
    {
        std::lock_guard<std::mutex> lock(st.mu);
        st.want_running = false;
    }
    StopAndDestroyUnderLifecycleLock();
}

HwDecoderStats XComponentHwDecoder::GetStats() const noexcept {
    auto& st = State();
    std::lock_guard<std::mutex> lock(st.mu);
    HwDecoderStats out{};
    out.vdec_supported = GetMediaCoreApi().EnsureLoaded() && st.vdec_api.EnsureLoaded();
    out.surface_ready = st.native_window != nullptr;
    out.decoder_running = st.running;
    out.is_hevc = st.configured_hevc;
    const auto& cfg = st.configured_hevc ? st.cached_hevc_config : st.cached_avc_config;
    out.codec_config_cached = !cfg.empty();
    out.width = st.stream_width > 0
                    ? st.stream_width
                    : (st.configured_width > 0 ? st.configured_width : st.surface_width);
    out.height = st.stream_height > 0
                     ? st.stream_height
                     : (st.configured_height > 0 ? st.configured_height : st.surface_height);
    out.target_fps = st.configured_fps;
    out.submitted_packets = st.submitted_packets;
    out.rendered_frames = st.rendered_frames;
    out.dropped_packets = st.dropped_packets;
    out.replayed_codec_configs = st.replayed_codec_configs;
    out.stream_reconfigures = st.stream_reconfigures;
    out.last_error = st.last_error;
    return out;
}

void XComponentHwDecoder::OnCodecError(
    OH_AVCodec* codec,
    int32_t errorCode,
    void* /*userData*/) noexcept {
    auto& st = State();
    std::lock_guard<std::mutex> lock(st.mu);
    if (st.decoder != nullptr && st.decoder != codec) {
        return;
    }
    st.last_error = errorCode;
}

void XComponentHwDecoder::OnCodecStreamChanged(
    OH_AVCodec* codec,
    OH_AVFormat* format,
    void* /*userData*/) noexcept {
    auto& st = State();
    std::lock_guard<std::mutex> lock(st.mu);
    if (!st.running || st.decoder != codec) {
        return;
    }
    auto& core = GetMediaCoreApi();
    if (format != nullptr && core.format_get_int != nullptr) {
        int32_t w = 0;
        int32_t h = 0;
        if ((!core.format_get_int(format, "video_picture_width", &w) || w <= 0)) {
            (void)core.format_get_int(format, "width", &w);
        }
        if ((!core.format_get_int(format, "video_picture_height", &h) || h <= 0)) {
            (void)core.format_get_int(format, "height", &h);
        }
        if (w > 0 && h > 0) {
            const uint32_t nw = static_cast<uint32_t>(w);
            const uint32_t nh = static_cast<uint32_t>(h);
            if (nw != st.stream_width || nh != st.stream_height) {
                ++st.stream_reconfigures;
            }
            st.stream_width = nw;
            st.stream_height = nh;
            st.configured_width = nw;
            st.configured_height = nh;
        }
    }
}

void XComponentHwDecoder::OnCodecNeedInputBuffer(
    OH_AVCodec* codec,
    uint32_t index,
    OH_AVBuffer* buffer,
    void* /*userData*/) noexcept {
    auto& st = State();
    std::lock_guard<std::mutex> lock(st.mu);
    if (!st.running || st.decoder != codec || buffer == nullptr) {
        return;
    }
    st.free_inputs.push_back(FreeInputSlot{index, buffer});
    st.input_cv.notify_one();
}

void XComponentHwDecoder::OnCodecNewOutputBuffer(
    OH_AVCodec* codec,
    uint32_t index,
    OH_AVBuffer* buffer,
    void* /*userData*/) noexcept {
    auto& st = State();
    FnVdecRenderOutputBuffer render_fn = nullptr;
    FnVdecFreeOutputBuffer free_fn = nullptr;
    bool has_surface = false;
    {
        std::lock_guard<std::mutex> lock(st.mu);
        if (!st.running || st.decoder != codec) {
            return;
        }
        render_fn = st.vdec_api.render_output;
        free_fn = st.vdec_api.free_output;
        has_surface = (st.native_window != nullptr);
    }

    OH_AVCodecBufferAttr attr{};
    if (buffer != nullptr && GetMediaCoreApi().buffer_get_attr != nullptr) {
        (void)GetMediaCoreApi().buffer_get_attr(buffer, &attr);
    }
    if ((attr.flags & kAvCodecBufferFlagsEos) != 0 || !has_surface) {
        if (free_fn != nullptr) {
            (void)free_fn(codec, index);
        }
        return;
    }

    // Zero-copy render straight onto `XComponent`'s `OHNativeWindow*`!
    if (render_fn != nullptr && render_fn(codec, index) == kAvErrOk) {
        std::lock_guard<std::mutex> lock(st.mu);
        if (st.decoder == codec) {
            ++st.rendered_frames;
        }
    } else if (free_fn != nullptr) {
        (void)free_fn(codec, index);
    }
}

}  // namespace kuku_ohos
