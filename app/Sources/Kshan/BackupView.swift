import SwiftUI
import AppKit
import CamHubCore

// MARK: - Run state shared by the whole app

/// Receives backup events from the Rust worker threads and forwards them to the main thread.
final class BackupRunObserver: BackupObserver, @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private var paused = false
    private let onEvent: @Sendable (BackupEvent) -> Void

    init(onEvent: @escaping @Sendable (BackupEvent) -> Void) { self.onEvent = onEvent }

    func event(e: BackupEvent) { onEvent(e) }
    func isCancelled() -> Bool { lock.lock(); defer { lock.unlock() }; return cancelled }
    func isPaused() -> Bool { lock.lock(); defer { lock.unlock() }; return paused }
    func cancel() { lock.lock(); cancelled = true; lock.unlock() }
    func setPaused(_ p: Bool) { lock.lock(); paused = p; lock.unlock() }
}

/// Live progress of one destination during a run.
struct DestinationProgress: Equatable {
    var name: String
    var clipName = ""
    var phase: BackupPhase = .queued
    var bytesDone: UInt64 = 0
    var bytesTotal: UInt64 = 0
    var bytesPerSec: UInt64 = 0
    var copied = 0
    var failed = 0
}

/// One line in the activity list.
struct BackupActivity: Identifiable, Equatable {
    let id = UUID()
    let time = Date()
    let text: String
    let state: StatusState
}

/// The Backup page's state. App-wide, so a run keeps going (and stays visible) when you switch pages.
@MainActor
final class BackupCenter: ObservableObject {
    static let shared = BackupCenter()

    enum Filter: String, CaseIterable, Identifiable {
        case notBackedUp = "Not backed up", all = "All", backedUp = "Backed up"
        var id: String { rawValue }
    }

    // Destinations
    @Published var destinations: [DestinationStatus] = []
    @Published var chosen: Set<String> = []
    @Published var testResults: [String: TestResult] = [:]
    // Clips
    @Published var status: [String: ClipBackupStatus] = [:]
    @Published var statusLoaded = false
    @Published var picked: Set<String> = []
    @Published var filter: Filter = .notBackedUp
    // Run
    @Published var running = false
    @Published var paused = false
    @Published var startedAt: Date?
    @Published var clipIndex: UInt32 = 0
    @Published var clipCount: UInt32 = 0
    @Published var currentClip = ""
    @Published var perDestination: [String: DestinationProgress] = [:]
    @Published var activity: [BackupActivity] = []
    @Published var planMessage: String?
    @Published var error: String?
    // Finish
    @Published var summary: BackupSummary?
    // Agent requests
    @Published var deleteRequests: [DeleteRequest] = []
    // Where clips come from: nil = the camera over USB, else a saved SD card or folder source.
    @Published var sourceID: String?
    /// Files of the chosen SD card or folder (paths are absolute).
    @Published var sourceItems: [MediaItem] = []
    @Published var sourceError: String?

    private var observer: BackupRunObserver?

    func loadDestinations() {
        Task {
            do {
                let list = try await runCore(qos: .utility) { try listDestinationsWithSpace() }
                destinations = list
                // One switch per destination: switched on means "back up here", for backups you start
                // and for automatic ones. The same rule decides "Backed up" in Library and here.
                chosen = Set(list.filter { $0.destination.enabled }.map { $0.destination.id })
            } catch { self.error = friendlyError(error) }
        }
    }

    /// Picks where clips come from (nil = camera). Clears picks, which belong to one source.
    func choose(source id: String?, camera: Camera?) {
        guard id != sourceID, !running else { return }
        sourceID = id
        picked = []
        status = [:]; statusLoaded = false
        sourceItems = []; sourceError = nil
        loadStatus(camera: camera)
    }

    func loadStatus(camera: Camera?) {
        if let id = sourceID {
            Task {
                do {
                    let (items, list) = try await runCore(qos: .utility) {
                        (try sourceBackupItems(sourceId: id), try sourceBackupStatus(sourceId: id))
                    }
                    guard sourceID == id else { return }
                    sourceItems = items; sourceError = nil
                    status = Dictionary(list.map { ($0.path, $0) }, uniquingKeysWith: { a, _ in a })
                } catch {
                    guard sourceID == id else { return }
                    sourceItems = []; status = [:]; sourceError = friendlyError(error)
                }
                statusLoaded = true
            }
            return
        }
        guard let camera else { status = [:]; statusLoaded = true; return }
        Task {
            if let list = try? await runCore(qos: .utility, { try clipBackupStatus(camera: camera, paths: nil) }) {
                status = Dictionary(list.map { ($0.path, $0) }, uniquingKeysWith: { a, _ in a })
            }
            statusLoaded = true
        }
    }

    func loadRequests() {
        Task { deleteRequests = (try? await runCore(qos: .utility) { try pendingDeleteRequests() }) ?? [] }
    }

    func refresh(camera: Camera?) {
        loadDestinations(); loadStatus(camera: camera); loadRequests()
    }

    /// True when the clip has a verified copy on every chosen destination.
    func isSafe(_ path: String) -> Bool {
        guard let s = status[path] else { return false }
        let verified = Set(s.verifiedDestinationIds)
        return !chosen.isEmpty && chosen.isSubset(of: verified)
    }

    func copies(_ path: String) -> Set<String> { Set(status[path]?.verifiedDestinationIds ?? []) }

    func visible(_ media: [MediaItem]) -> [MediaItem] {
        switch filter {
        case .all: return media
        case .notBackedUp: return media.filter { !isSafe($0.path) }
        case .backedUp: return media.filter { isSafe($0.path) }
        }
    }

    func test(_ id: String) async {
        do { testResults[id] = try await runCore { try testDestination(id: id) } }
        catch { testResults[id] = TestResult(ok: false, message: friendlyError(error)) }
    }

    func setEnabled(_ id: String, _ on: Bool) {
        do { try setDestinationEnabled(id: id, enabled: on) } catch { self.error = friendlyError(error) }
        loadDestinations()
        BackupStatusStore.shared.invalidate()
    }

    func remove(_ id: String) {
        do { try removeDestination(id: id) } catch { self.error = friendlyError(error) }
        chosen.remove(id)
        loadDestinations()
        BackupStatusStore.shared.invalidate()
    }

    private func log(_ text: String, _ state: StatusState) {
        activity.insert(BackupActivity(text: text, state: state), at: 0)
        if activity.count > 60 { activity.removeLast(activity.count - 60) }
    }

    /// Backs up `paths` (nil = every clip that needs it) to the chosen destinations, from the
    /// camera or, when `sourceID` is set, from that SD card or folder.
    func start(camera: Camera?, paths: [String]?, media: [MediaItem]) async {
        guard !running else { return }
        let source = sourceID
        guard source != nil || camera != nil else { return }
        let dests = Array(chosen)
        guard !dests.isEmpty else { error = "Pick at least one destination."; return }
        error = nil; planMessage = nil; summary = nil
        do {
            let plan = try await runCore(qos: .utility) { () throws -> BackupPlan in
                if let source { return try backupPlanSource(sourceId: source, paths: paths, destinationIds: dests) }
                return try backupPlanTo(camera: camera!, paths: paths, destinationIds: dests)
            }
            guard plan.ok else { planMessage = plan.message; return }
        } catch { self.error = friendlyError(error); return }

        running = true; paused = false; startedAt = Date()
        clipIndex = 0; clipCount = 0; currentClip = ""
        perDestination = Dictionary(uniqueKeysWithValues: destinations
            .filter { dests.contains($0.destination.id) }
            .map { ($0.destination.id, DestinationProgress(name: $0.destination.name)) })
        let names = destinations.filter { dests.contains($0.destination.id) }.map { $0.destination.name }
        log("Started: \(paths.map { "\($0.count) clips" } ?? "all new clips") to \(names.joined(separator: ", "))", .running)

        let obs = BackupRunObserver { e in Task { @MainActor in BackupCenter.shared.handle(e) } }
        observer = obs
        let result: Result<BackupReport, Error>
        do {
            result = .success(try await runCore(qos: .utility) { () throws -> BackupReport in
                if let source { return try runBackupSource(sourceId: source, paths: paths, destinationIds: dests, observer: obs) }
                return try runBackupTo(camera: camera!, paths: paths, destinationIds: dests, observer: obs)
            })
        } catch { result = .failure(error) }
        observer = nil
        running = false; paused = false

        switch result {
        case .failure(let e):
            self.error = friendlyError(e)
            log("Stopped: \(friendlyError(e))", .error)
        case .success(let report):
            log("Finished: copied \(report.copied), already safe \(report.skipped), failed \(report.failed)\(report.cancelled ? " (stopped)" : "")",
                report.failed > 0 ? .warn : .ok)
            if !report.cancelled && report.copied > 0 { HarnessHooks.backupFinished() }
            // Fresh status, then offer to free space on the camera (or the card).
            let fresh: [ClipBackupStatus] = (try? await runCore(qos: .utility) { () throws -> [ClipBackupStatus] in
                if let source { return try sourceBackupStatus(sourceId: source) }
                return try clipBackupStatus(camera: camera!, paths: nil)
            }) ?? []
            if sourceID == source {
                status = Dictionary(fresh.map { ($0.path, $0) }, uniquingKeysWith: { a, _ in a })
            }
            let scope = paths.map { Set($0) }
            let candidates = media.filter { scope?.contains($0.path) ?? true }
            let deletable: [String]
            if source != nil {
                // Same rule as the core's delete: a checked copy on every destination picked.
                let safe = Dictionary(fresh.map { ($0.path, Set($0.verifiedDestinationIds)) }, uniquingKeysWith: { a, _ in a })
                deletable = candidates.map(\.path).filter { p in safe[p].map { Set(dests).isSubset(of: $0) } ?? false }
            } else {
                deletable = (try? await runCore(qos: .utility) { try deletableClips(clips: candidates, destinationIds: dests) }) ?? []
            }
            summary = BackupSummary(report: report, destinationNames: names, deletable: deletable,
                                    bytes: media.filter { deletable.contains($0.path) }.reduce(0) { $0 + $1.sizeBytes },
                                    sourceID: source, sourceName: source.flatMap { BackupCenter.sourceName($0) })
        }
        BackupStatusStore.shared.invalidate()
    }

    func handle(_ e: BackupEvent) {
        guard running else { return }
        clipIndex = e.clipIndex; clipCount = e.clipCount
        if !e.clipName.isEmpty { currentClip = e.clipName }
        guard let id = e.destinationId, var p = perDestination[id] else {
            if e.phase == .failed { log("\(e.clipName): \(e.message ?? "failed")", .error) }
            return
        }
        p.clipName = e.clipName; p.phase = e.phase
        p.bytesDone = e.bytesDone; p.bytesTotal = e.bytesTotal
        if e.bytesPerSec > 0 { p.bytesPerSec = e.bytesPerSec }
        switch e.phase {
        case .done: p.copied += 1; log("\(e.clipName) safe on \(p.name)", .ok)
        case .failed: p.failed += 1; log("\(e.clipName) on \(p.name): \(e.message ?? "failed")", .error)
        default: break
        }
        perDestination[id] = p
    }

    func togglePause() {
        paused.toggle()
        observer?.setPaused(paused)
        log(paused ? "Paused" : "Resumed", .info)
    }

    func cancel() { observer?.cancel(); log("Stopping…", .warn) }

    func deleteFromCamera(camera: Camera, paths: [String]) async -> DeleteReport? {
        do {
            let r = try await runCore(qos: .utility) { try deleteClips(camera: camera, paths: paths, requireVerified: true) }
            log("Deleted \(r.deleted.count) clips from the camera" + (r.skipped.isEmpty ? "" : ", kept \(r.skipped.count) without a verified copy"), .ok)
            return r
        } catch { self.error = friendlyError(error); return nil }
    }

    /// Moves backed-up files of an SD card or folder to the Trash (on that card); never deletes for good.
    func trashFromSource(_ id: String, paths: [String]) async -> DeleteReport? {
        do {
            let r = try await runCore(qos: .utility) { try deleteSourceFiles(sourceId: id, paths: paths, requireVerified: true) }
            log("Moved \(r.deleted.count) files to the Trash" + (r.skipped.isEmpty ? "" : ", kept \(r.skipped.count) without a checked copy"), .ok)
            if sourceID == id { loadStatus(camera: nil) }
            return r
        } catch { self.error = friendlyError(error); return nil }
    }

    /// Backs up files of an SD card or folder from anywhere in the app (e.g. the Library).
    func backUpFromSource(_ id: String, paths: [String]) async {
        guard !running else { return }
        if sourceID != id { choose(source: id, camera: nil) }
        if chosen.isEmpty {
            let list = (try? await runCore(qos: .utility) { try listDestinationsWithSpace() }) ?? []
            destinations = list
            chosen = Set(list.filter { $0.destination.enabled }.map { $0.destination.id })
        }
        let items = (try? await runCore(qos: .utility) { try sourceBackupItems(sourceId: id) }) ?? []
        await start(camera: nil, paths: paths, media: items)
        if sourceID == id { sourceItems = items }
    }

    static func sourceName(_ id: String) -> String? {
        ImportModel.shared.sources.first { $0.id == id }?.label
    }

    func approve(_ req: DeleteRequest, camera: Camera) async {
        do {
            let r = try await runCore(qos: .utility) { try approveDeleteRequest(camera: camera, id: req.id) }
            log("Agent request approved: deleted \(r.deleted.count) clips", .ok)
        } catch { self.error = friendlyError(error) }
        loadRequests()
    }

    func deny(_ req: DeleteRequest) {
        do { try denyDeleteRequest(id: req.id); log("Agent delete request declined", .info) } catch { self.error = friendlyError(error) }
        loadRequests()
    }
}

struct BackupSummary: Identifiable {
    let id = UUID()
    let report: BackupReport
    let destinationNames: [String]
    let deletable: [String]
    let bytes: UInt64
    /// Set when the clips came from an SD card or folder (Free up then moves files to the Trash).
    var sourceID: String? = nil
    var sourceName: String? = nil
}

// MARK: - Page

struct BackupView: View {
    @EnvironmentObject var app: AppModel
    @ObservedObject private var center = BackupCenter.shared
    @ObservedObject private var imports = ImportModel.shared
    @State private var adding: AddKind?
    @State private var lastPicked: String?
    @State private var autoOn = false
    @State private var removing: Destination?
    @State private var freeUp: FreeUpList?

    enum AddKind: String, Identifiable { case folder, smb, s3; var id: String { rawValue } }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: DS.s4) {
                ForEach(center.deleteRequests, id: \.id) { req in
                    Banner("An agent (\(req.caller)) asks to delete \(req.paths.count) backed-up clips (\(req.totalBytes.gigabytes)) from the camera.", state: .warn) {
                        HStack {
                            Button("Decline") { center.deny(req) }
                            Button("Delete \(req.paths.count) clips", role: .destructive) {
                                if let cam = app.camera { Task { await center.approve(req, camera: cam); await app.loadMedia() } }
                            }.disabled(app.camera == nil)
                        }
                    }
                }
                destinationsSection
                if center.running || !center.perDestination.isEmpty { runSection }
                clipsSection
                automaticSection
                if !center.activity.isEmpty { activitySection }
            }
            .padding(DS.s5)
            .padding(.bottom, 80)
        }
        .pageBackground()
        .overlay(alignment: .bottom) { actionBar }
        .onAppear {
            imports.load()
            // No camera: start on the first SD card or folder that is plugged in.
            if !app.isConnected, center.sourceID == nil, !center.running,
               let first = imports.sources.first(where: { sourceConnected($0) }) {
                center.choose(source: first.id, camera: nil)
            }
            center.refresh(camera: app.camera)
            Task { autoOn = (try? await runCore { autoBackupEnabled() }) ?? false }
        }
        .onChange(of: imports.sources.count) { _, _ in
            if !app.isConnected, center.sourceID == nil, !center.running,
               let first = imports.sources.first(where: { sourceConnected($0) }) {
                center.choose(source: first.id, camera: nil)
            }
        }
        .onChange(of: app.media.count) { _, _ in if center.sourceID == nil { center.loadStatus(camera: app.camera) } }
        .sheet(item: $adding) { kind in AddDestinationSheet(kind: kind) { center.loadDestinations() } }
        .confirmationDialog("Remove \(removing?.name ?? "this destination") from Kshan?",
                            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
                            titleVisibility: .visible) {
            Button("Remove destination", role: .destructive) {
                if let d = removing { center.remove(d.id) }
                removing = nil
            }
            Button("Cancel", role: .cancel) { removing = nil }
        } message: {
            Text("Kshan stops copying to it and forgets its settings and saved password. Files already copied there stay where they are.")
        }
        .sheet(item: $center.summary) { s in BackupSummarySheet(summary: s).environmentObject(app) }
        .sheet(item: $freeUp) { f in FreeUpSheet(list: f).environmentObject(app) }
    }

    // MARK: Destinations

    private var destinationsSection: some View {
        VStack(alignment: .leading, spacing: DS.s2) {
            SectionTitle("Where to copy", systemImage: "externaldrive.connected.to.line.below")
            Text("Switch on every place your clips should go. Kshan copies each clip straight from the camera to all of them at once and reads every copy back to check it. A clip counts as backed up when every switched-on destination has a checked copy.")
                .font(DS.meta).foregroundStyle(DS.textMuted)
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 250), spacing: DS.s3)], spacing: DS.s3) {
                ForEach(center.destinations, id: \.destination.id) { d in destinationCard(d) }
                addCard
            }
        }
    }

    private func destinationCard(_ s: DestinationStatus) -> some View {
        let d = s.destination
        let on = center.chosen.contains(d.id)
        return Card(hoverLift: true) {
            HStack(alignment: .top) {
                Image(systemName: icon(d.kind)).font(.title2).foregroundStyle(on ? DS.accent : DS.textFaint).frame(width: 28)
                VStack(alignment: .leading, spacing: 4) {
                    Text(d.name).font(DS.cardTitle)
                    Text(describe(d.kind)).font(DS.meta).foregroundStyle(DS.textMuted).lineLimit(1).truncationMode(.middle)
                        .help(describe(d.kind))
                    HStack(spacing: 4) {
                        switch s.reachable {
                        case .some(true): StatusChip("Online", state: .ok)
                        case .some(false): StatusChip("Not reachable", state: .error)
                        case .none: StatusChip("Checked when used", state: .neutral)
                        }
                        if let f = s.freeBytes { StatusChip("\(f.gigabytes) free", state: f < 20_000_000_000 ? .warn : .neutral) }
                    }
                    if let t = s.lastBackupUnix {
                        Text("Last copy " + Date(timeIntervalSince1970: TimeInterval(t)).formatted(.relative(presentation: .named)))
                            .font(DS.meta).foregroundStyle(DS.textFaint)
                    }
                    if let r = center.testResults[d.id] {
                        StatusChip(r.message, state: r.ok ? .ok : .error)
                    }
                }
                Spacer(minLength: 0)
                VStack(alignment: .trailing, spacing: DS.s2) {
                    Toggle("", isOn: Binding(get: { on }, set: { v in center.setEnabled(d.id, v) }))
                        .toggleStyle(.switch).labelsHidden().disabled(center.running)
                        .help(on ? "Backups go here. Switch off to leave this destination out." : "Switched off: backups skip this destination.")
                    Menu {
                        destinationMenu(d)
                    } label: {
                        Image(systemName: "ellipsis.circle")
                    }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                    .help("Test, change or remove this destination")
                    .accessibilityLabel("More for \(d.name)")
                }
            }
        }
        .overlay(RoundedRectangle(cornerRadius: DS.radiusCard).stroke(on ? DS.accent : .clear, lineWidth: 1.5))
        .contextMenu { destinationMenu(d) }
    }

    @ViewBuilder private func destinationMenu(_ d: Destination) -> some View {
        Button("Test connection") { Task { await center.test(d.id) } }
        if case .folder(let path) = d.kind {
            Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)]) }
        }
        Divider()
        Button("Remove destination…", role: .destructive) { removing = d }
            .disabled(center.running)
    }

    private var addCard: some View {
        Card(hoverLift: true) {
            VStack(alignment: .leading, spacing: DS.s2) {
                Label("Add a destination", systemImage: "plus.circle").font(DS.cardTitle)
                VStack(alignment: .leading, spacing: DS.s1) {
                    Button { adding = .folder } label: { Label("Folder or drive", systemImage: "externaldrive").fixedSize() }
                    HStack(spacing: 4) {
                        Button { adding = .smb } label: { Label("Network drive (NAS)", systemImage: "server.rack").fixedSize() }
                        HelpTip(term: .nas)
                    }
                    HStack(spacing: 4) {
                        Button { adding = .s3 } label: { Label("Cloud storage (S3)", systemImage: "cloud").fixedSize() }
                        HelpTip(term: .s3)
                    }
                }
                .buttonStyle(.link)
            }
        }
    }

    // MARK: Run

    private var runSection: some View {
        Card(center.running ? (center.paused ? "Paused" : "Backing up") : "Last backup", systemImage: "arrow.triangle.2.circlepath", hoverLift: false) {
            if center.running {
                HStack {
                    Text(center.clipCount > 0 ? "Clip \(min(center.clipIndex + 1, center.clipCount)) of \(center.clipCount) · \(center.currentClip)" : "Getting ready…")
                        .font(DS.body).lineLimit(1).truncationMode(.middle)
                    Spacer()
                    Button(center.paused ? "Resume" : "Pause") { center.togglePause() }
                    Button("Stop", role: .destructive) { center.cancel() }
                }
                if center.clipCount > 0 {
                    ProgressView(value: Double(center.clipIndex), total: Double(max(center.clipCount, 1))).tint(DS.accent)
                }
            }
            ForEach(center.perDestination.keys.sorted(), id: \.self) { id in
                if let p = center.perDestination[id] { destinationProgressRow(p) }
            }
        }
    }

    private func destinationProgressRow(_ p: DestinationProgress) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: DS.s2) {
                Text(p.name).font(DS.cardTitle)
                StatusChip(phaseText(p.phase), state: phaseState(p.phase))
                Spacer()
                Text("\(p.copied) safe" + (p.failed > 0 ? " · \(p.failed) failed" : "")).font(DS.meta.monospacedDigit()).foregroundStyle(DS.textMuted)
            }
            if center.running, p.bytesTotal > 0 {
                ProgressView(value: Double(min(p.bytesDone, p.bytesTotal)), total: Double(p.bytesTotal)).tint(DS.accent)
                HStack {
                    Text(p.clipName).lineLimit(1).truncationMode(.middle)
                    Spacer()
                    Text(rateText(p)).monospacedDigit()
                }
                .font(DS.meta).foregroundStyle(DS.textFaint)
            }
        }
    }

    // MARK: Clips

    // MARK: Source

    /// Clips of the chosen source: the camera's, or the SD card's or folder's (absolute paths).
    private var media: [MediaItem] { center.sourceID == nil ? app.media : center.sourceItems }

    private var chosenSource: ClipSource? { center.sourceID.flatMap { id in imports.sources.first { $0.id == id } } }

    /// True when clips can be read: the camera is connected, or the card or folder is there.
    private var available: Bool {
        if let s = chosenSource { return sourceConnected(s) && center.sourceError == nil }
        return center.sourceID == nil && app.isConnected
    }

    private func sourceConnected(_ s: ClipSource) -> Bool {
        var dir: ObjCBool = false
        return FileManager.default.fileExists(atPath: s.path, isDirectory: &dir) && dir.boolValue
    }

    private func sourceIcon(_ s: ClipSource) -> String { s.path.hasPrefix("/Volumes/") ? "sdcard" : "folder" }

    private var sourcePicker: some View {
        HStack(spacing: DS.s2) {
            Text("Back up from").font(DS.cardTitle)
            Menu {
                Button { center.choose(source: nil, camera: app.camera) } label: {
                    Label("Camera (USB)" + (app.isConnected ? "" : " · not connected"), systemImage: "camera")
                }
                if !imports.sources.isEmpty { Divider() }
                ForEach(imports.sources, id: \.id) { s in
                    Button { center.choose(source: s.id, camera: app.camera) } label: {
                        Label(s.label + (sourceConnected(s) ? "" : " · not connected"), systemImage: sourceIcon(s))
                    }
                }
            } label: {
                if let s = chosenSource {
                    Label(s.label, systemImage: sourceIcon(s))
                } else {
                    Label("Camera (USB)", systemImage: "camera")
                }
            }
            .fixedSize()
            .disabled(center.running)
            .help("Back up from the camera, or from an SD card, drone card or folder you added in Library")
            if let s = chosenSource {
                StatusChip(sourceConnected(s) ? "Connected" : "Not connected", state: sourceConnected(s) ? .ok : .neutral)
                Text(s.path).font(DS.meta).foregroundStyle(DS.textFaint).lineLimit(1).truncationMode(.middle)
            } else {
                StatusChip(app.isConnected ? "Connected" : "Not connected", state: app.isConnected ? .ok : .neutral)
            }
        }
    }

    private var clipsSection: some View {
        let shown = center.visible(media)
        let fromSource = center.sourceID != nil
        return VStack(alignment: .leading, spacing: DS.s2) {
            sourcePicker
            HStack {
                SectionTitle(fromSource ? "Files on the card or folder" : "Clips on the camera", systemImage: "film.stack")
                Spacer()
                Button {
                    openFreeUp()
                } label: {
                    Label(fromSource ? "Move backed-up files to the Trash…" : "Free up camera space…",
                          systemImage: fromSource ? "trash" : "sdcard")
                }
                .disabled(!available || center.running || center.chosen.isEmpty)
                .help(fromSource
                      ? "Move to the Trash the files that already have a checked copy on every destination you picked. They go to the Trash on that card, so you can still put them back."
                      : "Delete from the camera the clips that already have a checked copy on every destination you picked")
                Picker("", selection: $center.filter) {
                    ForEach(BackupCenter.Filter.allCases) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented).labelsHidden().frame(width: 320)
                Button(allPicked(shown) ? "Select none" : "Select all") {
                    if allPicked(shown) { center.picked.subtract(shown.map(\.path)) } else { center.picked.formUnion(shown.map(\.path)) }
                }
                .disabled(shown.isEmpty || center.running)
                .keyboardShortcut("a", modifiers: .command)
            }
            if let s = chosenSource, !available {
                EmptyState(icon: sourceIcon(s), title: "\(s.label) is not connected",
                           message: center.sourceError ?? "Put the card back in the reader, or plug in the drive with this folder. Its files appear here with their backup status.")
                    .frame(height: 220)
            } else if !available {
                EmptyState(icon: "cable.connector", title: "Connect the camera",
                           message: imports.sources.isEmpty
                           ? "Plug the GoPro in with a USB cable and turn it on. Its clips appear here with their backup status. To back up an SD card or a drone's card, add it in Library first."
                           : "Plug the GoPro in with a USB cable and turn it on, or pick an SD card or folder above.")
                    .frame(height: 220)
            } else if shown.isEmpty {
                EmptyState(icon: "checkmark.seal", title: center.filter == .notBackedUp ? "Everything is backed up" : "No clips here",
                           message: center.filter == .notBackedUp
                           ? (fromSource ? "Every file here has a verified copy on the destinations you picked." : "Every clip on the camera has a verified copy on the destinations you picked.")
                           : nil)
                    .frame(height: 220)
            } else {
                VStack(spacing: 0) {
                    ForEach(shown, id: \.path) { item in
                        clipRow(item, shown: shown)
                        Divider().opacity(0.5)
                    }
                }
                .background(DS.surface, in: RoundedRectangle(cornerRadius: DS.radiusCard))
                .overlay(RoundedRectangle(cornerRadius: DS.radiusCard).stroke(DS.border))
            }
        }
    }

    private func clipRow(_ item: MediaItem, shown: [MediaItem]) -> some View {
        let picked = center.picked.contains(item.path)
        let copies = center.copies(item.path)
        return HStack(spacing: DS.s3) {
            Image(systemName: picked ? "checkmark.square.fill" : "square")
                .font(.title3).foregroundStyle(picked ? DS.accent : DS.textFaint)
            ClipThumb(item: item).frame(width: 72, height: 40).clipShape(RoundedRectangle(cornerRadius: 4))
            VStack(alignment: .leading, spacing: 2) {
                Text(item.name).font(DS.body.monospaced())
                Text(Date(timeIntervalSince1970: TimeInterval(item.createdUnix)).formatted(date: .abbreviated, time: .shortened)
                     + " · " + item.sizeBytes.gigabytes)
                    .font(DS.meta).foregroundStyle(DS.textMuted)
            }
            Spacer()
            HStack(spacing: 4) {
                ForEach(center.destinations.filter { center.chosen.contains($0.destination.id) }, id: \.destination.id) { d in
                    let has = copies.contains(d.destination.id)
                    StatusChip(d.destination.name, state: has ? .ok : .neutral, icon: has ? "checkmark.seal.fill" : "circle.dashed")
                        .help(has ? "A verified copy is on \(d.destination.name)" : "Not on \(d.destination.name) yet")
                }
            }
        }
        .padding(.horizontal, DS.s3).padding(.vertical, DS.s2)
        .background(picked ? DS.accentSoft : .clear)
        .contentShape(Rectangle())
        .onTapGesture { togglePick(item, in: shown) }
        .contextMenu {
            Button("Back up this clip") { startBackup([item.path]) }.disabled(center.running || center.chosen.isEmpty)
        }
    }

    private func togglePick(_ item: MediaItem, in shown: [MediaItem]) {
        guard !center.running else { return }
        if NSEvent.modifierFlags.contains(.shift), let last = lastPicked,
           let a = shown.firstIndex(where: { $0.path == last }), let b = shown.firstIndex(where: { $0.path == item.path }) {
            center.picked.formUnion(shown[min(a, b)...max(a, b)].map(\.path))
        } else if center.picked.contains(item.path) {
            center.picked.remove(item.path)
        } else {
            center.picked.insert(item.path)
        }
        lastPicked = item.path
    }

    private func allPicked(_ shown: [MediaItem]) -> Bool { !shown.isEmpty && shown.allSatisfy { center.picked.contains($0.path) } }

    // MARK: Automatic, activity

    private var automaticSection: some View {
        Card("Automatic", systemImage: "bolt.badge.clock", hoverLift: false) {
            Toggle("Back up new clips when the camera is plugged in", isOn: Binding(
                get: { autoOn },
                set: { v in autoOn = v; Task { try? await runCore { try setAutoBackupEnabled(enabled: v) } } }))
            Text("Runs once each time you connect the camera, to every destination that is switched on above. It checks there is enough space first.")
                .font(DS.meta).foregroundStyle(DS.textMuted)
            if let s = app.autoBackupStatus { StatusChip(s, state: app.autoBackupRunning ? .running : .info) }
        }
    }

    private var activitySection: some View {
        Card("Activity", systemImage: "list.bullet.rectangle", hoverLift: false) {
            Text("What you and your agents did on this page.").font(DS.meta).foregroundStyle(DS.textMuted)
            ForEach(center.activity.prefix(12)) { a in
                HStack(spacing: DS.s2) {
                    Image(systemName: a.state.icon).foregroundStyle(a.state.color).font(DS.meta)
                    Text(a.text).font(DS.meta).lineLimit(1).truncationMode(.middle)
                    Spacer()
                    Text(a.time.formatted(date: .omitted, time: .shortened)).font(DS.meta).foregroundStyle(DS.textFaint)
                }
            }
        }
    }

    // MARK: Action bar

    @ViewBuilder private var actionBar: some View {
        if available && !center.running {
            let paths = center.picked.isEmpty ? nil : Array(center.picked)
            let items = media.filter { paths == nil ? !center.isSafe($0.path) : center.picked.contains($0.path) }
            let bytes = items.reduce(UInt64(0)) { $0 + $1.sizeBytes }
            let names = center.destinations.filter { center.chosen.contains($0.destination.id) }.map { $0.destination.name }
            ActionBar {
                if let m = center.planMessage ?? center.error {
                    Text(m).font(DS.meta).foregroundStyle(DS.bad).lineLimit(2).frame(maxWidth: 320)
                }
                Text(names.isEmpty ? "Pick a destination above" :
                        "\(items.count) clips · \(bytes.gigabytes) → \(names.joined(separator: ", "))")
                    .font(DS.meta).foregroundStyle(DS.textMuted).lineLimit(1).fixedSize()
                if !center.picked.isEmpty {
                    Button("Clear") { center.picked = [] }
                }
                Button {
                    startBackup(paths)
                } label: {
                    Label(center.picked.isEmpty ? "Back up all new clips" : "Back up \(center.picked.count) selected", systemImage: "externaldrive.badge.plus")
                        .fixedSize()
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut("b", modifiers: .command)
                .disabled(names.isEmpty || items.isEmpty)
            }
        }
    }

    private func openFreeUp() {
        let media = self.media
        let dests = Array(center.chosen)
        let names = center.destinations.filter { center.chosen.contains($0.destination.id) }.map { $0.destination.name }
        if let s = chosenSource {
            freeUp = FreeUpList(items: media.filter { center.isSafe($0.path) }, destinationNames: names,
                                sourceID: s.id, sourceName: s.label)
            return
        }
        Task {
            let paths = (try? await runCore(qos: .utility) { try deletableClips(clips: media, destinationIds: dests) }) ?? []
            let set = Set(paths)
            let items = media.filter { set.contains($0.path) }
            freeUp = FreeUpList(items: items, destinationNames: names)
        }
    }

    private func startBackup(_ paths: [String]?) {
        let cam = app.camera
        guard center.sourceID != nil || cam != nil else { return }
        let media = self.media
        Task {
            await center.start(camera: cam, paths: paths, media: media)
            center.picked = []
            app.loadBackups()
        }
    }

    // MARK: Helpers

    private func icon(_ k: DestinationKind) -> String {
        switch k {
        case .folder: return "externaldrive"
        case .smb: return "server.rack"
        case .s3: return "cloud"
        }
    }

    private func describe(_ k: DestinationKind) -> String {
        switch k {
        case .folder(let path): return path
        case .smb(let url, let user): return "\(url) · \(user)"
        case .s3(let endpoint, let bucket, _, let prefix, _): return "\(endpoint) · \(bucket)/\(prefix)"
        }
    }

    private func phaseText(_ p: BackupPhase) -> String {
        switch p {
        case .queued: return "Waiting"
        case .reading: return "Reading"
        case .copying: return "Copying"
        case .verifying: return "Checking copy"
        case .done: return "Safe"
        case .skipped: return "Already safe"
        case .failed: return "Failed"
        }
    }

    private func phaseState(_ p: BackupPhase) -> StatusState {
        switch p {
        case .done, .skipped: return .ok
        case .failed: return .error
        case .queued: return .neutral
        default: return .running
        }
    }

    private func rateText(_ p: DestinationProgress) -> String {
        var s = "\(p.bytesDone.megabytes) of \(p.bytesTotal.megabytes)"
        if p.bytesPerSec > 0 {
            s += String(format: " · %.0f MB/s", Double(p.bytesPerSec) / 1_000_000)
            let left = Double(p.bytesTotal - min(p.bytesDone, p.bytesTotal)) / Double(p.bytesPerSec)
            s += left < 60 ? String(format: " · %.0f s left", left) : String(format: " · %.0f min left", left / 60)
        }
        return s
    }
}

/// Small camera thumbnail, cached and rate-limited like the Library's.
struct ClipThumb: View {
    @EnvironmentObject var app: AppModel
    let item: MediaItem
    @State private var image: NSImage?

    var body: some View {
        ZStack {
            DS.sunken
            if let image { Image(nsImage: image).resizable().scaledToFill() }
            else { Image(systemName: "film").foregroundStyle(DS.textFaint) }
        }
        .task(id: item.path) {
            // SD card and folder files have absolute paths; camera paths look like "100GOPRO/x.MP4".
            if item.path.hasPrefix("/") {
                guard item.kind != .other else { return }
                let key = "file:" + item.path
                if let hit = Thumbnails.cached(key) { image = hit; return }
                let path = item.path
                image = await Thumbnails.load(key: key, limiter: Thumbnails.folderLimiter) { try clipThumbnail(path: path) }
                return
            }
            let key = "cam:" + item.path
            if let hit = Thumbnails.cached(key) { image = hit; return }
            guard let cam = app.camera else { return }
            let path = item.path
            image = await Thumbnails.load(key: key, limiter: Thumbnails.cameraLimiter) { try cam.thumbnail(path: path) }
        }
    }
}

// MARK: - Free up camera space

struct FreeUpList: Identifiable {
    let id = UUID()
    let items: [MediaItem]
    let destinationNames: [String]
    /// Set for an SD card or folder: files are moved to the Trash instead of deleted.
    var sourceID: String? = nil
    var sourceName: String? = nil
}

/// Lists the camera clips that have a checked copy on every chosen destination and deletes the ticked ones.
struct FreeUpSheet: View {
    @EnvironmentObject var app: AppModel
    @Environment(\.dismiss) private var dismiss
    let list: FreeUpList
    @State private var chosen: Set<String> = []
    @State private var confirm = false
    @State private var deleting = false
    @State private var result: String?

    private var bytes: UInt64 { list.items.filter { chosen.contains($0.path) }.reduce(0) { $0 + $1.sizeBytes } }
    private var fromSource: Bool { list.sourceID != nil }
    private var place: String { list.sourceName ?? "the card" }

    var body: some View {
        VStack(alignment: .leading, spacing: DS.s4) {
            Text(fromSource ? "Move backed-up files to the Trash" : "Free up space on the camera").font(DS.pageTitle)
            if list.items.isEmpty {
                Text("No \(fromSource ? "file" : "clip") has a checked copy on every destination you picked (\(list.destinationNames.joined(separator: ", "))) yet. Back them up first.")
                    .foregroundStyle(DS.textMuted)
            } else if fromSource {
                Text("These \(list.items.count) files from \(place) have a checked copy on \(list.destinationNames.joined(separator: ", ")). They go to the Trash on that card, not deleted for good: you can still put them back until you empty the Trash. The space frees up when you empty it.")
                    .foregroundStyle(DS.textMuted)
            } else {
                Text("These \(list.items.count) clips have a checked copy on \(list.destinationNames.joined(separator: ", ")), so deleting them from the camera's memory card is safe.")
                    .foregroundStyle(DS.textMuted)
                HStack {
                    Button(chosen.count == list.items.count ? "Select none" : "Select all") {
                        chosen = chosen.count == list.items.count ? [] : Set(list.items.map(\.path))
                    }
                    Spacer()
                    Text("\(chosen.count) clips · \(bytes.gigabytes)").font(DS.meta.monospacedDigit()).foregroundStyle(DS.textMuted)
                }
                List(list.items, id: \.path) { item in
                    Toggle(isOn: Binding(get: { chosen.contains(item.path) },
                                         set: { v in if v { chosen.insert(item.path) } else { chosen.remove(item.path) } })) {
                        HStack {
                            Text(item.name).font(DS.body.monospaced())
                            Spacer()
                            Text(item.sizeBytes.gigabytes).font(DS.meta).foregroundStyle(DS.textMuted)
                        }
                    }
                }
                .frame(minHeight: 160, maxHeight: 300)
            }
            if let result { Banner(result, state: .ok) }
            HStack {
                Spacer()
                Button(result == nil ? "Cancel" : "Done") { dismiss() }.keyboardShortcut(.cancelAction)
                if !list.items.isEmpty && result == nil {
                    Button(fromSource ? "Move \(chosen.count) to the Trash…" : "Delete \(chosen.count) from camera…", role: .destructive) { confirm = true }
                        .buttonStyle(.borderedProminent).tint(DS.bad)
                        .disabled(chosen.isEmpty || deleting || (!fromSource && app.camera == nil))
                }
            }
        }
        .padding(DS.s5)
        .frame(width: 560)
        .onAppear { chosen = Set(list.items.map(\.path)) }
        .confirmationDialog(fromSource ? "Move \(chosen.count) files (\(bytes.gigabytes)) to the Trash?" : "Delete \(chosen.count) clips (\(bytes.gigabytes)) from the camera?", isPresented: $confirm) {
            Button(fromSource ? "Move \(chosen.count) to the Trash" : "Delete \(chosen.count) clips", role: .destructive) { Task { await delete() } }
        } message: {
            Text(fromSource
                 ? "Each one has a checked copy in your backup. They go to the Trash on \(place), so you can still put them back. Kshan skips any file without a checked copy on every destination you switched on."
                 : "Each one has a checked copy in your backup. The files on the camera's memory card are deleted for good. Kshan skips any clip that has no checked copy.")
        }
    }

    private func delete() async {
        if let id = list.sourceID {
            deleting = true
            if let r = await BackupCenter.shared.trashFromSource(id, paths: Array(chosen)) {
                result = "Moved \(r.deleted.count) files to the Trash." + (r.skipped.isEmpty ? "" : " Kept \(r.skipped.count) without a checked copy.")
                    + (r.errors.isEmpty ? "" : " " + r.errors.joined(separator: "; "))
            }
            deleting = false
            return
        }
        guard let cam = app.camera else { return }
        deleting = true
        if let r = await BackupCenter.shared.deleteFromCamera(camera: cam, paths: Array(chosen)) {
            result = "Deleted \(r.deleted.count) clips from the camera." + (r.skipped.isEmpty ? "" : " Kept \(r.skipped.count) without a checked copy.")
                + (r.errors.isEmpty ? "" : " " + r.errors.joined(separator: "; "))
        }
        deleting = false
        await app.loadMedia()
        BackupCenter.shared.loadStatus(camera: app.camera)
    }
}

// MARK: - Finished popup

struct BackupSummarySheet: View {
    @EnvironmentObject var app: AppModel
    @Environment(\.dismiss) private var dismiss
    let summary: BackupSummary
    @State private var chosen: Set<String> = []
    @State private var deleting = false
    @State private var confirm = false
    @State private var result: String?

    var body: some View {
        let r = summary.report
        VStack(alignment: .leading, spacing: DS.s4) {
            HStack(spacing: DS.s3) {
                Image(systemName: r.failed == 0 && !r.cancelled ? "checkmark.seal.fill" : "exclamationmark.triangle.fill")
                    .font(.system(size: 34)).foregroundStyle(r.failed == 0 && !r.cancelled ? DS.good : DS.warn)
                VStack(alignment: .leading) {
                    Text(r.cancelled ? "Backup stopped" : (r.failed == 0 ? "Backup complete" : "Backup finished with problems"))
                        .font(DS.pageTitle)
                    Text("To " + summary.destinationNames.joined(separator: ", ")).foregroundStyle(DS.textMuted)
                }
            }
            HStack(spacing: DS.s3) {
                MetricTile(title: "Copied and checked", value: "\(r.copied)", state: .ok)
                MetricTile(title: "Already safe", value: "\(r.skipped)")
                MetricTile(title: "Failed", value: "\(r.failed)", state: r.failed > 0 ? .error : .neutral)
            }
            if r.resumedBytes > 0 || r.freedBytes > 0 {
                let size = { (n: UInt64) in ByteCountFormatter.string(fromByteCount: Int64(n), countStyle: .file) }
                let parts = (r.resumedBytes > 0 ? ["Picked up \(size(r.resumedBytes)) where it stopped"] : [])
                    + (r.freedBytes > 0 ? ["cleaned up \(size(r.freedBytes)) of leftovers"] : [])
                Text(parts.joined(separator: " · ")).font(DS.meta).foregroundStyle(DS.textMuted)
            }
            if !r.errors.isEmpty {
                ScrollView {
                    VStack(alignment: .leading) {
                        ForEach(r.errors, id: \.self) { Text($0).font(DS.meta).foregroundStyle(DS.bad).textSelection(.enabled) }
                    }
                }.frame(maxHeight: 90)
            }

            if !summary.deletable.isEmpty && result == nil {
                Divider()
                Text(fromSource ? "Move backed-up files to the Trash" : "Free up space on the camera").font(DS.sectionTitle)
                Text(fromSource
                     ? "These files now have a checked copy on every destination you picked. You can move them to the Trash on \(summary.sourceName ?? "the card"); nothing is deleted for good until you empty the Trash."
                     : "These clips now have a checked copy on every destination you picked. Deleting them from the camera's memory card is safe.")
                    .font(DS.meta).foregroundStyle(DS.textMuted)
                List(summary.deletable, id: \.self) { p in
                    Toggle(isOn: Binding(get: { chosen.contains(p) }, set: { v in if v { chosen.insert(p) } else { chosen.remove(p) } })) {
                        Text((p as NSString).lastPathComponent).font(DS.body.monospaced())
                    }
                }
                .frame(minHeight: 120, maxHeight: 220)
            }
            if let result { Banner(result, state: .ok) }

            HStack {
                Spacer()
                Button(result == nil && !summary.deletable.isEmpty ? (fromSource ? "Keep on the card" : "Keep on camera") : "Done") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                if !summary.deletable.isEmpty && result == nil {
                    Button(fromSource ? "Move \(chosen.count) to the Trash…" : "Delete \(chosen.count) from camera…", role: .destructive) { confirm = true }
                        .buttonStyle(.borderedProminent).tint(DS.bad)
                        .disabled(chosen.isEmpty || deleting || (!fromSource && app.camera == nil))
                }
            }
        }
        .padding(DS.s5)
        .frame(width: 560)
        .onAppear { chosen = Set(summary.deletable) }
        .confirmationDialog(fromSource ? "Move \(chosen.count) files to the Trash?" : "Delete \(chosen.count) clips from the camera?", isPresented: $confirm) {
            Button(fromSource ? "Move \(chosen.count) to the Trash" : "Delete \(chosen.count) clips", role: .destructive) { Task { await delete() } }
        } message: {
            Text(fromSource
                 ? "Each one has a checked copy in your backup. They go to the Trash on that card, so you can still put them back."
                 : "Each one has a checked copy in your backup. The files on the camera's memory card are deleted for good.")
        }
    }

    private var fromSource: Bool { summary.sourceID != nil }

    private func delete() async {
        if let id = summary.sourceID {
            deleting = true
            if let r = await BackupCenter.shared.trashFromSource(id, paths: Array(chosen)) {
                result = "Moved \(r.deleted.count) files to the Trash." + (r.errors.isEmpty ? "" : " " + r.errors.joined(separator: "; "))
            }
            deleting = false
            return
        }
        guard let cam = app.camera else { return }
        deleting = true
        if let r = await BackupCenter.shared.deleteFromCamera(camera: cam, paths: Array(chosen)) {
            result = "Deleted \(r.deleted.count) clips from the camera." + (r.errors.isEmpty ? "" : " " + r.errors.joined(separator: "; "))
        }
        deleting = false
        await app.loadMedia()
    }
}

struct AddDestinationSheet: View {
    let kind: BackupView.AddKind
    var onAdded: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var path = ""
    @State private var url = "smb://"
    @State private var username = ""
    @State private var password = ""
    @State private var endpoint = "https://"
    @State private var bucket = ""
    @State private var region = "us-east-1"
    @State private var prefix = "gopro/"
    @State private var accessKey = ""
    @State private var secretKey = ""
    @State private var error: String?

    var body: some View {
        Form {
            VStack(alignment: .leading, spacing: 4) {
                Text(sheetTitle).font(.title3.bold())
                Text(sheetHint).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            TextField("Name", text: $name, prompt: Text(namePrompt))
            switch kind {
            case .folder:
                HStack {
                    TextField("Folder", text: $path, prompt: Text("/Volumes/Backup/GoPro"))
                        .frame(minWidth: 260)
                    Button("Choose…") {
                        let p = NSOpenPanel(); p.canChooseDirectories = true; p.canChooseFiles = false; p.canCreateDirectories = true
                        if p.runModal() == .OK, let u = p.url { path = u.path }
                    }
                }
            case .smb:
                LabeledContent {
                    TextField("Network address", text: $url, prompt: Text("smb://nas.local/share/GoPro")).labelsHidden()
                } label: { TermLabel("Network address", term: .smbAddress) }
                TextField("User name", text: $username)
                LabeledContent {
                    SecureField("Password", text: $password).labelsHidden()
                } label: { TermLabel("Password (kept in your Keychain)", term: .keychain) }
            case .s3:
                LabeledContent {
                    TextField("Server address", text: $endpoint, prompt: Text("https://s3.us-west-004.backblazeb2.com")).labelsHidden()
                } label: { TermLabel("Server address (endpoint)", term: .endpoint) }
                LabeledContent {
                    TextField("Bucket", text: $bucket).labelsHidden()
                } label: { TermLabel("Bucket", term: .bucket) }
                LabeledContent {
                    TextField("Region", text: $region).labelsHidden()
                } label: { TermLabel("Region", term: .region) }
                LabeledContent {
                    TextField("Folder inside the bucket", text: $prefix).labelsHidden()
                } label: { TermLabel("Folder inside the bucket", term: .prefix) }
                LabeledContent {
                    TextField("Access key ID", text: $accessKey).labelsHidden()
                } label: { TermLabel("Access key ID", term: .accessKey) }
                LabeledContent {
                    SecureField("Secret key", text: $secretKey).labelsHidden()
                } label: { TermLabel("Secret key (kept in your Keychain)", term: .secretKey) }
            }
            if let error { Text(error).foregroundStyle(.red) }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                Button("Add") { add() }.buttonStyle(.borderedProminent).disabled(name.isEmpty)
            }
        }
        .formStyle(.grouped)
        .textFieldStyle(.roundedBorder)
        .frame(width: 480)
        .padding()
    }

    private var sheetTitle: String {
        switch kind {
        case .folder: return "Add a folder or drive"
        case .smb: return "Add a network drive (NAS)"
        case .s3: return "Add cloud storage (S3)"
        }
    }

    private var sheetHint: String {
        switch kind {
        case .folder: return "Pick a folder on this Mac or on an external drive. Kshan copies new clips into it."
        case .smb: return "A storage box on your home or office network. Ask whoever set it up for its address, user name and password."
        case .s3: return "Online storage such as Backblaze B2 or Amazon S3. Copy these details from your provider's website."
        }
    }

    private var namePrompt: String {
        switch kind {
        case .folder: return "e.g. Backup drive"
        case .smb: return "e.g. Home NAS"
        case .s3: return "e.g. Backblaze"
        }
    }

    private func add() {
        do {
            switch kind {
            case .folder: _ = try addFolderDestination(name: name, path: path)
            case .smb: _ = try addSmbDestination(name: name, url: url, username: username, password: password)
            case .s3: _ = try addS3Destination(name: name, endpoint: endpoint, bucket: bucket, region: region,
                                              prefix: prefix, accessKeyId: accessKey, secretKey: secretKey)
            }
            onAdded(); dismiss()
        } catch { self.error = friendlyError(error) }
    }
}

/// The backup status of clips now lives in BackupStatusStore (loaded once, off the main thread).
typealias BackupBadgeCache = BackupStatusStore

func clipHasVerifiedCopy(_ path: String) -> Bool {
    (try? hasVerifiedCopy(path: path)) ?? false
}
