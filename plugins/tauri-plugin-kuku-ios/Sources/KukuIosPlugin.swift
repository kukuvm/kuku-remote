import CKukuIosRing
import Foundation
#if canImport(ReplayKit)
import ReplayKit
#endif
#if canImport(UIKit)
import UIKit
#endif
#if canImport(WidgetKit)
import WidgetKit
#endif

/// iOS native companion bridge for `KuKu Remote` (`docs/08-KUKU-REMOTE-ARCHITECTURE.md` §2.3.2 & §7.2):
/// 1. Synchronizes pinned remote VM apps into the shared AppGroup (`group.com.kukuvm.remote`) so the
///    iOS Home Screen `WidgetKit` 2x2 / 4x2 Launchpad grid updates immediately and opens directly via
///    `kukuremote://launch?...` deep links.
/// 2. Exposes system-wide ReplayKit Broadcast Picker presentation (`RPSystemBroadcastPickerView`) on
///    the main thread for launching the `KukuReplayKitBroadcastHandler` Upload Extension.
@objc public final class KukuIosShortcutSync: NSObject {
    public static let appGroupId = "group.com.kukuvm.remote"
    private static let pinnedAppsKey = "kuku.remote.pinned_apps_json"
    private static var activeBroadcastPicker: AnyObject?

    @objc public static func syncPinnedAppsJson(_ json: String) {
        guard let defaults = UserDefaults(suiteName: appGroupId) else { return }
        defaults.set(json, forKey: pinnedAppsKey)
        #if canImport(WidgetKit)
        if #available(iOS 14.0, *) {
            WidgetCenter.shared.reloadAllTimelines()
        }
        #endif
    }

    #if canImport(UIKit)
    private static func findBroadcastButton(in root: UIView) -> UIButton? {
        for subview in root.subviews {
            if let button = subview as? UIButton {
                return button
            }
            if let nested = findBroadcastButton(in: subview) {
                return nested
            }
        }
        return nil
    }
    #endif

    /// Triggers Apple's native `RPSystemBroadcastPickerView` sheet strictly on the main thread
    /// so the user can start or stop system-wide screen sharing in one tap.
    @objc public static func presentBroadcastPicker(preferredExtensionBundleId: String?) {
        #if canImport(UIKit) && canImport(ReplayKit)
        let presentBlock = {
            let picker = RPSystemBroadcastPickerView(frame: CGRect(x: 0, y: 0, width: 44, height: 44))
            picker.showsMicrophoneButton = false
            if let extId = preferredExtensionBundleId, !extId.isEmpty {
                picker.preferredExtension = extId
            }
            picker.setNeedsLayout()
            picker.layoutIfNeeded()
            Self.activeBroadcastPicker = picker
            if let button = Self.findBroadcastButton(in: picker) {
                let evs = button.allControlEvents
                if evs.contains(.touchUpInside) || evs.isEmpty {
                    button.sendActions(for: .touchUpInside)
                } else if evs.contains(.touchDown) {
                    button.sendActions(for: .touchDown)
                } else {
                    button.sendActions(for: .primaryActionTriggered)
                }
            }
        }
        // Always dispatch onto the next main-queue turn so presenting the ReplayKit picker never
        // re-enters `tao`'s iOS `CFRunLoopObserver` wakeup transition (`AppState::InProgress`).
        DispatchQueue.main.async(execute: presentBlock)
        #else
        _ = preferredExtensionBundleId
        #endif
    }
}
