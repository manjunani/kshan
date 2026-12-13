import SwiftUI
import AppKit
import AVFoundation
import Vision
import CamHubCore

/// Shot-list director: Claude plans shots for a scene, clips on this Mac are
/// labelled on-device and matched to shots, and "Arrange" joins them in story order.
@MainActor
final class ShotListModel: ObservableObject {
    @Published var plans: [ShotPlan] = []
    @Published var selected: Int64?
    @Published var matches: [ShotMatch] = []
    @Published var scene = ""
    @Published var busy: String?
    @Published var progress: Double = 0
    @Published var message: String?

    var current: ShotPlan? { plans.first { $0.id == selected } }

    func load() {
        plans = (try? listPlans()) ?? []
        if selected == nil { selected = plans.first?.id }
        refreshMatches()
    }

    func refreshMatches() {
        guard let id = selected else { matches = []; return }
        matches = (try? matchShots(planId: id)) ?? []
    }

    func plan() async {
        let s = scene.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !s.isEmpty else { return }
        busy = "Planning shots with Claude…"; message = nil
        do {
            let p = try await runCore { try planShots(scene: s) }
            scene = ""
            selected = p.id
            load()
        } catch { message = report("shot plan", error) }
        busy = nil
    }

    /// Labels every clip on this Mac (downloads and verified local backups) from 3 frames each.
    func labelClips(backups: [LocalBackup]) async {
        var files: [URL] = ((try? FileManager.default.contentsOfDirectory(at: Paths.downloads, includingPropertiesForKeys: nil)) ?? [])
            .filter { ["mp4", "mov"].contains($0.pathExtension.lowercased()) }
        files += backups.map { URL(fileURLWithPath: $0.localFile) }.filter { $0.pathExtension.lowercased() == "mp4" }
        guard !files.isEmpty else { message = "No clips on this Mac yet. Download or back up clips first."; return }
        busy = "Looking at your clips on this Mac…"
        for (i, url) in files.enumerated() {
            progress = Double(i) / Double(files.count)
            let labels = await Self.labels(for: url)
            try? saveClipLabels(clipPath: url.path, labels: labels)
        }
        progress = 1
        busy = nil
        message = "Labelled \(files.count) clips."
        refreshMatches()
    }

    nonisolated static func labels(for url: URL) async -> [String] {
        let asset = AVURLAsset(url: url)
        guard let duration = try? await asset.load(.duration).seconds, duration > 0 else { return [] }
        let gen = AVAssetImageGenerator(asset: asset)
        gen.appliesPreferredTrackTransform = true
        gen.maximumSize = CGSize(width: 512, height: 512)
        var scores: [String: Float] = [:]
        for f in [0.2, 0.5, 0.8] {
            guard let (img, _) = try? await gen.image(at: CMTime(seconds: duration * f, preferredTimescale: 600)) else { continue }
            let req = VNClassifyImageRequest()
            try? VNImageRequestHandler(cgImage: img).perform([req])
            for o in (req.results ?? []) where o.confidence > 0.25 {
                scores[o.identifier, default: 0] = max(scores[o.identifier] ?? 0, o.confidence)
            }
            let faces = VNDetectFaceRectanglesRequest()
            try? VNImageRequestHandler(cgImage: img).perform([faces])
            if let n = faces.results?.count, n > 0 { scores["people", default: 0] = 1; if n == 1 { scores["person", default: 0] = 1 } }
        }
        return scores.sorted { $0.value > $1.value }.prefix(12).map { $0.key.replacingOccurrences(of: "_", with: " ") }
    }

    func arrangePlan() async {
        guard let id = selected else { return }
        let p = NSSavePanel()
        p.nameFieldStringValue = (current?.title ?? "story").replacingOccurrences(of: "/", with: "-") + ".mp4"
        guard p.runModal() == .OK, let out = p.url?.path else { return }
        busy = "Joining clips in story order…"; progress = 0
        let r = ProgressReporter { _, d, t in Task { @MainActor in self.progress = t > 0 ? Double(d) / Double(t) : 0 } }
        do {
            try await runCore { try arrange(planId: id, outputPath: out, sink: r) }
            message = "Saved \(out)"
            NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: out)])
        } catch { message = report("arrange", error) }
        busy = nil
    }
}

struct ShotListView: View {
    @EnvironmentObject var app: AppModel
    @StateObject private var model = ShotListModel()

    var body: some View {
        HSplitView {
            VStack(alignment: .leading, spacing: 10) {
                Text("Shot list").font(.title2.bold())
                Text("Describe the day or story you want to film. Claude, an AI, suggests a list of shots. Your clips are checked on this Mac only.")
                    .foregroundStyle(.secondary)
                TextField("e.g. A morning boat ride on Ooty lake with friends", text: $model.scene, axis: .vertical)
                    .textFieldStyle(.roundedBorder).lineLimit(2...4)
                HStack {
                    Button("Plan shots") { Task { await model.plan() } }
                        .buttonStyle(.borderedProminent)
                        .disabled(model.scene.isEmpty || model.busy != nil || !hasAnthropicKey())
                    if !hasAnthropicKey() {
                        Text("Add your Claude key in Settings → AI shot planning").font(.callout).foregroundStyle(.orange)
                        HelpTip(term: .apiKey)
                    }
                }
                if let b = model.busy { ProgressView(b, value: model.progress) }
                if let m = model.message { Text(m).foregroundStyle(.secondary).textSelection(.enabled) }
                Text("Plans").font(.headline).padding(.top, 6)
                List(model.plans, id: \.id, selection: Binding(get: { model.selected }, set: { model.selected = $0; model.refreshMatches() })) { p in
                    VStack(alignment: .leading) {
                        Text(p.title).bold()
                        Text(p.scene).font(.callout).foregroundStyle(.secondary).lineLimit(1)
                    }.tag(p.id)
                }
                .overlay { if model.plans.isEmpty { ContentUnavailableView("No plans yet", systemImage: "list.bullet.rectangle") } }
            }
            .padding().frame(minWidth: 360, idealWidth: 420, maxHeight: .infinity)

            Group {
                if let plan = model.current {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack {
                            Text(plan.title).font(.title2.bold())
                            Spacer()
                            Button("Check my clips") { Task { await model.labelClips(backups: app.backups) } }.disabled(model.busy != nil)
                                .help("Looks at the clips on this Mac and matches them to the planned shots")
                            Button("Arrange") { Task { await model.arrangePlan() } }
                                .buttonStyle(.borderedProminent)
                                .disabled(model.busy != nil || !model.matches.contains { $0.clipPath != nil })
                                .help("Joins the matched clips into one video, in the planned order")
                            Button(role: .destructive) { try? deletePlan(id: plan.id); model.selected = nil; model.load() } label: { Image(systemName: "trash") }
                                .help("Delete this plan").accessibilityLabel("Delete this plan")
                        }
                        let covered = model.matches.filter { $0.clipPath != nil }.count
                        Text("\(covered) of \(plan.shots.count) shots covered").foregroundStyle(covered == plan.shots.count ? .green : .orange)
                        List(plan.shots, id: \.id) { shot in
                            let m = model.matches.first { $0.shotId == shot.id }
                            HStack(alignment: .top) {
                                Image(systemName: m?.clipPath != nil ? "checkmark.circle.fill" : "circle.dashed")
                                    .foregroundStyle(m?.clipPath != nil ? .green : .orange).font(.title3)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("\(shot.id). \(shot.name)").bold()
                                    Text(shot.purpose).foregroundStyle(.secondary)
                                    Text("Tip: \(shot.hint)").font(.callout).foregroundStyle(.secondary)
                                    if let c = m?.clipPath {
                                        Text(URL(fileURLWithPath: c).lastPathComponent).font(.callout.monospaced()).foregroundStyle(.green)
                                    } else {
                                        Text("Missing — get this shot before you leave").font(.callout).foregroundStyle(.orange)
                                    }
                                }
                            }
                        }
                    }.padding()
                } else {
                    ContentUnavailableView("Plan a story", systemImage: "film.stack")
                }
            }
            .frame(minWidth: 360, maxWidth: .infinity, maxHeight: .infinity)
        }
        .onAppear { model.load() }
    }
}
