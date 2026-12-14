import SwiftUI
import AppKit
import CamHubCore

/// Notices SD cards and drives with a DCIM folder (cameras and drones) when they are plugged in,
/// so the Library can offer to add them as a source. It never backs anything up by itself.
@MainActor
final class SDCardWatcher: ObservableObject {
    static let shared = SDCardWatcher()

    struct Offer: Identifiable, Equatable {
        let path: String
        let name: String
        var id: String { path }
    }

    @Published private(set) var offers: [Offer] = []
    private var started = false
    private var dismissed: Set<String> = []
    private var observers: [NSObjectProtocol] = []

    /// Starts watching (once) and looks at the cards already plugged in.
    func start() {
        guard !started else { return }
        started = true
        let nc = NSWorkspace.shared.notificationCenter
        observers.append(nc.addObserver(forName: NSWorkspace.didMountNotification, object: nil, queue: .main) { note in
            let url = note.userInfo?[NSWorkspace.volumeURLUserInfoKey] as? URL
            Task { @MainActor in if let url { SDCardWatcher.shared.consider(url) } }
        })
        observers.append(nc.addObserver(forName: NSWorkspace.didUnmountNotification, object: nil, queue: .main) { note in
            let url = note.userInfo?[NSWorkspace.volumeURLUserInfoKey] as? URL
            Task { @MainActor in if let url { SDCardWatcher.shared.forget(url) } }
        })
        let keys: [URLResourceKey] = [.volumeIsRemovableKey, .volumeIsInternalKey]
        for url in FileManager.default.mountedVolumeURLs(includingResourceValuesForKeys: keys, options: [.skipHiddenVolumes]) ?? []
        where url.path.hasPrefix("/Volumes/") {
            consider(url)
        }
    }

    /// Offers `volume` when it has a DCIM folder and is not a saved source yet.
    private func consider(_ volume: URL) {
        let path = volume.path
        guard !dismissed.contains(path), !offers.contains(where: { $0.path == path }) else { return }
        var dir: ObjCBool = false
        guard FileManager.default.fileExists(atPath: volume.appendingPathComponent("DCIM").path, isDirectory: &dir),
              dir.boolValue else { return }
        let known = ImportModel.shared.sources.contains { $0.path == path || $0.path.hasPrefix(path + "/") }
        guard !known else { return }
        offers.append(Offer(path: path, name: volume.lastPathComponent))
    }

    private func forget(_ volume: URL) { offers.removeAll { $0.path == volume.path } }

    func dismiss(_ o: Offer) {
        dismissed.insert(o.path)
        offers.removeAll { $0 == o }
    }

    /// Saves the card as a source. Returns its id.
    func add(_ o: Offer) -> String? {
        offers.removeAll { $0 == o }
        do {
            let s = try addSource(path: o.path, label: o.name)
            ImportModel.shared.load(force: true)
            return s.id
        } catch {
            ImportModel.shared.message = friendlyError(error)
            return nil
        }
    }
}

/// Banners in the Library for SD cards that were just plugged in.
struct SDCardOffers: View {
    @ObservedObject private var watcher = SDCardWatcher.shared
    var onAdded: (String) -> Void

    var body: some View {
        VStack(spacing: DS.s2) {
            ForEach(watcher.offers) { o in
                Banner("SD card \(o.name) found — add it?", state: .info) {
                    HStack {
                        Button("Not now") { watcher.dismiss(o) }.buttonStyle(.borderless)
                        Button("Add card") { if let id = watcher.add(o) { onAdded(id) } }
                            .buttonStyle(.borderedProminent)
                            .help("Show its clips in the Library. Nothing is copied until you choose Back up.")
                    }
                }
            }
        }
        .padding(.horizontal, watcher.offers.isEmpty ? 0 : DS.s4)
        .padding(.top, watcher.offers.isEmpty ? 0 : DS.s3)
        .onAppear { watcher.start() }
    }
}
