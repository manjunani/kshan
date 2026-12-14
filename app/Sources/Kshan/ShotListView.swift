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

    @Published var hasKey = false

    func load() {
        Task {
            hasKey = (try? await runCore { hasAnthropicKey() }) ?? false
            plans = (try? await runCore { try listPlans() }) ?? plans
            if selected == nil || !plans.contains(where: { $0.id == selected }) { selected = plans.first?.id }
            refreshMatches()
        }
    }

    func refreshMatches() {
        guard let id = selected else { matches = []; return }
        Task {
            let m = (try? await runCore { try matchShots(planId: id) }) ?? []
            if selected == id { matches = m }
        }
    }

    func deleteCurrent() {
        guard let id = selected else { return }
        Task { _ = try? await runCore { try deletePlan(id: id) }; selected = nil; load() }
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
        let dir = Paths.downloads
        var files: [URL] = ((try? await runCore(qos: .background) { try FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil) }) ?? [])
            .filter { ["mp4", "mov"].contains($0.pathExtension.lowercased()) }
        files += backups.map { URL(fileURLWithPath: $0.localFile) }.filter { $0.pathExtension.lowercased() == "mp4" }
        guard !files.isEmpty else { message = "No clips on this Mac yet. Download or back up clips first."; return }
        busy = "Looking at your clips on this Mac…"
        for (i, url) in files.enumerated() {
            progress = Double(i) / Double(files.count)
            let labels = await Task.detached(priority: .background) { await Self.labels(for: url) }.value
            let path = url.path
            _ = try? await runCore(qos: .background) { try saveClipLabels(clipPath: path, labels: labels) }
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
            try await runCore(qos: .utility) { try arrange(planId: id, outputPath: out, sink: r) }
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
        VStack(spacing: 0) {
            PageHeader("Shot list", subtitle: "Describe the day or story you want to film. Claude, an AI, suggests a list of shots. Your clips are checked on this Mac only.",
                       overline: "Create")
            HSplitView {
                ScrollView { left.padding(DS.s5) }
                    .frame(minWidth: 360, idealWidth: 420, maxHeight: .infinity)
                Group {
                    if let plan = model.current { planDetail(plan) }
                    else {
                        EmptyState(icon: "film.stack", title: "Plan a story",
                                   message: "Write what you want to film on the left and press Plan shots. Kshan then checks which shots your clips already cover.")
                    }
                }
                .frame(minWidth: 360, maxWidth: .infinity, maxHeight: .infinity)
                .background(DS.surface)
            }
        }
        .pageBackground()
        .onAppear { model.load() }
    }

    @ViewBuilder private var left: some View {
        VStack(alignment: .leading, spacing: DS.s3) {
            Card("New plan", systemImage: "sparkles") {
                TextField("e.g. A morning boat ride on the lake with friends", text: $model.scene, axis: .vertical)
                    .textFieldStyle(.roundedBorder).lineLimit(2...4)
                HStack {
                    Button("Plan shots") { Task { await model.plan() } }
                        .buttonStyle(.borderedProminent)
                        .keyboardShortcut(.return, modifiers: .command)
                        .disabled(model.scene.isEmpty || model.busy != nil || !model.hasKey)
                        .help("Ask Claude for a shot list (⌘Return)")
                    Spacer()
                }
                if !model.hasKey {
                    Banner("Add your Claude key in Settings → AI shot planning to plan shots.", state: .warn) { HelpTip(term: .apiKey) }
                }
            }
            if let b = model.busy { LiveProgress(label: b, done: UInt64(model.progress * 1000), total: model.progress > 0 ? 1000 : 0) }
            if let m = model.message { Banner(m, state: .info) }
            SectionTitle("Plans", systemImage: "list.bullet.rectangle")
            if model.plans.isEmpty {
                EmptyState(icon: "list.bullet.rectangle", title: "No plans yet", message: "Your shot plans appear here.").frame(height: 200)
            } else {
                VStack(spacing: 2) {
                    ForEach(model.plans, id: \.id) { p in
                        Button { model.selected = p.id; model.refreshMatches() } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(p.title).font(DS.cardTitle)
                                Text(p.scene).font(DS.meta).foregroundStyle(DS.textMuted).lineLimit(1)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, DS.s2).padding(.vertical, 6)
                            .background(model.selected == p.id ? DS.accentSoft : .clear, in: RoundedRectangle(cornerRadius: DS.radiusInput))
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
    }

    private func planDetail(_ plan: ShotPlan) -> some View {
        let covered = model.matches.filter { $0.clipPath != nil }.count
        return VStack(alignment: .leading, spacing: DS.s3) {
            HStack {
                Text(plan.title).font(DS.pageTitle)
                Spacer()
                Button("Check my clips") { Task { await model.labelClips(backups: app.backups) } }.disabled(model.busy != nil)
                    .help("Looks at the clips on this Mac and matches them to the planned shots")
                Button("Arrange") { Task { await model.arrangePlan() } }
                    .buttonStyle(.borderedProminent)
                    .disabled(model.busy != nil || !model.matches.contains { $0.clipPath != nil })
                    .help("Joins the matched clips into one video, in the planned order")
                Button(role: .destructive) { model.deleteCurrent() } label: { Image(systemName: "trash") }
                    .help("Delete this plan").accessibilityLabel("Delete this plan")
            }
            HStack(spacing: DS.s2) {
                StatusChip("\(covered) of \(plan.shots.count) shots covered", state: covered == plan.shots.count ? .ok : .warn)
                ProgressView(value: Double(covered), total: Double(max(plan.shots.count, 1))).tint(covered == plan.shots.count ? DS.good : DS.accent)
                    .frame(maxWidth: 200)
            }
            ScrollView {
                VStack(spacing: DS.s2) {
                    ForEach(plan.shots, id: \.id) { shot in
                        let m = model.matches.first { $0.shotId == shot.id }
                        Card(padding: DS.s3) {
                            HStack(alignment: .top, spacing: DS.s3) {
                                Image(systemName: m?.clipPath != nil ? "checkmark.circle.fill" : "circle.dashed")
                                    .foregroundStyle(m?.clipPath != nil ? DS.good : DS.warn).font(.title3)
                                VStack(alignment: .leading, spacing: 3) {
                                    Text("\(shot.id). \(shot.name)").font(DS.cardTitle)
                                    Text(shot.purpose).foregroundStyle(DS.textMuted)
                                    Text("Tip: \(shot.hint)").font(DS.meta).foregroundStyle(DS.textMuted)
                                    if let c = m?.clipPath {
                                        StatusChip(URL(fileURLWithPath: c).lastPathComponent, state: .ok, icon: "film")
                                    } else {
                                        StatusChip("Missing — get this shot before you leave", state: .warn)
                                    }
                                }
                                Spacer(minLength: 0)
                            }
                        }
                    }
                }
            }
        }
        .padding(DS.s5)
    }
}
