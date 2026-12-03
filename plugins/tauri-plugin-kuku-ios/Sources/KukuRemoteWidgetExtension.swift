import AppIntents
import SwiftUI
#if canImport(UIKit)
import UIKit
#endif
import WidgetKit

// MARK: - AppGroup Data Shared with KukuIosPlugin (`group.com.kukuvm.remote`)

public struct WidgetPinnedRemoteApp: Codable, Identifiable {
    public let id: String
    public let appName: String
    public let packageName: String
    public let hostLabel: String
    public let launchUrl: String
    public let iconBase64: String?

    enum CodingKeys: String, CodingKey {
        case id = "package_name"
        case appName = "app_name"
        case packageName = "package_name"
        case hostLabel = "host_label"
        case launchUrl = "launch_url"
        case iconBase64 = "icon_base64"
    }
}

public enum KukuWidgetStore {
    public static let appGroupId = "group.com.kukuvm.remote"
    public static let key = "kuku.remote.pinned_apps_json"

    public static func loadPinnedApps() -> [WidgetPinnedRemoteApp] {
        guard let defaults = UserDefaults(suiteName: appGroupId),
              let raw = defaults.string(forKey: key),
              let data = raw.data(using: .utf8),
              let items = try? JSONDecoder().decode([WidgetPinnedRemoteApp].self, from: data)
        else {
            return []
        }
        return items
    }
}

// MARK: - AppIntents (Shortcuts & Spotlight Integration, Track B `docs/08` §2.3.2)

@available(iOS 17.0, *)
public struct LaunchRemoteAndroidAppIntent: AppIntent {
    public static var title: LocalizedStringResource = "Launch Remote Android App"
    public static var description = IntentDescription(
        "Wakes your KuKuVM host or Android device and launches the pinned Android application."
    )
    public static var openAppWhenRun: Bool = true

    @Parameter(title: "Package Name")
    public var packageName: String

    @Parameter(title: "Launch URI")
    public var launchUri: String

    public init() {
        self.packageName = ""
        self.launchUri = "kukuremote://launch"
    }

    public init(packageName: String, launchUri: String) {
        self.packageName = packageName
        self.launchUri = launchUri
    }

    public func perform() async throws -> some IntentResult & OpensIntent {
        let targetUrl = URL(string: launchUri) ?? URL(string: "kukuremote://launch")!
        return .result(opensIntent: OpenURLIntent(targetUrl))
    }
}

// MARK: - WidgetKit Home Screen Grid (`systemSmall` 2x2 / `systemMedium` 4x2, Track A)

@available(iOS 17.0, *)
public struct KukuLauncherTimelineEntry: TimelineEntry {
    public let date: Date
    public let apps: [WidgetPinnedRemoteApp]
}

@available(iOS 17.0, *)
public struct KukuLauncherProvider: TimelineProvider {
    public func placeholder(in context: Context) -> KukuLauncherTimelineEntry {
        KukuLauncherTimelineEntry(date: Date(), apps: [])
    }

    public func getSnapshot(in context: Context, completion: @escaping (KukuLauncherTimelineEntry) -> Void) {
        completion(KukuLauncherTimelineEntry(date: Date(), apps: KukuWidgetStore.loadPinnedApps()))
    }

    public func getTimeline(in context: Context, completion: @escaping (Timeline<KukuLauncherTimelineEntry>) -> Void) {
        let entry = KukuLauncherTimelineEntry(date: Date(), apps: KukuWidgetStore.loadPinnedApps())
        completion(Timeline(entries: [entry], policy: .never))
    }
}

@available(iOS 17.0, *)
public struct KukuRemoteWidgetView: View {
    @Environment(\.widgetFamily) var family
    public let entry: KukuLauncherTimelineEntry

    public var body: some View {
        let limit = (family == .systemSmall) ? 4 : 8
        let cols = (family == .systemSmall) ? 2 : 4
        let shown = Array(entry.apps.prefix(limit))

        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("KuKu Remote")
                    .font(.caption2.bold())
                    .foregroundColor(.emeraldAccent)
                Spacer()
            }

            if shown.isEmpty {
                Text("Pin any KuKuVM / Android app inside KuKu Remote to launch directly from Home Screen.")
                    .font(.caption2)
                    .foregroundColor(.secondary)
            } else {
                LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 8), count: cols), spacing: 8) {
                    ForEach(shown) { item in
                        if let url = URL(string: item.launchUrl) {
                            Link(destination: url) {
                                VStack(spacing: 3) {
                                    #if canImport(UIKit)
                                    if let b64 = item.iconBase64,
                                       let data = Data(base64Encoded: b64),
                                       let uiImage = UIImage(data: data) {
                                        Image(uiImage: uiImage)
                                            .resizable()
                                            .scaledToFill()
                                            .frame(width: 36, height: 36)
                                            .clipShape(RoundedRectangle(cornerRadius: 9))
                                    } else {
                                        RoundedRectangle(cornerRadius: 9)
                                            .fill(Color.secondary.opacity(0.18))
                                            .frame(width: 36, height: 36)
                                            .overlay(
                                                Text(String(item.appName.prefix(1)))
                                                    .font(.headline.bold())
                                            )
                                    }
                                    #else
                                    RoundedRectangle(cornerRadius: 9)
                                        .fill(Color.secondary.opacity(0.18))
                                        .frame(width: 36, height: 36)
                                        .overlay(
                                            Text(String(item.appName.prefix(1)))
                                                .font(.headline.bold())
                                        )
                                    #endif
                                    Text(item.appName)
                                        .font(.system(size: 10, weight: .medium))
                                        .lineLimit(1)
                                }
                            }
                        }
                    }
                }
            }
        }
        .padding(10)
    }
}

@available(iOS 17.0, *)
private extension Color {
    static let emeraldAccent = Color(red: 16 / 255, green: 185 / 255, blue: 129 / 255)
}
