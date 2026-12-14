import SwiftUI
import AppKit
import AVKit
import CamHubCore

/// Camera-fear practice coach: record or pick a take, analyse it on this Mac,
/// and track progress across takes.
@MainActor
final class PracticeModel: ObservableObject {
    @Published var takes: [Take] = []
    @Published var comparison: TakeComparison?
    @Published var selected: Take?
    @Published var status: String?
    @Published var busy = false
    @Published var recording = false
    @Published var recordStart: Date?
    @Published var ladder: LadderStatus?
    @Published var rehearsing = false

    /// Reads the ladder, takes and comparison off the main thread.
    func load() {
        Task {
            let r: (LadderStatus?, [Take], TakeComparison?)? = try? await runCore {
                ((try? ladderStatus()), (try? listTakes())?.reversed() ?? [], (try? compareTakes()) ?? nil)
            }
            guard let (l, t, c) = r else { return }
            ladder = l; takes = t; comparison = c
            if selected == nil || !takes.contains(where: { $0.id == selected?.id }) { selected = takes.first }
        }
    }

    func delete(_ t: Take) {
        let id = t.id
        Task {
            _ = try? await runCore { try deleteTake(id: id) }
            if selected?.id == id { selected = nil }
            load()
        }
    }

    func analyze(url: URL) async {
        busy = true
        do {
            let r = try await CoachEngine.analyze(url: url) { msg in Task { @MainActor in self.status = msg } }
            let path = url.path
            let (stats, newLadder) = try await runCore { () throws -> (SpeechStats, LadderStatus?) in
                let stats = analyzeSpeech(words: r.words, totalDurationS: r.durationS, eyeContactRatio: r.eyeContact)
                let takeId = try saveTake(sourcePath: path, durationS: r.durationS, transcript: r.transcript, stats: stats)
                return (stats, try? ladderRecordTake(takeId: takeId, stats: stats))
            }
            _ = stats
            let before = ladder?.level
            ladder = newLadder
            if let b = before, let now = ladder?.level, now > b { status = "Level \(now) unlocked: \(ladder?.title ?? "")" }
            status = r.words.isEmpty ? "Take saved, but no speech was heard. Speak up and keep the mic uncovered." : "Take saved."
            selected = nil
            load()
        } catch { status = report("practice", error) }
        busy = false
    }

    func startRecording(_ cam: Camera) async {
        do { try await runCore { try cam.shutterStart() }; recording = true; recordStart = Date(); status = "Recording… look at the lens and talk." }
        catch { status = report("practice record", error) }
    }

    func stopRecording(_ cam: Camera, app: AppModel) async {
        do {
            try await runCore { try cam.shutterStop() }
            recording = false
            status = "Saving the take…"
            try? await Task.sleep(nanoseconds: 3_000_000_000)
            await app.loadMedia()
            guard let newest = app.media.first(where: { $0.kind == .video }) else { status = "No new clip found."; return }
            let dest = Paths.downloads.appendingPathComponent(newest.name)
            status = "Downloading \(newest.name)…"
            let path = newest.path, destPath = dest.path
            _ = try await runCore(qos: .utility) { try cam.downloadTo(path: path, destFile: destPath, sink: ProgressReporter { _, _, _ in }) }
            await analyze(url: dest)
        } catch { status = report("practice stop", error); recording = false }
    }
}

struct PracticeView: View {
    @EnvironmentObject var app: AppModel
    @StateObject private var model = PracticeModel()

    var body: some View {
        VStack(spacing: 0) {
            PageHeader("Practice", subtitle: "Record a short take talking to the camera. Kshan listens and watches on this Mac only, then shows how you did.",
                       overline: "Create") {
                Button("Analyse a clip…") { pickClip() }.disabled(model.busy || model.recording)
                    .keyboardShortcut("o", modifiers: .command)
                    .help("Analyse a video already on this Mac (⌘O)")
            }
            HSplitView {
                ScrollView { left.padding(DS.s5) }
                    .frame(minWidth: 380, idealWidth: 460, maxHeight: .infinity)
                Group {
                    if let t = model.selected { TakeDetail(take: t) { model.delete(t) } }
                    else {
                        EmptyState(icon: "waveform", title: "No take selected",
                                   message: "Record a take or pick one from the list to see your pace, filler words and eye contact.")
                    }
                }
                .frame(minWidth: 340, maxWidth: .infinity, maxHeight: .infinity)
                .background(DS.surface)
            }
        }
        .pageBackground()
        .onAppear { model.load() }
        .sheet(isPresented: $model.rehearsing) {
            RehearsalSheet(targetS: model.ladder?.targetS ?? 30) { url in Task { await model.analyze(url: url) } }
                .environmentObject(app)
        }
    }

    private func pickClip() {
        let p = NSOpenPanel(); p.allowedContentTypes = [.movie, .mpeg4Movie]; p.directoryURL = Paths.downloads
        if p.runModal() == .OK, let u = p.url { Task { await model.analyze(url: u) } }
    }

    @ViewBuilder private var left: some View {
        VStack(alignment: .leading, spacing: DS.s3) {
            if let l = model.ladder {
                Card("Confidence ladder", systemImage: "stairs", term: .confidenceLadder) {
                    HStack(alignment: .firstTextBaseline) {
                        Text("Level \(l.level) of 6").font(DS.sectionTitle)
                        Spacer()
                        StatusChip("\(l.passedAtLevel)/3 passed", state: l.passedAtLevel >= 3 ? .ok : .info)
                    }
                    ProgressView(value: min(6, max(0, Double(l.level) - 1 + Double(l.passedAtLevel) / 3)), total: 6).tint(DS.accent)
                    Text(l.title).font(DS.cardTitle)
                    Text(l.nextUnlockHint).font(DS.meta).foregroundStyle(DS.textMuted).fixedSize(horizontal: false, vertical: true)
                    HStack(spacing: 4) {
                        Button { model.rehearsing = true } label: {
                            Label("Rehearse with Live director (\(Int(l.targetS)) s)", systemImage: "person.wave.2.fill")
                        }
                        .buttonStyle(.borderedProminent).disabled(model.busy || model.recording)
                        HelpTip(term: .liveDirector)
                    }
                }
            }
            Card("Record a take", systemImage: "record.circle") {
                HStack {
                    if model.recording {
                        Button { if let c = app.camera { Task { await model.stopRecording(c, app: app) } } } label: {
                            Label("Stop and analyse", systemImage: "stop.circle.fill")
                        }.buttonStyle(.borderedProminent).tint(DS.bad)
                        if let s = model.recordStart {
                            TimelineView(.periodic(from: s, by: 1)) { ctx in
                                StatusChip(String(format: "Recording %.0f s", ctx.date.timeIntervalSince(s)), state: .error, icon: "record.circle.fill")
                            }
                        }
                    } else {
                        Button { if let c = app.camera { Task { await model.startRecording(c) } } } label: {
                            Label("Record with the GoPro", systemImage: "record.circle")
                        }.buttonStyle(.borderedProminent).tint(DS.bad).disabled(app.camera == nil || model.busy)
                    }
                    Spacer()
                }
                if app.camera == nil && !model.recording {
                    Text("Connect the GoPro to record here, or use Rehearse to record with this Mac's camera.")
                        .font(DS.meta).foregroundStyle(DS.textMuted)
                }
                if model.busy { LiveProgress(label: model.status ?? "Working…", done: 0, total: 0) }
                else if let s = model.status { Text(s).font(DS.meta).foregroundStyle(DS.textMuted).textSelection(.enabled) }
            }
            if let c = model.comparison, model.takes.count >= 2 {
                Card("Since your first take", systemImage: "chart.line.uptrend.xyaxis") {
                    change("Filler words per minute", c.fillersPerMinuteChange, lowerIsBetter: true)
                    change("Words per minute", c.wpmChange, lowerIsBetter: nil)
                    change("Pauses longer than 2 s", Double(c.pausesChange), lowerIsBetter: true)
                    if let e = c.eyeContactChange { change("Eye contact (percentage points)", e * 100, lowerIsBetter: false) }
                }
            }
            SectionTitle("Takes", systemImage: "list.bullet")
            if model.takes.isEmpty {
                EmptyState(icon: "mic", title: "No takes yet", message: "Record your first 30-second take. Look at the lens and talk about anything.")
                    .frame(height: 220)
            } else {
                VStack(spacing: 2) {
                    ForEach(model.takes, id: \.id) { t in
                        Button { model.selected = t } label: {
                            HStack {
                                Text(Date(timeIntervalSince1970: TimeInterval(t.createdAt)), format: .dateTime.day().month().hour().minute())
                                Spacer()
                                Text(String(format: "%.0f wpm · %.1f fillers/min", t.stats.wordsPerMinute, t.stats.fillersPerMinute))
                                    .font(DS.meta.monospacedDigit()).foregroundStyle(DS.textMuted)
                            }
                            .padding(.horizontal, DS.s2).padding(.vertical, 6)
                            .background(model.selected?.id == t.id ? DS.accentSoft : .clear, in: RoundedRectangle(cornerRadius: DS.radiusInput))
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
    }

    @ViewBuilder private func change(_ label: String, _ v: Double, lowerIsBetter: Bool?) -> some View {
        let better: Bool? = lowerIsBetter.map { $0 ? v < 0 : v > 0 }
        HStack {
            Text(label)
            Spacer()
            if better == nil || v == 0 {
                Text(String(format: "%+.1f", v)).monospacedDigit()
            } else {
                StatusChip(String(format: "%+.1f", v), state: better! ? .ok : .warn, icon: better! ? "arrow.up.right" : "arrow.down.right")
            }
        }
    }
}

struct TakeDetail: View {
    let take: Take
    var onDelete: () -> Void
    @State private var player: AVPlayer?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if let player { VideoPlayer(player: player).frame(height: 260).clipShape(RoundedRectangle(cornerRadius: DS.radiusCard)) }
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 150))], spacing: 10) {
                    stat("Pace", String(format: "%.0f words/min", take.stats.wordsPerMinute), hint: "130–160 feels natural", term: .wordsPerMinute)
                    stat("Filler words", String(format: "%.1f / min", take.stats.fillersPerMinute), hint: "\(take.stats.fillers) in total", term: .fillerWords)
                    stat("Long pauses", "\(take.stats.pausesOver2s)", hint: String(format: "longest %.1f s", take.stats.longestPauseS))
                    stat("Eye contact", take.stats.eyeContactRatio.map { String(format: "%.0f%%", $0 * 100) } ?? "–", hint: "time spent looking at the lens", term: .eyeContact)
                }
                if !take.stats.fillerBreakdown.isEmpty {
                    Text("Fillers: " + take.stats.fillerBreakdown.map { "\($0.word) ×\($0.count)" }.joined(separator: ", "))
                        .foregroundStyle(.secondary)
                }
                TermLabel("Transcript", term: .transcript).font(.headline)
                Text(take.transcript.isEmpty ? "No speech found." : take.transcript).textSelection(.enabled)
                HStack {
                    Button("Reveal in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: take.sourcePath)]) }
                    Spacer()
                    Button("Delete take", role: .destructive, action: onDelete)
                }
            }.padding()
        }
        .task {
            let path = take.sourcePath
            if (try? await runCore { FileManager.default.fileExists(atPath: path) }) == true {
                player = AVPlayer(url: URL(fileURLWithPath: path))
            }
        }
        .onDisappear { player?.pause() }
        .id(take.id)
    }

    private func stat(_ title: String, _ value: String, hint: String, term: GlossaryTerm? = nil) -> some View {
        MetricTile(title: title, value: value, hint: hint, term: term)
    }
}
