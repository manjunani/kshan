import SwiftUI
import AVKit
import CamHubCore

// MARK: - Long job work (built-in crew, render)

/// Built-in crew runs and renders, keyed by job id. They keep going when the user leaves the job page.
@MainActor
final class JobRunner: ObservableObject {
    static let shared = JobRunner()

    struct Run {
        var isRender: Bool
        var title: String
        var label: String
        var done: UInt64 = 0
        var total: UInt64 = 0
        var startedAt = Date()
        let reporter: ProgressReporter
    }

    struct Outcome { let text: String; let state: StatusState; var isRender = false }

    @Published var runs: [String: Run] = [:]
    @Published var outcomes: [String: Outcome] = [:]

    func isRunning(_ id: String) -> Bool { runs[id] != nil }

    private func reporter(for id: String) -> ProgressReporter {
        ProgressReporter { label, done, total in
            Task { @MainActor in
                let r = JobRunner.shared
                guard var run = r.runs[id] else { return }
                run.label = label; run.done = done; run.total = total
                r.runs[id] = run
            }
        }
    }

    /// Lets Kshan's built-in Claude fill the job's open roles.
    func runCrew(_ id: String) {
        guard runs[id] == nil else { return }
        let r = reporter(for: id)
        runs[id] = Run(isRender: false, title: "Kshan's crew is working", label: "Starting…", reporter: r)
        outcomes[id] = nil
        Task {
            do {
                let text = try await runCore(qos: .utility) { try runBuiltinCrew(id: id, sink: r) }
                outcomes[id] = Outcome(text: text, state: .ok)
            } catch {
                let msg = friendlyError(error)
                outcomes[id] = r.isCancelled() || msg.contains("stopped")
                    ? Outcome(text: "Stopped. The roles Kshan held are open again.", state: .info)
                    : Outcome(text: msg, state: .error)
            }
            runs[id] = nil
            AgentLinkModel.shared.refreshJobs()
        }
    }

    /// Renders the job's current plan. The click on Render is the approval.
    func render(_ id: String, after save: (() async -> Bool)? = nil) {
        guard runs[id] == nil else { return }
        let r = reporter(for: id)
        runs[id] = Run(isRender: true, title: "Rendering the video", label: "Rendering the video…", reporter: r)
        outcomes[id] = nil
        Task {
            if let save, !(await save()) { runs[id] = nil; return }
            do {
                let path = try await runCore(qos: .utility) { try renderJob(id: id, sink: r) }
                outcomes[id] = Outcome(text: "Saved \((path as NSString).lastPathComponent).", state: .ok, isRender: true)
            } catch {
                outcomes[id] = r.isCancelled()
                    ? Outcome(text: "Render stopped.", state: .info, isRender: true)
                    : Outcome(text: friendlyError(error), state: .error, isRender: true)
            }
            runs[id] = nil
            AgentLinkModel.shared.refreshJobs()
        }
    }

    func stop(_ id: String) { runs[id]?.reporter.cancel() }
}

// MARK: - Starting a job from the Library

/// A clip picked in the Library for an agent edit.
struct AgentClip: Identifiable, Hashable {
    let name: String
    /// A local file (folder or SD card clips, or a camera clip already on this Mac).
    var localPath: String?
    /// The clip's path on the camera, when it still has to be copied to this Mac.
    var cameraPath: String?
    var id: String { localPath ?? cameraPath ?? name }

    static func folder(_ c: ImportedClip) -> AgentClip { AgentClip(name: c.name, localPath: c.path) }

    /// A camera clip: the full-quality copy on this Mac or a backup copy when there is one.
    static func camera(_ item: MediaItem, backups: [LocalBackup]) -> AgentClip {
        let downloaded = Paths.downloads.appendingPathComponent(item.name).path
        if FileManager.default.fileExists(atPath: downloaded) { return AgentClip(name: item.name, localPath: downloaded) }
        if let b = backups.first(where: { $0.clipPath == item.path }), FileManager.default.fileExists(atPath: b.localFile) {
            return AgentClip(name: item.name, localPath: b.localFile)
        }
        return AgentClip(name: item.name, cameraPath: item.path)
    }
}

/// Plain words for the three shapes a job can have.
let jobAspects: [(key: String, label: String)] = [("16:9", "Wide 16:9"), ("9:16", "Vertical 9:16"), ("1:1", "Square 1:1")]

/// "Edit with an agent…": the picked clips, what the video should be, its shape, and who does the work.
struct AgentEditSheet: View {
    @EnvironmentObject var model: AppModel
    @ObservedObject private var link = AgentLinkModel.shared
    @Environment(\.dismiss) private var dismiss
    let clips: [AgentClip]

    @State private var prompt = ""
    @State private var aspect = "16:9"
    @State private var hasKey = false
    @State private var busy: String?
    @State private var done: UInt64 = 0
    @State private var total: UInt64 = 0
    @State private var started: Date?
    @State private var error: String?
    @State private var reporter: ProgressReporter?

    private static let examples = ["30-second highlight reel", "Vertical reel for Instagram with the best moments", "Calm 1-minute recap"]

    private var toCopy: [AgentClip] { clips.filter { $0.localPath == nil } }
    private var canStart: Bool { !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && busy == nil && !clips.isEmpty }

    var body: some View {
        VStack(alignment: .leading, spacing: DS.s3) {
            HStack {
                Text("Edit with an agent").font(DS.pageTitle)
                HelpTip(term: .videoJob)
                Spacer()
            }
            VStack(alignment: .leading, spacing: 4) {
                Text("\(clips.count) clip\(clips.count == 1 ? "" : "s")").font(DS.cardTitle)
                Text(clips.map(\.name).joined(separator: ", ")).font(DS.meta.monospaced()).foregroundStyle(DS.textMuted)
                    .lineLimit(3).truncationMode(.middle)
                if !toCopy.isEmpty {
                    Text("\(toCopy.count) clip\(toCopy.count == 1 ? " is" : "s are") copied from the camera to this Mac first, so agents can read \(toCopy.count == 1 ? "it" : "them").")
                        .font(DS.meta).foregroundStyle(DS.textMuted).lineLimit(4)
                }
            }

            VStack(alignment: .leading, spacing: 6) {
                Text("What should the video be?").font(DS.cardTitle)
                TextEditor(text: $prompt)
                    .font(DS.body)
                    .frame(height: 80)
                    .scrollContentBackground(.hidden)
                    .padding(6)
                    .background(DS.sunken, in: RoundedRectangle(cornerRadius: DS.radiusInput))
                    .overlay(RoundedRectangle(cornerRadius: DS.radiusInput).stroke(DS.border))
                    .accessibilityLabel("What should the video be?")
                HStack(spacing: 6) {
                    ForEach(Self.examples, id: \.self) { ex in
                        Button(ex) {
                            prompt = ex
                            if ex.lowercased().contains("vertical") { aspect = "9:16" }
                        }
                        .buttonStyle(.bordered).controlSize(.small)
                    }
                }
            }

            VStack(alignment: .leading, spacing: 6) {
                TermLabel("Shape", term: .aspectRatio).font(DS.cardTitle)
                Picker("Shape", selection: $aspect) {
                    ForEach(jobAspects, id: \.key) { Text($0.label).tag($0.key) }
                }
                .pickerStyle(.segmented).labelsHidden()
            }

            if let busy {
                LiveProgress(label: busy, done: done, total: total, startedAt: started, bytes: total > 1_000_000,
                             onCancel: { reporter?.cancel() })
            }
            if let error { Banner(error, state: .error) }

            Divider()
            choice(title: "Let my connected agent do it", icon: "person.2.wave.2",
                   text: link.enabled
                       ? "Kshan posts the job; an AI app connected through Agent Link picks it up and splits the work. You check the plan and render."
                       : "Kshan posts the job; an AI app connected through Agent Link picks it up. Agent Link is off: turn it on on the Agents page.",
                   prominent: !hasKey) { Task { await start(builtin: false) } }
            HStack {
                Spacer()
                Button("Open the Agents page") { dismiss(); link.openJobID = nil; link.paneRequest = .agents }.buttonStyle(.link)
            }
            if hasKey {
                choice(title: "Let Kshan do it now", icon: "sparkles",
                       text: "Kshan's built-in Claude finds the best moments, plans the cut and writes the title, using your Anthropic key. You check the plan and render.",
                       prominent: true) { Task { await start(builtin: true) } }
            }
            HStack {
                Spacer()
                Button("Cancel") { reporter?.cancel(); dismiss() }.keyboardShortcut(.cancelAction)
            }
        }
        .padding(DS.s5)
        .frame(width: 560)
        .task { hasKey = (try? await runCore { hasAnthropicKey() }) ?? false }
    }

    private func choice(title: String, icon: String, text: String, prominent: Bool, action: @escaping () -> Void) -> some View {
        HStack(alignment: .top, spacing: DS.s3) {
            Image(systemName: icon).font(.title2).foregroundStyle(DS.accent).frame(width: 28)
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(DS.cardTitle)
                Text(text).font(DS.meta).foregroundStyle(DS.textMuted).lineLimit(4)
            }
            Spacer(minLength: DS.s2)
            if prominent {
                Button("Start", action: action).buttonStyle(.borderedProminent).disabled(!canStart)
            } else {
                Button("Start", action: action).disabled(!canStart)
            }
        }
    }

    /// Copies camera clips to this Mac when needed, creates the job, then opens its page.
    private func start(builtin: Bool) async {
        error = nil
        var paths: [String] = []
        for clip in clips {
            if let p = clip.localPath { paths.append(p); continue }
            guard let cam = model.camera, let src = clip.cameraPath else {
                error = "Connect the camera to copy \(clip.name) to this Mac, or pick clips that are already on this Mac."
                return
            }
            let dest = Paths.downloads.appendingPathComponent(clip.name).path
            busy = "Copying \(clip.name) to this Mac…"; done = 0; total = 0; started = Date()
            let r = ProgressReporter { _, d, t in Task { @MainActor in done = d; total = t } }
            reporter = r
            do {
                _ = try await runCore(qos: .utility) { try cam.downloadTo(path: src, destFile: dest, sink: r) }
            } catch {
                busy = nil
                self.error = r.isCancelled() ? "Copy stopped." : friendlyError(error)
                return
            }
            paths.append(dest)
        }
        if !toCopy.isEmpty { Paths.pruneDownloads() }
        busy = "Starting the job…"; total = 0
        let text = prompt.trimmingCharacters(in: .whitespacesAndNewlines), shape = aspect, files = paths
        do {
            let job = try await runCore { try startVideoJob(prompt: text, clipPaths: files, aspect: shape) }
            busy = nil
            if builtin { JobRunner.shared.runCrew(job.id) }
            link.open(job: job.id)
            dismiss()
        } catch {
            busy = nil
            self.error = friendlyError(error)
        }
    }
}

// MARK: - The job page

/// A segment of the plan while the owner edits it.
struct EditableSegment: Identifiable, Equatable {
    let id = UUID()
    var path: String
    var name: String
    var start: Double
    var end: Double
    var duration: Double { max(0, end - start) }

    init(_ s: PlanSegment) { path = s.path; name = s.name; start = s.startS; end = s.endS }

    static func == (a: EditableSegment, b: EditableSegment) -> Bool {
        a.path == b.path && a.start == b.start && a.end == b.end
    }
}

/// One video job: the prompt, the clips, each role's work, the plan to adjust, render and play.
struct VideoJobPage: View {
    @EnvironmentObject var model: AppModel
    @ObservedObject private var link = AgentLinkModel.shared
    @ObservedObject private var runner = JobRunner.shared
    let id: String

    @State private var detail: VideoJobDetail?
    @State private var loadError: String?
    @State private var segments: [EditableSegment] = []
    @State private var aspect = "16:9"
    @State private var problems: [String] = []
    @State private var checkedOK = false
    @State private var saving = false
    @State private var hasKey = false
    @State private var confirmCancel = false
    @State private var player: AVPlayer?
    @State private var playerPath: String?
    @State private var publishing = false

    private var saved: [EditableSegment] { detail?.segments.map(EditableSegment.init) ?? [] }
    private var dirty: Bool { segments != saved || aspect != (detail?.job.aspect ?? aspect) }
    private var running: JobRunner.Run? { runner.runs[id] }
    private var canEdit: Bool { detail.map { !$0.cancelled && $0.job.publishStatus != "done" && $0.job.publishStatus != "uploading" } ?? false }
    private var hasOpenRoles: Bool { detail?.tasks.contains { $0.state == "open" || $0.state == "stale" } ?? false }

    var body: some View {
        VStack(spacing: 0) {
            PageHeader("Video job", subtitle: detail?.job.prompt ?? "Loading…", overline: "Agents", term: .videoJob) {
                Button { link.openJobID = nil } label: { Label("All agents", systemImage: "chevron.left") }
                    .keyboardShortcut(.escape, modifiers: [])
                    .help("Back to the Agents page (Esc)")
                if let d = detail {
                    StatusChip(Self.statusText(d.job.status), state: Self.statusState(d.job.status))
                    Button {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(d.job.id, forType: .string)
                    } label: { Label("Copy job ID", systemImage: "doc.on.doc") }
                    .help("Job ID \(d.job.id). Give it to your agent so it can work on this job.")
                }
                Button { Task { await load(force: true) } } label: { Label("Refresh", systemImage: "arrow.clockwise") }
                    .keyboardShortcut("r", modifiers: .command).help("Read the job again (⌘R)")
            }
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: DS.s3) {
                    if let loadError { Banner(loadError, state: .error) }
                    if let d = detail {
                        if d.cancelled { Banner("You cancelled this job. Agents can no longer work on it.", state: .neutral) }
                        overview(d)
                        crewCard(d)
                        planCard(d)
                        if d.title != nil { textCard(d) }
                        renderCard(d)
                        if canEdit {
                            HStack {
                                Spacer()
                                Button("Cancel job…", role: .destructive) { confirmCancel = true }
                                    .disabled(running != nil)
                            }
                        }
                    } else if loadError == nil {
                        ProgressView().frame(maxWidth: .infinity).padding(DS.s5)
                    }
                }
                .padding(DS.s4)
            }
        }
        .pageBackground()
        .task(id: id) {
            hasKey = (try? await runCore { hasAnthropicKey() }) ?? false
            await load(force: true)
            // Agents change the job from outside: read it again every 3 s while this page is open and the job is active.
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 3_000_000_000)
                if Task.isCancelled { break }
                if detail?.job.active == true || running != nil { await load(force: false) }
            }
        }
        .onDisappear { player?.pause() }
        .onChange(of: segments) { _, _ in if dirty { problems = []; checkedOK = false } }
        .confirmationDialog("Cancel this video job?", isPresented: $confirmCancel, titleVisibility: .visible) {
            Button("Cancel job", role: .destructive) { Task { await cancelJob() } }
            Button("Keep it", role: .cancel) {}
        } message: {
            Text("Agents stop working on it and it can no longer be rendered or uploaded. Clips and any rendered video stay on this Mac.")
        }
        .sheet(isPresented: $publishing) {
            if let path = detail?.renderedPath {
                let name = (path as NSString).lastPathComponent
                EditPublishSheet(item: MediaItem(path: path, folder: "", name: name, kind: .video, createdUnix: 0, sizeBytes: 0, lrvSize: nil),
                                 localFile: path)
            }
        }
    }

    // MARK: Sections

    private func overview(_ d: VideoJobDetail) -> some View {
        Card(hoverLift: false) {
            Text(d.job.prompt).font(DS.body).foregroundStyle(DS.text).textSelection(.enabled).lineLimit(6)
            HStack(spacing: DS.s2) {
                StatusChip(jobAspects.first { $0.key == d.job.aspect }?.label ?? d.job.aspect, state: .neutral, icon: "aspectratio")
                if let t = d.targetS { StatusChip("Target \(Self.secs(t))", state: .neutral, icon: "timer") }
                Text(d.job.createdBy == "you" ? "Started by you" : "Started by an agent")
                    .font(DS.meta).foregroundStyle(DS.textMuted)
                Text(Date(timeIntervalSince1970: TimeInterval(d.job.createdAt)), style: .relative)
                    .font(DS.meta).foregroundStyle(DS.textFaint)
            }
            if !d.clips.isEmpty {
                HStack(spacing: 6) {
                    ForEach(d.clips, id: \.path) { c in
                        Label(c.name, systemImage: c.exists ? "film" : "exclamationmark.triangle")
                            .font(DS.meta.monospaced()).lineLimit(1)
                            .foregroundStyle(c.exists ? DS.textMuted : DS.warn)
                            .padding(.horizontal, 6).padding(.vertical, 3)
                            .background(DS.sunken, in: RoundedRectangle(cornerRadius: DS.radiusChip))
                            .help(c.exists ? c.path : "\(c.path) is missing")
                    }
                }
            }
        }
    }

    private func crewCard(_ d: VideoJobDetail) -> some View {
        Card("The crew", systemImage: "person.3", hoverLift: false) {
            ForEach(d.tasks, id: \.role) { t in
                HStack(alignment: .top, spacing: DS.s2) {
                    Image(systemName: VideoJobRow.icon(t.state)).foregroundStyle(VideoJobRow.color(t.state)).frame(width: 18)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(Self.roleName(t.role)).font(DS.cardTitle)
                            StatusChip(VideoJobRow.statusText(t.state).capitalized, state: Self.taskState(t.state))
                            if let who = t.claimedBy { Text(who).font(DS.meta).foregroundStyle(DS.textMuted).lineLimit(1) }
                            Spacer(minLength: 0)
                        }
                        Text(t.summary).font(DS.meta).foregroundStyle(DS.textMuted).lineLimit(4).textSelection(.enabled)
                    }
                }
            }
            if let run = running, !run.isRender {
                LiveProgress(label: run.label, done: run.done, total: run.total, startedAt: run.startedAt,
                             onCancel: { runner.stop(id) })
            } else if let o = runner.outcomes[id], !o.isRender {
                Banner(o.text, state: o.state) { Button("Dismiss") { runner.outcomes[id] = nil }.buttonStyle(.borderless) }
            }
            if hasKey && hasOpenRoles && canEdit && running == nil && !d.clips.isEmpty {
                HStack {
                    Button { runner.runCrew(id) } label: { Label("Let Kshan do the open roles", systemImage: "sparkles") }
                    Text("Uses Kshan's built-in Claude with your Anthropic key.").font(DS.meta).foregroundStyle(DS.textMuted)
                    HelpTip(term: .builtinCrew)
                }
            } else if !link.enabled && hasOpenRoles && running == nil && !d.cancelled {
                Text("Agent Link is off, so connected agents cannot pick up this job. Turn it on on the Agents page.")
                    .font(DS.meta).foregroundStyle(DS.textMuted).lineLimit(3)
            }
            if let notes = d.reviewNotes, let passed = d.reviewPassed {
                Banner("Review: \(notes)", state: passed ? .ok : .warn)
            }
        }
    }

    @ViewBuilder private func planCard(_ d: VideoJobDetail) -> some View {
        Card("The plan", systemImage: "film.stack", term: .editPlan, hoverLift: false) {
            if segments.isEmpty && saved.isEmpty {
                Text("No plan yet. The editor makes one from the best moments; then you can trim, reorder or remove parts here.")
                    .font(DS.meta).foregroundStyle(DS.textMuted).lineLimit(3)
            } else {
                ForEach(Array(segments.enumerated()), id: \.element.id) { i, s in
                    segmentRow(i, s)
                    if i < segments.count - 1 { Divider() }
                }
                HStack(spacing: DS.s3) {
                    let total = segments.reduce(0) { $0 + $1.duration }
                    Text("Total \(Self.secs(total))").font(DS.cardTitle.monospacedDigit())
                    if let t = d.targetS {
                        let off = abs(total - t) > max(5, t * 0.25)
                        StatusChip("Target \(Self.secs(t))", state: off ? .warn : .ok, icon: "timer")
                    }
                    Spacer()
                    Picker("Shape", selection: $aspect) {
                        ForEach(jobAspects, id: \.key) { Text($0.label).tag($0.key) }
                    }
                    .labelsHidden().frame(width: 150).disabled(!canEdit)
                }
                if !problems.isEmpty {
                    Banner(problems.joined(separator: "\n"), state: .error)
                } else if checkedOK && !dirty {
                    Banner("The plan checks out.", state: .ok)
                }
                HStack {
                    Button { Task { _ = await savePlan() } } label: { Label(dirty ? "Check and save" : "Check plan", systemImage: "checkmark.circle") }
                        .disabled(!canEdit || saving || segments.isEmpty)
                        .help("Checks every part against its clip and saves your changes when they are fine")
                    if dirty {
                        Button("Undo my changes") { segments = saved; aspect = d.job.aspect; problems = []; checkedOK = false }
                    }
                    Spacer()
                    if !d.ownerEdits.isEmpty {
                        Text(d.ownerEdits.last ?? "").font(DS.meta).foregroundStyle(DS.textFaint).lineLimit(1)
                            .help(d.ownerEdits.joined(separator: "\n"))
                    }
                }
            }
        }
    }

    private func segmentRow(_ i: Int, _ s: EditableSegment) -> some View {
        HStack(spacing: DS.s2) {
            Text("\(i + 1)").font(DS.meta.monospacedDigit()).foregroundStyle(DS.textFaint).frame(width: 18)
            SegmentThumb(path: s.path, at: s.start)
            VStack(alignment: .leading, spacing: 2) {
                Text(s.name).font(DS.meta.monospaced()).lineLimit(1).truncationMode(.middle)
                Text(Self.secs(s.duration)).font(DS.meta.monospacedDigit()).foregroundStyle(DS.textMuted)
            }
            .frame(minWidth: 90, alignment: .leading)
            Spacer(minLength: DS.s2)
            timeField("Start", value: binding(i, \.start))
            timeField("End", value: binding(i, \.end))
            Button { move(i, by: -1) } label: { Image(systemName: "arrow.up") }
                .buttonStyle(.borderless).disabled(i == 0 || !canEdit).help("Move earlier").accessibilityLabel("Move part \(i + 1) earlier")
            Button { move(i, by: 1) } label: { Image(systemName: "arrow.down") }
                .buttonStyle(.borderless).disabled(i == segments.count - 1 || !canEdit).help("Move later").accessibilityLabel("Move part \(i + 1) later")
            Button { segments.remove(at: i); checkedOK = false } label: { Image(systemName: "trash") }
                .buttonStyle(.borderless).foregroundStyle(DS.bad).disabled(segments.count <= 1 || !canEdit)
                .help("Remove this part").accessibilityLabel("Remove part \(i + 1)")
        }
        .padding(.vertical, 2)
    }

    private func timeField(_ label: String, value: Binding<Double>) -> some View {
        HStack(spacing: 2) {
            Text(label).font(DS.meta).foregroundStyle(DS.textMuted)
            TextField(label, value: value, format: .number.precision(.fractionLength(0...1)))
                .textFieldStyle(.roundedBorder).frame(width: 56).multilineTextAlignment(.trailing)
                .disabled(!canEdit)
                .accessibilityLabel("\(label) in seconds")
            Stepper(label, value: value, in: 0...36_000, step: 0.5).labelsHidden().disabled(!canEdit)
            Text("s").font(DS.meta).foregroundStyle(DS.textFaint)
        }
    }

    private func binding(_ i: Int, _ key: WritableKeyPath<EditableSegment, Double>) -> Binding<Double> {
        Binding(get: { i < segments.count ? segments[i][keyPath: key] : 0 },
                set: { v in if i < segments.count { segments[i][keyPath: key] = max(0, v); checkedOK = false } })
    }

    private func move(_ i: Int, by d: Int) {
        let j = i + d
        guard segments.indices.contains(j) else { return }
        segments.swapAt(i, j); checkedOK = false
    }

    private func textCard(_ d: VideoJobDetail) -> some View {
        Card("Title and description", systemImage: "text.quote", hoverLift: false) {
            Text(d.title ?? "").font(DS.cardTitle).textSelection(.enabled).lineLimit(3)
            if let desc = d.description { Text(desc).font(DS.body).foregroundStyle(DS.textMuted).textSelection(.enabled).lineLimit(8) }
            if !d.tags.isEmpty {
                Text(d.tags.map { "#\($0)" }.joined(separator: " ")).font(DS.meta).foregroundStyle(DS.accent).lineLimit(2)
            }
        }
    }

    @ViewBuilder private func renderCard(_ d: VideoJobDetail) -> some View {
        Card("Video", systemImage: "play.rectangle", term: .export, hoverLift: false) {
            if let path = d.renderedPath, FileManager.default.fileExists(atPath: path) {
                ZStack {
                    RoundedRectangle(cornerRadius: DS.radiusCard).fill(.black)
                    if let player { VideoPlayer(player: player).clipShape(RoundedRectangle(cornerRadius: DS.radiusCard)) }
                }
                .frame(height: 260)
                .task(id: path) {
                    if playerPath != path { player = AVPlayer(url: URL(fileURLWithPath: path)); playerPath = path }
                }
                if !d.renderedIsCurrent {
                    Banner("This video is from an earlier plan. Render again to see your latest changes.", state: .warn)
                }
                HStack {
                    Text((path as NSString).lastPathComponent).font(DS.meta.monospaced()).foregroundStyle(DS.textMuted).lineLimit(1)
                    Spacer()
                    Button { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)]) } label: {
                        Label("Reveal in Finder", systemImage: "folder")
                    }
                    Button { publishing = true } label: { Label("Publish…", systemImage: "square.and.arrow.up") }
                        .disabled(d.cancelled)
                }
            } else {
                Text("Render the plan into one video file on this Mac. Your clips are never changed.")
                    .font(DS.meta).foregroundStyle(DS.textMuted).lineLimit(3)
            }
            if let run = running, run.isRender {
                LiveProgress(label: run.label, done: run.done, total: run.total, startedAt: run.startedAt,
                             onCancel: { runner.stop(id) })
            } else if let o = runner.outcomes[id], o.isRender {
                Banner(o.text, state: o.state) { Button("Dismiss") { runner.outcomes[id] = nil }.buttonStyle(.borderless) }
            }
            HStack {
                Button { render() } label: {
                    Label(d.renderedPath == nil ? "Render video" : "Render again", systemImage: "film")
                }
                .buttonStyle(.borderedProminent)
                .disabled(!canRender(d))
                .help("Makes the video from the plan. Clicking this is your approval.")
                if saved.isEmpty { Text("Waiting for a plan.").font(DS.meta).foregroundStyle(DS.textMuted) }
                else if !problems.isEmpty { Text("Fix the plan's problems first.").font(DS.meta).foregroundStyle(DS.warn) }
                Spacer()
            }
        }
    }

    private func canRender(_ d: VideoJobDetail) -> Bool {
        canEdit && running == nil && !saved.isEmpty && problems.isEmpty && !segments.isEmpty && !saving
    }

    // MARK: Actions

    private func load(force: Bool) async {
        let jobID = id
        do {
            let d = try await runCore { try getVideoJob(id: jobID) }
            loadError = nil
            let wasDirty = detail != nil && dirty
            if d != detail { detail = d }
            // Keep the owner's unsaved changes; otherwise follow what the agents do.
            if force || !wasDirty {
                let fresh = d.segments.map(EditableSegment.init)
                if fresh != segments { segments = fresh; problems = [] }
                aspect = d.job.aspect
            }
        } catch {
            loadError = friendlyError(error)
        }
    }

    /// Checks the edited plan; saves it when it passes. Returns true when the saved plan is the edited one.
    private func savePlan() async -> Bool {
        saving = true
        defer { saving = false }
        let jobID = id, shape = aspect
        let input = segments.map { PlanSegmentInput(path: $0.path, startS: $0.start, endS: $0.end) }
        do {
            let check = try await runCore(qos: .utility) { try updateJobPlan(id: jobID, segments: input, aspect: shape) }
            problems = check.problems
            checkedOK = check.ok
            if check.saved { await load(force: true) }
            return check.ok
        } catch {
            problems = [friendlyError(error)]
            checkedOK = false
            return false
        }
    }

    private func render() {
        let needsSave = dirty
        runner.render(id, after: needsSave ? { await savePlan() } : nil)
    }

    private func cancelJob() async {
        let jobID = id
        runner.stop(jobID)
        do {
            _ = try await runCore { try cancelVideoJob(id: jobID) }
            await load(force: true)
            link.refreshJobs()
        } catch { loadError = friendlyError(error) }
    }

    // MARK: Words

    static func secs(_ s: Double) -> String {
        s < 60 ? String(format: s.rounded() == s ? "%.0f s" : "%.1f s", s) : String(format: "%d min %02.0f s", Int(s) / 60, s.truncatingRemainder(dividingBy: 60))
    }

    static func roleName(_ role: String) -> String {
        switch role {
        case "scout": return "Scout · finds the best moments"
        case "editor": return "Editor · plans the cut"
        case "writer": return "Writer · title and description"
        case "reviewer": return "Reviewer · checks the result"
        default: return role.capitalized
        }
    }

    static func taskState(_ s: String) -> StatusState {
        switch s {
        case "done": return .ok
        case "claimed": return .running
        case "stale": return .warn
        default: return .neutral
        }
    }

    static func statusText(_ s: String) -> String {
        switch s {
        case "waiting": return "Waiting for an agent"
        case "working": return "Agents at work"
        case "plan ready": return "Plan ready"
        case "rendered": return "Rendered"
        case "uploading": return "Uploading"
        case "upload failed": return "Upload failed"
        case "published": return "Published"
        case "cancelled": return "Cancelled"
        default: return s.capitalized
        }
    }

    static func statusState(_ s: String) -> StatusState {
        switch s {
        case "rendered", "published", "plan ready": return .ok
        case "working", "uploading": return .running
        case "upload failed": return .error
        case "cancelled": return .neutral
        default: return .info
        }
    }
}

/// A small frame from a local clip at `at` seconds, cached with the other thumbnails.
struct SegmentThumb: View {
    let path: String
    let at: Double
    @State private var image: NSImage?

    var body: some View {
        ZStack {
            Rectangle().fill(DS.sunken)
            if let image { Image(nsImage: image).resizable().scaledToFill() }
            else { Image(systemName: "film").foregroundStyle(DS.textFaint) }
        }
        .frame(width: 72, height: 42)
        .clipShape(RoundedRectangle(cornerRadius: 6))
        .task(id: "\(path)@\(Int(at))") {
            let key = "seg:\(path)@\(Int(at))"
            if let hit = Thumbnails.cached(key) { image = hit; return }
            await Thumbnails.folderLimiter.acquire()
            let url = URL(fileURLWithPath: path), time = CMTime(seconds: at, preferredTimescale: 600)
            let gen = AVAssetImageGenerator(asset: AVURLAsset(url: url))
            gen.maximumSize = CGSize(width: 160, height: 160)
            gen.appliesPreferredTrackTransform = true
            let cg = try? await gen.image(at: time).image
            await Thumbnails.folderLimiter.release()
            guard let cg else { return }
            let img = NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
            Thumbnails.cache.setObject(img, forKey: key as NSString)
            image = img
        }
    }
}
