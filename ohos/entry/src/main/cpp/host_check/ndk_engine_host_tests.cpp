// Host-side C++17 verification suite for OpenHarmony H2 (`vdec_xcomponent`), H3 (`screencapture_venc`),
// H4 (`pc_input_injector`), and Annex-B / SPS bitstream utilities (`annexb_bitstream.h`).
//
// Compiled & executed under `-std=c++17 -Wall -Wextra -Werror -fno-exceptions -fno-rtti` by
// `bash scripts/build-ohos.sh --check-only` with zero artifacts on `/`.

#include <napi/native_api.h>

#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include "annexb_bitstream.h"
#include "ohos_ndk_abi.h"
#include "pc_input_injector.h"
#include "screencapture_venc.h"
#include "vdec_xcomponent.h"

// ============================================================================
// Minimal N-API link stubs so `napi_init.cpp` links into the host test binary
// ============================================================================
extern "C" {

void napi_module_register(napi_module* /*mod*/) {}
napi_status napi_define_properties(
    napi_env /*env*/,
    napi_value /*object*/,
    size_t /*property_count*/,
    const napi_property_descriptor* /*properties*/) {
    return napi_ok;
}
napi_status napi_get_cb_info(
    napi_env /*env*/,
    napi_callback_info /*cbinfo*/,
    size_t* argc,
    napi_value* /*argv*/,
    napi_value* /*this_arg*/,
    void** /*data*/) {
    if (argc != nullptr) {
        *argc = 0;
    }
    return napi_ok;
}
napi_status napi_create_int32(napi_env /*env*/, int32_t /*value*/, napi_value* result) {
    if (result != nullptr) *result = nullptr;
    return napi_ok;
}
napi_status napi_get_boolean(napi_env /*env*/, bool /*value*/, napi_value* result) {
    if (result != nullptr) *result = nullptr;
    return napi_ok;
}
napi_status napi_create_string_utf8(
    napi_env /*env*/,
    const char* /*str*/,
    size_t /*length*/,
    napi_value* result) {
    if (result != nullptr) *result = nullptr;
    return napi_ok;
}
napi_status napi_get_value_string_utf8(
    napi_env /*env*/,
    napi_value /*value*/,
    char* /*buf*/,
    size_t /*bufsize*/,
    size_t* result) {
    if (result != nullptr) *result = 0;
    return napi_ok;
}
napi_status napi_get_value_int32(napi_env /*env*/, napi_value /*value*/, int32_t* /*result*/) {
    return napi_ok;
}
napi_status napi_get_value_int64(napi_env /*env*/, napi_value /*value*/, int64_t* /*result*/) {
    return napi_ok;
}
napi_status napi_get_value_bool(napi_env /*env*/, napi_value /*value*/, bool* /*result*/) {
    return napi_ok;
}
napi_status napi_get_typedarray_info(
    napi_env /*env*/,
    napi_value /*typedarray*/,
    napi_typedarray_type* /*type*/,
    size_t* /*length*/,
    void** /*data*/,
    napi_value* /*arraybuffer*/,
    size_t* /*byte_offset*/) {
    return napi_invalid_arg;
}
napi_status napi_has_named_property(
    napi_env /*env*/,
    napi_value /*object*/,
    const char* /*utf8name*/,
    bool* result) {
    if (result != nullptr) *result = false;
    return napi_ok;
}
napi_status napi_get_named_property(
    napi_env /*env*/,
    napi_value /*object*/,
    const char* /*utf8name*/,
    napi_value* result) {
    if (result != nullptr) *result = nullptr;
    return napi_ok;
}
napi_status napi_unwrap(napi_env /*env*/, napi_value /*js_object*/, void** native_object) {
    if (native_object != nullptr) *native_object = nullptr;
    return napi_ok;
}

}  // extern "C"

#define KUKU_CHECK(cond)                                                                      \
    do {                                                                                      \
        if (!(cond)) {                                                                        \
            std::fprintf(stderr, "FAIL [%s:%d]: %s\n", __FILE__, __LINE__, #cond);            \
            std::abort();                                                                     \
        }                                                                                     \
    } while (0)

namespace {

using namespace kuku_ohos;

// ============================================================================
// Bitstream writer helper for generating exact Baseline H.264 SPS NAL units
// ============================================================================
class BitPacker {
public:
    void WriteBits(uint32_t val, uint32_t bits) {
        for (uint32_t i = 0; i < bits; ++i) {
            const uint32_t bit = (val >> (bits - 1u - i)) & 1u;
            if ((bit_len_ & 7u) == 0u) {
                bytes_.push_back(0u);
            }
            bytes_.back() |= static_cast<uint8_t>(bit << (7u - (bit_len_ & 7u)));
            ++bit_len_;
        }
    }

    void WriteUe(uint32_t val) {
        const uint32_t code = val + 1u;
        uint32_t bits = 0;
        uint32_t tmp = code;
        while (tmp > 0u) {
            ++bits;
            tmp >>= 1u;
        }
        const uint32_t zeros = bits - 1u;
        for (uint32_t i = 0; i < zeros; ++i) {
            WriteBits(0u, 1u);
        }
        WriteBits(code, bits);
    }

    std::vector<uint8_t> FinishAvcNal(uint8_t nal_header) {
        WriteBits(1u, 1u);  // RBSP stop bit
        std::vector<uint8_t> out = {0x00, 0x00, 0x00, 0x01, nal_header};
        int zero_run = 0;
        for (uint8_t b : bytes_) {
            if (zero_run >= 2 && b <= 0x03u) {
                out.push_back(0x03u);
                zero_run = 0;
            }
            out.push_back(b);
            if (b == 0u) {
                ++zero_run;
            } else {
                zero_run = 0;
            }
        }
        return out;
    }

    std::vector<uint8_t> FinishHevcNal(uint8_t nal_type) {
        WriteBits(1u, 1u);
        const uint8_t h0 = static_cast<uint8_t>((nal_type << 1u) & 0x7Eu);
        const uint8_t h1 = 0x01u;
        std::vector<uint8_t> out = {0x00, 0x00, 0x00, 0x01, h0, h1};
        int zero_run = 0;
        for (uint8_t b : bytes_) {
            if (zero_run >= 2 && b <= 0x03u) {
                out.push_back(0x03u);
                zero_run = 0;
            }
            out.push_back(b);
            if (b == 0u) {
                ++zero_run;
            } else {
                zero_run = 0;
            }
        }
        return out;
    }

private:
    std::vector<uint8_t> bytes_;
    size_t bit_len_ = 0;
};

std::vector<uint8_t> MakeAvcBaselineSps(uint32_t width, uint32_t height) {
    const uint32_t mbs_w = (width + 15u) / 16u;
    const uint32_t mbs_h = (height + 15u) / 16u;
    const uint32_t crop_right = (mbs_w * 16u - width) / 2u;
    const uint32_t crop_bottom = (mbs_h * 16u - height) / 2u;

    BitPacker bp;
    bp.WriteBits(66u, 8u);   // Baseline profile_idc = 66
    bp.WriteBits(0xC0u, 8u); // constraints
    bp.WriteBits(40u, 8u);   // level 4.0
    bp.WriteUe(0u);          // sps_id
    bp.WriteUe(0u);          // log2_max_frame_num_minus4
    bp.WriteUe(0u);          // pic_order_cnt_type = 0
    bp.WriteUe(0u);          // log2_max_pic_order_cnt_lsb_minus4
    bp.WriteUe(1u);          // max_num_ref_frames
    bp.WriteBits(0u, 1u);    // gaps_in_frame_num_value_allowed_flag
    bp.WriteUe(mbs_w - 1u);
    bp.WriteUe(mbs_h - 1u);
    bp.WriteBits(1u, 1u);    // frame_mbs_only_flag = 1
    bp.WriteBits(1u, 1u);    // direct_8x8_inference_flag = 1
    if (crop_right > 0u || crop_bottom > 0u) {
        bp.WriteBits(1u, 1u);
        bp.WriteUe(0u);
        bp.WriteUe(crop_right);
        bp.WriteUe(0u);
        bp.WriteUe(crop_bottom);
    } else {
        bp.WriteBits(0u, 1u);
    }
    return bp.FinishAvcNal(0x67u);
}

std::vector<uint8_t> MakeHevcSps(uint32_t width, uint32_t height) {
    BitPacker bp;
    bp.WriteBits(0u, 4u);  // vps_id
    bp.WriteBits(0u, 3u);  // max_sub_layers_minus1 = 0
    bp.WriteBits(1u, 1u);  // temporal_id_nesting_flag = 1
    // 96 bits of general profile_tier_level
    bp.WriteBits(0x01u, 8u);
    bp.WriteBits(0x60000000u, 32u);
    bp.WriteBits(0xB0000000u, 32u);
    bp.WriteBits(0x000078u, 24u);
    bp.WriteUe(0u);        // sps_id
    bp.WriteUe(1u);        // chroma_format_idc = 1 (4:2:0)
    bp.WriteUe(width);
    bp.WriteUe(height);
    bp.WriteBits(0u, 1u);  // conformance_window_flag = 0
    return bp.FinishHevcNal(33u);
}

// ============================================================================
// Mock OpenHarmony NDK Media Core, VENC, ScreenCapture, VDEC & Input Harnesses
// ============================================================================
struct FakeAvFormat {
    std::map<std::string, int32_t> ints;
    std::map<std::string, int64_t> longs;
    std::map<std::string, double> doubles;
};

struct FakeAvBuffer {
    std::vector<uint8_t> storage;
    OH_AVCodecBufferAttr attr{};
};

struct MediaMockEnv {
    std::atomic<int> format_created{0};
    std::atomic<int> format_destroyed{0};
    std::atomic<int> last_req_i_frame{0};

    // VENC / ScreenCapture tracking
    OH_AVCodecCallback venc_cb{};
    OH_AVScreenCapture_OnStateChange cap_state_cb = nullptr;
    OH_AVCodec* active_venc = reinterpret_cast<OH_AVCodec*>(0x1001);
    OHNativeWindow* venc_surface = reinterpret_cast<OHNativeWindow*>(0x2001);
    OH_AVScreenCapture* active_cap = reinterpret_cast<OH_AVScreenCapture*>(0x3001);
    std::atomic<int> venc_free_output_calls{0};
    std::atomic<int> venc_destroyed{0};
    std::atomic<int> cap_released{0};

    // Rust bridge capture sink
    struct PushedRustFrame {
        std::vector<uint8_t> bytes;
        uint32_t width = 0;
        uint32_t height = 0;
        uint32_t flags = 0;
    };
    std::mutex rust_mu;
    std::vector<PushedRustFrame> rust_frames;
    OhosRequestKeyframeFn rust_kf_cb = nullptr;
    OhosInputInjectFn rust_input_cb = nullptr;

    // VDEC / XComponent tracking
    OH_NativeXComponent_Callback* xcomp_cb = nullptr;
    OH_AVCodecCallback vdec_cb{};
    uintptr_t next_vdec_id = 0x5000;
    OHNativeWindow* bound_vdec_surface = nullptr;
    OHNativeWindow* destroyed_surface_trap = nullptr;
    FakeAvBuffer vdec_slots[4];
    struct PushedVdecPacket {
        std::vector<uint8_t> bytes;
        uint32_t flags = 0;
    };
    std::mutex vdec_mu;
    std::vector<PushedVdecPacket> vdec_pushed;
    std::atomic<int> vdec_rendered{0};
    std::atomic<int> vdec_freed_outputs{0};
    std::atomic<int> vdec_flushes{0};
    std::atomic<int> vdec_resets{0};
    std::atomic<int> vdec_destroys{0};

    // H4 `libohinput.so` tracking
    struct RecordedMouse {
        int32_t action = 0;
        int32_t x = 0;
        int32_t y = 0;
        int32_t button = 0;
        int32_t axis_type = -1;
        float axis_val = 0.0f;
        int64_t time = 0;
    };
    struct RecordedKey {
        int32_t action = 0;
        int32_t key_code = 0;
        int64_t time = 0;
    };
    struct RecordedTouch {
        int32_t action = 0;
        int32_t finger = 0;
        int32_t x = 0;
        int32_t y = 0;
    };
    std::atomic<int> mouse_created{0};
    std::atomic<int> mouse_destroyed{0};
    std::atomic<int> key_created{0};
    std::atomic<int> key_destroyed{0};
    std::atomic<int> touch_created{0};
    std::atomic<int> touch_destroyed{0};
    std::vector<RecordedMouse> mouse_events;
    std::vector<RecordedKey> key_events;
    std::vector<RecordedTouch> touch_events;
};

MediaMockEnv& Env() {
    static MediaMockEnv e;
    return e;
}

extern "C" {

OH_AVFormat* MockFormatCreate() {
    ++Env().format_created;
    return reinterpret_cast<OH_AVFormat*>(new FakeAvFormat());
}

void MockFormatDestroy(OH_AVFormat* fmt) {
    if (fmt != nullptr) {
        ++Env().format_destroyed;
        delete reinterpret_cast<FakeAvFormat*>(fmt);
    }
}

bool MockFormatSetInt(OH_AVFormat* fmt, const char* key, int32_t val) {
    if (fmt == nullptr || key == nullptr) return false;
    reinterpret_cast<FakeAvFormat*>(fmt)->ints[key] = val;
    return true;
}

bool MockFormatSetLong(OH_AVFormat* fmt, const char* key, int64_t val) {
    if (fmt == nullptr || key == nullptr) return false;
    reinterpret_cast<FakeAvFormat*>(fmt)->longs[key] = val;
    return true;
}

bool MockFormatSetDouble(OH_AVFormat* fmt, const char* key, double val) {
    if (fmt == nullptr || key == nullptr) return false;
    reinterpret_cast<FakeAvFormat*>(fmt)->doubles[key] = val;
    return true;
}

bool MockFormatGetInt(OH_AVFormat* fmt, const char* key, int32_t* out) {
    if (fmt == nullptr || key == nullptr || out == nullptr) return false;
    auto* f = reinterpret_cast<FakeAvFormat*>(fmt);
    auto it = f->ints.find(key);
    if (it == f->ints.end()) return false;
    *out = it->second;
    return true;
}

uint8_t* MockBufferGetAddr(OH_AVBuffer* buf) {
    if (buf == nullptr) return nullptr;
    auto* b = reinterpret_cast<FakeAvBuffer*>(buf);
    return b->storage.empty() ? nullptr : b->storage.data();
}

int32_t MockBufferGetCapacity(OH_AVBuffer* buf) {
    if (buf == nullptr) return 0;
    return static_cast<int32_t>(reinterpret_cast<FakeAvBuffer*>(buf)->storage.size());
}

int32_t MockBufferSetAttr(OH_AVBuffer* buf, const OH_AVCodecBufferAttr* attr) {
    if (buf == nullptr || attr == nullptr) return -1;
    reinterpret_cast<FakeAvBuffer*>(buf)->attr = *attr;
    return kAvErrOk;
}

int32_t MockBufferGetAttr(OH_AVBuffer* buf, OH_AVCodecBufferAttr* attr) {
    if (buf == nullptr || attr == nullptr) return -1;
    *attr = reinterpret_cast<FakeAvBuffer*>(buf)->attr;
    return kAvErrOk;
}

// Rust C ABI mock callbacks
uint32_t MockRustPushFrame(
    const uint8_t* data,
    size_t len,
    uint32_t width,
    uint32_t height,
    uint16_t /*rotation_deg*/,
    uint32_t flags) {
    std::lock_guard<std::mutex> lock(Env().rust_mu);
    Env().rust_frames.push_back(
        {std::vector<uint8_t>(data, data + len), width, height, flags});
    return static_cast<uint32_t>(Env().rust_frames.size());
}

void MockRustUpdateCaps(
    int32_t /*cap_sup*/,
    int32_t /*cap_act*/,
    int32_t /*inp_auth*/,
    uint32_t /*w*/,
    uint32_t /*h*/,
    uint32_t /*hz*/) {}

void MockRustRegisterInjector(OhosInputInjectFn cb) { Env().rust_input_cb = cb; }
void MockRustSetKeyframeReq(OhosRequestKeyframeFn cb) { Env().rust_kf_cb = cb; }

// H3 VENC + ScreenCapture mocks
OH_AVCodec* MockVencCreate(const char* /*mime*/) { return Env().active_venc; }
int32_t MockVencDestroy(OH_AVCodec* /*codec*/) {
    ++Env().venc_destroyed;
    return kAvErrOk;
}
int32_t MockVencRegCb(OH_AVCodec* /*c*/, OH_AVCodecCallback cb, void* /*ud*/) {
    Env().venc_cb = cb;
    return kAvErrOk;
}
int32_t MockVencConfigure(OH_AVCodec* /*c*/, OH_AVFormat* /*f*/) { return kAvErrOk; }
int32_t MockVencPrepare(OH_AVCodec* /*c*/) { return kAvErrOk; }
int32_t MockVencStart(OH_AVCodec* /*c*/) { return kAvErrOk; }
int32_t MockVencStop(OH_AVCodec* /*c*/) { return kAvErrOk; }
int32_t MockVencGetSurface(OH_AVCodec* /*c*/, OHNativeWindow** win) {
    *win = Env().venc_surface;
    return kAvErrOk;
}
int32_t MockVencFreeOutput(OH_AVCodec* /*c*/, uint32_t /*idx*/) {
    ++Env().venc_free_output_calls;
    return kAvErrOk;
}
int32_t MockVencSetParam(OH_AVCodec* /*c*/, OH_AVFormat* fmt) {
    int32_t req = 0;
    if (MockFormatGetInt(fmt, "req_i_frame", &req) && req == 1) {
        ++Env().last_req_i_frame;
    }
    return kAvErrOk;
}
int32_t MockVencNotifyEos(OH_AVCodec* /*c*/) { return kAvErrOk; }

OH_AVScreenCapture* MockCapCreate() { return Env().active_cap; }
int32_t MockCapInit(OH_AVScreenCapture* /*c*/, OH_AVScreenCaptureConfig /*cfg*/) { return kAvErrOk; }
int32_t MockCapSetMic(OH_AVScreenCapture* /*c*/, bool /*en*/) { return kAvErrOk; }
int32_t MockCapSetStateCb(OH_AVScreenCapture* /*c*/, OH_AVScreenCapture_OnStateChange cb, void*) {
    Env().cap_state_cb = cb;
    return kAvErrOk;
}
int32_t MockCapSetErrCb(OH_AVScreenCapture* /*c*/, OH_AVScreenCapture_OnError /*cb*/, void*) {
    return kAvErrOk;
}
int32_t MockCapStartSurface(OH_AVScreenCapture* cap, OHNativeWindow* /*win*/) {
    if (Env().cap_state_cb != nullptr) {
        Env().cap_state_cb(cap, OH_SCREEN_CAPTURE_STATE_STARTED, nullptr);
    }
    return kAvErrOk;
}
int32_t MockCapStop(OH_AVScreenCapture* /*c*/) { return kAvErrOk; }
int32_t MockCapRelease(OH_AVScreenCapture* /*c*/) {
    ++Env().cap_released;
    return kAvErrOk;
}

// H2 XComponent + VDEC mocks (with synchronous NeedInputBuffer + worker-thread Stop callback!)
int32_t MockXCompGetSize(
    OH_NativeXComponent* /*comp*/,
    const void* window,
    uint64_t* w,
    uint64_t* h) {
    if (window == reinterpret_cast<const void*>(0x6001)) {
        *w = 1280;
        *h = 720;
    } else {
        *w = 2208;
        *h = 2480;
    }
    return kOhNatXComponentResultSuccess;
}
int32_t MockXCompRegCb(OH_NativeXComponent* /*comp*/, OH_NativeXComponent_Callback* cb) {
    Env().xcomp_cb = cb;
    return kOhNatXComponentResultSuccess;
}
int32_t MockXCompSetRate(
    OH_NativeXComponent* /*comp*/,
    OH_NativeXComponent_ExpectedRateRange* /*range*/) {
    return kOhNatXComponentResultSuccess;
}

OH_AVCodec* MockVdecCreate(const char* /*mime*/) {
    return reinterpret_cast<OH_AVCodec*>(++Env().next_vdec_id);
}
int32_t MockVdecDestroy(OH_AVCodec* /*c*/) {
    ++Env().vdec_destroys;
    return kAvErrOk;
}
int32_t MockVdecRegCb(OH_AVCodec* /*c*/, OH_AVCodecCallback cb, void* /*ud*/) {
    Env().vdec_cb = cb;
    return kAvErrOk;
}
int32_t MockVdecSetSurface(OH_AVCodec* /*c*/, OHNativeWindow* win) {
    // Reject hot SetSurface across foldable display controller change to exercise full clean rebind
    // when bound_vdec_surface was already set, or bind initial window cleanly.
    if (Env().bound_vdec_surface != nullptr && Env().bound_vdec_surface != win) {
        return -1;
    }
    KUKU_CHECK(win != Env().destroyed_surface_trap);
    Env().bound_vdec_surface = win;
    return kAvErrOk;
}
int32_t MockVdecConfigure(OH_AVCodec* /*c*/, OH_AVFormat* /*f*/) { return kAvErrOk; }
int32_t MockVdecPrepare(OH_AVCodec* /*c*/) { return kAvErrOk; }

int32_t MockVdecStart(OH_AVCodec* codec) {
    // Synchronously fire `onNeedInputBuffer` on the SAME calling thread to verify zero self-deadlock!
    for (uint32_t i = 0; i < 4; ++i) {
        Env().vdec_slots[i].storage.assign(8192, 0);
        Env().vdec_slots[i].attr = {};
        if (Env().vdec_cb.onNeedInputBuffer != nullptr) {
            Env().vdec_cb.onNeedInputBuffer(
                codec, i, reinterpret_cast<OH_AVBuffer*>(&Env().vdec_slots[i]), nullptr);
        }
    }
    return kAvErrOk;
}

int32_t MockVdecStop(OH_AVCodec* codec) {
    // Spawn a worker thread firing callbacks during `Stop()` to verify zero AB-BA deadlock!
    std::thread callback_drain([codec]() {
        FakeAvBuffer dummy;
        dummy.storage.assign(64, 0);
        if (Env().vdec_cb.onNeedInputBuffer != nullptr) {
            Env().vdec_cb.onNeedInputBuffer(
                codec, 0, reinterpret_cast<OH_AVBuffer*>(&dummy), nullptr);
        }
        if (Env().vdec_cb.onNewOutputBuffer != nullptr) {
            Env().vdec_cb.onNewOutputBuffer(
                codec, 0, reinterpret_cast<OH_AVBuffer*>(&dummy), nullptr);
        }
    });
    callback_drain.join();
    Env().bound_vdec_surface = nullptr;
    return kAvErrOk;
}

int32_t MockVdecFlush(OH_AVCodec* /*c*/) {
    ++Env().vdec_flushes;
    return kAvErrOk;
}

int32_t MockVdecReset(OH_AVCodec* /*c*/) {
    ++Env().vdec_resets;
    Env().bound_vdec_surface = nullptr;
    return kAvErrOk;
}

int32_t MockVdecPushInput(OH_AVCodec* codec, uint32_t index) {
    KUKU_CHECK(index < 4);
    KUKU_CHECK(Env().bound_vdec_surface != nullptr);
    KUKU_CHECK(Env().bound_vdec_surface != Env().destroyed_surface_trap);
    const auto& slot = Env().vdec_slots[index];
    {
        std::lock_guard<std::mutex> lock(Env().vdec_mu);
        Env().vdec_pushed.push_back(
            {std::vector<uint8_t>(
                 slot.storage.begin() + slot.attr.offset,
                 slot.storage.begin() + slot.attr.offset + slot.attr.size),
             slot.attr.flags});
    }
    // Recycle input slot immediately and emit decoded frame when VCL frame pushed
    const bool is_cfg_only = (slot.attr.flags & kAvCodecBufferFlagsCodecData) != 0 &&
                             (slot.attr.flags & kAvCodecBufferFlagsSyncFrame) == 0;
    if (Env().vdec_cb.onNeedInputBuffer != nullptr) {
        Env().vdec_cb.onNeedInputBuffer(
            codec, index, reinterpret_cast<OH_AVBuffer*>(&Env().vdec_slots[index]), nullptr);
    }
    if (!is_cfg_only && Env().vdec_cb.onNewOutputBuffer != nullptr) {
        FakeAvBuffer out_buf;
        out_buf.attr.flags = 0;
        Env().vdec_cb.onNewOutputBuffer(
            codec, 0, reinterpret_cast<OH_AVBuffer*>(&out_buf), nullptr);
    }
    return kAvErrOk;
}

int32_t MockVdecRenderOutput(OH_AVCodec* /*c*/, uint32_t /*idx*/) {
    KUKU_CHECK(Env().bound_vdec_surface != nullptr);
    KUKU_CHECK(Env().bound_vdec_surface != Env().destroyed_surface_trap);
    ++Env().vdec_rendered;
    return kAvErrOk;
}

int32_t MockVdecFreeOutput(OH_AVCodec* /*c*/, uint32_t /*idx*/) {
    ++Env().vdec_freed_outputs;
    return kAvErrOk;
}

// H4 `libohinput.so` mocks
int32_t MockInputQueryStatus(Input_InjectionStatus* st) {
    *st = INPUT_INJECTION_AUTHORIZED;
    return 0;
}
int32_t MockInputRequestAuth(Input_InjectAuthorizeCallback cb) {
    if (cb != nullptr) cb(INPUT_INJECTION_AUTHORIZED);
    return 0;
}
Input_MouseEvent* MockCreateMouse() {
    ++Env().mouse_created;
    return reinterpret_cast<Input_MouseEvent*>(new MediaMockEnv::RecordedMouse());
}
void MockDestroyMouse(Input_MouseEvent** me) {
    if (me != nullptr && *me != nullptr) {
        ++Env().mouse_destroyed;
        delete reinterpret_cast<MediaMockEnv::RecordedMouse*>(*me);
        *me = nullptr;
    }
}
void MockSetMouseAction(Input_MouseEvent* me, int32_t a) {
    reinterpret_cast<MediaMockEnv::RecordedMouse*>(me)->action = a;
}
void MockSetMouseX(Input_MouseEvent* me, int32_t x) {
    reinterpret_cast<MediaMockEnv::RecordedMouse*>(me)->x = x;
}
void MockSetMouseY(Input_MouseEvent* me, int32_t y) {
    reinterpret_cast<MediaMockEnv::RecordedMouse*>(me)->y = y;
}
void MockSetMouseBtn(Input_MouseEvent* me, int32_t b) {
    reinterpret_cast<MediaMockEnv::RecordedMouse*>(me)->button = b;
}
void MockSetMouseAxisType(Input_MouseEvent* me, int32_t t) {
    reinterpret_cast<MediaMockEnv::RecordedMouse*>(me)->axis_type = t;
}
void MockSetMouseAxisVal(Input_MouseEvent* me, float v) {
    reinterpret_cast<MediaMockEnv::RecordedMouse*>(me)->axis_val = v;
}
void MockSetMouseTime(Input_MouseEvent* me, int64_t tm) {
    reinterpret_cast<MediaMockEnv::RecordedMouse*>(me)->time = tm;
}
int32_t MockInjectMouseGlobal(const Input_MouseEvent* me) {
    Env().mouse_events.push_back(*reinterpret_cast<const MediaMockEnv::RecordedMouse*>(me));
    return 0;
}

Input_KeyEvent* MockCreateKey() {
    ++Env().key_created;
    return reinterpret_cast<Input_KeyEvent*>(new MediaMockEnv::RecordedKey());
}
void MockDestroyKey(Input_KeyEvent** ke) {
    if (ke != nullptr && *ke != nullptr) {
        ++Env().key_destroyed;
        delete reinterpret_cast<MediaMockEnv::RecordedKey*>(*ke);
        *ke = nullptr;
    }
}
void MockSetKeyAction(Input_KeyEvent* ke, int32_t a) {
    reinterpret_cast<MediaMockEnv::RecordedKey*>(ke)->action = a;
}
void MockSetKeyCode(Input_KeyEvent* ke, int32_t kc) {
    reinterpret_cast<MediaMockEnv::RecordedKey*>(ke)->key_code = kc;
}
void MockSetKeyTime(Input_KeyEvent* ke, int64_t tm) {
    reinterpret_cast<MediaMockEnv::RecordedKey*>(ke)->time = tm;
}
int32_t MockInjectKey(const Input_KeyEvent* ke) {
    Env().key_events.push_back(*reinterpret_cast<const MediaMockEnv::RecordedKey*>(ke));
    return 0;
}

Input_TouchEvent* MockCreateTouch() {
    ++Env().touch_created;
    return reinterpret_cast<Input_TouchEvent*>(new MediaMockEnv::RecordedTouch());
}
void MockDestroyTouch(Input_TouchEvent** te) {
    if (te != nullptr && *te != nullptr) {
        ++Env().touch_destroyed;
        delete reinterpret_cast<MediaMockEnv::RecordedTouch*>(*te);
        *te = nullptr;
    }
}
void MockSetTouchAction(Input_TouchEvent* te, int32_t a) {
    reinterpret_cast<MediaMockEnv::RecordedTouch*>(te)->action = a;
}
void MockSetTouchFinger(Input_TouchEvent* te, int32_t f) {
    reinterpret_cast<MediaMockEnv::RecordedTouch*>(te)->finger = f;
}
void MockSetTouchX(Input_TouchEvent* te, int32_t x) {
    reinterpret_cast<MediaMockEnv::RecordedTouch*>(te)->x = x;
}
void MockSetTouchY(Input_TouchEvent* te, int32_t y) {
    reinterpret_cast<MediaMockEnv::RecordedTouch*>(te)->y = y;
}
void MockSetTouchTime(Input_TouchEvent* /*te*/, int64_t /*tm*/) {}
int32_t MockInjectTouchGlobal(const Input_TouchEvent* te) {
    Env().touch_events.push_back(*reinterpret_cast<const MediaMockEnv::RecordedTouch*>(te));
    return 0;
}

}  // extern "C"

void InstallCoreAndRustMocks() {
    auto& core = GetMediaCoreApi();
    core.format_create = MockFormatCreate;
    core.format_destroy = MockFormatDestroy;
    core.format_set_int = MockFormatSetInt;
    core.format_set_long = MockFormatSetLong;
    core.format_set_double = MockFormatSetDouble;
    core.format_get_int = MockFormatGetInt;
    core.buffer_get_addr = MockBufferGetAddr;
    core.buffer_get_capacity = MockBufferGetCapacity;
    core.buffer_set_attr = MockBufferSetAttr;
    core.buffer_get_attr = MockBufferGetAttr;

    auto& rust = GetRustBridge();
    rust.push_frame = MockRustPushFrame;
    rust.update_caps = MockRustUpdateCaps;
    rust.register_injector = MockRustRegisterInjector;
    rust.set_keyframe_requester = MockRustSetKeyframeReq;
}

void TestAnnexBBitstreamAndSpsParser() {
    // 1. Real High-Profile 1920x1080 H.264 SPS containing `00 00 03` emulation-prevention bytes
    const uint8_t kHigh1080pSps[] = {
        0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x28, 0xac, 0xd9, 0x40,
        0x78, 0x02, 0x27, 0xe5, 0xc0, 0x44, 0x00, 0x00, 0x03, 0x00, 0x04,
        0x00, 0x00, 0x03, 0x00, 0xf0, 0x3c, 0x60, 0xc6, 0x58};
    std::vector<uint8_t> extracted;
    const auto info =
        InspectAndExtractAnnexB(kHigh1080pSps, sizeof(kHigh1080pSps), false, &extracted);
    KUKU_CHECK(info.has_sps);
    KUKU_CHECK(!info.has_pps);
    KUKU_CHECK(!info.has_vcl_slice);
    KUKU_CHECK(info.sps_width == 1920);
    KUKU_CHECK(info.sps_height == 1080);

    // 2. Portrait 1080x1920 cropped Baseline SPS + PPS
    const auto sps_portrait = MakeAvcBaselineSps(1080, 1920);
    std::vector<uint8_t> combo = sps_portrait;
    const uint8_t pps[] = {0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80};
    combo.insert(combo.end(), pps, pps + sizeof(pps));
    const auto p_info = InspectAndExtractAnnexB(combo.data(), combo.size(), false, &extracted);
    KUKU_CHECK(p_info.HasCompleteParameterSets(false));
    KUKU_CHECK(p_info.sps_width == 1080);
    KUKU_CHECK(p_info.sps_height == 1920);

    // 3. HEVC 2560x1440 VPS + SPS + PPS
    const uint8_t vps_hevc[] = {0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0x0c, 0x01, 0xff};
    const auto sps_hevc = MakeHevcSps(2560, 1440);
    const uint8_t pps_hevc[] = {0x00, 0x00, 0x00, 0x01, 0x44, 0x01, 0xc1, 0x73};
    std::vector<uint8_t> hevc_cfg(vps_hevc, vps_hevc + sizeof(vps_hevc));
    hevc_cfg.insert(hevc_cfg.end(), sps_hevc.begin(), sps_hevc.end());
    hevc_cfg.insert(hevc_cfg.end(), pps_hevc, pps_hevc + sizeof(pps_hevc));
    const auto h_info =
        InspectAndExtractAnnexB(hevc_cfg.data(), hevc_cfg.size(), true, &extracted);
    KUKU_CHECK(h_info.HasCompleteParameterSets(true));
    KUKU_CHECK(h_info.sps_width == 2560);
    KUKU_CHECK(h_info.sps_height == 1440);
}

void TestH3ScreenCaptureCodecDataCachingAndIdrPrepend() {
    auto& pipe = ScreenCaptureHwPipeline::Instance();
    AvScreenCaptureApi cap_api{};
    cap_api.create = MockCapCreate;
    cap_api.init = MockCapInit;
    cap_api.set_mic_enabled = MockCapSetMic;
    cap_api.set_state_callback = MockCapSetStateCb;
    cap_api.set_error_callback = MockCapSetErrCb;
    cap_api.start_with_surface = MockCapStartSurface;
    cap_api.stop = MockCapStop;
    cap_api.release = MockCapRelease;

    AvVencApi venc_api{};
    venc_api.create_by_mime = MockVencCreate;
    venc_api.destroy = MockVencDestroy;
    venc_api.register_callback = MockVencRegCb;
    venc_api.configure = MockVencConfigure;
    venc_api.prepare = MockVencPrepare;
    venc_api.start = MockVencStart;
    venc_api.stop = MockVencStop;
    venc_api.get_surface = MockVencGetSurface;
    venc_api.free_output = MockVencFreeOutput;
    venc_api.set_parameter = MockVencSetParam;
    venc_api.notify_eos = MockVencNotifyEos;

    pipe.OverrideApisForTesting(cap_api, venc_api);
    pipe.ResetForTesting();
    Env().rust_frames.clear();
    Env().venc_free_output_calls = 0;

    KUKU_CHECK(pipe.Start(1080, 1920, 60, 8000000) == 0);

    auto emit_venc_buf = [](const std::vector<uint8_t>& bytes, uint32_t flags) {
        FakeAvBuffer buf;
        buf.storage = bytes;
        buf.attr.offset = 0;
        buf.attr.size = static_cast<int32_t>(bytes.size());
        buf.attr.pts = 16666;
        buf.attr.flags = flags;
        Env().venc_cb.onNewOutputBuffer(
            Env().active_venc, 0, reinterpret_cast<OH_AVBuffer*>(&buf), nullptr);
    };

    // 1. Emit out-of-band `AVCODEC_BUFFER_FLAGS_CODEC_DATA` (`SPS + PPS` only, no IDR slice)
    std::vector<uint8_t> sps_pps = MakeAvcBaselineSps(1088, 1920);
    const uint8_t pps[] = {0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80};
    sps_pps.insert(sps_pps.end(), pps, pps + sizeof(pps));
    emit_venc_buf(sps_pps, kAvCodecBufferFlagsCodecData);

    const auto st_after_cfg = pipe.GetStats();
    KUKU_CHECK(st_after_cfg.codec_data_cached);
    KUKU_CHECK(st_after_cfg.encoded_frames == 0);
    KUKU_CHECK(Env().rust_frames.size() == 1);
    KUKU_CHECK(Env().rust_frames[0].flags == kOhosFrameFlagCodecConfig);

    // 2. Emit bare IDR slice (`SYNC_FRAME` WITHOUT `SPS/PPS`) -> MUST prepend `SPS/PPS`!
    const std::vector<uint8_t> bare_idr = {0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x21};
    emit_venc_buf(bare_idr, kAvCodecBufferFlagsSyncFrame);

    KUKU_CHECK(Env().rust_frames.size() == 2);
    const auto& idr_1 = Env().rust_frames[1];
    KUKU_CHECK(idr_1.flags == kOhosFrameFlagKeyframe);
    KUKU_CHECK(idr_1.bytes.size() == sps_pps.size() + bare_idr.size());
    KUKU_CHECK(std::memcmp(idr_1.bytes.data(), sps_pps.data(), sps_pps.size()) == 0);
    KUKU_CHECK(
        std::memcmp(idr_1.bytes.data() + sps_pps.size(), bare_idr.data(), bare_idr.size()) == 0);

    // 3. Emit P-frame -> MUST NOT prepend `SPS/PPS`!
    const std::vector<uint8_t> p_frame = {0x00, 0x00, 0x00, 0x01, 0x41, 0x9a, 0x10, 0x20};
    emit_venc_buf(p_frame, kAvCodecBufferFlagsNone);
    KUKU_CHECK(Env().rust_frames.size() == 3);
    KUKU_CHECK(Env().rust_frames[2].flags == 0);
    KUKU_CHECK(Env().rust_frames[2].bytes == p_frame);

    // 4. Request immediate keyframe from Rust callback & emit 2nd bare IDR -> MUST prepend again!
    KUKU_CHECK(Env().rust_kf_cb != nullptr);
    KUKU_CHECK(Env().rust_kf_cb() == 0);
    KUKU_CHECK(Env().last_req_i_frame.load() == 1);
    emit_venc_buf(bare_idr, kAvCodecBufferFlagsSyncFrame);
    KUKU_CHECK(Env().rust_frames.size() == 4);
    KUKU_CHECK(Env().rust_frames[3].bytes.size() == sps_pps.size() + bare_idr.size());

    // 5. Emit already-prefixed IDR (`SPS + PPS + IDR`) -> MUST NOT duplicate `SPS/PPS`!
    std::vector<uint8_t> full_idr = sps_pps;
    full_idr.insert(full_idr.end(), bare_idr.begin(), bare_idr.end());
    emit_venc_buf(full_idr, kAvCodecBufferFlagsSyncFrame);
    KUKU_CHECK(Env().rust_frames.size() == 5);
    KUKU_CHECK(Env().rust_frames[4].bytes.size() == full_idr.size());

    const auto final_st = pipe.GetStats();
    KUKU_CHECK(final_st.encoded_frames == 4);
    KUKU_CHECK(final_st.keyframes == 3);
    KUKU_CHECK(final_st.prepended_keyframes == 2);
    KUKU_CHECK(Env().venc_free_output_calls.load() == 5);

    pipe.Stop();
    KUKU_CHECK(Env().format_created.load() == Env().format_destroyed.load());
}

void TestH2VdecSurfaceRecreateReplayAndDynamicResolution() {
    auto& dec = XComponentHwDecoder::Instance();
    AceXComponentApi xapi{};
    xapi.get_size = MockXCompGetSize;
    xapi.register_callback = MockXCompRegCb;
    xapi.set_expected_rate_range = MockXCompSetRate;

    AvVdecApi vapi{};
    vapi.create_by_mime = MockVdecCreate;
    vapi.destroy = MockVdecDestroy;
    vapi.register_callback = MockVdecRegCb;
    vapi.set_surface = MockVdecSetSurface;
    vapi.configure = MockVdecConfigure;
    vapi.prepare = MockVdecPrepare;
    vapi.start = MockVdecStart;
    vapi.stop = MockVdecStop;
    vapi.flush = MockVdecFlush;
    vapi.reset = MockVdecReset;
    vapi.push_input = MockVdecPushInput;
    vapi.render_output = MockVdecRenderOutput;
    vapi.free_output = MockVdecFreeOutput;

    dec.OverrideApisForTesting(xapi, vapi);
    dec.ResetForTesting();
    Env().vdec_pushed.clear();
    Env().vdec_rendered = 0;

    auto* comp = reinterpret_cast<OH_NativeXComponent*>(0x7001);
    auto* win1 = reinterpret_cast<OHNativeWindow*>(0x6001);
    auto* win2 = reinterpret_cast<OHNativeWindow*>(0x6002);

    KUKU_CHECK(dec.AttachNativeXComponent(comp));
    KUKU_CHECK(Env().xcomp_cb != nullptr);

    // 1. Create initial surface & start 1280x720 AVC decoder
    Env().xcomp_cb->OnSurfaceCreated(comp, win1);
    KUKU_CHECK(dec.ConfigureAndStart(1280, 720, 120, false) == 0);

    std::vector<uint8_t> avc_cfg = MakeAvcBaselineSps(1280, 720);
    const uint8_t pps[] = {0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80};
    avc_cfg.insert(avc_cfg.end(), pps, pps + sizeof(pps));
    const std::vector<uint8_t> bare_idr = {0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x21};
    const std::vector<uint8_t> p_slice = {0x00, 0x00, 0x00, 0x01, 0x41, 0x9a, 0x33};

    std::vector<uint8_t> initial_au = avc_cfg;
    initial_au.insert(initial_au.end(), bare_idr.begin(), bare_idr.end());
    KUKU_CHECK(dec.DecodeAnnexBPacket(initial_au.data(), initial_au.size(), 1000, true, false, false) == 0);
    KUKU_CHECK(Env().vdec_rendered.load() == 1);

    // 2. Foldable unfold: `OnSurfaceDestroyed(win1)` -> poison `win1` to catch any UAF -> `OnSurfaceCreated(win2)`
    Env().destroyed_surface_trap = win1;
    Env().xcomp_cb->OnSurfaceDestroyed(comp, win1);
    // Feeding packet while surface is destroyed MUST NOT touch `win1` or deadlock!
    KUKU_CHECK(dec.DecodeAnnexBPacket(p_slice.data(), p_slice.size(), 2000, false, false, false) == -1002);

    Env().vdec_pushed.clear();
    Env().xcomp_cb->OnSurfaceCreated(comp, win2);

    // Orphan P-frame before IDR on recreated surface MUST be rejected cleanly (`-4`)
    KUKU_CHECK(dec.DecodeAnnexBPacket(p_slice.data(), p_slice.size(), 3000, false, false, false) == -4);

    // Next bare IDR (`00 00 00 01 65 ...` WITHOUT inline SPS/PPS): cached `SPS/PPS` MUST already
    // have been replayed (`CODEC_DATA`) on `OnSurfaceCreated` / before the IDR!
    KUKU_CHECK(dec.DecodeAnnexBPacket(bare_idr.data(), bare_idr.size(), 4000, true, false, false) == 0);
    {
        std::lock_guard<std::mutex> lock(Env().vdec_mu);
        KUKU_CHECK(Env().vdec_pushed.size() == 2);
        KUKU_CHECK(Env().vdec_pushed[0].flags == kAvCodecBufferFlagsCodecData);
        KUKU_CHECK(Env().vdec_pushed[0].bytes == avc_cfg);
        KUKU_CHECK((Env().vdec_pushed[1].flags & kAvCodecBufferFlagsSyncFrame) != 0);
    }
    KUKU_CHECK(dec.GetStats().replayed_codec_configs >= 1);

    // 3. Dynamic mid-stream resolution / orientation change (`1280x720` -> `1920x1080`)
    std::vector<uint8_t> rotated_au = MakeAvcBaselineSps(1920, 1080);
    rotated_au.insert(rotated_au.end(), pps, pps + sizeof(pps));
    rotated_au.insert(rotated_au.end(), bare_idr.begin(), bare_idr.end());
    KUKU_CHECK(dec.DecodeAnnexBPacket(rotated_au.data(), rotated_au.size(), 5000, true, false, false) == 0);
    const auto st_rot = dec.GetStats();
    KUKU_CHECK(st_rot.width == 1920);
    KUKU_CHECK(st_rot.height == 1080);
    KUKU_CHECK(st_rot.stream_reconfigures >= 1);

    // 4. HEVC `VPS/SPS/PPS` caching + surface recreate replay
    const uint8_t vps_h[] = {0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0x0c, 0x01, 0xff};
    const auto sps_h = MakeHevcSps(1920, 1080);
    const uint8_t pps_h[] = {0x00, 0x00, 0x00, 0x01, 0x44, 0x01, 0xc1, 0x73};
    std::vector<uint8_t> hevc_cfg(vps_h, vps_h + sizeof(vps_h));
    hevc_cfg.insert(hevc_cfg.end(), sps_h.begin(), sps_h.end());
    hevc_cfg.insert(hevc_cfg.end(), pps_h, pps_h + sizeof(pps_h));
    const std::vector<uint8_t> bare_hevc_idr = {0x00, 0x00, 0x00, 0x01, 0x26, 0x01, 0xaf, 0x11};

    KUKU_CHECK(dec.DecodeAnnexBPacket(hevc_cfg.data(), hevc_cfg.size(), 6000, false, true, true) == 0);
    KUKU_CHECK(dec.DecodeAnnexBPacket(bare_hevc_idr.data(), bare_hevc_idr.size(), 6000, true, false, true) == 0);

    Env().xcomp_cb->OnSurfaceDestroyed(comp, win2);
    Env().destroyed_surface_trap = win2;
    auto* win3 = reinterpret_cast<OHNativeWindow*>(0x6003);
    Env().vdec_pushed.clear();
    Env().xcomp_cb->OnSurfaceCreated(comp, win3);
    KUKU_CHECK(dec.DecodeAnnexBPacket(bare_hevc_idr.data(), bare_hevc_idr.size(), 7000, true, false, true) == 0);
    {
        std::lock_guard<std::mutex> lock(Env().vdec_mu);
        KUKU_CHECK(Env().vdec_pushed.size() == 2);
        KUKU_CHECK(Env().vdec_pushed[0].flags == kAvCodecBufferFlagsCodecData);
        KUKU_CHECK(Env().vdec_pushed[0].bytes == hevc_cfg);
    }

    dec.StopDecoder();
    Env().destroyed_surface_trap = nullptr;
    KUKU_CHECK(Env().format_created.load() == Env().format_destroyed.load());
}

void TestH4PcInputWheelMultidisplayAndModifierRelease() {
    auto& inj = PcInputInjector::Instance();
    OhInputApi api{};
    api.request_injection = MockInputRequestAuth;
    api.query_authorized_status = MockInputQueryStatus;
    api.create_mouse = MockCreateMouse;
    api.destroy_mouse = MockDestroyMouse;
    api.set_mouse_action = MockSetMouseAction;
    api.set_mouse_x = MockSetMouseX;
    api.set_mouse_y = MockSetMouseY;
    api.set_mouse_button = MockSetMouseBtn;
    api.set_mouse_axis_type = MockSetMouseAxisType;
    api.set_mouse_axis_value = MockSetMouseAxisVal;
    api.set_mouse_time = MockSetMouseTime;
    api.inject_mouse_global = MockInjectMouseGlobal;
    api.create_key = MockCreateKey;
    api.destroy_key = MockDestroyKey;
    api.set_key_action = MockSetKeyAction;
    api.set_key_code = MockSetKeyCode;
    api.set_key_time = MockSetKeyTime;
    api.inject_key = MockInjectKey;
    api.create_touch = MockCreateTouch;
    api.destroy_touch = MockDestroyTouch;
    api.set_touch_action = MockSetTouchAction;
    api.set_touch_finger = MockSetTouchFinger;
    api.set_touch_x = MockSetTouchX;
    api.set_touch_y = MockSetTouchY;
    api.set_touch_time = MockSetTouchTime;
    api.inject_touch_global = MockInjectTouchGlobal;

    inj.OverrideApiForTesting(api);
    inj.ResetForTesting();
    Env().mouse_events.clear();
    Env().key_events.clear();
    Env().touch_events.clear();

    // 1. Retail `phone` deviceType MUST strictly block injection
    inj.SetDeviceType("phone");
    KUKU_CHECK(inj.InjectMouseGlobal(false, 1, 100, 100) < 0);
    KUKU_CHECK(inj.InjectWheelScroll(0.0f, -1.0f) < 0);
    KUKU_CHECK(inj.InjectUsbHidKey(0x04, true) < 0);

    // 2. Enable `2in1` PC + authorized status + negative-origin left secondary display `[-2560..0, 0..1440]`
    inj.SetDeviceType("2in1");
    KUKU_CHECK(inj.GetStatus().authorized);
    inj.SetDisplayGeometry(-2560, 0, 2560, 1440, -2560, 0, 6400, 2160);

    KUKU_CHECK(inj.InjectMouseNormalized(0, 0, 0) == 0);
    KUKU_CHECK(Env().mouse_events.back().x == -2560);
    KUKU_CHECK(Env().mouse_events.back().y == 0);

    KUKU_CHECK(inj.InjectMouseNormalized(0, 65535, 65535) == 0);
    KUKU_CHECK(Env().mouse_events.back().x == -1);
    KUKU_CHECK(Env().mouse_events.back().y == 1439);

    // Relative motion on negative-origin display clamps to `-2560` instead of `0`!
    KUKU_CHECK(inj.InjectMouseGlobal(true, 0x01, -3000, -2000) == 0);
    KUKU_CHECK(Env().mouse_events.back().x == -2560);
    KUKU_CHECK(Env().mouse_events.back().y == 0);
    KUKU_CHECK(Env().mouse_events.back().action == kOhInputMouseActionButtonDown);

    // 3. Wheel scroll `AXIS_BEGIN` -> `AXIS_UPDATE` -> `AXIS_END` with `actionTime == -1`
    const size_t before_wheel = Env().mouse_events.size();
    KUKU_CHECK(inj.InjectWheelScroll(1.5f, -3.0f, true) == 0);
    KUKU_CHECK(Env().mouse_events.size() == before_wheel + 6);
    KUKU_CHECK(Env().mouse_events[before_wheel + 0].action == kOhInputMouseActionAxisBegin);
    KUKU_CHECK(Env().mouse_events[before_wheel + 1].action == kOhInputMouseActionAxisUpdate);
    KUKU_CHECK(Env().mouse_events[before_wheel + 1].axis_type == kOhInputMouseAxisScrollVertical);
    KUKU_CHECK(Env().mouse_events[before_wheel + 1].axis_val == -3.0f);
    KUKU_CHECK(Env().mouse_events[before_wheel + 1].time == -1);
    KUKU_CHECK(Env().mouse_events[before_wheel + 2].action == kOhInputMouseActionAxisEnd);
    KUKU_CHECK(Env().mouse_events[before_wheel + 4].axis_type == kOhInputMouseAxisScrollHorizontal);
    KUKU_CHECK(Env().mouse_events[before_wheel + 4].axis_val == 1.5f);

    // 4. Hold CtrlLeft, ShiftRight, AltLeft, MetaRight, key `A`, mouse Left, and touch finger 1 -> ReleaseAll!
    KUKU_CHECK(inj.InjectUsbHidKey(0xE0, true) == 0);  // CtrlLeft
    KUKU_CHECK(inj.InjectUsbHidKey(0xE5, true) == 0);  // ShiftRight
    KUKU_CHECK(inj.InjectUsbHidKey(0xE2, true) == 0);  // AltLeft
    KUKU_CHECK(inj.InjectUsbHidKey(0xE7, true) == 0);  // MetaRight
    KUKU_CHECK(inj.InjectUsbHidKey(0x04, true) == 0);  // Key A
    KUKU_CHECK(inj.InjectTouchPoint(1, true, 500, 600) == 0);

    Env().key_events.clear();
    inj.ReleaseAllHeldInputs();

    // Every held key + all 8 modifiers MUST receive KEY_ACTION_UP, mouse left BUTTON_UP, touch UP!
    int key_ups = 0;
    for (const auto& ke : Env().key_events) {
        if (ke.action == kOhInputKeyActionUp) {
            ++key_ups;
        }
    }
    KUKU_CHECK(key_ups == 9);  // `A` + all 8 modifier keycodes
    KUKU_CHECK(inj.GetStatus().released_modifiers == 4);
    KUKU_CHECK(Env().mouse_events.back().action == kOhInputMouseActionButtonUp);
    KUKU_CHECK(Env().mouse_events.back().button == kOhInputMouseButtonLeft);
    KUKU_CHECK(Env().touch_events.back().action == kOhInputTouchActionUp);
    KUKU_CHECK(Env().touch_events.back().finger == 1);

    // Zero NDK event handle leaks!
    KUKU_CHECK(Env().mouse_created.load() == Env().mouse_destroyed.load());
    KUKU_CHECK(Env().key_created.load() == Env().key_destroyed.load());
    KUKU_CHECK(Env().touch_created.load() == Env().touch_destroyed.load());
}

}  // namespace

int main() {
    InstallCoreAndRustMocks();
    TestAnnexBBitstreamAndSpsParser();
    TestH3ScreenCaptureCodecDataCachingAndIdrPrepend();
    TestH2VdecSurfaceRecreateReplayAndDynamicResolution();
    TestH4PcInputWheelMultidisplayAndModifierRelease();
    std::printf("OK: All 4 OpenHarmony C++17 NDK host test suites passed (zero leaks).\n");
    return 0;
}
