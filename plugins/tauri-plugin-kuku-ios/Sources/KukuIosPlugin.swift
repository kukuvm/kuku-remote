import Foundation
#if canImport(WidgetKit)
import WidgetKit
#endif

/// iOS native companion bridge for `KuKu Remote` (`docs/08-KUKU-REMOTE-ARCHITECTURE.md` §2.3.2 & §7.2):
/// Synchronizes pinned remote VM apps into the shared AppGroup (`group.com.kukuvm.remote`) so the
/// iOS Home Screen `WidgetKit` 2x2 / 4x2 Launchpad grid updates immediately and opens directly via
/// `kukuremote://launch?...` deep links.
@objc public final class KukuIosShortcutSync: NSObject {
    public static let appGroupId = "group.com.kukuvm.remote"
    private static let pinnedAppsKey = "kuku.remote.pinned_apps_json"

    @objc public static func syncPinnedAppsJson(_ json: String) {
        guard let defaults = UserDefaults(suiteName: appGroupId) else { return }
        defaults.set(json, forKey: pinnedAppsKey)
        #if canImport(WidgetKit)
        if #available(iOS 14.0, *) {
            WidgetCenter.shared.reloadAllTimelines()
        }
        #endif
    }
}
