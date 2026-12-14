import SwiftUI
import AppKit

/// Settings section: size of downloaded originals and a Clear button.
struct DownloadsSection: View {
    @State private var bytes: UInt64 = 0
    @State private var files = 0
    @State private var confirm = false
    @State private var message: String?

    var body: some View {
        Section("Downloads") {
            LabeledContent("Full-quality copies on this Mac", value: "\(files) files · \(bytes.megabytes)")
            Text("Kshan keeps up to 20 GB here and removes the least recently used copies beyond that. Practice takes are kept.")
                .font(.callout).foregroundStyle(DS.textMuted)
            HStack {
                Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([Paths.downloads]) }
                Spacer()
                Button("Clear downloads…", role: .destructive) { confirm = true }.disabled(files == 0)
            }
            if let message { Text(message).font(.callout).foregroundStyle(.secondary) }
        }
        .onAppear { measure() }
        .confirmationDialog("Move \(files) downloaded files (\(bytes.megabytes)) to the Trash?", isPresented: $confirm) {
            Button("Move to Trash", role: .destructive) { clear() }
        } message: {
            Text("The clips stay on the camera and in your backups. Empty the Trash to free the space.")
        }
    }

    private func measure() {
        let dir = Paths.downloads
        Task {
            let r = try? await runCore(qos: .utility) { () -> (Int, UInt64) in
                let items = (try? FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: [.fileSizeKey])) ?? []
                return (items.count, items.reduce(0) { $0 + UInt64((try? $1.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0) })
            }
            if let r { files = r.0; bytes = r.1 }
        }
    }

    private func clear() {
        let fm = FileManager.default
        var moved = 0
        for url in (try? fm.contentsOfDirectory(at: Paths.downloads, includingPropertiesForKeys: nil)) ?? [] {
            if (try? fm.trashItem(at: url, resultingItemURL: nil)) != nil { moved += 1 }
        }
        message = "Moved \(moved) files to the Trash."
        measure()
    }
}
