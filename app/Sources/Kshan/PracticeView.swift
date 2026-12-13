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

    func load() {
        ladder = try? ladderStatus()
        takes = (try? listTakes())?.reversed() ?? []
        comparison = try? compareTakes()
        if selected == nil { selected = takes.first }
    }

    func analyze(url: URL) async {
        busy = true
        do {
            let r = try await CoachEngine.analyze(url: url) { msg in Task { @MainActor in self.status = msg } }
            let stats = analyzeSpeech(words: r.words, totalDurationS: r.durationS, eyeContactRatio: r.eyeContact)
            let takeId = try saveTake(sourcePath: url.path, durationS: r.durationS, transcript: r.transcript, stats: stats)
            let before = ladder?.level
            ladder = try? ladderRecordTake(takeId: takeId, stats: stats)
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
            _ = try await runCore { try cam.downloadTo(path: path, destFile: destPath, sink: ProgressReporter { _, _, _ in }) }
            await analyze(url: dest)
        } catch { status = report("practice stop", error); recording = false }
    }
}

struct PracticeView: View {
    @EnvironmentObject var app: AppModel
    @StateObject private var model = PracticeModel()

    var body: some View {
        HSplitView {
            VStack(alignment: .leading, spacing: 10) {
                Text("Practice").font(.title2.bold())
                Text("Record a short take (one try) talking to the camera. Kshan listens and watches on this Mac only, then shows how you did.")
                    .foregroundStyle(.secondary)
                if let l = model.ladder {
                    GroupBox {
                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text("Level \(l.level) of 6").font(.headline)
                                Spacer()
                                Text("\(l.passedAtLevel)/3 passed").foregroundStyle(.secondary).monospacedDigit()
                            }
                            Text(l.title).font(.title3.bold())
                            Text(l.nextUnlockHint).font(.callout).foregroundStyle(.secondary)
                            HStack(spacing: 4) {
                                Button { model.rehearsing = true } label: {
                                    Label("Rehearse with Live director (\(Int(l.targetS)) s)", systemImage: "person.wave.2.fill")
                                }
                                .buttonStyle(.borderedProminent).disabled(model.busy || model.recording)
                                HelpTip(term: .liveDirector)
                            }
                        }.frame(maxWidth: .infinity, alignment: .leading)
                    } label: {
                        HStack(spacing: 4) { Label("Confidence ladder", systemImage: "stairs"); HelpTip(term: .confidenceLadder) }
                    }
                }
                HStack {
                    if model.recording {
                        Button { if let c = app.camera { Task { await model.stopRecording(c, app: app) } } } label: {
                            Label("Stop and analyse", systemImage: "stop.circle.fill")
                        }.buttonStyle(.borderedProminent).tint(.red)
                        if let s = model.recordStart {
                            TimelineView(.periodic(from: s, by: 1)) { ctx in
                                Text(String(format: "%.0f s", ctx.date.timeIntervalSince(s))).monospacedDigit()
                            }
                        }
                    } else {
                        Button { if let c = app.camera { Task { await model.startRecording(c) } } } label: {
                            Label("Record a take", systemImage: "record.circle")
                        }.buttonStyle(.borderedProminent).tint(.red).disabled(app.camera == nil || model.busy)
                    }
                    Button("Analyse a clip…") {
                        let p = NSOpenPanel(); p.allowedContentTypes = [.movie, .mpeg4Movie]; p.directoryURL = Paths.downloads
                        if p.runModal() == .OK, let u = p.url { Task { await model.analyze(url: u) } }
                    }.disabled(model.busy || model.recording)
                }
                if model.busy { ProgressView().controlSize(.small) }
                if let s = model.status { Text(s).foregroundStyle(.secondary).textSelection(.enabled) }
                if let c = model.comparison, model.takes.count >= 2 {
                    GroupBox("Since your first take") {
                        VStack(alignment: .leading, spacing: 4) {
                            change("Filler words per minute", c.fillersPerMinuteChange, lowerIsBetter: true)
                            change("Words per minute", c.wpmChange, lowerIsBetter: nil)
                            change("Pauses longer than 2 s", Double(c.pausesChange), lowerIsBetter: true)
                            if let e = c.eyeContactChange { change("Eye contact (percentage points)", e * 100, lowerIsBetter: false) }
                        }.frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                Text("Takes").font(.headline).padding(.top, 6)
                List(model.takes, id: \.id, selection: Binding(get: { model.selected?.id }, set: { id in model.selected = model.takes.first { $0.id == id } })) { t in
                    HStack {
                        Text(Date(timeIntervalSince1970: TimeInterval(t.createdAt)), format: .dateTime.day().month().hour().minute())
                        Spacer()
                        Text(String(format: "%.0f words/min · %.1f fillers/min", t.stats.wordsPerMinute, t.stats.fillersPerMinute))
                            .foregroundStyle(.secondary).monospacedDigit()
                    }.tag(t.id)
                }
                .overlay { if model.takes.isEmpty { ContentUnavailableView("No takes yet", systemImage: "mic", description: Text("Record your first 30-second take.")) } }
            }
            .padding()
            .frame(minWidth: 380, idealWidth: 460, maxHeight: .infinity)

            Group {
                if let t = model.selected { TakeDetail(take: t) { try? deleteTake(id: t.id); model.selected = nil; model.load() } }
                else { ContentUnavailableView("Select a take", systemImage: "waveform") }
            }
            .frame(minWidth: 340, maxWidth: .infinity, maxHeight: .infinity)
        }
        .onAppear { model.load() }
        .sheet(isPresented: $model.rehearsing) {
            RehearsalSheet(targetS: model.ladder?.targetS ?? 30) { url in Task { await model.analyze(url: url) } }
                .environmentObject(app)
        }
    }

    @ViewBuilder private func change(_ label: String, _ v: Double, lowerIsBetter: Bool?) -> some View {
        let better: Bool? = lowerIsBetter.map { $0 ? v < 0 : v > 0 }
        HStack {
            Text(label)
            Spacer()
            Text(String(format: "%+.1f", v)).monospacedDigit()
                .foregroundStyle(better == nil || v == 0 ? Color.primary : (better! ? .green : .orange))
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
                if let player { VideoPlayer(player: player).frame(height: 260) }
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
        .onAppear {
            if FileManager.default.fileExists(atPath: take.sourcePath) { player = AVPlayer(url: URL(fileURLWithPath: take.sourcePath)) }
        }
        .id(take.id)
    }

    private func stat(_ title: String, _ value: String, hint: String, term: GlossaryTerm? = nil) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 4) {
                Text(title)
                if let term { HelpTip(term: term) }
            }.foregroundStyle(.secondary)
            Text(value).font(.title2.bold().monospacedDigit())
            Text(hint).font(.callout).foregroundStyle(.secondary)
        }
        .padding(10).frame(maxWidth: .infinity, alignment: .leading)
        .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 8))
    }
}
