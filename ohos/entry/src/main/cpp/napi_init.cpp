// OpenHarmony N-API Module Entry (`libkuku_ohos_ndk.so`) for H2 / H3 / H4 Native Engines.
//
// Exposes:
// 1. `__OH_NATIVEXCOMPONENT_OBJ__` automatic surface binding (`XComponent` `libraryname: 'kuku_ohos_ndk'`)
// 2. `initDeviceCapabilities(deviceType)` — probes H2/H3/H4 NDK libraries & enforces `2in1` gate
// 3. `configureHwDecoder(width, height, maxFps, isHevc)` / `decodeAnnexBFrame(bytes, ptsUs, isKey, isCfg, isHevc)` / `stopHwDecoder()` / `getHwDecoderStats()`
// 4. `startScreenCapture(width, height, fps, bitrateBps)` / `stopScreenCapture()` / `requestKeyFrame()` / `getScreenCaptureStats()`
// 5. `requestPcInputInjection()` / `queryPcInputInjectionStatus()` / `getPcInputStats()`

#include <napi/native_api.h>

#include <cstdint>
#include <cstdio>

#include "ohos_ndk_abi.h"
#include "pc_input_injector.h"
#include "screencapture_venc.h"
#include "vdec_xcomponent.h"

namespace kuku_ohos {

RustCoreBridgeApi& GetRustBridge() noexcept {
    static RustCoreBridgeApi inst;
    return inst;
}

AvMediaCoreApi& GetMediaCoreApi() noexcept {
    static AvMediaCoreApi inst;
    return inst;
}

namespace {

napi_value MakeInt32(napi_env env, int32_t v) {
    napi_value out = nullptr;
    napi_create_int32(env, v, &out);
    return out;
}

napi_value MakeBool(napi_env env, bool v) {
    napi_value out = nullptr;
    napi_get_boolean(env, v, &out);
    return out;
}

napi_value MakeString(napi_env env, const char* s) {
    napi_value out = nullptr;
    napi_create_string_utf8(env, s, NAPI_AUTO_LENGTH, &out);
    return out;
}

void TryBindExportedXComponent(napi_env env, napi_value exports) {
    if (env == nullptr || exports == nullptr) {
        return;
    }
    bool has_prop = false;
    if (napi_has_named_property(env, exports, "__OH_NATIVEXCOMPONENT_OBJ__", &has_prop) != napi_ok ||
        !has_prop) {
        return;
    }
    napi_value export_instance = nullptr;
    if (napi_get_named_property(env, exports, "__OH_NATIVEXCOMPONENT_OBJ__", &export_instance) !=
        napi_ok) {
        return;
    }
    OH_NativeXComponent* native_xcomp = nullptr;
    if (napi_unwrap(env, export_instance, reinterpret_cast<void**>(&native_xcomp)) == napi_ok &&
        native_xcomp != nullptr) {
        (void)XComponentHwDecoder::Instance().AttachNativeXComponent(native_xcomp);
    }
}

napi_value JsInitDeviceCapabilities(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value argv[1] = {nullptr};
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);

    char dev_type[32] = "phone";
    if (argc >= 1 && argv[0] != nullptr) {
        size_t copied = 0;
        napi_get_value_string_utf8(env, argv[0], dev_type, sizeof(dev_type), &copied);
        dev_type[sizeof(dev_type) - 1] = '\0';
    }

    const bool vdec_ok = XComponentHwDecoder::Instance().ProbeVdecAvailable();
    const bool cap_ok = ScreenCaptureHwPipeline::Instance().ProbeSupported();
    PcInputInjector::Instance().SetDeviceType(dev_type);
    const auto pc_st = PcInputInjector::Instance().GetStatus();

    char json_buf[256];
    std::snprintf(
        json_buf,
        sizeof(json_buf),
        "{\"deviceType\":\"%s\",\"hwVdecSupported\":%s,\"screenCaptureSupported\":%s,"
        "\"is2in1\":%s,\"pcInputAuthorized\":%s}",
        dev_type,
        vdec_ok ? "true" : "false",
        cap_ok ? "true" : "false",
        pc_st.is_2in1_device ? "true" : "false",
        pc_st.authorized ? "true" : "false");
    return MakeString(env, json_buf);
}

napi_value JsConfigureHwDecoder(napi_env env, napi_callback_info info) {
    size_t argc = 4;
    napi_value argv[4] = {nullptr};
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);

    int32_t w = 1920;
    int32_t h = 1080;
    int32_t fps = 120;
    bool is_hevc = false;
    if (argc >= 1) napi_get_value_int32(env, argv[0], &w);
    if (argc >= 2) napi_get_value_int32(env, argv[1], &h);
    if (argc >= 3) napi_get_value_int32(env, argv[2], &fps);
    if (argc >= 4) napi_get_value_bool(env, argv[3], &is_hevc);

    const int32_t rc = XComponentHwDecoder::Instance().ConfigureAndStart(
        static_cast<uint32_t>(w > 0 ? w : 1920),
        static_cast<uint32_t>(h > 0 ? h : 1080),
        static_cast<uint32_t>(fps > 0 ? fps : 120),
        is_hevc);
    return MakeInt32(env, rc);
}

napi_value JsDecodeAnnexBFrame(napi_env env, napi_callback_info info) {
    size_t argc = 5;
    napi_value argv[5] = {nullptr};
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    if (argc < 1 || argv[0] == nullptr) {
        return MakeInt32(env, -1);
    }

    napi_typedarray_type ta_type = napi_uint8_array;
    size_t byte_len = 0;
    void* raw_data = nullptr;
    napi_value arraybuf = nullptr;
    size_t byte_off = 0;
    if (napi_get_typedarray_info(
            env, argv[0], &ta_type, &byte_len, &raw_data, &arraybuf, &byte_off) != napi_ok ||
        raw_data == nullptr || byte_len == 0) {
        return MakeInt32(env, -2);
    }

    int64_t pts_us = 0;
    bool is_keyframe = false;
    bool is_codec_cfg = false;
    bool is_hevc = false;
    if (argc >= 2) napi_get_value_int64(env, argv[1], &pts_us);
    if (argc >= 3) napi_get_value_bool(env, argv[2], &is_keyframe);
    if (argc >= 4) napi_get_value_bool(env, argv[3], &is_codec_cfg);
    if (argc >= 5) napi_get_value_bool(env, argv[4], &is_hevc);

    const int32_t rc = XComponentHwDecoder::Instance().DecodeAnnexBPacket(
        static_cast<const uint8_t*>(raw_data),
        byte_len,
        pts_us,
        is_keyframe,
        is_codec_cfg,
        is_hevc);
    return MakeInt32(env, rc);
}

napi_value JsStopHwDecoder(napi_env env, napi_callback_info /*info*/) {
    XComponentHwDecoder::Instance().StopDecoder();
    return MakeBool(env, true);
}

napi_value JsGetHwDecoderStats(napi_env env, napi_callback_info /*info*/) {
    const auto st = XComponentHwDecoder::Instance().GetStats();
    char buf[512];
    std::snprintf(
        buf,
        sizeof(buf),
        "{\"vdecSupported\":%s,\"surfaceReady\":%s,\"decoderRunning\":%s,\"isHevc\":%s,"
        "\"codecConfigCached\":%s,\"width\":%u,\"height\":%u,\"targetFps\":%u,"
        "\"submittedPackets\":%llu,\"renderedFrames\":%llu,\"droppedPackets\":%llu,"
        "\"replayedCodecConfigs\":%llu,\"streamReconfigures\":%llu,\"lastError\":%d}",
        st.vdec_supported ? "true" : "false",
        st.surface_ready ? "true" : "false",
        st.decoder_running ? "true" : "false",
        st.is_hevc ? "true" : "false",
        st.codec_config_cached ? "true" : "false",
        st.width,
        st.height,
        st.target_fps,
        static_cast<unsigned long long>(st.submitted_packets),
        static_cast<unsigned long long>(st.rendered_frames),
        static_cast<unsigned long long>(st.dropped_packets),
        static_cast<unsigned long long>(st.replayed_codec_configs),
        static_cast<unsigned long long>(st.stream_reconfigures),
        st.last_error);
    return MakeString(env, buf);
}

napi_value JsStartScreenCapture(napi_env env, napi_callback_info info) {
    size_t argc = 4;
    napi_value argv[4] = {nullptr};
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);

    int32_t w = 1080;
    int32_t h = 2400;
    int32_t fps = 60;
    int32_t bps = 8000000;
    if (argc >= 1) napi_get_value_int32(env, argv[0], &w);
    if (argc >= 2) napi_get_value_int32(env, argv[1], &h);
    if (argc >= 3) napi_get_value_int32(env, argv[2], &fps);
    if (argc >= 4) napi_get_value_int32(env, argv[3], &bps);

    const int32_t rc = ScreenCaptureHwPipeline::Instance().Start(
        static_cast<uint32_t>(w > 0 ? w : 1080),
        static_cast<uint32_t>(h > 0 ? h : 2400),
        static_cast<uint32_t>(fps > 0 ? fps : 60),
        static_cast<uint32_t>(bps > 0 ? bps : 8000000));
    return MakeInt32(env, rc);
}

napi_value JsStopScreenCapture(napi_env env, napi_callback_info /*info*/) {
    ScreenCaptureHwPipeline::Instance().Stop();
    return MakeBool(env, true);
}

napi_value JsRequestKeyFrame(napi_env env, napi_callback_info /*info*/) {
    return MakeInt32(env, ScreenCaptureHwPipeline::Instance().RequestImmediateKeyframe());
}

napi_value JsGetScreenCaptureStats(napi_env env, napi_callback_info /*info*/) {
    const auto st = ScreenCaptureHwPipeline::Instance().GetStats();
    char buf[512];
    std::snprintf(
        buf,
        sizeof(buf),
        "{\"supported\":%s,\"active\":%s,\"userCanceled\":%s,\"inPrivateScene\":%s,"
        "\"codecDataCached\":%s,\"width\":%u,\"height\":%u,\"fps\":%u,\"bitrateBps\":%u,"
        "\"encodedFrames\":%llu,\"keyframes\":%llu,\"prependedKeyframes\":%llu,"
        "\"lastStateCode\":%d,\"lastError\":%d}",
        st.supported ? "true" : "false",
        st.active ? "true" : "false",
        st.user_canceled ? "true" : "false",
        st.in_private_scene ? "true" : "false",
        st.codec_data_cached ? "true" : "false",
        st.width,
        st.height,
        st.fps,
        st.bitrate_bps,
        static_cast<unsigned long long>(st.encoded_frames),
        static_cast<unsigned long long>(st.keyframes),
        static_cast<unsigned long long>(st.prepended_keyframes),
        st.last_state_code,
        st.last_error);
    return MakeString(env, buf);
}

napi_value JsRequestPcInputInjection(napi_env env, napi_callback_info /*info*/) {
    return MakeInt32(env, PcInputInjector::Instance().RequestAuthorization());
}

napi_value JsQueryPcInputInjectionStatus(napi_env env, napi_callback_info /*info*/) {
    return MakeInt32(env, PcInputInjector::Instance().QueryAuthorizationStatus());
}

napi_value JsReleasePcModifiers(napi_env env, napi_callback_info /*info*/) {
    PcInputInjector::Instance().ReleaseAllHeldInputs();
    return MakeBool(env, true);
}

napi_value JsUpdatePcDisplayGeometry(napi_env env, napi_callback_info info) {
    size_t argc = 8;
    napi_value argv[8] = {nullptr};
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);

    int32_t ox = 0;
    int32_t oy = 0;
    int32_t w = 1920;
    int32_t h = 1280;
    int32_t vx = 0;
    int32_t vy = 0;
    int32_t vw = 1920;
    int32_t vh = 1280;
    if (argc >= 1) napi_get_value_int32(env, argv[0], &ox);
    if (argc >= 2) napi_get_value_int32(env, argv[1], &oy);
    if (argc >= 3) napi_get_value_int32(env, argv[2], &w);
    if (argc >= 4) napi_get_value_int32(env, argv[3], &h);
    vx = ox;
    vy = oy;
    vw = w;
    vh = h;
    if (argc >= 5) napi_get_value_int32(env, argv[4], &vx);
    if (argc >= 6) napi_get_value_int32(env, argv[5], &vy);
    if (argc >= 7) napi_get_value_int32(env, argv[6], &vw);
    if (argc >= 8) napi_get_value_int32(env, argv[7], &vh);

    PcInputInjector::Instance().SetDisplayGeometry(
        ox,
        oy,
        static_cast<uint32_t>(w > 0 ? w : 1920),
        static_cast<uint32_t>(h > 0 ? h : 1280),
        vx,
        vy,
        static_cast<uint32_t>(vw > 0 ? vw : 1920),
        static_cast<uint32_t>(vh > 0 ? vh : 1280));
    return MakeBool(env, true);
}

napi_value JsGetPcInputStats(napi_env env, napi_callback_info /*info*/) {
    const auto st = PcInputInjector::Instance().GetStatus();
    char buf[384];
    std::snprintf(
        buf,
        sizeof(buf),
        "{\"is2in1\":%s,\"ohinputLoaded\":%s,\"authorized\":%s,\"authStatusCode\":%d,"
        "\"displayOriginX\":%d,\"displayOriginY\":%d,\"displayWidth\":%u,\"displayHeight\":%u,"
        "\"injectedEvents\":%llu,\"releasedModifiers\":%llu,\"lastError\":%d}",
        st.is_2in1_device ? "true" : "false",
        st.ohinput_loaded ? "true" : "false",
        st.authorized ? "true" : "false",
        st.auth_status_code,
        st.display_origin_x,
        st.display_origin_y,
        st.display_width,
        st.display_height,
        static_cast<unsigned long long>(st.injected_events),
        static_cast<unsigned long long>(st.released_modifiers),
        st.last_error);
    return MakeString(env, buf);
}

napi_value RegisterOhosNdkModule(napi_env env, napi_value exports) {
    TryBindExportedXComponent(env, exports);

    const napi_property_descriptor props[] = {
        {"initDeviceCapabilities", nullptr, JsInitDeviceCapabilities, nullptr, nullptr, nullptr,
         napi_default, nullptr},
        {"configureHwDecoder", nullptr, JsConfigureHwDecoder, nullptr, nullptr, nullptr,
         napi_default, nullptr},
        {"decodeAnnexBFrame", nullptr, JsDecodeAnnexBFrame, nullptr, nullptr, nullptr,
         napi_default, nullptr},
        {"stopHwDecoder", nullptr, JsStopHwDecoder, nullptr, nullptr, nullptr, napi_default,
         nullptr},
        {"getHwDecoderStats", nullptr, JsGetHwDecoderStats, nullptr, nullptr, nullptr,
         napi_default, nullptr},
        {"startScreenCapture", nullptr, JsStartScreenCapture, nullptr, nullptr, nullptr,
         napi_default, nullptr},
        {"stopScreenCapture", nullptr, JsStopScreenCapture, nullptr, nullptr, nullptr,
         napi_default, nullptr},
        {"requestKeyFrame", nullptr, JsRequestKeyFrame, nullptr, nullptr, nullptr, napi_default,
         nullptr},
        {"getScreenCaptureStats", nullptr, JsGetScreenCaptureStats, nullptr, nullptr, nullptr,
         napi_default, nullptr},
        {"requestPcInputInjection", nullptr, JsRequestPcInputInjection, nullptr, nullptr, nullptr,
         napi_default, nullptr},
        {"queryPcInputInjectionStatus", nullptr, JsQueryPcInputInjectionStatus, nullptr, nullptr,
         nullptr, napi_default, nullptr},
        {"releasePcModifiers", nullptr, JsReleasePcModifiers, nullptr, nullptr, nullptr,
         napi_default, nullptr},
        {"updatePcDisplayGeometry", nullptr, JsUpdatePcDisplayGeometry, nullptr, nullptr, nullptr,
         napi_default, nullptr},
        {"getPcInputStats", nullptr, JsGetPcInputStats, nullptr, nullptr, nullptr, napi_default,
         nullptr},
    };
    napi_define_properties(env, exports, sizeof(props) / sizeof(props[0]), props);
    return exports;
}

}  // namespace
}  // namespace kuku_ohos

extern "C" {

static napi_module g_kuku_ohos_ndk_module = {
    1,
    0,
    nullptr,
    kuku_ohos::RegisterOhosNdkModule,
    "kuku_ohos_ndk",
    nullptr,
    {nullptr},
};

__attribute__((constructor)) void RegisterKukuOhosNdkModule(void) {
    napi_module_register(&g_kuku_ohos_ndk_module);
}

}  // extern "C"
