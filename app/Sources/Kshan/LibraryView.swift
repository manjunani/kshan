import SwiftUI
import AVKit
import CamHubCore

struct LibraryView: View {
    @EnvironmentObject var model: AppModel
    @State private var selection: MediaItem.ID?
    @State private var selecting = false
    @State private var picked: Set<String> = []
    @State private var backupStatus: String?
    @State private var backupRunning = false
    @State private var backupProgress: Double = 0
    @State private var offlineSelection: String?

    private let columns = [GridItem(.adaptive(minimum: 160, maximum: 240), spacing: 12)]

    var body: some View {
        HSplitView {
            Group {
                if !model.isConnected && !model.backups.isEmpty {
                    OfflineLibrary(backups: model.backups, selection: $offlineSelection)
                } else if !model.isConnected && model.media.isEmpty {
                    ContentUnavailableView("No camera connected",
                        systemImage: "camera",
                        description: Text("Connect the GoPro with a USB cable and turn it on. Clips you backed up still open from their backup folders."))
                } else {
                    ScrollView {
                        if let err = model.mediaError {
                            Text(err).foregroundStyle(.red).padding()
                        }
                        TermLabel("\(model.media.count) items on the camera's memory card", term: .sdCard)
                            .font(.headline).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal)
                        if backupRunning { ProgressView(backupStatus ?? "Backing up…", value: backupProgress).padding(.horizontal) }
                        else if let b = backupStatus { Text(b).foregroundStyle(.secondary).textSelection(.enabled).padding(.horizontal) }
                        LazyVGrid(columns: columns, spacing: 12) {
                            ForEach(model.media, id: \.path) { item in
                                MediaTile(item: item, selected: selecting ? picked.contains(item.path) : selection == item.path)
                                    .overlay(alignment: .topTrailing) {
                                        if selecting {
                                            Image(systemName: picked.contains(item.path) ? "checkmark.circle.fill" : "circle")
                                                .font(.title2).foregroundStyle(.white, Color.accentColor).padding(6)
                                        }
                                    }
                                    .onTapGesture {
                                        if selecting {
                                            if picked.contains(item.path) { picked.remove(item.path) } else { picked.insert(item.path) }
                                        } else { selection = item.path }
                                    }
                            }
                        }
                        .padding()
                    }
                }
            }
            .frame(minWidth: 380, idealWidth: 820, maxWidth: .infinity, maxHeight: .infinity)

            Group {
                if !model.isConnected, let p = offlineSelection, let b = model.backups.first(where: { $0.localFile == p }) {
                    OfflineDetail(backup: b).id(b.localFile)
                } else if let path = selection, let item = model.media.first(where: { $0.path == path }) {
                    MediaDetailView(item: item, onDeleted: { selection = nil })
                        .id(item.path)
                } else {
                    ContentUnavailableView("Select a clip", systemImage: "film")
                }
            }
            .frame(minWidth: 320, idealWidth: 480, maxWidth: 640, maxHeight: .infinity)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .toolbar {
            if model.isConnected {
                Button(selecting ? "Done" : "Select") { selecting.toggle(); picked = [] }
                if selecting {
                    Button("Back up selected (\(picked.count))") { Task { await backupSelected() } }
                        .disabled(picked.isEmpty || backupRunning)
                }
            }
            Button { Task { await model.loadMedia() } } label: { Label("Refresh", systemImage: "arrow.clockwise") }
        }
    }
}

extension LibraryView {
    /// Backs up only the picked clips after a free-space check.
    func backupSelected() async {
        guard let cam = model.camera else { return }
        let paths = Array(picked)
        backupRunning = true; backupProgress = 0
        do {
            let plan = try await runCore { try backupPlan(camera: cam, paths: paths) }
            guard plan.ok else { backupStatus = plan.message; backupRunning = false; return }
            let r = ProgressReporter { label, done, total in
                Task { @MainActor in backupStatus = label; backupProgress = total > 0 ? Double(done) / Double(total) : 0 }
            }
            let rep = try await runCore { try runBackupSelected(camera: cam, paths: paths, sink: r) }
            backupStatus = "Backed up \(rep.copied), already safe \(rep.skipped), failed \(rep.failed)" + (rep.errors.isEmpty ? "" : " · " + rep.errors.joined(separator: "; "))
            selecting = false; picked = []
            BackupBadgeCache.shared.invalidate()
            model.loadBackups()
        } catch { backupStatus = report("backup selected", error) }
        backupRunning = false
    }
}

/// Clips available from backups while the camera is unplugged.
struct OfflineLibrary: View {
    let backups: [LocalBackup]
    @Binding var selection: String?

    var body: some View {
        List(selection: $selection) {
            Section("\(backups.count) backed-up clips (camera not connected)") {
                ForEach(backups, id: \.localFile) { b in
                    HStack {
                        Image(systemName: b.localFile.lowercased().hasSuffix(".jpg") ? "photo" : "film")
                        Text(URL(fileURLWithPath: b.localFile).lastPathComponent).font(.body.monospaced())
                        Spacer()
                        Text(b.destinationName).foregroundStyle(.secondary)
                        Text(b.sizeBytes.megabytes).foregroundStyle(.secondary).monospacedDigit()
                    }.tag(b.localFile)
                }
            }
        }
    }
}

struct OfflineDetail: View {
    let backup: LocalBackup
    @State private var player: AVPlayer?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ZStack {
                Rectangle().fill(.black)
                if let player { VideoPlayer(player: player) }
                else if let img = NSImage(contentsOfFile: backup.localFile) { Image(nsImage: img).resizable().scaledToFit() }
            }.frame(minHeight: 260)
            Text(URL(fileURLWithPath: backup.localFile).lastPathComponent).font(.title3.monospaced())
            Text("From \(backup.destinationName) · copy checked \(Date(timeIntervalSince1970: TimeInterval(backup.verifiedAt)).formatted(date: .abbreviated, time: .shortened))").foregroundStyle(.secondary)
            Button("Reveal in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: backup.localFile)]) }
            Spacer()
        }
        .padding()
        .onAppear { if !backup.localFile.lowercased().hasSuffix(".jpg") { player = AVPlayer(url: URL(fileURLWithPath: backup.localFile)) } }
    }
}

/// /gopro/media/list reports a clip's local clock time as if it were UTC, so it is formatted in UTC
/// to show the time the camera's clock read when recording.
func cameraDateText(_ cre: Int64) -> String {
    var style = Date.FormatStyle().day().month().hour().minute()
    style.timeZone = TimeZone(identifier: "UTC")!
    return Date(timeIntervalSince1970: TimeInterval(cre)).formatted(style)
}

extension MediaItem: Identifiable {
    public var id: String { path }
}

struct MediaTile: View {
    @EnvironmentObject var model: AppModel
    let item: MediaItem
    let selected: Bool
    @State private var image: NSImage?

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ZStack {
                Rectangle().fill(.quaternary)
                if let image {
                    Image(nsImage: image).resizable().scaledToFill()
                } else {
                    Image(systemName: item.kind == .video ? "film" : "photo").font(.largeTitle).foregroundStyle(.secondary)
                }
            }
            .frame(height: 100)
            .clipShape(RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).stroke(selected ? Color.accentColor : .clear, lineWidth: 3))
            Text(item.name).font(.caption.monospaced())
            HStack {
                Text(cameraDateText(item.createdUnix))
                Spacer()
                Text(item.sizeBytes.megabytes)
            }
            .font(.callout).foregroundStyle(.secondary)
            BackupBadges(path: item.path)
        }
        .task {
            guard image == nil, let cam = model.camera else { return }
            let path = item.path
            if let data = try? await runCore({ try cam.thumbnail(path: path) }) {
                image = NSImage(data: data)
            }
        }
    }
}

struct MediaDetailView: View {
    @EnvironmentObject var model: AppModel
    let item: MediaItem
    var onDeleted: () -> Void

    @State private var details: MediaDetails?
    @State private var player: AVPlayer?
    @State private var playingFull = false
    @State private var busy: String?
    @State private var progress: Double = 0
    @State private var confirmDelete = false
    @State private var error: String?
    @State private var showEditor = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ZStack {
                Rectangle().fill(.black)
                if let player {
                    VideoPlayer(player: player)
                } else if item.kind == .photo {
                    AsyncImage(url: model.camera.map { URL(string: $0.fileUrl(path: item.path))! }) { img in
                        img.resizable().scaledToFit()
                    } placeholder: { ProgressView() }
                }
            }
            .frame(minHeight: 260)

            HStack {
                Text(item.name).font(.title3.monospaced())
                if playingFull { Text("Full quality").font(.caption).padding(4).background(.green.opacity(0.2), in: Capsule()) }
                else if player != nil {
                    Text("Quick preview").font(.caption).padding(4).background(.yellow.opacity(0.2), in: Capsule())
                    HelpTip(term: .quickPreview)
                }
                Spacer()
            }
            if let d = details {
                HStack(spacing: 14) {
                    if let w = d.width, let h = d.height { Text("\(w)×\(h)") }
                    if let fps = d.fps { Text(String(format: "%.0f fps", fps)) }
                    if let dur = d.durationS { Text("\(dur / 60)m \(dur % 60)s") }
                    Text(item.sizeBytes.megabytes)
                    if d.width != nil || d.fps != nil { HelpTip(term: .resolution) }
                }
                .foregroundStyle(.secondary)
            }
            BackupBadges(path: item.path)

            if let busy {
                ProgressView(busy, value: progress)
            }
            if let error { Text(error).foregroundStyle(.red).textSelection(.enabled) }

            HStack {
                if item.kind == .video {
                    Button("Play full quality") { Task { await playFull() } }
                        .disabled(busy != nil)
                        .help("Copies the original, full-quality file to this Mac, then plays it")
                    Button("Edit & publish…") { showEditor = true }
                        .disabled(busy != nil)
                }
                if FileManager.default.fileExists(atPath: localFileURL.path) {
                    Button("Reveal in Finder") { NSWorkspace.shared.activateFileViewerSelecting([localFileURL]) }
                } else if let b = model.backups.first(where: { $0.clipPath == item.path }) {
                    Button("Reveal backup in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: b.localFile)]) }
                }
                Spacer()
                Button("Delete from camera…", role: .destructive) { confirmDelete = true }
                    .disabled(busy != nil)
            }
            Spacer()
        }
        .padding()
        .task { await load() }
        .onDisappear { player?.pause() }
        .confirmationDialog(deleteTitle, isPresented: $confirmDelete) {
            Button(clipHasVerifiedCopy(item.path) ? "Delete \(item.name)" : "Delete without a backup", role: .destructive) {
                Task { await delete() }
            }
        } message: {
            Text(deleteMessage)
        }
        .sheet(isPresented: $showEditor) {
            EditPublishSheet(item: item, localFile: localFileURL.path)
        }
    }

    private var localFileURL: URL { Paths.downloads.appendingPathComponent(item.name) }

    private var deleteTitle: String { "Delete \(item.name) from the camera?" }
    private var deleteMessage: String {
        clipHasVerifiedCopy(item.path)
            ? "A verified backup copy exists, so the clip is safe. The file on the camera's memory card is deleted for good."
            : "There is no verified backup copy. The file is deleted for good and cannot be recovered."
    }

    private func load() async {
        guard let cam = model.camera else { return }
        let path = item.path
        details = try? await runCore { try cam.mediaDetails(path: path) }
        if item.kind == .video {
            if FileManager.default.fileExists(atPath: localFileURL.path) {
                player = AVPlayer(url: localFileURL); playingFull = true
            } else if let lrv = cam.lrvUrl(path: path), let url = URL(string: lrv) {
                // Low-res preview streamed from the camera: fast scrubbing.
                player = AVPlayer(url: url)
            }
        }
    }

    private func playFull() async {
        guard let cam = model.camera else { return }
        if FileManager.default.fileExists(atPath: localFileURL.path) {
            player = AVPlayer(url: localFileURL); playingFull = true; player?.play(); return
        }
        busy = "Downloading \(item.name)…"
        progress = 0
        let reporter = ProgressReporter { _, done, total in
            Task { @MainActor in progress = total > 0 ? Double(done) / Double(total) : 0 }
        }
        let path = item.path, dest = localFileURL.path
        do {
            _ = try await runCore { try cam.downloadTo(path: path, destFile: dest, sink: reporter) }
            player = AVPlayer(url: localFileURL)
            playingFull = true
            player?.play()
        } catch {
            self.error = friendlyError(error)
        }
        busy = nil
    }

    private func delete() async {
        guard let cam = model.camera else { return }
        let path = item.path
        do {
            try await runCore { try cam.delete(path: path) }
            await model.loadMedia()
            onDeleted()
        } catch {
            self.error = friendlyError(error)
        }
    }
}
