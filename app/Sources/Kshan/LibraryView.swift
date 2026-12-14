import SwiftUI
import AVKit
import CamHubCore

/// Where the Library shows clips from.
enum LibrarySource: Hashable {
    case camera
    case folder(String)
    case backups
}

/// Back up and delete actions on camera clips, shared by the grid, the action bar and the detail pane.
/// Progress survives switching screens.
@MainActor
final class LibraryOps: ObservableObject {
    static let shared = LibraryOps()
    struct Outcome { let text: String; let state: StatusState }

    @Published var running: String?
    @Published var label = ""
    @Published var done: UInt64 = 0
    @Published var total: UInt64 = 0
    @Published var startedAt: Date?
    @Published var outcome: Outcome?
    private var reporter: ProgressReporter?

    var isBusy: Bool { running != nil }

    private func makeReporter() -> ProgressReporter {
        let r = ProgressReporter { label, done, total in
            Task { @MainActor in
                let ops = LibraryOps.shared
                if ops.label != label { ops.label = label; ops.startedAt = Date() }
                ops.done = done; ops.total = total
            }
        }
        reporter = r
        return r
    }

    /// Backs up the given camera clips after the free-space check.
    func backUp(paths: [String], camera: Camera, app: AppModel) async {
        guard !isBusy, !paths.isEmpty else { return }
        running = "Backing up \(paths.count) clip\(paths.count == 1 ? "" : "s")"
        label = "Checking free space…"; done = 0; total = 0; startedAt = Date(); outcome = nil
        defer { running = nil; reporter = nil }
        do {
            let plan = try await runCore { try backupPlan(camera: camera, paths: paths) }
            guard plan.ok else { outcome = Outcome(text: plan.message, state: .warn); return }
            let r = makeReporter()
            let rep = try await runCore(qos: .utility) { try runBackupSelected(camera: camera, paths: paths, sink: r) }
            let text = "Backed up \(rep.copied), already safe \(rep.skipped), failed \(rep.failed)"
                + (rep.errors.isEmpty ? "" : " · " + rep.errors.joined(separator: "; "))
            outcome = Outcome(text: text, state: rep.failed > 0 ? .warn : .ok)
            BackupStatusStore.shared.invalidate()
            app.loadBackups()
        } catch { outcome = Outcome(text: report("backup selected", error), state: .error) }
    }

    /// Splits clips into those with a verified backup copy and those without (checked off the main thread).
    func splitBySafety(_ paths: [String]) async -> (safe: [String], unsafe: [String]) {
        let safe: [String] = (try? await runCore { paths.filter { (try? hasVerifiedCopy(path: $0)) ?? false } }) ?? []
        let set = Set(safe)
        return (safe, paths.filter { !set.contains($0) })
    }

    /// Deletes clips from the camera's memory card, one at a time.
    func delete(paths: [String], camera: Camera, app: AppModel) async {
        guard !isBusy, !paths.isEmpty else { return }
        running = "Deleting from the camera"
        label = "Deleting…"; done = 0; total = UInt64(paths.count); startedAt = Date(); outcome = nil
        defer { running = nil }
        var failed: [String] = []
        for p in paths {
            do { try await runCore { try camera.delete(path: p) } }
            catch { failed.append("\((p as NSString).lastPathComponent): \(report("delete", error))") }
            done += 1
        }
        outcome = failed.isEmpty
            ? Outcome(text: "Deleted \(paths.count) clip\(paths.count == 1 ? "" : "s") from the camera.", state: .ok)
            : Outcome(text: "Deleted \(paths.count - failed.count), failed \(failed.count): " + failed.joined(separator: "; "), state: .error)
        await app.loadMedia()
    }

    func cancel() { reporter?.cancel() }
}

struct LibraryView: View {
    @EnvironmentObject var model: AppModel
    @ObservedObject private var imports = ImportModel.shared
    @ObservedObject private var ops = LibraryOps.shared
    @ObservedObject private var store = BackupStatusStore.shared
    @State private var source: LibrarySource?
    @State private var focus: String?
    /// Picked clips are shared with the Backup page, so a pick made in one tab shows in the other.
    @ObservedObject private var center = BackupCenter.shared
    private var picked: Set<String> {
        get { center.picked }
        nonmutating set { center.picked = newValue }
    }
    @State private var anchor: String?
    @State private var offlineSelection: String?
    @State private var deleteCandidates: (safe: [String], unsafe: [String])?
    @State private var agentPick: AgentPick?

    private var current: LibrarySource {
        source ?? ((model.isConnected || model.backups.isEmpty) ? .camera : .backups)
    }

    var body: some View {
        VStack(spacing: 0) {
            PageHeader("Library", subtitle: subtitle, overline: "Media") { headerActions }
            Divider()
            HStack(spacing: 0) {
                sourceList
                    .frame(width: 220)
                    .frame(maxHeight: .infinity)
                Divider()
                mainArea
                    .frame(minWidth: 340, maxWidth: .infinity, maxHeight: .infinity)
                if hasDetail {
                    Divider()
                    detailArea
                        .frame(width: 400)
                        .frame(maxHeight: .infinity)
                        .background(DS.surface)
                        .overlay(alignment: .topTrailing) {
                            Button { closeDetail() } label: { Image(systemName: "xmark.circle.fill").font(.title3) }
                                .buttonStyle(.borderless).foregroundStyle(DS.textFaint)
                                .padding(DS.s2)
                                .keyboardShortcut(.escape, modifiers: [])
                                .help("Close the preview (Esc)")
                        }
                        .transition(.move(edge: .trailing).combined(with: .opacity))
                }
            }
            .animation(.easeOut(duration: 0.15), value: hasDetail)
        }
        .pageBackground()
        .onAppear { imports.load() }
        .sheet(item: $agentPick) { AgentEditSheet(clips: $0.clips) }
        .confirmationDialog(deleteTitle, isPresented: Binding(get: { deleteCandidates != nil }, set: { if !$0 { deleteCandidates = nil } }),
                            titleVisibility: .visible) {
            if let c = deleteCandidates {
                if !c.safe.isEmpty {
                    Button("Delete \(c.safe.count) backed-up clip\(c.safe.count == 1 ? "" : "s")", role: .destructive) { runDelete(c.safe) }
                }
                if !c.unsafe.isEmpty {
                    Button(c.safe.isEmpty ? "Delete without a backup" : "Delete all \(c.safe.count + c.unsafe.count), including \(c.unsafe.count) without a backup",
                           role: .destructive) { runDelete(c.safe + c.unsafe) }
                }
                Button("Cancel", role: .cancel) {}
            }
        } message: {
            if let c = deleteCandidates {
                Text(c.unsafe.isEmpty
                     ? "Every picked clip has a verified backup copy, so they are safe. The files on the camera's memory card are deleted for good."
                     : "\(c.unsafe.count) of the picked clips have no verified backup copy. Deleting those cannot be undone. Clips with a backup are safe to delete.")
            }
        }
    }

    private var subtitle: String {
        switch current {
        case .camera: return model.isConnected ? "Clips on the camera's memory card. Pick clips to back them up or free space." : "Connect the camera to see its clips."
        case .folder: return "Clips from an SD card or folder. Files stay where they are."
        case .backups: return "Backed-up copies on this Mac or your network drive. They open even without the camera."
        }
    }

    @ViewBuilder private var headerActions: some View {
        if current == .camera && model.isConnected {
            Button { picked = picked.count == model.media.count ? [] : Set(model.media.map(\.path)) } label: {
                Label(picked.count == model.media.count && !picked.isEmpty ? "Select none" : "Select all", systemImage: "checklist")
            }
            .keyboardShortcut("a", modifiers: .command)
            .disabled(model.media.isEmpty)
            .help("Pick every clip (⌘A)")
        }
        Button { refresh() } label: { Label("Refresh", systemImage: "arrow.clockwise") }
            .keyboardShortcut("r", modifiers: .command)
            .help("Read the clip list again (⌘R)")
    }

    private func refresh() {
        switch current {
        case .camera: Task { await model.loadMedia() }
        case .folder: imports.loadClips(force: true)
        case .backups: model.loadBackups()
        }
    }

    // MARK: Sources

    private var sourceList: some View {
        List(selection: Binding<LibrarySource?>(get: { current }, set: { s in
            guard let s else { return }
            source = s
            if case .folder(let id) = s { imports.select(id) }
        })) {
            Section {
                SourceRow(title: "Camera (USB)", icon: "camera", count: model.isConnected ? model.media.count : nil,
                          chip: model.isConnected ? ("Connected", .ok) : ("Not connected", .neutral))
                    .tag(LibrarySource.camera)
            } header: { sourceHeader("Clips on the camera") }

            Section {
                ForEach(imports.sources, id: \.id) { s in
                    SourceRow(title: s.label, icon: "sdcard", subtitle: s.path, count: nil, chip: nil)
                        .tag(LibrarySource.folder(s.id))
                        .contextMenu {
                            Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: s.path)]) }
                            Button("Remove from Kshan (files stay)", role: .destructive) {
                                if current == .folder(s.id) { source = .camera }
                                imports.remove(s)
                            }
                        }
                }
                Button { if let id = imports.addFolder() { source = .folder(id) } } label: {
                    Label("Add card or folder…", systemImage: "plus.circle")
                }
                .buttonStyle(.borderless).foregroundStyle(DS.accent)
                .help("Choose an SD card, USB drive or folder with clips from any camera or drone")
            } header: { sourceHeader("SD cards and folders") }

            Section {
                SourceRow(title: "Backups", icon: "externaldrive.badge.checkmark", count: model.backups.count, chip: nil)
                    .tag(LibrarySource.backups)
            } header: { sourceHeader("Backed-up copies") }
        }
        .listStyle(.sidebar)
        .scrollContentBackground(.hidden)
        .background(DS.background)
    }

    private func sourceHeader(_ text: String) -> some View {
        Text(text.uppercased()).font(DS.overline).tracking(0.5).foregroundStyle(DS.textFaint)
    }

    // MARK: Main area

    @ViewBuilder private var mainArea: some View {
        VStack(spacing: 0) {
            SDCardOffers { id in source = .folder(id); imports.select(id) }
            mainContent
        }
    }

    @ViewBuilder private var mainContent: some View {
        switch current {
        case .camera: cameraArea
        case .folder: FolderClipsGrid(model: imports)
        case .backups:
            if model.backups.isEmpty {
                EmptyState(icon: "externaldrive.badge.questionmark", title: "No backed-up copies yet",
                           message: "Back up clips from the camera (pick clips, then Back up) or set up a destination on the Backup screen.")
            } else {
                OfflineLibrary(backups: model.backups, selection: $offlineSelection)
            }
        }
    }

    @ViewBuilder private var cameraArea: some View {
        if !model.isConnected && model.media.isEmpty {
            EmptyState(icon: "cable.connector", title: "No camera connected",
                       message: "Connect the GoPro with a USB cable and turn it on. Clips you backed up still open from Backed-up copies on the left.",
                       actionTitle: model.backups.isEmpty ? nil : "Show backed-up copies",
                       action: model.backups.isEmpty ? nil : { source = .backups })
        } else {
            ZStack(alignment: .bottom) {
                ScrollView {
                    VStack(alignment: .leading, spacing: DS.s3) {
                        if let err = model.mediaError { Banner(err, state: .error) }
                        statusLine
                        if model.media.isEmpty && !model.loadingMedia {
                            EmptyState(icon: "film.stack", title: "The memory card is empty",
                                       message: "Record a clip on the Camera screen, then it shows up here.")
                                .frame(minHeight: 260)
                        }
                        CameraGrid(media: model.media, focus: $focus, picked: $center.picked, anchor: $anchor,
                                   onBackUp: { backUp($0) }, onDelete: { askDelete($0) })
                    }
                    .padding(DS.s4)
                    .padding(.bottom, picked.isEmpty ? 0 : 64)
                }
                if !picked.isEmpty { actionBar }
            }
        }
    }

    @ViewBuilder private var statusLine: some View {
        HStack(spacing: DS.s2) {
            TermLabel("\(model.media.count) items on the camera's memory card", term: .sdCard)
                .font(DS.cardTitle).foregroundStyle(DS.text)
            if model.loadingMedia { ProgressView().controlSize(.small) }
            Spacer()
            if store.loaded {
                let notBacked = model.media.filter { !store.isBackedUp($0.path) }.count
                StatusChip(notBacked == 0 ? "All backed up" : "\(notBacked) not backed up", state: notBacked == 0 ? .ok : .warn)
            }
        }
        if ops.isBusy {
            Card(hoverLift: false) {
                LiveProgress(label: "\(ops.running ?? "") · \(ops.label)", done: ops.done, total: ops.total,
                             startedAt: ops.startedAt, bytes: ops.total > 1_000_000, onCancel: { ops.cancel() })
            }
        } else if let o = ops.outcome {
            Banner(o.text, state: o.state) { Button("Dismiss") { ops.outcome = nil }.buttonStyle(.borderless) }
        }
    }

    private var actionBar: some View {
        ActionBar {
            Text("\(picked.count) picked").font(DS.body.monospacedDigit()).foregroundStyle(DS.textMuted)
            Button("Clear") { picked = [] }.buttonStyle(.borderless)
            Divider().frame(height: 18)
            Button { backUp(Array(picked)) } label: { Label("Back up (\(picked.count))", systemImage: "externaldrive.badge.plus") }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut("b", modifiers: .command)
                .disabled(ops.isBusy || model.camera == nil)
                .help("Copy the picked clips to your backup destinations (⌘B)")
            Button { editWithAgent() } label: { Label("Edit with an agent…", systemImage: "sparkles") }
                .disabled(pickedVideos.isEmpty)
                .help("Hand the picked videos to an AI agent or to Kshan's built-in crew to make one edited video")
            Button(role: .destructive) { askDelete(Array(picked)) } label: {
                Label("Delete from camera (\(picked.count))…", systemImage: "trash")
            }
            .disabled(ops.isBusy || model.camera == nil)
        }
    }

    /// Picked camera videos in the order the camera lists them (photos are left out).
    private var pickedVideos: [MediaItem] { model.media.filter { picked.contains($0.path) && $0.kind == .video } }

    private func editWithAgent() {
        let clips = pickedVideos.prefix(20).map { AgentClip.camera($0, backups: model.backups) }
        agentPick = AgentPick(clips: Array(clips))
    }

    private func backUp(_ paths: [String]) {
        guard let cam = model.camera else { return }
        Task { await ops.backUp(paths: paths, camera: cam, app: model); picked = [] }
    }

    private func askDelete(_ paths: [String]) {
        Task { deleteCandidates = await ops.splitBySafety(paths) }
    }

    private var deleteTitle: String {
        let n = (deleteCandidates?.safe.count ?? 0) + (deleteCandidates?.unsafe.count ?? 0)
        return "Delete \(n) clip\(n == 1 ? "" : "s") from the camera?"
    }

    private func runDelete(_ paths: [String]) {
        guard let cam = model.camera else { return }
        deleteCandidates = nil
        Task {
            await ops.delete(paths: paths, camera: cam, app: model)
            picked.subtract(paths)
            if let f = focus, paths.contains(f) { focus = nil }
        }
    }

    // MARK: Detail

    /// The preview panel shows only when a clip is selected, so the grid gets the full width otherwise.
    private var hasDetail: Bool {
        switch current {
        case .camera: return focus.map { p in model.media.contains { $0.path == p } } ?? false
        case .folder: return imports.selectedClip.map { p in imports.clips.contains { $0.path == p } } ?? false
        case .backups: return offlineSelection.map { p in model.backups.contains { $0.localFile == p } } ?? false
        }
    }

    private func closeDetail() {
        switch current {
        case .camera: focus = nil
        case .folder: imports.selectedClip = nil
        case .backups: offlineSelection = nil
        }
    }

    @ViewBuilder private var detailArea: some View {
        switch current {
        case .camera:
            if let path = focus, let item = model.media.first(where: { $0.path == path }) {
                MediaDetailView(item: item, onDeleted: { focus = nil }, onDelete: { askDelete([item.path]) }).id(item.path)
            } else {
                EmptyState(icon: "film", title: "Select a clip", message: "Click a clip to preview it. ⌘-click or ⇧-click picks several.")
            }
        case .folder:
            if let p = imports.selectedClip, let c = imports.clips.first(where: { $0.path == p }) {
                ImportedClipDetail(clip: c).id(c.path)
            } else {
                EmptyState(icon: "sparkles.rectangle.stack", title: "Select a clip",
                           message: "Pick a clip to play it, see its flight log and find its best moments.")
            }
        case .backups:
            if let p = offlineSelection, let b = model.backups.first(where: { $0.localFile == p }) {
                OfflineDetail(backup: b).id(b.localFile)
            } else {
                EmptyState(icon: "externaldrive", title: "Select a backed-up clip", message: "Pick a copy to play it or show it in Finder.")
            }
        }
    }
}

private struct SourceRow: View {
    let title: String
    let icon: String
    var subtitle: String? = nil
    let count: Int?
    let chip: (String, StatusState)?

    var body: some View {
        HStack(spacing: DS.s2) {
            Image(systemName: icon).frame(width: 18).foregroundStyle(DS.textMuted)
            VStack(alignment: .leading, spacing: 1) {
                Text(title).lineLimit(1)
                if let subtitle {
                    Text(subtitle).font(DS.meta).foregroundStyle(DS.textFaint).lineLimit(1).truncationMode(.middle)
                }
                if let chip { StatusChip(chip.0, state: chip.1) }
            }
            Spacer(minLength: 0)
            if let count { Text("\(count)").font(DS.meta.monospacedDigit()).foregroundStyle(DS.textFaint) }
        }
        .padding(.vertical, 2)
    }
}

/// Camera clips with click, ⌘-click and ⇧-click selection and a hover checkbox.
private struct CameraGrid: View {
    @EnvironmentObject var model: AppModel
    let media: [MediaItem]
    @Binding var focus: String?
    @Binding var picked: Set<String>
    @Binding var anchor: String?
    var onBackUp: ([String]) -> Void
    var onDelete: ([String]) -> Void

    private let columns = [GridItem(.adaptive(minimum: 168, maximum: 260), spacing: DS.s3)]

    var body: some View {
        LazyVGrid(columns: columns, spacing: DS.s3) {
            ForEach(media, id: \.path) { item in
                MediaTile(item: item, focused: focus == item.path, picked: picked.contains(item.path),
                          showCheckbox: !picked.isEmpty, onToggle: { toggle(item.path) })
                    .onTapGesture { click(item.path) }
                    .contextMenu { menu(for: item) }
            }
        }
    }

    private func toggle(_ p: String) {
        if picked.contains(p) { picked.remove(p) } else { picked.insert(p) }
        anchor = p
    }

    private func click(_ p: String) {
        let flags = NSEvent.modifierFlags
        if flags.contains(.shift), let a = anchor, let i = media.firstIndex(where: { $0.path == a }),
           let j = media.firstIndex(where: { $0.path == p }) {
            for k in min(i, j)...max(i, j) { picked.insert(media[k].path) }
        } else if flags.contains(.command) {
            toggle(p)
        } else {
            anchor = p
        }
        focus = p
    }

    /// Acts on all picked clips when the clicked clip is one of them, otherwise on this clip only.
    private func targets(_ item: MediaItem) -> [String] {
        picked.contains(item.path) ? Array(picked) : [item.path]
    }

    @ViewBuilder private func menu(for item: MediaItem) -> some View {
        let t = targets(item)
        Button(t.count > 1 ? "Back up \(t.count) clips" : "Back up") { onBackUp(t) }
            .disabled(LibraryOps.shared.isBusy)
        if let b = model.backups.first(where: { $0.clipPath == item.path }) {
            Button("Reveal backup in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: b.localFile)]) }
        }
        Button(picked.contains(item.path) ? "Unpick" : "Pick") { toggle(item.path) }
        Divider()
        Button(t.count > 1 ? "Delete \(t.count) clips from camera…" : "Delete from camera…", role: .destructive) { onDelete(t) }
    }
}

/// Clips from an SD card or folder source, with the highlight finder in the detail pane.
/// Click shows a clip; ⌘-click or ⇧-click (or the checkbox) picks several, e.g. to hand them to an agent.
private struct FolderClipsGrid: View {
    @EnvironmentObject var app: AppModel
    @ObservedObject var model: ImportModel
    @ObservedObject private var center = BackupCenter.shared
    @ObservedObject private var store = BackupStatusStore.shared
    @State private var picked: Set<String> = []
    @State private var anchor: String?
    @State private var agentPick: AgentPick?
    /// Absolute file path -> destinations with a checked copy, for the selected source.
    @State private var copies: [String: Set<String>] = [:]
    private let columns = [GridItem(.adaptive(minimum: 168, maximum: 260), spacing: DS.s3)]

    private var pickedVideos: [ImportedClip] { model.clips.filter { picked.contains($0.path) && $0.kind == .video } }

    var body: some View {
        ZStack(alignment: .bottom) {
            ScrollView {
                VStack(alignment: .leading, spacing: DS.s3) {
                    if let b = model.busy { LiveProgress(label: b, done: 0, total: 0) }
                    if let m = model.message { Banner(m, state: .error) }
                    if center.running, center.sourceID == model.selectedSource {
                        Banner(center.clipCount > 0
                               ? "Backing up \(min(center.clipIndex + 1, center.clipCount)) of \(center.clipCount) · \(center.currentClip)"
                               : "Getting the backup ready…", state: .running) {
                            Button("Stop") { center.cancel() }.buttonStyle(.borderless)
                        }
                    } else if let e = center.planMessage ?? center.error, center.sourceID == model.selectedSource {
                        Banner(e, state: .error)
                    }
                    if model.clips.isEmpty && model.busy == nil {
                        EmptyState(icon: "film.stack", title: "No clips found here",
                                   message: "This card or folder has no videos or photos Kshan can read.")
                            .frame(minHeight: 260)
                    } else if !model.clips.isEmpty {
                        HStack {
                            Text("\(model.clips.count) clips").font(DS.cardTitle)
                            Spacer()
                            Button(picked.count == model.clips.count ? "Select none" : "Select all") {
                                picked = picked.count == model.clips.count ? [] : Set(model.clips.map(\.path))
                            }
                            .help("Pick every clip in this card or folder")
                        }
                    }
                    LazyVGrid(columns: columns, spacing: DS.s3) {
                        ForEach(model.clips, id: \.path) { c in
                            ImportTile(clip: c, selected: model.selectedClip == c.path || picked.contains(c.path))
                                .overlay(alignment: .topLeading) { backupChip(c.path).padding(12) }
                                .overlay(alignment: .topTrailing) {
                                    Button { toggle(c.path) } label: {
                                        Image(systemName: picked.contains(c.path) ? "checkmark.circle.fill" : "circle")
                                            .font(.title3).foregroundStyle(picked.contains(c.path) ? DS.accent : .white)
                                            .shadow(radius: 2)
                                    }
                                    .buttonStyle(.borderless).padding(12)
                                    .help(picked.contains(c.path) ? "Unpick" : "Pick this clip")
                                }
                                .onTapGesture { tap(c.path) }
                                .contextMenu {
                                    Button(picked.contains(c.path) ? "Unpick" : "Pick") { toggle(c.path) }
                                    Button(picked.contains(c.path) && picked.count > 1 ? "Back up \(picked.count) clips" : "Back up") {
                                        backUp(picked.contains(c.path) ? Array(picked) : [c.path])
                                    }
                                    .disabled(center.running || store.required.isEmpty)
                                    Button("Reveal in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: c.path)]) }
                                }
                        }
                    }
                }
                .padding(DS.s4)
                .padding(.bottom, picked.isEmpty ? 0 : 64)
            }
            if !picked.isEmpty {
                ActionBar {
                    Text("\(picked.count) picked").font(DS.body.monospacedDigit()).foregroundStyle(DS.textMuted)
                    Button("Clear") { picked = [] }.buttonStyle(.borderless)
                    Divider().frame(height: 18)
                    Button { backUp(Array(picked)) } label: { Label("Back up (\(picked.count))", systemImage: "externaldrive.badge.plus") }
                        .keyboardShortcut("b", modifiers: .command)
                        .disabled(center.running || store.required.isEmpty)
                        .help(store.required.isEmpty ? "Switch on a destination on the Backup screen first"
                                                     : "Copy the picked files to your backup destinations (⌘B)")
                    Button {
                        agentPick = AgentPick(clips: pickedVideos.prefix(20).map { AgentClip.folder($0) })
                    } label: { Label("Edit with an agent (\(pickedVideos.count))…", systemImage: "sparkles") }
                    .buttonStyle(.borderedProminent)
                    .disabled(pickedVideos.isEmpty)
                    .help(pickedVideos.isEmpty ? "Pick at least one video (photos are left out)"
                                               : "Hand the picked videos to an agent or to Kshan's built-in crew to make one edited video")
                }
            }
        }
        .onChange(of: model.selectedSource) { _, _ in picked = []; anchor = nil }
        .onAppear { if !store.loaded { store.invalidate() } }
        .task(id: "\(model.selectedSource ?? "")|\(model.clips.count)|\(center.running)|\(store.required)") { await loadCopies() }
        .sheet(item: $agentPick) { AgentEditSheet(clips: $0.clips) }
        .sheet(item: $center.summary) { s in BackupSummarySheet(summary: s).environmentObject(app) }
    }

    /// Backup status of the selected source's files (same rule as camera clips).
    private func loadCopies() async {
        guard let id = model.selectedSource, !model.clips.isEmpty, !center.running else { return }
        let list = (try? await runCore(qos: .utility) { try sourceBackupStatus(sourceId: id) }) ?? []
        guard model.selectedSource == id else { return }
        copies = Dictionary(list.map { ($0.path, Set($0.verifiedDestinationIds)) }, uniquingKeysWith: { a, _ in a })
    }

    /// "Backed up" when every switched-on destination has a checked copy, else "On k of n" or "Not backed up".
    @ViewBuilder private func backupChip(_ path: String) -> some View {
        let need = Set(store.required)
        let have = (copies[path] ?? []).intersection(need).count
        if !need.isEmpty {
            if have == need.count {
                StatusChip("Backed up", state: .ok, icon: "checkmark.seal.fill")
            } else if have > 0 {
                StatusChip("On \(have) of \(need.count)", state: .warn)
            } else {
                StatusChip("Not backed up", state: .neutral)
            }
        }
    }

    private func backUp(_ paths: [String]) {
        guard let id = model.selectedSource, !paths.isEmpty else { return }
        Task {
            await center.backUpFromSource(id, paths: paths)
            picked = []
            await loadCopies()
            app.loadBackups()
        }
    }

    private func toggle(_ p: String) {
        if picked.contains(p) { picked.remove(p) } else { picked.insert(p) }
        anchor = p
    }

    /// Plain click shows the clip; ⌘-click toggles a pick; ⇧-click picks the range from the last pick.
    private func tap(_ p: String) {
        let flags = NSEvent.modifierFlags
        if flags.contains(.shift), let a = anchor,
           let i = model.clips.firstIndex(where: { $0.path == a }), let j = model.clips.firstIndex(where: { $0.path == p }) {
            for k in min(i, j)...max(i, j) { picked.insert(model.clips[k].path) }
        } else if flags.contains(.command) {
            toggle(p)
        } else {
            model.selectedClip = p
        }
    }
}

/// Clips available from backups, also while the camera is unplugged.
struct OfflineLibrary: View {
    let backups: [LocalBackup]
    @Binding var selection: String?

    var body: some View {
        List(selection: $selection) {
            Section {
                ForEach(backups, id: \.localFile) { b in
                    HStack(spacing: DS.s2) {
                        Image(systemName: b.localFile.lowercased().hasSuffix(".jpg") ? "photo" : "film").foregroundStyle(DS.textMuted)
                        Text(URL(fileURLWithPath: b.localFile).lastPathComponent).font(.body.monospaced())
                        Spacer()
                        StatusChip(b.destinationName, state: .ok, icon: "checkmark.seal.fill")
                        Text(b.sizeBytes.megabytes).font(DS.meta.monospacedDigit()).foregroundStyle(DS.textFaint)
                            .frame(width: 64, alignment: .trailing)
                    }
                    .padding(.vertical, 2)
                    .tag(b.localFile)
                }
            } header: {
                Text("\(backups.count) backed-up clips").font(DS.cardTitle)
            }
        }
        .scrollContentBackground(.hidden)
    }
}

struct OfflineDetail: View {
    let backup: LocalBackup
    @State private var player: AVPlayer?
    @State private var image: NSImage?
    @State private var showAgent = false

    private var isPhoto: Bool { backup.localFile.lowercased().hasSuffix(".jpg") }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: DS.s3) {
                ZStack {
                    RoundedRectangle(cornerRadius: DS.radiusCard).fill(.black)
                    if let player { VideoPlayer(player: player).clipShape(RoundedRectangle(cornerRadius: DS.radiusCard)) }
                    else if let image { Image(nsImage: image).resizable().scaledToFit() }
                    else if isPhoto { ProgressView() }
                }
                .frame(minHeight: 260)
                Text(URL(fileURLWithPath: backup.localFile).lastPathComponent).font(.title3.monospaced())
                HStack(spacing: DS.s2) {
                    StatusChip("In \(backup.destinationName)", state: .ok, icon: "checkmark.seal.fill")
                    Text("Copy checked \(Date(timeIntervalSince1970: TimeInterval(backup.verifiedAt)).formatted(date: .abbreviated, time: .shortened))")
                        .font(DS.meta).foregroundStyle(DS.textMuted)
                }
                HStack(spacing: DS.s2) {
                    Button { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: backup.localFile)]) } label: {
                        Label("Reveal in Finder", systemImage: "folder")
                    }
                    if !isPhoto {
                        Button { showAgent = true } label: { Label("Edit with an agent…", systemImage: "sparkles") }
                            .help("Hand this clip to an agent to make an edited video")
                    }
                }
            }
            .padding(DS.s4)
        }
        .sheet(isPresented: $showAgent) {
            AgentEditSheet(clips: [AgentClip(name: URL(fileURLWithPath: backup.localFile).lastPathComponent, localPath: backup.localFile)])
        }
        .task {
            if isPhoto {
                let path = backup.localFile
                if let cg = try? await runCore(qos: .utility, { downsampleFile(path, maxPixel: 1600) }) {
                    image = NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
                }
            } else {
                player = AVPlayer(url: URL(fileURLWithPath: backup.localFile))
            }
        }
        .onDisappear { player?.pause() }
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
    let focused: Bool
    var picked = false
    var showCheckbox = false
    var onToggle: () -> Void = {}
    @State private var image: NSImage?
    @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ZStack {
                Rectangle().fill(DS.sunken)
                if let image {
                    Image(nsImage: image).resizable().scaledToFill()
                } else {
                    Image(systemName: item.kind == .video ? "film" : "photo").font(.title).foregroundStyle(DS.textFaint)
                }
            }
            .frame(height: 104)
            .clipShape(RoundedRectangle(cornerRadius: 8))
            .overlay(alignment: .topLeading) {
                Image(systemName: item.kind == .video ? "video.fill" : "camera.fill")
                    .font(.system(size: 9)).foregroundStyle(.white)
                    .padding(4).background(.black.opacity(0.45), in: RoundedRectangle(cornerRadius: 4)).padding(6)
            }
            .overlay(alignment: .topTrailing) {
                if hovering || showCheckbox || picked {
                    Button(action: onToggle) {
                        Image(systemName: picked ? "checkmark.circle.fill" : "circle")
                            .font(.title3).foregroundStyle(.white, picked ? DS.accent : Color.black.opacity(0.35))
                            .shadow(radius: 2)
                    }
                    .buttonStyle(.plain).padding(5)
                    .help(picked ? "Unpick this clip" : "Pick this clip")
                    .accessibilityLabel(picked ? "Unpick \(item.name)" : "Pick \(item.name)")
                }
            }
            .overlay(alignment: .bottomLeading) { BackupBadges(path: item.path, compact: true).padding(6) }
            .overlay(RoundedRectangle(cornerRadius: 8)
                .stroke(focused ? DS.accent : (picked ? DS.accent.opacity(0.6) : .clear), lineWidth: focused ? 3 : 2))
            Text(item.name).font(.caption.monospaced()).foregroundStyle(DS.text).lineLimit(1)
            HStack {
                Text(cameraDateText(item.createdUnix))
                Spacer()
                Text(item.sizeBytes.megabytes).monospacedDigit()
            }
            .font(DS.meta).foregroundStyle(DS.textMuted)
        }
        .padding(DS.s2)
        .background(picked ? DS.accentSoft : (hovering ? DS.surface : .clear), in: RoundedRectangle(cornerRadius: DS.radiusCard))
        .contentShape(Rectangle())
        .onHover { h in if reduceMotion { hovering = h } else { withAnimation(.easeOut(duration: 0.12)) { hovering = h } } }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(focused ? .isSelected : [])
        .task(id: item.path) {
            let key = "cam:" + item.path
            if let hit = Thumbnails.cached(key) { image = hit; return }
            guard let cam = model.camera else { return }
            let path = item.path
            image = await Thumbnails.load(key: key, limiter: Thumbnails.cameraLimiter) { try cam.thumbnail(path: path) }
        }
    }
}

struct MediaDetailView: View {
    @EnvironmentObject var model: AppModel
    @ObservedObject private var ops = LibraryOps.shared
    let item: MediaItem
    var onDeleted: () -> Void
    var onDelete: () -> Void

    @State private var details: MediaDetails?
    @State private var player: AVPlayer?
    @State private var playingFull = false
    @State private var busy: String?
    @State private var progress: Double = 0
    @State private var error: String?
    @State private var showEditor = false
    @State private var showAgent = false
    @State private var localExists = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: DS.s3) {
                ZStack {
                    RoundedRectangle(cornerRadius: DS.radiusCard).fill(.black)
                    if let player {
                        VideoPlayer(player: player).clipShape(RoundedRectangle(cornerRadius: DS.radiusCard))
                    } else if item.kind == .photo {
                        AsyncImage(url: model.camera.flatMap { URL(string: $0.fileUrl(path: item.path)) }) { img in
                            img.resizable().scaledToFit()
                        } placeholder: { ProgressView() }
                    }
                }
                .frame(minHeight: 240)

                HStack(spacing: DS.s2) {
                    Text(item.name).font(.title3.monospaced()).foregroundStyle(DS.text)
                    if playingFull { StatusChip("Full quality", state: .ok) }
                    else if player != nil {
                        StatusChip("Quick preview", state: .info)
                        HelpTip(term: .quickPreview)
                    }
                    Spacer()
                }
                HStack(spacing: DS.s3) {
                    if let d = details {
                        if let w = d.width, let h = d.height { Text("\(w)×\(h)") }
                        if let fps = d.fps { Text(String(format: "%.0f fps", fps)) }
                        if let dur = d.durationS { Text("\(dur / 60)m \(dur % 60)s") }
                    }
                    Text(item.sizeBytes.megabytes)
                    Text(cameraDateText(item.createdUnix))
                    if details?.width != nil || details?.fps != nil { HelpTip(term: .resolution) }
                }
                .font(DS.body.monospacedDigit()).foregroundStyle(DS.textMuted)
                BackupBadges(path: item.path)

                Card("Keep it safe", systemImage: "externaldrive.badge.checkmark", term: .verifiedBackup, hoverLift: false) {
                    if ops.isBusy {
                        LiveProgress(label: "\(ops.running ?? "") · \(ops.label)", done: ops.done, total: ops.total,
                                     startedAt: ops.startedAt, bytes: ops.total > 1_000_000, onCancel: { ops.cancel() })
                    } else {
                        HStack {
                            Button {
                                if let cam = model.camera { Task { await ops.backUp(paths: [item.path], camera: cam, app: model) } }
                            } label: { Label("Back up", systemImage: "externaldrive.badge.plus").frame(minWidth: 100) }
                            .buttonStyle(.borderedProminent).controlSize(.large)
                            .disabled(model.camera == nil)
                            Text(BackupStatusStore.shared.isBackedUp(item.path)
                                 ? "Already has a verified copy. Back up again to add it to new destinations."
                                 : "Copies this clip to every backup destination that is switched on.")
                                .font(DS.meta).foregroundStyle(DS.textMuted).lineLimit(4)
                        }
                        if let o = ops.outcome { Banner(o.text, state: o.state) }
                    }
                }

                if let busy { LiveProgress(label: busy, done: UInt64(progress * 1000), total: 1000) }
                if let error { Banner(error, state: .error) }

                HStack {
                    if item.kind == .video {
                        Button { Task { await playFull() } } label: { Label("Play full quality", systemImage: "play.rectangle") }
                            .disabled(busy != nil)
                            .help("Copies the original, full-quality file to this Mac, then plays it")
                        Button { showEditor = true } label: { Label("Edit & publish…", systemImage: "scissors") }
                            .disabled(busy != nil)
                        Button { showAgent = true } label: { Label("Edit with an agent…", systemImage: "sparkles") }
                            .disabled(busy != nil)
                            .help("Hand this clip to an AI agent or to Kshan's built-in crew to make an edited video")
                    }
                    Spacer()
                }
                HStack {
                    if localExists {
                        Button("Reveal in Finder") { NSWorkspace.shared.activateFileViewerSelecting([localFileURL]) }
                    } else if let b = model.backups.first(where: { $0.clipPath == item.path }) {
                        Button("Reveal backup in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: b.localFile)]) }
                    }
                    Spacer()
                    Button("Delete from camera…", role: .destructive) { onDelete() }
                        .disabled(busy != nil || ops.isBusy)
                }
            }
            .padding(DS.s4)
        }
        .task { await load() }
        .onDisappear { player?.pause() }
        .sheet(isPresented: $showEditor) {
            EditPublishSheet(item: item, localFile: localFileURL.path)
        }
        .sheet(isPresented: $showAgent) {
            AgentEditSheet(clips: [AgentClip.camera(item, backups: model.backups)])
        }
    }

    private var localFileURL: URL { Paths.downloads.appendingPathComponent(item.name) }

    private func load() async {
        let local = localFileURL.path
        localExists = (try? await runCore { FileManager.default.fileExists(atPath: local) }) ?? false
        guard let cam = model.camera else { return }
        let path = item.path
        details = try? await runCore { try cam.mediaDetails(path: path) }
        if item.kind == .video {
            if localExists {
                player = AVPlayer(url: localFileURL); playingFull = true
            } else if let lrv = cam.lrvUrl(path: path), let url = URL(string: lrv) {
                // Low-res preview streamed from the camera: fast scrubbing.
                player = AVPlayer(url: url)
            }
        }
    }

    private func playFull() async {
        guard let cam = model.camera else { return }
        if localExists {
            player = AVPlayer(url: localFileURL); playingFull = true; player?.play(); return
        }
        busy = "Downloading \(item.name)…"
        progress = 0
        let reporter = ProgressReporter { _, done, total in
            Task { @MainActor in progress = total > 0 ? Double(done) / Double(total) : 0 }
        }
        let path = item.path, dest = localFileURL.path
        do {
            _ = try await runCore(qos: .utility) { try cam.downloadTo(path: path, destFile: dest, sink: reporter) }
            localExists = true
            Paths.pruneDownloads()
            player = AVPlayer(url: localFileURL)
            playingFull = true
            player?.play()
        } catch {
            self.error = friendlyError(error)
        }
        busy = nil
    }
}

/// Clips handed to the "Edit with an agent" sheet.
struct AgentPick: Identifiable {
    let id = UUID()
    let clips: [AgentClip]
}
