import SwiftUI
import CamHubCore

/// Which backup destinations hold a verified copy of each camera clip.
/// Loaded in one batched core call off the main thread after the media list loads,
/// and again when a backup finishes (`invalidate`). Views only read the published dictionary.
@MainActor
final class BackupStatusStore: ObservableObject {
    static let shared = BackupStatusStore()
    /// Clip path -> names of destinations with a verified copy.
    @Published private(set) var copies: [String: [String]] = [:]
    @Published private(set) var loaded = false
    private var paths: [String] = []
    private var generation = 0

    /// Loads the status for these clip paths (replaces the previous set).
    func load(paths: [String]) {
        self.paths = paths
        reload()
    }

    /// Re-reads the status for the current clips, e.g. after a backup or delete.
    func invalidate() { reload() }

    func names(_ path: String) -> [String] { copies[path] ?? [] }
    func isBackedUp(_ path: String) -> Bool { !(copies[path] ?? []).isEmpty }

    private func reload() {
        generation += 1
        let gen = generation, paths = self.paths
        guard !paths.isEmpty else { copies = [:]; loaded = true; return }
        Task {
            let result: [String: [String]]? = try? await runCore(qos: .utility) {
                let names = Dictionary((try listDestinations()).map { ($0.id, $0.name) }, uniquingKeysWith: { a, _ in a })
                var out: [String: [String]] = [:]
                for c in try clipCopies(paths: paths) {
                    out[c.path] = c.verifiedDestinationIds.map { names[$0] ?? $0 }
                }
                return out
            }
            guard gen == self.generation else { return }
            if let result { copies = result }
            loaded = true
        }
    }
}

/// "Backed up" / "Not backed up" chip for a clip, read from the store.
struct BackupBadges: View {
    let path: String
    var compact = false
    @ObservedObject private var store = BackupStatusStore.shared

    var body: some View {
        let names = store.names(path)
        if !store.loaded {
            EmptyView()
        } else if names.isEmpty {
            StatusChip("Not backed up", state: .warn, icon: "exclamationmark.circle")
                .help("No verified copy of this clip in any backup yet")
        } else if compact {
            StatusChip("Backed up", state: .ok, icon: "checkmark.seal.fill")
                .help("Verified copies in: " + names.joined(separator: ", "))
        } else {
            HStack(spacing: 4) {
                ForEach(names, id: \.self) { n in
                    StatusChip(n, state: .ok, icon: "checkmark.seal.fill").help("A verified copy is in this backup")
                }
            }
        }
    }
}
