import SwiftUI
import CamHubCore

/// Which backup destinations hold a verified copy of each camera clip.
/// Loaded in one batched core call off the main thread after the media list loads,
/// and again when a backup finishes (`invalidate`). Views only read the published dictionary.
@MainActor
final class BackupStatusStore: ObservableObject {
    static let shared = BackupStatusStore()
    /// Clip path -> ids of destinations with a verified copy.
    @Published private(set) var copyIDs: [String: [String]] = [:]
    /// Destination id -> name.
    @Published private(set) var destinationNames: [String: String] = [:]
    /// Destinations switched on for backups. A clip counts as backed up only when every one of them
    /// has a checked copy. The Library and the Backup page both use this rule.
    @Published private(set) var required: [String] = []
    @Published private(set) var loaded = false
    private var paths: [String] = []
    private var generation = 0

    /// Loads the status for these clip paths (replaces the previous set).
    func load(paths: [String]) {
        self.paths = paths
        reload()
    }

    /// Re-reads the status for the current clips, e.g. after a backup, a delete or a destination change.
    func invalidate() { reload() }

    /// Names of the destinations that hold a checked copy.
    func names(_ path: String) -> [String] { (copyIDs[path] ?? []).map { destinationNames[$0] ?? $0 } }
    /// How many of the required destinations hold a checked copy.
    func safeCount(_ path: String) -> Int { Set(copyIDs[path] ?? []).intersection(required).count }
    /// True when every destination switched on holds a checked copy.
    func isBackedUp(_ path: String) -> Bool { !required.isEmpty && safeCount(path) == required.count }

    private func reload() {
        generation += 1
        let gen = generation, paths = self.paths
        Task {
            let result: ([String: [String]], [String: String], [String])? = try? await runCore(qos: .utility) {
                let dests = try listDestinations()
                let names = Dictionary(dests.map { ($0.id, $0.name) }, uniquingKeysWith: { a, _ in a })
                let required = dests.filter { $0.enabled }.map { $0.id }
                var out: [String: [String]] = [:]
                if !paths.isEmpty {
                    for c in try clipCopies(paths: paths) { out[c.path] = c.verifiedDestinationIds }
                }
                return (out, names, required)
            }
            guard gen == self.generation else { return }
            if let (c, n, r) = result { copyIDs = c; destinationNames = n; required = r }
            loaded = true
        }
    }
}

/// "Backed up" / "On 1 of 2" / "Not backed up" chip for a clip, read from the store.
struct BackupBadges: View {
    let path: String
    var compact = false
    @ObservedObject private var store = BackupStatusStore.shared

    var body: some View {
        let names = store.names(path)
        let need = store.required.count
        let have = store.safeCount(path)
        if !store.loaded {
            EmptyView()
        } else if store.isBackedUp(path) {
            if compact {
                StatusChip("Backed up", state: .ok, icon: "checkmark.seal.fill")
                    .help("Checked copies in: " + names.joined(separator: ", "))
            } else {
                HStack(spacing: 4) {
                    ForEach(names, id: \.self) { n in
                        StatusChip(n, state: .ok, icon: "checkmark.seal.fill").help("A checked copy is in this backup")
                    }
                }
            }
        } else if have > 0 || (need == 0 && !names.isEmpty) {
            StatusChip(need > 0 ? "On \(have) of \(need)" : "Backed up", state: need > 0 ? .warn : .ok, icon: "circle.lefthalf.filled")
                .help("Checked copies in: " + names.joined(separator: ", ") + ". Not yet on every destination that is switched on.")
        } else {
            StatusChip("Not backed up", state: .warn, icon: "exclamationmark.circle")
                .help("No checked copy of this clip on the destinations that are switched on")
        }
    }
}
