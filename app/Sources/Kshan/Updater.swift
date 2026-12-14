import SwiftUI
import Combine
import Sparkle

/// Automatic updates through Sparkle 2 (docs/updates.md).
///
/// Sparkle reads the feed address (`SUFeedURL`) and the public signing key (`SUPublicEDKey`) from
/// Info.plist. Every update must carry an EdDSA signature made with the matching private key, or
/// Sparkle refuses to install it. A build whose Info.plist still holds the placeholder key, or that
/// runs outside an app bundle (`swift run`), never starts the updater: Settings then says
/// "Updates are not set up in this build" and the menu item stays disabled.
@MainActor
final class Updater: ObservableObject {
    static let shared = Updater()

    /// Placeholder shipped in Info.plist until the owner pastes the real public key.
    static let placeholderKey = "REPLACE_WITH_PUBLIC_ED_KEY"

    /// True when this build has a feed and a real public key, so Sparkle is running.
    let isConfigured: Bool
    @Published private(set) var canCheckForUpdates = false

    private let controller: SPUStandardUpdaterController?
    private var observers: Set<AnyCancellable> = []

    private init() {
        let info = Bundle.main.infoDictionary ?? [:]
        let key = (info["SUPublicEDKey"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let feed = (info["SUFeedURL"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        isConfigured = Bundle.main.bundleURL.pathExtension == "app"
            && !key.isEmpty && key != Self.placeholderKey
            && feed.hasPrefix("https://")
        guard isConfigured else { controller = nil; return }

        let controller = SPUStandardUpdaterController(startingUpdater: true, updaterDelegate: nil, userDriverDelegate: nil)
        self.controller = controller
        controller.updater.publisher(for: \.canCheckForUpdates)
            .receive(on: DispatchQueue.main)
            .sink { [weak self] in self?.canCheckForUpdates = $0 }
            .store(in: &observers)
    }

    /// Shows Sparkle's own window: "You're up to date" or the new version with its notes.
    func checkForUpdates() { controller?.checkForUpdates(nil) }

    /// "Check for updates automatically" (Sparkle checks once a day, see SUScheduledCheckInterval).
    var automaticallyChecks: Bool {
        get { controller?.updater.automaticallyChecksForUpdates ?? false }
        set { objectWillChange.send(); controller?.updater.automaticallyChecksForUpdates = newValue }
    }

    /// "Download and install automatically": the update is fetched quietly and installed on quit.
    var automaticallyDownloads: Bool {
        get { controller?.updater.automaticallyDownloadsUpdates ?? false }
        set { objectWillChange.send(); controller?.updater.automaticallyDownloadsUpdates = newValue }
    }

    /// "0.1.7 (8)" from Info.plist.
    static var currentVersion: String {
        let info = Bundle.main.infoDictionary ?? [:]
        let short = info["CFBundleShortVersionString"] as? String ?? "development build"
        guard let build = info["CFBundleVersion"] as? String else { return short }
        return "\(short) (\(build))"
    }
}

/// Kshan menu → "Check for Updates…".
struct CheckForUpdatesCommand: View {
    @ObservedObject private var updater = Updater.shared

    var body: some View {
        Button("Check for Updates…") { updater.checkForUpdates() }
            .disabled(!updater.isConfigured || !updater.canCheckForUpdates)
    }
}

/// Settings → Updates.
struct UpdatesSection: View {
    @ObservedObject private var updater = Updater.shared

    var body: some View {
        Section("Updates") {
            LabeledContent("Current version", value: Updater.currentVersion)
            if updater.isConfigured {
                Toggle("Check for updates automatically", isOn: Binding(
                    get: { updater.automaticallyChecks },
                    set: { updater.automaticallyChecks = $0 }))
                Toggle("Download and install automatically", isOn: Binding(
                    get: { updater.automaticallyDownloads },
                    set: { updater.automaticallyDownloads = $0 }))
                    .disabled(!updater.automaticallyChecks)
                Button("Check now") { updater.checkForUpdates() }
                    .disabled(!updater.canCheckForUpdates)
                Text("Kshan looks for a new version once a day on GitHub. It installs an update only if it carries the Kshan signature. With automatic install on, the new version is put in place when you quit Kshan.")
                    .font(.callout).foregroundStyle(DS.textMuted)
            } else {
                Banner("Updates are not set up in this build. Download new versions from the GitHub Releases page.", state: .info) {
                    Link("Releases", destination: URL(string: "https://github.com/manjunani/kshan/releases")!)
                }
            }
        }
    }
}
