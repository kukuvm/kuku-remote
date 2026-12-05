#ifndef KUKU_OHOS_NDK_ABI_H
#define KUKU_OHOS_NDK_ABI_H

// Official OpenHarmony Native API ABI layouts & dynamic `dlopen`/`dlsym` symbol tables
// (`docs/12-HARMONYOS-REMOTE-ARCHITECTURE.md` H2 / H3 / H4).
//
// Why `dlopen`/`dlsym`:
// 1. HarmonyOS NEXT single-package (`com.kukuvm.remote.hm`) targets `compatibleSdkVersion: 5.0.0(12)`
//    across `phone`, `tablet`, and `2in1` (HarmonyOS PC).
// 2. `libohinput.so` (`OH_Input_RequestInjection`, `OH_Input_InjectMouseEventGlobal`, etc.) only
//    authorizes global injection on `2in1` PCs and newer API levels; resolving via `dlopen` ensures
//    zero ELF loader (`DT_NEEDED`) crash on retail HarmonyOS NEXT phones/tablets.

#include <cstddef>
#include <cstdint>
#include <dlfcn.h>

namespace kuku_ohos {

template <typename FnPtr>
inline bool LoadSym(void* handle, const char* symbol, FnPtr* out) noexcept {
    if (handle == nullptr || out == nullptr) {
        return false;
    }
    void* raw = ::dlsym(handle, symbol);
    if (raw == nullptr) {
        *out = nullptr;
        return false;
    }
    *out = reinterpret_cast<FnPtr>(raw);
    return true;
}

// ============================================================================
// 1. Rust `libkuku_remote_ohos.so` C ABI Bridge
// ============================================================================

constexpr uint32_t kOhosFrameFlagKeyframe = 1u << 0;
constexpr uint32_t kOhosFrameFlagHevc = 1u << 1;
constexpr uint32_t kOhosFrameFlagCodecConfig = 1u << 2;

constexpr uint8_t kOhosInputKindMouse = 1;
constexpr uint8_t kOhosInputKindWheel = 2;
constexpr uint8_t kOhosInputKindKey = 3;
constexpr uint8_t kOhosInputKindTouch = 4;
constexpr uint8_t kOhosInputKindReleaseAll = 5;

constexpr uint8_t kOhosMouseFlagRelative = 1u << 0;
constexpr uint8_t kOhosMouseFlagNormalized = 1u << 1;

extern "C" {

struct OhosInjectedInputEvent {
    uint8_t kind;
    uint8_t flags;
    uint8_t modifiers;
    uint8_t lock_flags;
    uint32_t code_or_buttons;
    int32_t x_or_dx;
    int32_t y_or_dy;
    float wheel_dx;
    float wheel_dy;
    int32_t slot_or_finger;
};

using OhosInputInjectFn = int32_t (*)(const OhosInjectedInputEvent* ev);
using OhosRequestKeyframeFn = int32_t (*)();

using FnPushCapturedEncodedFrame = uint32_t (*)(
    const uint8_t* data,
    size_t len,
    uint32_t width,
    uint32_t height,
    uint16_t rotation_deg,
    uint32_t flags);

using FnUpdateNativeCapabilities = void (*)(
    int32_t screen_capture_supported,
    int32_t screen_capture_active,
    int32_t input_injection_authorized,
    uint32_t width,
    uint32_t height,
    uint32_t refresh_hz);

using FnRegisterInputInjector = void (*)(OhosInputInjectFn cb);
using FnSetKeyframeRequester = void (*)(OhosRequestKeyframeFn cb);

}  // extern "C"

struct RustCoreBridgeApi {
    void* handle = nullptr;
    FnPushCapturedEncodedFrame push_frame = nullptr;
    FnUpdateNativeCapabilities update_caps = nullptr;
    FnRegisterInputInjector register_injector = nullptr;
    FnSetKeyframeRequester set_keyframe_requester = nullptr;

    bool EnsureLoaded() noexcept {
        if (push_frame != nullptr && update_caps != nullptr) {
            return true;
        }
#ifdef RTLD_NOLOAD
        handle = ::dlopen("libkuku_remote_ohos.so", RTLD_LAZY | RTLD_NOLOAD);
#endif
        if (handle == nullptr) {
            handle = ::dlopen("libkuku_remote_ohos.so", RTLD_LAZY | RTLD_LOCAL);
        }
        if (handle == nullptr) {
            return false;
        }
        LoadSym(handle, "kuku_ohos_push_captured_encoded_frame", &push_frame);
        LoadSym(handle, "kuku_ohos_update_native_capabilities", &update_caps);
        LoadSym(handle, "kuku_ohos_register_input_injector", &register_injector);
        LoadSym(handle, "kuku_ohos_set_keyframe_requester", &set_keyframe_requester);
        return push_frame != nullptr && update_caps != nullptr;
    }
};

RustCoreBridgeApi& GetRustBridge() noexcept;

// ============================================================================
// 2. `libace_ndk.z.so` — `OH_NativeXComponent` 120Hz Surface Lifecycle (`H2`)
// ============================================================================

extern "C" {

struct OH_NativeXComponent;
using OHNativeWindow = void;

constexpr uint32_t kOhXComponentIdLenMax = 128;
constexpr int32_t kOhNatXComponentResultSuccess = 0;

struct OH_NativeXComponent_Callback {
    void (*OnSurfaceCreated)(OH_NativeXComponent* component, void* window);
    void (*OnSurfaceChanged)(OH_NativeXComponent* component, void* window);
    void (*OnSurfaceDestroyed)(OH_NativeXComponent* component, void* window);
    void (*DispatchTouchEvent)(OH_NativeXComponent* component, void* window);
};

struct OH_NativeXComponent_ExpectedRateRange {
    int32_t min;
    int32_t max;
    int32_t expected;
};

using FnXCompGetId = int32_t (*)(OH_NativeXComponent* component, char* id, uint64_t* size);
using FnXCompGetSize = int32_t (*)(
    OH_NativeXComponent* component,
    const void* window,
    uint64_t* width,
    uint64_t* height);
using FnXCompRegisterCallback = int32_t (*)(
    OH_NativeXComponent* component,
    OH_NativeXComponent_Callback* callback);
using FnXCompSetExpectedRateRange = int32_t (*)(
    OH_NativeXComponent* component,
    OH_NativeXComponent_ExpectedRateRange* range);

}  // extern "C"

struct AceXComponentApi {
    void* handle = nullptr;
    FnXCompGetId get_id = nullptr;
    FnXCompGetSize get_size = nullptr;
    FnXCompRegisterCallback register_callback = nullptr;
    FnXCompSetExpectedRateRange set_expected_rate_range = nullptr;

    bool EnsureLoaded() noexcept {
        if (register_callback != nullptr) {
            return true;
        }
        handle = ::dlopen("libace_ndk.z.so", RTLD_LAZY | RTLD_LOCAL);
        if (handle == nullptr) {
            return false;
        }
        LoadSym(handle, "OH_NativeXComponent_GetXComponentId", &get_id);
        LoadSym(handle, "OH_NativeXComponent_GetXComponentSize", &get_size);
        LoadSym(handle, "OH_NativeXComponent_RegisterCallback", &register_callback);
        LoadSym(handle, "OH_NativeXComponent_SetExpectedFrameRateRange", &set_expected_rate_range);
        return register_callback != nullptr && get_size != nullptr;
    }
};

// ============================================================================
// 3. `libnative_media_*.so` — `OH_VideoDecoder` (`H2`) & `OH_VideoEncoder` (`H3`)
// ============================================================================

extern "C" {

struct OH_AVCodec;
struct OH_AVFormat;
struct OH_AVBuffer;

constexpr int32_t kAvErrOk = 0;
constexpr int32_t kAvPixelFormatNv12 = 2;
constexpr int32_t kAvPixelFormatRgba = 3;
constexpr int32_t kAvPixelFormatSurfaceFormat = 4;
constexpr int32_t kVideoEncodeBitrateModeCbr = 0;

constexpr uint32_t kAvCodecBufferFlagsNone = 0;
constexpr uint32_t kAvCodecBufferFlagsEos = 1u << 0;
constexpr uint32_t kAvCodecBufferFlagsSyncFrame = 1u << 1;
constexpr uint32_t kAvCodecBufferFlagsIncompleteFrame = 1u << 2;
constexpr uint32_t kAvCodecBufferFlagsCodecData = 1u << 3;

struct OH_AVCodecBufferAttr {
    int64_t pts;
    int32_t size;
    int32_t offset;
    uint32_t flags;
};

using OH_AVCodecOnError = void (*)(OH_AVCodec* codec, int32_t errorCode, void* userData);
using OH_AVCodecOnStreamChanged = void (*)(OH_AVCodec* codec, OH_AVFormat* format, void* userData);
using OH_AVCodecOnNeedInputBuffer = void (*)(
    OH_AVCodec* codec,
    uint32_t index,
    OH_AVBuffer* buffer,
    void* userData);
using OH_AVCodecOnNewOutputBuffer = void (*)(
    OH_AVCodec* codec,
    uint32_t index,
    OH_AVBuffer* buffer,
    void* userData);

struct OH_AVCodecCallback {
    OH_AVCodecOnError onError;
    OH_AVCodecOnStreamChanged onStreamChanged;
    OH_AVCodecOnNeedInputBuffer onNeedInputBuffer;
    OH_AVCodecOnNewOutputBuffer onNewOutputBuffer;
};

// `libnative_media_core.so` / `libnative_media_codecbase.so`
using FnAvFormatCreate = OH_AVFormat* (*)();
using FnAvFormatDestroy = void (*)(OH_AVFormat* format);
using FnAvFormatSetIntValue = bool (*)(OH_AVFormat* format, const char* key, int32_t value);
using FnAvFormatSetLongValue = bool (*)(OH_AVFormat* format, const char* key, int64_t value);
using FnAvFormatSetDoubleValue = bool (*)(OH_AVFormat* format, const char* key, double value);
using FnAvFormatGetIntValue = bool (*)(OH_AVFormat* format, const char* key, int32_t* out);

using FnAvBufferGetAddr = uint8_t* (*)(OH_AVBuffer* buffer);
using FnAvBufferGetCapacity = int32_t (*)(OH_AVBuffer* buffer);
using FnAvBufferSetBufferAttr = int32_t (*)(OH_AVBuffer* buffer, const OH_AVCodecBufferAttr* attr);
using FnAvBufferGetBufferAttr = int32_t (*)(OH_AVBuffer* buffer, OH_AVCodecBufferAttr* attr);

// `libnative_media_vdec.so`
using FnVdecCreateByMime = OH_AVCodec* (*)(const char* mime);
using FnVdecDestroy = int32_t (*)(OH_AVCodec* codec);
using FnVdecRegisterCallback = int32_t (*)(
    OH_AVCodec* codec,
    OH_AVCodecCallback callback,
    void* userData);
using FnVdecSetSurface = int32_t (*)(OH_AVCodec* codec, OHNativeWindow* window);
using FnVdecConfigure = int32_t (*)(OH_AVCodec* codec, OH_AVFormat* format);
using FnVdecPrepare = int32_t (*)(OH_AVCodec* codec);
using FnVdecStart = int32_t (*)(OH_AVCodec* codec);
using FnVdecStop = int32_t (*)(OH_AVCodec* codec);
using FnVdecFlush = int32_t (*)(OH_AVCodec* codec);
using FnVdecReset = int32_t (*)(OH_AVCodec* codec);
using FnVdecPushInputBuffer = int32_t (*)(OH_AVCodec* codec, uint32_t index);
using FnVdecRenderOutputBuffer = int32_t (*)(OH_AVCodec* codec, uint32_t index);
using FnVdecFreeOutputBuffer = int32_t (*)(OH_AVCodec* codec, uint32_t index);

// `libnative_media_venc.so`
using FnVencCreateByMime = OH_AVCodec* (*)(const char* mime);
using FnVencDestroy = int32_t (*)(OH_AVCodec* codec);
using FnVencRegisterCallback = int32_t (*)(
    OH_AVCodec* codec,
    OH_AVCodecCallback callback,
    void* userData);
using FnVencConfigure = int32_t (*)(OH_AVCodec* codec, OH_AVFormat* format);
using FnVencPrepare = int32_t (*)(OH_AVCodec* codec);
using FnVencStart = int32_t (*)(OH_AVCodec* codec);
using FnVencStop = int32_t (*)(OH_AVCodec* codec);
using FnVencFlush = int32_t (*)(OH_AVCodec* codec);
using FnVencReset = int32_t (*)(OH_AVCodec* codec);
using FnVencGetSurface = int32_t (*)(OH_AVCodec* codec, OHNativeWindow** window);
using FnVencFreeOutputBuffer = int32_t (*)(OH_AVCodec* codec, uint32_t index);
using FnVencSetParameter = int32_t (*)(OH_AVCodec* codec, OH_AVFormat* format);
using FnVencNotifyEndOfStream = int32_t (*)(OH_AVCodec* codec);

}  // extern "C"

struct AvMediaCoreApi {
    void* core_handle = nullptr;
    void* base_handle = nullptr;
    FnAvFormatCreate format_create = nullptr;
    FnAvFormatDestroy format_destroy = nullptr;
    FnAvFormatSetIntValue format_set_int = nullptr;
    FnAvFormatSetLongValue format_set_long = nullptr;
    FnAvFormatSetDoubleValue format_set_double = nullptr;
    FnAvFormatGetIntValue format_get_int = nullptr;
    FnAvBufferGetAddr buffer_get_addr = nullptr;
    FnAvBufferGetCapacity buffer_get_capacity = nullptr;
    FnAvBufferSetBufferAttr buffer_set_attr = nullptr;
    FnAvBufferGetBufferAttr buffer_get_attr = nullptr;

    bool EnsureLoaded() noexcept {
        if (format_create != nullptr && buffer_get_addr != nullptr) {
            return true;
        }
        core_handle = ::dlopen("libnative_media_core.so", RTLD_LAZY | RTLD_LOCAL);
        base_handle = ::dlopen("libnative_media_codecbase.so", RTLD_LAZY | RTLD_LOCAL);
        void* primary = core_handle != nullptr ? core_handle : base_handle;
        if (primary == nullptr) {
            return false;
        }
        auto resolve = [&](const char* sym, auto* out) {
            if (!LoadSym(primary, sym, out) && base_handle != nullptr) {
                LoadSym(base_handle, sym, out);
            }
        };
        resolve("OH_AVFormat_Create", &format_create);
        resolve("OH_AVFormat_Destroy", &format_destroy);
        resolve("OH_AVFormat_SetIntValue", &format_set_int);
        resolve("OH_AVFormat_SetLongValue", &format_set_long);
        resolve("OH_AVFormat_SetDoubleValue", &format_set_double);
        resolve("OH_AVFormat_GetIntValue", &format_get_int);
        resolve("OH_AVBuffer_GetAddr", &buffer_get_addr);
        resolve("OH_AVBuffer_GetCapacity", &buffer_get_capacity);
        resolve("OH_AVBuffer_SetBufferAttr", &buffer_set_attr);
        resolve("OH_AVBuffer_GetBufferAttr", &buffer_get_attr);
        return format_create != nullptr && format_destroy != nullptr &&
               format_set_int != nullptr && buffer_get_addr != nullptr &&
               buffer_set_attr != nullptr && buffer_get_attr != nullptr;
    }
};

struct AvVdecApi {
    void* handle = nullptr;
    FnVdecCreateByMime create_by_mime = nullptr;
    FnVdecDestroy destroy = nullptr;
    FnVdecRegisterCallback register_callback = nullptr;
    FnVdecSetSurface set_surface = nullptr;
    FnVdecConfigure configure = nullptr;
    FnVdecPrepare prepare = nullptr;
    FnVdecStart start = nullptr;
    FnVdecStop stop = nullptr;
    FnVdecFlush flush = nullptr;
    FnVdecReset reset = nullptr;
    FnVdecPushInputBuffer push_input = nullptr;
    FnVdecRenderOutputBuffer render_output = nullptr;
    FnVdecFreeOutputBuffer free_output = nullptr;

    bool EnsureLoaded() noexcept {
        if (create_by_mime != nullptr) {
            return true;
        }
        handle = ::dlopen("libnative_media_vdec.so", RTLD_LAZY | RTLD_LOCAL);
        if (handle == nullptr) {
            return false;
        }
        LoadSym(handle, "OH_VideoDecoder_CreateByMime", &create_by_mime);
        LoadSym(handle, "OH_VideoDecoder_Destroy", &destroy);
        LoadSym(handle, "OH_VideoDecoder_RegisterCallback", &register_callback);
        LoadSym(handle, "OH_VideoDecoder_SetSurface", &set_surface);
        LoadSym(handle, "OH_VideoDecoder_Configure", &configure);
        LoadSym(handle, "OH_VideoDecoder_Prepare", &prepare);
        LoadSym(handle, "OH_VideoDecoder_Start", &start);
        LoadSym(handle, "OH_VideoDecoder_Stop", &stop);
        LoadSym(handle, "OH_VideoDecoder_Flush", &flush);
        LoadSym(handle, "OH_VideoDecoder_Reset", &reset);
        LoadSym(handle, "OH_VideoDecoder_PushInputBuffer", &push_input);
        LoadSym(handle, "OH_VideoDecoder_RenderOutputBuffer", &render_output);
        LoadSym(handle, "OH_VideoDecoder_FreeOutputBuffer", &free_output);
        return create_by_mime != nullptr && destroy != nullptr &&
               register_callback != nullptr && set_surface != nullptr &&
               configure != nullptr && prepare != nullptr && start != nullptr &&
               push_input != nullptr && render_output != nullptr && free_output != nullptr;
    }
};

struct AvVencApi {
    void* handle = nullptr;
    FnVencCreateByMime create_by_mime = nullptr;
    FnVencDestroy destroy = nullptr;
    FnVencRegisterCallback register_callback = nullptr;
    FnVencConfigure configure = nullptr;
    FnVencPrepare prepare = nullptr;
    FnVencStart start = nullptr;
    FnVencStop stop = nullptr;
    FnVencFlush flush = nullptr;
    FnVencReset reset = nullptr;
    FnVencGetSurface get_surface = nullptr;
    FnVencFreeOutputBuffer free_output = nullptr;
    FnVencSetParameter set_parameter = nullptr;
    FnVencNotifyEndOfStream notify_eos = nullptr;

    bool EnsureLoaded() noexcept {
        if (create_by_mime != nullptr) {
            return true;
        }
        handle = ::dlopen("libnative_media_venc.so", RTLD_LAZY | RTLD_LOCAL);
        if (handle == nullptr) {
            return false;
        }
        LoadSym(handle, "OH_VideoEncoder_CreateByMime", &create_by_mime);
        LoadSym(handle, "OH_VideoEncoder_Destroy", &destroy);
        LoadSym(handle, "OH_VideoEncoder_RegisterCallback", &register_callback);
        LoadSym(handle, "OH_VideoEncoder_Configure", &configure);
        LoadSym(handle, "OH_VideoEncoder_Prepare", &prepare);
        LoadSym(handle, "OH_VideoEncoder_Start", &start);
        LoadSym(handle, "OH_VideoEncoder_Stop", &stop);
        LoadSym(handle, "OH_VideoEncoder_Flush", &flush);
        LoadSym(handle, "OH_VideoEncoder_Reset", &reset);
        LoadSym(handle, "OH_VideoEncoder_GetSurface", &get_surface);
        LoadSym(handle, "OH_VideoEncoder_FreeOutputBuffer", &free_output);
        LoadSym(handle, "OH_VideoEncoder_SetParameter", &set_parameter);
        LoadSym(handle, "OH_VideoEncoder_NotifyEndOfStream", &notify_eos);
        return create_by_mime != nullptr && destroy != nullptr &&
               register_callback != nullptr && configure != nullptr &&
               prepare != nullptr && start != nullptr && get_surface != nullptr &&
               free_output != nullptr;
    }
};

// ============================================================================
// 4. `libnative_avscreencapture.so` — `OH_AVScreenCapture` (`H3`)
// ============================================================================

extern "C" {

struct OH_AVScreenCapture;

enum OH_CaptureMode : int32_t {
    OH_CAPTURE_HOME_SCREEN = 0,
    OH_CAPTURE_SPECIFIED_SCREEN = 1,
    OH_CAPTURE_SPECIFIED_WINDOW = 2,
};

enum OH_DataType : int32_t {
    OH_ORIGINAL_STREAM = 0,
    OH_ENCODED_STREAM = 1,
    OH_CAPTURE_FILE = 2,
};

enum OH_AudioCaptureSourceType : int32_t {
    OH_SOURCE_INVALID = -1,
    OH_SOURCE_DEFAULT = 0,
    OH_MIC = 1,
    OH_ALL_PLAYBACK = 2,
    OH_APP_PLAYBACK = 3,
};

enum OH_VideoSourceType : int32_t {
    OH_VIDEO_SOURCE_SURFACE_RGBA = 0,
    OH_VIDEO_SOURCE_SURFACE_ES = 1,
    OH_VIDEO_SOURCE_SURFACE_YUV = 2,
};

enum OH_AVScreenCaptureStateCode : int32_t {
    OH_SCREEN_CAPTURE_STATE_STARTED = 0,
    OH_SCREEN_CAPTURE_STATE_CANCELED = 1,
    OH_SCREEN_CAPTURE_STATE_STOPPED_BY_USER = 2,
    OH_SCREEN_CAPTURE_STATE_INTERRUPTED_BY_OTHER = 3,
    OH_SCREEN_CAPTURE_STATE_STOPPED_BY_CALL = 4,
    OH_SCREEN_CAPTURE_STATE_MIC_UNAVAILABLE = 5,
    OH_SCREEN_CAPTURE_STATE_MIC_MUTED_BY_USER = 6,
    OH_SCREEN_CAPTURE_STATE_MIC_UNMUTED_BY_USER = 7,
    OH_SCREEN_CAPTURE_STATE_ENTER_PRIVATE_SCENE = 8,
    OH_SCREEN_CAPTURE_STATE_EXIT_PRIVATE_SCENE = 9,
};

struct OH_AudioCaptureInfo {
    int32_t audioSampleRate;
    int32_t audioChannels;
    OH_AudioCaptureSourceType audioSource;
};

struct OH_AudioEncInfo {
    int32_t audioBitrate;
    int32_t audioCodecformat;
};

struct OH_AudioInfo {
    OH_AudioCaptureInfo micCapInfo;
    OH_AudioCaptureInfo innerCapInfo;
    OH_AudioEncInfo audioEncInfo;
};

struct OH_VideoCaptureInfo {
    uint64_t displayId;
    int32_t* missionIds;
    int32_t missionIdsLen;
    int32_t videoFrameWidth;
    int32_t videoFrameHeight;
    OH_VideoSourceType videoSource;
};

struct OH_VideoEncInfo {
    int32_t videoCodec;
    int32_t videoBitrate;
    int32_t videoFrameRate;
};

struct OH_VideoInfo {
    OH_VideoCaptureInfo videoCapInfo;
    OH_VideoEncInfo videoEncInfo;
};

struct OH_RecorderInfo {
    char* url;
    uint32_t urlLen;
    int32_t fileFormat;
};

struct OH_AVScreenCaptureConfig {
    OH_CaptureMode captureMode;
    OH_DataType dataType;
    OH_AudioInfo audioInfo;
    OH_VideoInfo videoInfo;
    OH_RecorderInfo recorderInfo;
};

using OH_AVScreenCapture_OnError = void (*)(
    OH_AVScreenCapture* capture,
    int32_t errorCode,
    void* userData);

using OH_AVScreenCapture_OnStateChange = void (*)(
    OH_AVScreenCapture* capture,
    OH_AVScreenCaptureStateCode stateCode,
    void* userData);

using FnScreenCaptureCreate = OH_AVScreenCapture* (*)();
using FnScreenCaptureInit = int32_t (*)(
    OH_AVScreenCapture* capture,
    OH_AVScreenCaptureConfig config);
using FnScreenCaptureSetMicrophoneEnabled = int32_t (*)(
    OH_AVScreenCapture* capture,
    bool isMicrophone);
using FnScreenCaptureSetStateCallback = int32_t (*)(
    OH_AVScreenCapture* capture,
    OH_AVScreenCapture_OnStateChange callback,
    void* userData);
using FnScreenCaptureSetErrorCallback = int32_t (*)(
    OH_AVScreenCapture* capture,
    OH_AVScreenCapture_OnError callback,
    void* userData);
using FnScreenCaptureStartWithSurface = int32_t (*)(
    OH_AVScreenCapture* capture,
    OHNativeWindow* window);
using FnScreenCaptureStop = int32_t (*)(OH_AVScreenCapture* capture);
using FnScreenCaptureRelease = int32_t (*)(OH_AVScreenCapture* capture);

}  // extern "C"

struct AvScreenCaptureApi {
    void* handle = nullptr;
    FnScreenCaptureCreate create = nullptr;
    FnScreenCaptureInit init = nullptr;
    FnScreenCaptureSetMicrophoneEnabled set_mic_enabled = nullptr;
    FnScreenCaptureSetStateCallback set_state_callback = nullptr;
    FnScreenCaptureSetErrorCallback set_error_callback = nullptr;
    FnScreenCaptureStartWithSurface start_with_surface = nullptr;
    FnScreenCaptureStop stop = nullptr;
    FnScreenCaptureRelease release = nullptr;

    bool EnsureLoaded() noexcept {
        if (create != nullptr) {
            return true;
        }
        handle = ::dlopen("libnative_avscreencapture.so", RTLD_LAZY | RTLD_LOCAL);
        if (handle == nullptr) {
            return false;
        }
        LoadSym(handle, "OH_AVScreenCapture_Create", &create);
        LoadSym(handle, "OH_AVScreenCapture_Init", &init);
        LoadSym(handle, "OH_AVScreenCapture_SetMicrophoneEnabled", &set_mic_enabled);
        LoadSym(handle, "OH_AVScreenCapture_SetStateCallback", &set_state_callback);
        LoadSym(handle, "OH_AVScreenCapture_SetErrorCallback", &set_error_callback);
        LoadSym(handle, "OH_AVScreenCapture_StartScreenCaptureWithSurface", &start_with_surface);
        LoadSym(handle, "OH_AVScreenCapture_StopScreenCapture", &stop);
        LoadSym(handle, "OH_AVScreenCapture_Release", &release);
        return create != nullptr && init != nullptr && start_with_surface != nullptr &&
               stop != nullptr && release != nullptr;
    }
};

// ============================================================================
// 5. `libohinput.so` — HarmonyOS PC (`2in1`) Conditional Input Injection (`H4`)
// ============================================================================

extern "C" {

struct Input_MouseEvent;
struct Input_KeyEvent;
struct Input_TouchEvent;

enum Input_InjectionStatus : int32_t {
    INPUT_INJECTION_UNAUTHORIZED = 0,
    INPUT_INJECTION_AUTHORIZING = 1,
    INPUT_INJECTION_AUTHORIZED = 2,
};

using Input_InjectAuthorizeCallback = void (*)(Input_InjectionStatus status);

// Mouse actions (`<multimodalinput/oh_input_manager.h>`)
constexpr int32_t kOhInputMouseActionCancel = 0;
constexpr int32_t kOhInputMouseActionMove = 1;
constexpr int32_t kOhInputMouseActionButtonDown = 2;
constexpr int32_t kOhInputMouseActionButtonUp = 3;
constexpr int32_t kOhInputMouseActionAxisBegin = 4;
constexpr int32_t kOhInputMouseActionAxisUpdate = 5;
constexpr int32_t kOhInputMouseActionAxisEnd = 6;

constexpr int32_t kOhInputMouseButtonNone = -1;
constexpr int32_t kOhInputMouseButtonLeft = 0;
constexpr int32_t kOhInputMouseButtonMiddle = 1;
constexpr int32_t kOhInputMouseButtonRight = 2;
constexpr int32_t kOhInputMouseButtonBack = 3;
constexpr int32_t kOhInputMouseButtonForward = 4;

constexpr int32_t kOhInputMouseAxisScrollVertical = 0;
constexpr int32_t kOhInputMouseAxisScrollHorizontal = 1;

// Key actions
constexpr int32_t kOhInputKeyActionDown = 1;
constexpr int32_t kOhInputKeyActionUp = 2;

// Touch actions
constexpr int32_t kOhInputTouchActionDown = 1;
constexpr int32_t kOhInputTouchActionMove = 2;
constexpr int32_t kOhInputTouchActionUp = 3;

using FnOhInputRequestInjection = int32_t (*)(Input_InjectAuthorizeCallback callback);
using FnOhInputQueryAuthorizedStatus = int32_t (*)(Input_InjectionStatus* status);

using FnOhInputCreateMouseEvent = Input_MouseEvent* (*)();
using FnOhInputDestroyMouseEvent = void (*)(Input_MouseEvent** mouseEvent);
using FnOhInputSetMouseEventAction = void (*)(Input_MouseEvent* mouseEvent, int32_t action);
using FnOhInputSetMouseEventDisplayX = void (*)(Input_MouseEvent* mouseEvent, int32_t displayX);
using FnOhInputSetMouseEventDisplayY = void (*)(Input_MouseEvent* mouseEvent, int32_t displayY);
using FnOhInputSetMouseEventButton = void (*)(Input_MouseEvent* mouseEvent, int32_t button);
using FnOhInputSetMouseEventAxisType = void (*)(Input_MouseEvent* mouseEvent, int32_t axisType);
using FnOhInputSetMouseEventAxisValue = void (*)(Input_MouseEvent* mouseEvent, float axisValue);
using FnOhInputSetMouseEventActionTime = void (*)(Input_MouseEvent* mouseEvent, int64_t actionTime);
using FnOhInputInjectMouseEvent = int32_t (*)(const Input_MouseEvent* mouseEvent);
using FnOhInputInjectMouseEventGlobal = int32_t (*)(const Input_MouseEvent* mouseEvent);

using FnOhInputCreateKeyEvent = Input_KeyEvent* (*)();
using FnOhInputDestroyKeyEvent = void (*)(Input_KeyEvent** keyEvent);
using FnOhInputSetKeyEventAction = void (*)(Input_KeyEvent* keyEvent, int32_t action);
using FnOhInputSetKeyEventKeyCode = void (*)(Input_KeyEvent* keyEvent, int32_t keyCode);
using FnOhInputSetKeyEventActionTime = void (*)(Input_KeyEvent* keyEvent, int64_t actionTime);
using FnOhInputInjectKeyEvent = int32_t (*)(const Input_KeyEvent* keyEvent);

using FnOhInputCreateTouchEvent = Input_TouchEvent* (*)();
using FnOhInputDestroyTouchEvent = void (*)(Input_TouchEvent** touchEvent);
using FnOhInputSetTouchEventAction = void (*)(Input_TouchEvent* touchEvent, int32_t action);
using FnOhInputSetTouchEventFingerId = void (*)(Input_TouchEvent* touchEvent, int32_t id);
using FnOhInputSetTouchEventDisplayX = void (*)(Input_TouchEvent* touchEvent, int32_t displayX);
using FnOhInputSetTouchEventDisplayY = void (*)(Input_TouchEvent* touchEvent, int32_t displayY);
using FnOhInputSetTouchEventActionTime = void (*)(Input_TouchEvent* touchEvent, int64_t actionTime);
using FnOhInputInjectTouchEvent = int32_t (*)(const Input_TouchEvent* touchEvent);
using FnOhInputInjectTouchEventGlobal = int32_t (*)(const Input_TouchEvent* touchEvent);

}  // extern "C"

struct OhInputApi {
    void* handle = nullptr;
    FnOhInputRequestInjection request_injection = nullptr;
    FnOhInputQueryAuthorizedStatus query_authorized_status = nullptr;

    FnOhInputCreateMouseEvent create_mouse = nullptr;
    FnOhInputDestroyMouseEvent destroy_mouse = nullptr;
    FnOhInputSetMouseEventAction set_mouse_action = nullptr;
    FnOhInputSetMouseEventDisplayX set_mouse_x = nullptr;
    FnOhInputSetMouseEventDisplayY set_mouse_y = nullptr;
    FnOhInputSetMouseEventButton set_mouse_button = nullptr;
    FnOhInputSetMouseEventAxisType set_mouse_axis_type = nullptr;
    FnOhInputSetMouseEventAxisValue set_mouse_axis_value = nullptr;
    FnOhInputSetMouseEventActionTime set_mouse_time = nullptr;
    FnOhInputInjectMouseEvent inject_mouse = nullptr;
    FnOhInputInjectMouseEventGlobal inject_mouse_global = nullptr;

    FnOhInputCreateKeyEvent create_key = nullptr;
    FnOhInputDestroyKeyEvent destroy_key = nullptr;
    FnOhInputSetKeyEventAction set_key_action = nullptr;
    FnOhInputSetKeyEventKeyCode set_key_code = nullptr;
    FnOhInputSetKeyEventActionTime set_key_time = nullptr;
    FnOhInputInjectKeyEvent inject_key = nullptr;

    FnOhInputCreateTouchEvent create_touch = nullptr;
    FnOhInputDestroyTouchEvent destroy_touch = nullptr;
    FnOhInputSetTouchEventAction set_touch_action = nullptr;
    FnOhInputSetTouchEventFingerId set_touch_finger = nullptr;
    FnOhInputSetTouchEventDisplayX set_touch_x = nullptr;
    FnOhInputSetTouchEventDisplayY set_touch_y = nullptr;
    FnOhInputSetTouchEventActionTime set_touch_time = nullptr;
    FnOhInputInjectTouchEvent inject_touch = nullptr;
    FnOhInputInjectTouchEventGlobal inject_touch_global = nullptr;

    bool EnsureLoadedFor2In1() noexcept {
        if (create_mouse != nullptr && create_key != nullptr) {
            return true;
        }
        handle = ::dlopen("libohinput.so", RTLD_LAZY | RTLD_LOCAL);
        if (handle == nullptr) {
            return false;
        }
        LoadSym(handle, "OH_Input_RequestInjection", &request_injection);
        LoadSym(handle, "OH_Input_QueryAuthorizedStatus", &query_authorized_status);

        LoadSym(handle, "OH_Input_CreateMouseEvent", &create_mouse);
        LoadSym(handle, "OH_Input_DestroyMouseEvent", &destroy_mouse);
        LoadSym(handle, "OH_Input_SetMouseEventAction", &set_mouse_action);
        LoadSym(handle, "OH_Input_SetMouseEventDisplayX", &set_mouse_x);
        LoadSym(handle, "OH_Input_SetMouseEventDisplayY", &set_mouse_y);
        LoadSym(handle, "OH_Input_SetMouseEventButton", &set_mouse_button);
        LoadSym(handle, "OH_Input_SetMouseEventAxisType", &set_mouse_axis_type);
        LoadSym(handle, "OH_Input_SetMouseEventAxisValue", &set_mouse_axis_value);
        LoadSym(handle, "OH_Input_SetMouseEventActionTime", &set_mouse_time);
        LoadSym(handle, "OH_Input_InjectMouseEvent", &inject_mouse);
        LoadSym(handle, "OH_Input_InjectMouseEventGlobal", &inject_mouse_global);

        LoadSym(handle, "OH_Input_CreateKeyEvent", &create_key);
        LoadSym(handle, "OH_Input_DestroyKeyEvent", &destroy_key);
        LoadSym(handle, "OH_Input_SetKeyEventAction", &set_key_action);
        LoadSym(handle, "OH_Input_SetKeyEventKeyCode", &set_key_code);
        LoadSym(handle, "OH_Input_SetKeyEventActionTime", &set_key_time);
        LoadSym(handle, "OH_Input_InjectKeyEvent", &inject_key);

        LoadSym(handle, "OH_Input_CreateTouchEvent", &create_touch);
        LoadSym(handle, "OH_Input_DestroyTouchEvent", &destroy_touch);
        LoadSym(handle, "OH_Input_SetTouchEventAction", &set_touch_action);
        LoadSym(handle, "OH_Input_SetTouchEventFingerId", &set_touch_finger);
        LoadSym(handle, "OH_Input_SetTouchEventDisplayX", &set_touch_x);
        LoadSym(handle, "OH_Input_SetTouchEventDisplayY", &set_touch_y);
        LoadSym(handle, "OH_Input_SetTouchEventActionTime", &set_touch_time);
        LoadSym(handle, "OH_Input_InjectTouchEvent", &inject_touch);
        LoadSym(handle, "OH_Input_InjectTouchEventGlobal", &inject_touch_global);

        return create_mouse != nullptr && destroy_mouse != nullptr &&
               (inject_mouse_global != nullptr || inject_mouse != nullptr) &&
               create_key != nullptr && destroy_key != nullptr && inject_key != nullptr;
    }
};

AvMediaCoreApi& GetMediaCoreApi() noexcept;

}  // namespace kuku_ohos

#endif  // KUKU_OHOS_NDK_ABI_H
