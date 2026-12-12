import SwiftUI
import AppKit

/// Settings section: size of downloaded originals and a Clear button (R-036).
struct DownloadsSection: View {
    @State private var bytes: UInt64 = 0
    @State private var files = 0
    @State private var confirm = false
    @State private var message: String?

    var body: some View {
        Section("Downloads") {
            LabeledContent("Downloaded originals", value: "\(files) files · \(bytes.megabytes)")
            HStack {
                Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([Paths.downloads]) }
                Spacer()
                Button("Clear downloads…", role: .destructive) { confirm = true }.disabled(files == 0)
            }
            if let message { Text(message).font(.callout).foregroundStyle(.secondary) }
        }
        .onAppear(perform: measure)
        .confirmationDialog("Move \(files) downloaded files (\(bytes.megabytes)) to the Trash?", isPresented: $confirm) {
            Button("Move to Trash", role: .destructive) { clear() }
        } message: {
            Text("The originals stay on the camera and in your backups. Empty the Trash to free the space.")
        }
    }

    private func measure() {
        let fm = FileManager.default
        let items = (try? fm.contentsOfDirectory(at: Paths.downloads, includingPropertiesForKeys: [.fileSizeKey])) ?? []
        files = items.count
        bytes = items.reduce(0) { $0 + UInt64((try? $1.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0) }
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
