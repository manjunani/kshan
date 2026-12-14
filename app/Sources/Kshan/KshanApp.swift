import SwiftUI
import AppKit
import CamHubCore

@main
struct KshanApp: App {
    @StateObject private var model = AppModel()

    init() {
        installPanicLogging()
        // A SwiftPM executable starts as a background process; make it a normal app with a Dock icon.
        NSApplication.shared.setActivationPolicy(.regular)
        DispatchQueue.main.async { NSApplication.shared.activate(ignoringOtherApps: true) }
        // Start Sparkle at launch so the daily update check runs (does nothing in unconfigured builds).
        _ = Updater.shared
    }

    var body: some Scene {
        WindowGroup("Kshan") {
            ContentView()
                .environmentObject(model)
                .frame(minWidth: 1080, minHeight: 660)
        }
        .windowStyle(.titleBar)
        .commands {
            CommandGroup(after: .appInfo) { CheckForUpdatesCommand() }
        }
    }
}
