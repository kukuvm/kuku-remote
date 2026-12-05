#ifndef KUKU_OHOS_PC_INPUT_INJECTOR_H
#define KUKU_OHOS_PC_INPUT_INJECTOR_H

#include <cstdint>

#include "ohos_ndk_abi.h"

namespace kuku_ohos {

struct PcInputInjectorStatus {
    bool is_2in1_device = false;
    bool ohinput_loaded = false;
    bool authorized = false;
    int32_t auth_status_code = 0;
    int32_t display_origin_x = 0;
    int32_t display_origin_y = 0;
    uint32_t display_width = 1920;
    uint32_t display_height = 1280;
    uint64_t injected_events = 0;
    uint64_t released_modifiers = 0;
    int32_t last_error = 0;
};

/// H4: Conditional HarmonyOS PC (`2in1`) Desktop Agent Input Injector (`libohinput.so`).
///
/// Strict hardware & StarShield gate:
/// - Refuses to `dlopen("libohinput.so")` unless `SetDeviceType("2in1")` has been confirmed.
/// - Refuses to register or invoke `OH_Input_Inject*` unless `ohos.permission.CONTROL_DEVICE`
///   injection authorization status is `INPUT_INJECTION_AUTHORIZED` (`2`).
class PcInputInjector {
public:
    static PcInputInjector& Instance() noexcept;

    void SetDeviceType(const char* device_type) noexcept;
    void SetDisplayGeometry(
        int32_t origin_x,
        int32_t origin_y,
        uint32_t width,
        uint32_t height,
        int32_t virtual_left,
        int32_t virtual_top,
        uint32_t virtual_width,
        uint32_t virtual_height) noexcept;

    void MapNormalizedToDisplay(
        int32_t norm_x_65535,
        int32_t norm_y_65535,
        int32_t* out_x,
        int32_t* out_y) const noexcept;

    int32_t QueryAuthorizationStatus() noexcept;
    int32_t RequestAuthorization() noexcept;

    int32_t InjectFromRustEvent(const OhosInjectedInputEvent& ev) noexcept;
    int32_t InjectMouseGlobal(
        bool relative,
        uint8_t buttons_mask,
        int32_t x_or_dx,
        int32_t y_or_dy) noexcept;
    int32_t InjectMouseNormalized(
        uint8_t buttons_mask,
        int32_t norm_x_65535,
        int32_t norm_y_65535) noexcept;
    int32_t InjectWheelScroll(float dx, float dy, bool line_units = true) noexcept;
    int32_t InjectUsbHidKey(uint16_t usb_hid_usage, bool pressed) noexcept;
    int32_t InjectTouchPoint(int32_t finger_id, bool active, int32_t x, int32_t y) noexcept;
    void ReleaseAllModifiers() noexcept;
    void ReleaseAllHeldInputs() noexcept;

    PcInputInjectorStatus GetStatus() const noexcept;

    /// Translates standard USB HID Keyboard Usage (`0x04..=0xE7`) into OpenHarmony MultimodalInput
    /// `Input_KeyCode` (`<multimodalinput/oh_key_code.h>`). Returns `-1` if unmapped.
    static int32_t MapUsbHidToOhosKeyCode(uint16_t usb_hid_usage) noexcept;

    /// Host-only verification hooks (`ohos/entry/src/main/cpp/host_check/`).
    void OverrideApiForTesting(const OhInputApi& api) noexcept;
    void ResetForTesting() noexcept;

private:
    PcInputInjector() = default;
    static void OnAuthorizationCallback(Input_InjectionStatus status) noexcept;
};

}  // namespace kuku_ohos

#endif  // KUKU_OHOS_PC_INPUT_INJECTOR_H
