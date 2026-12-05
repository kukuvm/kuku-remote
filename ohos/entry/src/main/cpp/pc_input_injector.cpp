#include "pc_input_injector.h"

#include <cmath>
#include <cstring>
#include <map>
#include <mutex>
#include <set>
#include <utility>

namespace kuku_ohos {
namespace {

// Official OpenHarmony `<multimodalinput/oh_key_code.h>` keycodes
constexpr int32_t kKeyCodeFn = 0;
constexpr int32_t kKeyCodeBack = 2;
constexpr int32_t kKeyCode0 = 2000;
constexpr int32_t kKeyCodeA = 2017;
constexpr int32_t kKeyCodeComma = 2043;
constexpr int32_t kKeyCodePeriod = 2044;
constexpr int32_t kKeyCodeAltLeft = 2045;
constexpr int32_t kKeyCodeAltRight = 2046;
constexpr int32_t kKeyCodeShiftLeft = 2047;
constexpr int32_t kKeyCodeShiftRight = 2048;
constexpr int32_t kKeyCodeTab = 2049;
constexpr int32_t kKeyCodeSpace = 2050;
constexpr int32_t kKeyCodeEnter = 2054;
constexpr int32_t kKeyCodeDel = 2055;  // Backspace
constexpr int32_t kKeyCodeGrave = 2056;
constexpr int32_t kKeyCodeMinus = 2057;
constexpr int32_t kKeyCodeEquals = 2058;
constexpr int32_t kKeyCodeLeftBracket = 2059;
constexpr int32_t kKeyCodeRightBracket = 2060;
constexpr int32_t kKeyCodeBackslash = 2061;
constexpr int32_t kKeyCodeSemicolon = 2062;
constexpr int32_t kKeyCodeApostrophe = 2063;
constexpr int32_t kKeyCodeSlash = 2064;
constexpr int32_t kKeyCodeDpadUp = 2012;
constexpr int32_t kKeyCodeDpadDown = 2013;
constexpr int32_t kKeyCodeDpadLeft = 2014;
constexpr int32_t kKeyCodeDpadRight = 2015;
constexpr int32_t kKeyCodePageUp = 2068;
constexpr int32_t kKeyCodePageDown = 2069;
constexpr int32_t kKeyCodeEscape = 2070;
constexpr int32_t kKeyCodeForwardDel = 2071;
constexpr int32_t kKeyCodeCtrlLeft = 2072;
constexpr int32_t kKeyCodeCtrlRight = 2073;
constexpr int32_t kKeyCodeCapsLock = 2074;
constexpr int32_t kKeyCodeScrollLock = 2075;
constexpr int32_t kKeyCodeMetaLeft = 2076;
constexpr int32_t kKeyCodeMetaRight = 2077;
constexpr int32_t kKeyCodeSysRq = 2079;
constexpr int32_t kKeyCodeMoveHome = 2081;
constexpr int32_t kKeyCodeMoveEnd = 2082;
constexpr int32_t kKeyCodeInsert = 2083;
constexpr int32_t kKeyCodeF1 = 2090;
constexpr int32_t kKeyCodeNumLock = 2102;

constexpr int32_t kAllModifierKeyCodes[8] = {
    kKeyCodeCtrlLeft,
    kKeyCodeShiftLeft,
    kKeyCodeAltLeft,
    kKeyCodeMetaLeft,
    kKeyCodeCtrlRight,
    kKeyCodeShiftRight,
    kKeyCodeAltRight,
    kKeyCodeMetaRight,
};

struct BtnBit {
    uint8_t mask;
    int32_t oh_btn;
};

constexpr BtnBit kMouseButtons[5] = {
    {0x01, kOhInputMouseButtonLeft},
    {0x02, kOhInputMouseButtonRight},
    {0x04, kOhInputMouseButtonMiddle},
    {0x08, kOhInputMouseButtonBack},
    {0x10, kOhInputMouseButtonForward},
};

struct InjectorInternalState {
    mutable std::mutex mu;
    OhInputApi api;
    bool is_2in1 = false;
    Input_InjectionStatus auth_status = INPUT_INJECTION_UNAUTHORIZED;

    int32_t display_origin_x = 0;
    int32_t display_origin_y = 0;
    uint32_t display_width = 1920;
    uint32_t display_height = 1280;

    int32_t virtual_left = 0;
    int32_t virtual_top = 0;
    uint32_t virtual_width = 1920;
    uint32_t virtual_height = 1280;

    int32_t cursor_x = 960;
    int32_t cursor_y = 640;
    uint8_t prev_buttons = 0;
    std::set<int32_t> held_keycodes;
    std::map<int32_t, std::pair<int32_t, int32_t>> active_fingers;
    uint64_t injected_events = 0;
    uint64_t released_modifiers = 0;
    int32_t last_error = 0;
};

InjectorInternalState& InjState() noexcept {
    static InjectorInternalState s;
    return s;
}

extern "C" int32_t OnRustInjectInputCallback(const OhosInjectedInputEvent* ev) {
    if (ev == nullptr) {
        return -1;
    }
    return PcInputInjector::Instance().InjectFromRustEvent(*ev);
}

void SyncAuthorizationWithRust(bool authorized) noexcept {
    auto& rust = GetRustBridge();
    if (rust.EnsureLoaded()) {
        if (rust.register_injector != nullptr) {
            rust.register_injector(authorized ? &OnRustInjectInputCallback : nullptr);
        }
        if (rust.update_caps != nullptr) {
            rust.update_caps(-1, -1, authorized ? 1 : 0, 0, 0, 0);
        }
    }
}

void InjectKeyUpLocked(InjectorInternalState& st, int32_t kc) noexcept {
    if (st.api.create_key == nullptr || st.api.destroy_key == nullptr ||
        st.api.inject_key == nullptr) {
        return;
    }
    Input_KeyEvent* ke = st.api.create_key();
    if (ke == nullptr) {
        return;
    }
    st.api.set_key_action(ke, kOhInputKeyActionUp);
    st.api.set_key_code(ke, kc);
    if (st.api.set_key_time != nullptr) {
        st.api.set_key_time(ke, -1);
    }
    (void)st.api.inject_key(ke);
    st.api.destroy_key(&ke);
}

void ReleaseModifiersLocked(InjectorInternalState& st) noexcept {
    const bool can_inject =
        st.is_2in1 && (st.auth_status == INPUT_INJECTION_AUTHORIZED) && st.api.EnsureLoadedFor2In1();
    for (int32_t mod_kc : kAllModifierKeyCodes) {
        const bool was_held = st.held_keycodes.erase(mod_kc) > 0;
        if (can_inject) {
            // Always send defensive KEY_UP for all 8 modifier keycodes (Ctrl/Shift/Alt/Meta L+R)
            // so even out-of-band modifier states never stay stuck on HarmonyOS PC `2in1`!
            InjectKeyUpLocked(st, mod_kc);
            if (was_held) {
                ++st.released_modifiers;
            }
        }
    }
}

void ReleaseAllHeldLocked(InjectorInternalState& st) noexcept {
    const bool can_inject =
        st.is_2in1 && (st.auth_status == INPUT_INJECTION_AUTHORIZED) && st.api.EnsureLoadedFor2In1();
    if (can_inject) {
        // 1. Release any held mouse buttons (`Left`/`Right`/`Middle`/`Back`/`Forward`)
        const auto mouse_fn = st.api.inject_mouse_global != nullptr ? st.api.inject_mouse_global
                                                                    : st.api.inject_mouse;
        if (st.prev_buttons != 0 && mouse_fn != nullptr && st.api.create_mouse != nullptr &&
            st.api.destroy_mouse != nullptr) {
            for (const auto& b : kMouseButtons) {
                if ((st.prev_buttons & b.mask) != 0) {
                    Input_MouseEvent* me = st.api.create_mouse();
                    if (me != nullptr) {
                        st.api.set_mouse_action(me, kOhInputMouseActionButtonUp);
                        st.api.set_mouse_x(me, st.cursor_x);
                        st.api.set_mouse_y(me, st.cursor_y);
                        st.api.set_mouse_button(me, b.oh_btn);
                        if (st.api.set_mouse_time != nullptr) {
                            st.api.set_mouse_time(me, -1);
                        }
                        (void)mouse_fn(me);
                        st.api.destroy_mouse(&me);
                    }
                }
            }
        }

        // 2. Release any active multitouch slots at their last known coordinates
        const auto touch_fn = st.api.inject_touch_global != nullptr ? st.api.inject_touch_global
                                                                    : st.api.inject_touch;
        if (!st.active_fingers.empty() && touch_fn != nullptr && st.api.create_touch != nullptr &&
            st.api.destroy_touch != nullptr) {
            for (const auto& kv : st.active_fingers) {
                Input_TouchEvent* te = st.api.create_touch();
                if (te != nullptr) {
                    st.api.set_touch_action(te, kOhInputTouchActionUp);
                    st.api.set_touch_finger(te, kv.first);
                    st.api.set_touch_x(te, kv.second.first);
                    st.api.set_touch_y(te, kv.second.second);
                    if (st.api.set_touch_time != nullptr) {
                        st.api.set_touch_time(te, -1);
                    }
                    (void)touch_fn(te);
                    st.api.destroy_touch(&te);
                }
            }
        }

        // 3. Release all held regular keys, followed by full 8-modifier sweep
        for (int32_t kc : st.held_keycodes) {
            bool is_mod = false;
            for (int32_t mod_kc : kAllModifierKeyCodes) {
                if (kc == mod_kc) {
                    is_mod = true;
                    break;
                }
            }
            if (!is_mod) {
                InjectKeyUpLocked(st, kc);
            }
        }
    }

    ReleaseModifiersLocked(st);
    st.held_keycodes.clear();
    st.active_fingers.clear();
    st.prev_buttons = 0;
}

int32_t ClampToSpan(int64_t val, int32_t origin, uint32_t extent) noexcept {
    const int64_t lo = static_cast<int64_t>(origin);
    const int64_t hi = lo + static_cast<int64_t>(extent > 1u ? extent - 1u : 0u);
    if (val < lo) {
        return static_cast<int32_t>(lo);
    }
    if (val > hi) {
        return static_cast<int32_t>(hi);
    }
    return static_cast<int32_t>(val);
}

void MapNormalizedPointImpl(
    int32_t norm_x,
    int32_t norm_y,
    int32_t origin_x,
    int32_t origin_y,
    uint32_t width,
    uint32_t height,
    int32_t* out_x,
    int32_t* out_y) noexcept {
    const int32_t cx = norm_x < 0 ? 0 : (norm_x > 65535 ? 65535 : norm_x);
    const int32_t cy = norm_y < 0 ? 0 : (norm_y > 65535 ? 65535 : norm_y);
    const double nx = static_cast<double>(cx) / 65535.0;
    const double ny = static_cast<double>(cy) / 65535.0;
    const double span_w = static_cast<double>(width > 1u ? width - 1u : 1u);
    const double span_h = static_cast<double>(height > 1u ? height - 1u : 1u);
    if (out_x != nullptr) {
        *out_x = static_cast<int32_t>(
            std::lround(static_cast<double>(origin_x) + nx * span_w));
    }
    if (out_y != nullptr) {
        *out_y = static_cast<int32_t>(
            std::lround(static_cast<double>(origin_y) + ny * span_h));
    }
}

}  // namespace

PcInputInjector& PcInputInjector::Instance() noexcept {
    static PcInputInjector inst;
    return inst;
}

void PcInputInjector::OverrideApiForTesting(const OhInputApi& api) noexcept {
    auto& st = InjState();
    std::lock_guard<std::mutex> lock(st.mu);
    st.api = api;
}

void PcInputInjector::ResetForTesting() noexcept {
    auto& st = InjState();
    std::lock_guard<std::mutex> lock(st.mu);
    st.is_2in1 = false;
    st.auth_status = INPUT_INJECTION_UNAUTHORIZED;
    st.display_origin_x = 0;
    st.display_origin_y = 0;
    st.display_width = 1920;
    st.display_height = 1280;
    st.virtual_left = 0;
    st.virtual_top = 0;
    st.virtual_width = 1920;
    st.virtual_height = 1280;
    st.cursor_x = 960;
    st.cursor_y = 640;
    st.prev_buttons = 0;
    st.held_keycodes.clear();
    st.active_fingers.clear();
    st.injected_events = 0;
    st.released_modifiers = 0;
    st.last_error = 0;
}

void PcInputInjector::SetDeviceType(const char* device_type) noexcept {
    const bool next_is_2in1 =
        (device_type != nullptr) && (std::strcmp(device_type, "2in1") == 0);
    bool authorized_now = false;
    {
        auto& st = InjState();
        std::lock_guard<std::mutex> lock(st.mu);
        if (!next_is_2in1 && st.is_2in1) {
            ReleaseAllHeldLocked(st);
        }
        st.is_2in1 = next_is_2in1;
        if (!st.is_2in1) {
            st.auth_status = INPUT_INJECTION_UNAUTHORIZED;
        } else if (st.api.EnsureLoadedFor2In1() && st.api.query_authorized_status != nullptr) {
            Input_InjectionStatus queried = INPUT_INJECTION_UNAUTHORIZED;
            if (st.api.query_authorized_status(&queried) == 0) {
                st.auth_status = queried;
            }
        }
        authorized_now = st.is_2in1 && (st.auth_status == INPUT_INJECTION_AUTHORIZED);
    }
    SyncAuthorizationWithRust(authorized_now);
}

void PcInputInjector::SetDisplayGeometry(
    int32_t origin_x,
    int32_t origin_y,
    uint32_t width,
    uint32_t height,
    int32_t virtual_left,
    int32_t virtual_top,
    uint32_t virtual_width,
    uint32_t virtual_height) noexcept {
    auto& st = InjState();
    std::lock_guard<std::mutex> lock(st.mu);
    const uint32_t clean_w = width >= 64u ? width : 1920u;
    const uint32_t clean_h = height >= 64u ? height : 1280u;
    st.display_origin_x = origin_x;
    st.display_origin_y = origin_y;
    st.display_width = clean_w;
    st.display_height = clean_h;
    st.virtual_left = virtual_width >= clean_w ? virtual_left : origin_x;
    st.virtual_top = virtual_height >= clean_h ? virtual_top : origin_y;
    st.virtual_width = virtual_width >= clean_w ? virtual_width : clean_w;
    st.virtual_height = virtual_height >= clean_h ? virtual_height : clean_h;
    st.cursor_x = ClampToSpan(st.cursor_x, st.virtual_left, st.virtual_width);
    st.cursor_y = ClampToSpan(st.cursor_y, st.virtual_top, st.virtual_height);
}

void PcInputInjector::MapNormalizedToDisplay(
    int32_t norm_x_65535,
    int32_t norm_y_65535,
    int32_t* out_x,
    int32_t* out_y) const noexcept {
    auto& st = InjState();
    std::lock_guard<std::mutex> lock(st.mu);
    MapNormalizedPointImpl(
        norm_x_65535,
        norm_y_65535,
        st.display_origin_x,
        st.display_origin_y,
        st.display_width,
        st.display_height,
        out_x,
        out_y);
}

int32_t PcInputInjector::QueryAuthorizationStatus() noexcept {
    bool authorized_now = false;
    int32_t code = 0;
    {
        auto& st = InjState();
        std::lock_guard<std::mutex> lock(st.mu);
        if (!st.is_2in1) {
            return static_cast<int32_t>(INPUT_INJECTION_UNAUTHORIZED);
        }
        if (!st.api.EnsureLoadedFor2In1()) {
            st.last_error = -3001;
            return static_cast<int32_t>(INPUT_INJECTION_UNAUTHORIZED);
        }
        if (st.api.query_authorized_status != nullptr) {
            Input_InjectionStatus queried = INPUT_INJECTION_UNAUTHORIZED;
            if (st.api.query_authorized_status(&queried) == 0) {
                st.auth_status = queried;
            }
        }
        code = static_cast<int32_t>(st.auth_status);
        authorized_now = (st.auth_status == INPUT_INJECTION_AUTHORIZED);
    }
    SyncAuthorizationWithRust(authorized_now);
    return code;
}

int32_t PcInputInjector::RequestAuthorization() noexcept {
    auto& st = InjState();
    std::unique_lock<std::mutex> lock(st.mu);
    if (!st.is_2in1) {
        st.last_error = -3002;
        return st.last_error;
    }
    if (!st.api.EnsureLoadedFor2In1()) {
        st.last_error = -3001;
        return st.last_error;
    }
    if (st.api.request_injection == nullptr) {
        // Older HarmonyOS PC SDK where enterprise `CONTROL_DEVICE` grants injection statically
        if (st.api.query_authorized_status != nullptr) {
            Input_InjectionStatus queried = INPUT_INJECTION_UNAUTHORIZED;
            if (st.api.query_authorized_status(&queried) == 0) {
                st.auth_status = queried;
            }
        }
        const bool ok = (st.auth_status == INPUT_INJECTION_AUTHORIZED);
        lock.unlock();
        SyncAuthorizationWithRust(ok);
        return ok ? 0 : -3003;
    }

    const FnOhInputRequestInjection req_fn = st.api.request_injection;
    lock.unlock();
    return req_fn(&PcInputInjector::OnAuthorizationCallback);
}

void PcInputInjector::OnAuthorizationCallback(Input_InjectionStatus status) noexcept {
    bool authorized_now = false;
    {
        auto& st = InjState();
        std::lock_guard<std::mutex> lock(st.mu);
        if (st.auth_status == INPUT_INJECTION_AUTHORIZED && status != INPUT_INJECTION_AUTHORIZED) {
            ReleaseAllHeldLocked(st);
        }
        st.auth_status = st.is_2in1 ? status : INPUT_INJECTION_UNAUTHORIZED;
        authorized_now = st.is_2in1 && (st.auth_status == INPUT_INJECTION_AUTHORIZED);
    }
    SyncAuthorizationWithRust(authorized_now);
}

int32_t PcInputInjector::InjectFromRustEvent(const OhosInjectedInputEvent& ev) noexcept {
    switch (ev.kind) {
        case kOhosInputKindMouse: {
            const bool relative = (ev.flags & kOhosMouseFlagRelative) != 0;
            const bool normalized = (ev.flags & kOhosMouseFlagNormalized) != 0;
            const uint8_t buttons = static_cast<uint8_t>(ev.code_or_buttons & 0xFFu);
            if (!relative && normalized) {
                return InjectMouseNormalized(buttons, ev.x_or_dx, ev.y_or_dy);
            }
            return InjectMouseGlobal(relative, buttons, ev.x_or_dx, ev.y_or_dy);
        }
        case kOhosInputKindWheel:
            return InjectWheelScroll(ev.wheel_dx, ev.wheel_dy, ev.flags != 0);
        case kOhosInputKindKey:
            return InjectUsbHidKey(
                static_cast<uint16_t>(ev.code_or_buttons & 0xFFFFu),
                ev.flags != 0);
        case kOhosInputKindTouch:
            return InjectTouchPoint(ev.slot_or_finger, ev.flags != 0, ev.x_or_dx, ev.y_or_dy);
        case kOhosInputKindReleaseAll:
            ReleaseAllHeldInputs();
            return 0;
        default:
            return -1;
    }
}

int32_t PcInputInjector::InjectMouseNormalized(
    uint8_t buttons_mask,
    int32_t norm_x_65535,
    int32_t norm_y_65535) noexcept {
    int32_t gx = 0;
    int32_t gy = 0;
    MapNormalizedToDisplay(norm_x_65535, norm_y_65535, &gx, &gy);
    return InjectMouseGlobal(false, buttons_mask, gx, gy);
}

int32_t PcInputInjector::InjectMouseGlobal(
    bool relative,
    uint8_t buttons_mask,
    int32_t x_or_dx,
    int32_t y_or_dy) noexcept {
    auto& st = InjState();
    std::lock_guard<std::mutex> lock(st.mu);
    if (!st.is_2in1 || st.auth_status != INPUT_INJECTION_AUTHORIZED ||
        !st.api.EnsureLoadedFor2In1()) {
        return -3010;
    }

    if (relative) {
        const int64_t next_x = static_cast<int64_t>(st.cursor_x) + static_cast<int64_t>(x_or_dx);
        const int64_t next_y = static_cast<int64_t>(st.cursor_y) + static_cast<int64_t>(y_or_dy);
        st.cursor_x = ClampToSpan(next_x, st.virtual_left, st.virtual_width);
        st.cursor_y = ClampToSpan(next_y, st.virtual_top, st.virtual_height);
    } else {
        st.cursor_x = x_or_dx;
        st.cursor_y = y_or_dy;
    }

    const auto inject_fn =
        st.api.inject_mouse_global != nullptr ? st.api.inject_mouse_global : st.api.inject_mouse;
    if (inject_fn == nullptr) {
        return -3011;
    }

    auto dispatch_one = [&](int32_t action, int32_t button) -> int32_t {
        Input_MouseEvent* me = st.api.create_mouse();
        if (me == nullptr) {
            return -3012;
        }
        st.api.set_mouse_action(me, action);
        st.api.set_mouse_x(me, st.cursor_x);
        st.api.set_mouse_y(me, st.cursor_y);
        st.api.set_mouse_button(me, button);
        if (st.api.set_mouse_time != nullptr) {
            st.api.set_mouse_time(me, -1);
        }
        const int32_t rc = inject_fn(me);
        st.api.destroy_mouse(&me);
        return rc;
    };

    const uint8_t changed = static_cast<uint8_t>(buttons_mask ^ st.prev_buttons);
    st.prev_buttons = buttons_mask;

    int32_t last_rc = dispatch_one(kOhInputMouseActionMove, kOhInputMouseButtonNone);
    for (const auto& b : kMouseButtons) {
        if ((changed & b.mask) != 0) {
            const bool down = (buttons_mask & b.mask) != 0;
            last_rc = dispatch_one(
                down ? kOhInputMouseActionButtonDown : kOhInputMouseActionButtonUp,
                b.oh_btn);
        }
    }
    if (last_rc == 0) {
        ++st.injected_events;
    } else {
        st.last_error = last_rc;
    }
    return last_rc;
}

int32_t PcInputInjector::InjectWheelScroll(float dx, float dy, bool line_units) noexcept {
    auto& st = InjState();
    std::lock_guard<std::mutex> lock(st.mu);
    if (!st.is_2in1 || st.auth_status != INPUT_INJECTION_AUTHORIZED ||
        !st.api.EnsureLoadedFor2In1() || st.api.set_mouse_axis_type == nullptr ||
        st.api.set_mouse_axis_value == nullptr) {
        return -3020;
    }
    const auto inject_fn =
        st.api.inject_mouse_global != nullptr ? st.api.inject_mouse_global : st.api.inject_mouse;
    if (inject_fn == nullptr) {
        return -3021;
    }

    const float clean_dx = std::isfinite(dx) ? (line_units ? dx : (dx / 40.0f)) : 0.0f;
    const float clean_dy = std::isfinite(dy) ? (line_units ? dy : (dy / 40.0f)) : 0.0f;
    if (clean_dx == 0.0f && clean_dy == 0.0f) {
        return 0;
    }

    auto send_axis = [&](int32_t axis_type, float val) -> int32_t {
        if (val == 0.0f) {
            return 0;
        }
        for (int32_t act : {kOhInputMouseActionAxisBegin, kOhInputMouseActionAxisUpdate,
                            kOhInputMouseActionAxisEnd}) {
            Input_MouseEvent* me = st.api.create_mouse();
            if (me == nullptr) {
                return -3022;
            }
            st.api.set_mouse_action(me, act);
            st.api.set_mouse_x(me, st.cursor_x);
            st.api.set_mouse_y(me, st.cursor_y);
            st.api.set_mouse_button(me, kOhInputMouseButtonNone);
            st.api.set_mouse_axis_type(me, axis_type);
            st.api.set_mouse_axis_value(
                me, act == kOhInputMouseActionAxisUpdate ? val : 0.0f);
            if (st.api.set_mouse_time != nullptr) {
                st.api.set_mouse_time(me, -1);
            }
            const int32_t rc = inject_fn(me);
            st.api.destroy_mouse(&me);
            if (rc != 0) {
                return rc;
            }
        }
        return 0;
    };

    int32_t rc = send_axis(kOhInputMouseAxisScrollVertical, clean_dy);
    if (rc == 0 && clean_dx != 0.0f) {
        rc = send_axis(kOhInputMouseAxisScrollHorizontal, clean_dx);
    }
    if (rc == 0) {
        ++st.injected_events;
    } else {
        st.last_error = rc;
    }
    return rc;
}

int32_t PcInputInjector::InjectUsbHidKey(uint16_t usb_hid_usage, bool pressed) noexcept {
    const int32_t key_code = MapUsbHidToOhosKeyCode(usb_hid_usage);
    if (key_code < 0) {
        return 0;
    }
    auto& st = InjState();
    std::lock_guard<std::mutex> lock(st.mu);
    if (!st.is_2in1 || st.auth_status != INPUT_INJECTION_AUTHORIZED ||
        !st.api.EnsureLoadedFor2In1()) {
        return -3030;
    }

    Input_KeyEvent* ke = st.api.create_key();
    if (ke == nullptr) {
        return -3031;
    }
    st.api.set_key_action(ke, pressed ? kOhInputKeyActionDown : kOhInputKeyActionUp);
    st.api.set_key_code(ke, key_code);
    if (st.api.set_key_time != nullptr) {
        st.api.set_key_time(ke, -1);
    }
    const int32_t rc = st.api.inject_key(ke);
    st.api.destroy_key(&ke);

    if (rc == 0) {
        if (pressed) {
            st.held_keycodes.insert(key_code);
        } else {
            st.held_keycodes.erase(key_code);
        }
        ++st.injected_events;
    } else {
        st.last_error = rc;
    }
    return rc;
}

int32_t PcInputInjector::InjectTouchPoint(
    int32_t finger_id,
    bool active,
    int32_t x,
    int32_t y) noexcept {
    auto& st = InjState();
    std::lock_guard<std::mutex> lock(st.mu);
    if (!st.is_2in1 || st.auth_status != INPUT_INJECTION_AUTHORIZED ||
        !st.api.EnsureLoadedFor2In1() || st.api.create_touch == nullptr ||
        st.api.destroy_touch == nullptr) {
        return -3040;
    }
    const auto inject_fn =
        st.api.inject_touch_global != nullptr ? st.api.inject_touch_global : st.api.inject_touch;
    if (inject_fn == nullptr) {
        return -3041;
    }

    const auto existing_it = st.active_fingers.find(finger_id);
    const bool was_down = existing_it != st.active_fingers.end();
    int32_t action = kOhInputTouchActionMove;
    if (active && !was_down) {
        action = kOhInputTouchActionDown;
        st.active_fingers[finger_id] = std::make_pair(x, y);
    } else if (active && was_down) {
        action = kOhInputTouchActionMove;
        existing_it->second = std::make_pair(x, y);
    } else if (!active && was_down) {
        action = kOhInputTouchActionUp;
        st.active_fingers.erase(existing_it);
    } else {
        return 0;
    }

    Input_TouchEvent* te = st.api.create_touch();
    if (te == nullptr) {
        return -3042;
    }
    st.api.set_touch_action(te, action);
    st.api.set_touch_finger(te, finger_id);
    st.api.set_touch_x(te, x);
    st.api.set_touch_y(te, y);
    if (st.api.set_touch_time != nullptr) {
        st.api.set_touch_time(te, -1);
    }
    const int32_t rc = inject_fn(te);
    st.api.destroy_touch(&te);
    if (rc == 0) {
        ++st.injected_events;
    } else {
        st.last_error = rc;
    }
    return rc;
}

void PcInputInjector::ReleaseAllModifiers() noexcept {
    auto& st = InjState();
    std::lock_guard<std::mutex> lock(st.mu);
    ReleaseModifiersLocked(st);
}

void PcInputInjector::ReleaseAllHeldInputs() noexcept {
    auto& st = InjState();
    std::lock_guard<std::mutex> lock(st.mu);
    ReleaseAllHeldLocked(st);
}

PcInputInjectorStatus PcInputInjector::GetStatus() const noexcept {
    auto& st = InjState();
    std::lock_guard<std::mutex> lock(st.mu);
    PcInputInjectorStatus out{};
    out.is_2in1_device = st.is_2in1;
    out.ohinput_loaded =
        st.is_2in1 && (st.api.handle != nullptr || st.api.create_mouse != nullptr);
    out.authorized = st.is_2in1 && (st.auth_status == INPUT_INJECTION_AUTHORIZED);
    out.auth_status_code = static_cast<int32_t>(st.auth_status);
    out.display_origin_x = st.display_origin_x;
    out.display_origin_y = st.display_origin_y;
    out.display_width = st.display_width;
    out.display_height = st.display_height;
    out.injected_events = st.injected_events;
    out.released_modifiers = st.released_modifiers;
    out.last_error = st.last_error;
    return out;
}

int32_t PcInputInjector::MapUsbHidToOhosKeyCode(uint16_t usage) noexcept {
    // Letters A..Z (`0x04..=0x1D`) -> `2017..=2042`
    if (usage >= 0x04 && usage <= 0x1D) {
        return kKeyCodeA + static_cast<int32_t>(usage - 0x04);
    }
    // Digits 1..9 (`0x1E..=0x26`) -> `2001..=2009`, 0 (`0x27`) -> `2000`
    if (usage >= 0x1E && usage <= 0x26) {
        return kKeyCode0 + 1 + static_cast<int32_t>(usage - 0x1E);
    }
    if (usage == 0x27) {
        return kKeyCode0;
    }
    // Function keys F1..F12 (`0x3A..=0x45`) -> `2090..=2101`
    if (usage >= 0x3A && usage <= 0x45) {
        return kKeyCodeF1 + static_cast<int32_t>(usage - 0x3A);
    }
    switch (usage) {
        case 0x28: return kKeyCodeEnter;
        case 0x29: return kKeyCodeEscape;
        case 0x2A: return kKeyCodeDel;
        case 0x2B: return kKeyCodeTab;
        case 0x2C: return kKeyCodeSpace;
        case 0x2D: return kKeyCodeMinus;
        case 0x2E: return kKeyCodeEquals;
        case 0x2F: return kKeyCodeLeftBracket;
        case 0x30: return kKeyCodeRightBracket;
        case 0x31: return kKeyCodeBackslash;
        case 0x33: return kKeyCodeSemicolon;
        case 0x34: return kKeyCodeApostrophe;
        case 0x35: return kKeyCodeGrave;
        case 0x36: return kKeyCodeComma;
        case 0x37: return kKeyCodePeriod;
        case 0x38: return kKeyCodeSlash;
        case 0x39: return kKeyCodeCapsLock;
        case 0x46: return kKeyCodeSysRq;
        case 0x47: return kKeyCodeScrollLock;
        case 0x49: return kKeyCodeInsert;
        case 0x4A: return kKeyCodeMoveHome;
        case 0x4B: return kKeyCodePageUp;
        case 0x4C: return kKeyCodeForwardDel;
        case 0x4D: return kKeyCodeMoveEnd;
        case 0x4E: return kKeyCodePageDown;
        case 0x4F: return kKeyCodeDpadRight;
        case 0x50: return kKeyCodeDpadLeft;
        case 0x51: return kKeyCodeDpadDown;
        case 0x52: return kKeyCodeDpadUp;
        case 0x53: return kKeyCodeNumLock;
        case 0xE0: return kKeyCodeCtrlLeft;
        case 0xE1: return kKeyCodeShiftLeft;
        case 0xE2: return kKeyCodeAltLeft;
        case 0xE3: return kKeyCodeMetaLeft;
        case 0xE4: return kKeyCodeCtrlRight;
        case 0xE5: return kKeyCodeShiftRight;
        case 0xE6: return kKeyCodeAltRight;
        case 0xE7: return kKeyCodeMetaRight;
        default:
            (void)kKeyCodeFn;
            (void)kKeyCodeBack;
            return -1;
    }
}

}  // namespace kuku_ohos
