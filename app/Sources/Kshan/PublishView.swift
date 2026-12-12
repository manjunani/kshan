import SwiftUI
import AppKit
import AVKit
import CamHubCore

extension PublishPlatform: Identifiable, CaseIterable {
    public static var allCases: [PublishPlatform] { [.youTube, .instagram, .x] }
    public var id: String { label }
    var label: String {
        switch self { case .youTube: return "YouTube"; case .instagram: return "Instagram"; case .x: return "X" }
    }
    var defaultAspect: PublishAspect { self == .instagram ? .vertical : .landscape }
}

/// Runs the publish queue in the background (R-016, R-017).
@MainActor
final class PublishQueue: ObservableObject {
    static let shared = PublishQueue()
    @Published var jobs: [PublishJob] = []
    @Published var running = false
    @Published var label = ""
    @Published var error: String?
    private var reporter: ProgressReporter?
    private var timer: Timer?

    func refresh() {
        do { jobs = try listJobs() } catch { self.error = friendlyError(error) }
    }

    func start() {
        guard !running else { return }
        running = true; error = nil
        let r = ProgressReporter { label, _, _ in Task { @MainActor [weak self] in self?.label = label } }
        reporter = r
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in Task { @MainActor in self?.refresh() } }
        Task {
            do { try await runCore { try runQueue(sink: r) } } catch { self.error = friendlyError(error) }
            running = false
            timer?.invalidate(); timer = nil
            reporter = nil
            refresh()
        }
    }

    func pause() { reporter?.cancel() }
}

struct PublishView: View {
    @ObservedObject private var queue = PublishQueue.shared

    var body: some View {
        VStack(alignment: .leading) {
            HStack {
                Text("Publish queue").font(.title2)
                Spacer()
                if queue.running {
                    ProgressView().controlSize(.small)
                    Text(queue.label).foregroundStyle(.secondary)
                    Button("Pause") { queue.pause() }
                } else {
                    Button("Run queue") { queue.start() }
                        .disabled(!queue.jobs.contains { [.queued, .exporting, .uploading, .processing].contains($0.status) })
                }
            }
            if let e = queue.error { Text(e).foregroundStyle(.red).textSelection(.enabled) }
            Table(queue.jobs) {
                TableColumn("Clip") { Text(URL(fileURLWithPath: $0.sourcePath).lastPathComponent).font(.body.monospaced()) }
                TableColumn("Platform") { Text($0.platform.label) }.width(80)
                TableColumn("Title") { Text($0.title.isEmpty ? $0.caption : $0.title).lineLimit(1) }
                TableColumn("Status") { job in
                    HStack {
                        Text(statusText(job.status)).foregroundStyle(color(job.status))
                        if job.status == .uploading, job.totalBytes > 0 {
                            ProgressView(value: Double(job.bytesSent), total: Double(job.totalBytes)).frame(width: 80)
                        }
                    }
                }.width(170)
                TableColumn("") { job in
                    HStack {
                        if let u = job.url, let url = URL(string: u) { Link("Open", destination: url) }
                        if job.status == .failed { Button("Retry") { try? retryJob(id: job.id); queue.refresh() } }
                        if [.queued, .failed].contains(job.status) { Button("Cancel") { try? cancelJob(id: job.id); queue.refresh() } }
                    }
                    .help(job.error ?? "")
                }.width(150)
            }
            .overlay {
                if queue.jobs.isEmpty {
                    ContentUnavailableView("Nothing queued yet", systemImage: "square.and.arrow.up",
                        description: Text("Pick a clip in Library, then choose Edit & publish."))
                }
            }
            Text("Published clips come from Library → select a clip → Edit & publish.")
                .font(.callout).foregroundStyle(.secondary)
        }
        .padding()
        .onAppear { queue.refresh() }
    }

    private func statusText(_ s: PublishJobStatus) -> String {
        switch s {
        case .queued: return "Queued"; case .exporting: return "Exporting"; case .uploading: return "Uploading"
        case .processing: return "Processing"; case .done: return "Done"; case .failed: return "Failed"; case .cancelled: return "Cancelled"
        }
    }
    private func color(_ s: PublishJobStatus) -> Color {
        switch s { case .done: return .green; case .failed: return .red; case .cancelled: return .secondary; default: return .primary }
    }
}

extension PublishJob: Identifiable {}

/// Trim, preview and publish one clip to any mix of platforms (R-010, R-011, R-016).
struct EditPublishSheet: View {
    @EnvironmentObject var app: AppModel
    let item: MediaItem
    let localFile: String
    @Environment(\.dismiss) private var dismiss

    @State private var info: ProbeInfo?
    @State private var player: AVPlayer?
    @State private var start: Double = 0
    @State private var end: Double = 0
    @State private var cropX: Double = 0.5
    @State private var selected: Set<PublishPlatform> = [.youTube]
    @State private var title = ""
    @State private var captions: [PublishPlatform: String] = [:]
    @State private var privacy: PublishPrivacy = .unlisted
    @State private var busy: String?
    @State private var progress: Double = 0
    @State private var message: String?
    @State private var signedIn: [PublishPlatform: Bool] = [:]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Edit & publish \(item.name)").font(.title2)
            if !FileManager.default.fileExists(atPath: localFile) {
                ContentUnavailableView {
                    Label("Download the clip first", systemImage: "arrow.down.circle")
                } description: {
                    Text("Editing works on the full-quality file on this Mac.")
                } actions: {
                    Button("Download") { Task { await download() } }.disabled(busy != nil)
                }
                if let busy { ProgressView(busy, value: progress) }
            } else {
                if let player { VideoPlayer(player: player).frame(height: 240) }
                if let info {
                    HStack {
                        Text("In \(fmt(start))")
                        Slider(value: $start, in: 0...max(info.durationS, 0.1)) { _ in seek(start) }
                        Button("Set to playhead") { start = player?.currentTime().seconds ?? start }
                    }
                    HStack {
                        Text("Out \(fmt(end))")
                        Slider(value: $end, in: 0...max(info.durationS, 0.1)) { _ in seek(end) }
                        Button("Set to playhead") { end = player?.currentTime().seconds ?? end }
                    }
                    Text("Clip length \(fmt(max(0, end - start))) · source \(info.width)×\(info.height) \(Int(info.fps.rounded())) fps")
                        .font(.callout).foregroundStyle(.secondary)
                }
                Divider()
                HStack(alignment: .top, spacing: 24) {
                    VStack(alignment: .leading) {
                        Text("Publish to").bold()
                        ForEach(PublishPlatform.allCases) { p in
                            Toggle(isOn: Binding(get: { selected.contains(p) }, set: { if $0 { selected.insert(p) } else { selected.remove(p) } })) {
                                HStack {
                                    Text(p.label)
                                    Text(p == .instagram ? "9:16" : "16:9").font(.callout).foregroundStyle(.secondary)
                                    if signedIn[p] != true { Text("not signed in").font(.caption).foregroundStyle(.orange) }
                                }
                            }
                        }
                        if selected.contains(.instagram) {
                            Text("Vertical crop position").font(.callout)
                            Slider(value: $cropX, in: 0...1) { Text("") } minimumValueLabel: { Text("L") } maximumValueLabel: { Text("R") }
                                .frame(width: 180)
                        }
                    }
                    VStack(alignment: .leading) {
                        TextField("Title (YouTube)", text: $title)
                        ForEach(PublishPlatform.allCases.filter { selected.contains($0) }) { p in
                            TextField("\(p.label) caption", text: Binding(get: { captions[p] ?? "" }, set: { captions[p] = $0 }), axis: .vertical)
                                .lineLimit(2...4)
                        }
                        if selected.contains(.youTube) {
                            Picker("YouTube privacy", selection: $privacy) {
                                Text("Private").tag(PublishPrivacy.private)
                                Text("Unlisted").tag(PublishPrivacy.unlisted)
                                Text("Public").tag(PublishPrivacy.public)
                            }.frame(width: 260)
                        }
                    }
                }
                if let busy { ProgressView(busy, value: progress) }
                if let message { Text(message).foregroundStyle(.secondary).textSelection(.enabled) }
                HStack {
                    Button("Export trimmed (16:9)") { Task { await export(vertical: false) } }.disabled(busy != nil || end <= start)
                    Button("Export vertical (9:16)") { Task { await export(vertical: true) } }.disabled(busy != nil || end <= start)
                    Spacer()
                    Button("Close") { dismiss() }
                    Button("Publish") { publish() }
                        .buttonStyle(.borderedProminent)
                        .disabled(selected.isEmpty || end <= start || busy != nil)
                }
            }
        }
        .padding()
        .frame(width: 760)
        .task { await load() }
        .onDisappear { player?.pause() }
    }

    private func fmt(_ s: Double) -> String { String(format: "%d:%05.2f", Int(s) / 60, s.truncatingRemainder(dividingBy: 60)) }
    private func seek(_ s: Double) { player?.seek(to: CMTime(seconds: s, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: .zero) }

    private func load() async {
        for p in PublishPlatform.allCases { signedIn[p] = (try? isSignedIn(platform: p)) ?? false }
        guard FileManager.default.fileExists(atPath: localFile) else { return }
        let path = localFile
        if let i = try? await runCore({ try probe(path: path) }) {
            info = i; end = i.durationS
        }
        player = AVPlayer(url: URL(fileURLWithPath: localFile))
    }

    private func download() async {
        guard let cam = app.camera else { message = "Connect the camera to download."; return }
        busy = "Downloading…"
        let r = ProgressReporter { _, d, t in Task { @MainActor in progress = t > 0 ? Double(d) / Double(t) : 0 } }
        let path = item.path, dest = localFile
        do { _ = try await runCore { try cam.downloadTo(path: path, destFile: dest, sink: r) } } catch { message = friendlyError(error) }
        busy = nil
        await load()
    }

    private func export(vertical: Bool) async {
        let p = NSSavePanel()
        p.nameFieldStringValue = item.name.replacingOccurrences(of: ".MP4", with: vertical ? "_vertical.mp4" : "_trim.mp4")
        guard p.runModal() == .OK, let out = p.url?.path else { return }
        busy = "Exporting…"; progress = 0
        let r = ProgressReporter { _, d, t in Task { @MainActor in progress = t > 0 ? Double(d) / Double(t) : 0 } }
        let input = localFile, s = start, e = end, cx = cropX
        do {
            if vertical { try await runCore { try exportVertical(input: input, output: out, startS: s, endS: e, cropX: cx, sink: r) } }
            else { try await runCore { try exportTrim(input: input, output: out, startS: s, endS: e, sink: r) } }
            message = "Exported to \(out)"
        } catch { message = friendlyError(error) }
        busy = nil
    }

    private func publish() {
        let targets = PublishPlatform.allCases.filter { selected.contains($0) }.map { p in
            PublishTarget(platform: p, title: title.isEmpty ? item.name : title, caption: captions[p] ?? "",
                          privacy: privacy, aspect: p.defaultAspect, cropX: cropX)
        }
        let req = PublishRequest(sourcePath: localFile, trimStartS: start, trimEndS: end, targets: targets)
        do {
            let ids = try enqueuePublish(request: req)
            message = "Queued \(ids.count) jobs. Progress is in the Publish screen."
            PublishQueue.shared.refresh()
            PublishQueue.shared.start()
        } catch { message = friendlyError(error) }
    }
}

/// Sign-in and app credentials per platform, shown in Settings (R-012).
struct PublishAccountsSection: View {
    @State private var signedIn: [PublishPlatform: Bool] = [:]
    @State private var clientIds: [PublishPlatform: String] = [:]
    @State private var secrets: [PublishPlatform: String] = [:]
    @State private var status: [PublishPlatform: String] = [:]

    var body: some View {
        Section("Publishing accounts") {
            ForEach(PublishPlatform.allCases) { p in
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text(p.label).bold()
                        if signedIn[p] == true { Label("Signed in", systemImage: "checkmark.circle.fill").foregroundStyle(.green) }
                        Spacer()
                        if signedIn[p] == true {
                            Button("Sign out") { try? signOut(platform: p); refresh() }
                        } else {
                            Button("Sign in…") { Task { await signIn(p) } }
                        }
                    }
                    TextField("Client ID", text: Binding(get: { clientIds[p] ?? "" }, set: { clientIds[p] = $0 }),
                              prompt: Text("Client ID from the developer console"))
                        .textFieldStyle(.roundedBorder)
                    HStack {
                        SecureField("Client secret", text: Binding(get: { secrets[p] ?? "" }, set: { secrets[p] = $0 }),
                                    prompt: Text("Client secret, if the platform gives one"))
                            .textFieldStyle(.roundedBorder)
                        Button("Save") {
                            do {
                                let s = secrets[p] ?? ""
                                try setClientConfig(platform: p, clientId: clientIds[p] ?? "", clientSecret: s.isEmpty ? nil : s)
                                secrets[p] = ""; status[p] = "Saved. The secret is in the Keychain."
                            } catch { status[p] = friendlyError(error) }
                        }
                        .disabled((clientIds[p] ?? "").isEmpty)
                    }
                    if let s = status[p] { Text(s).font(.callout).foregroundStyle(.secondary) }
                }
            }
            Text("Tokens and secrets are kept only in the macOS Keychain. See README for creating the developer apps.")
                .font(.callout).foregroundStyle(.secondary)
        }
        .onAppear { refresh() }
    }

    private func refresh() {
        for p in PublishPlatform.allCases { signedIn[p] = (try? isSignedIn(platform: p)) ?? false }
    }

    private func signIn(_ p: PublishPlatform) async {
        do {
            let s = try beginSignIn(platform: p)
            if let url = URL(string: s.authUrl) { NSWorkspace.shared.open(url) }
            status[p] = "Finish signing in in your browser…"
            try await runCore { try completeSignIn(platform: p) }
            status[p] = "Signed in."
        } catch { status[p] = friendlyError(error) }
        refresh()
    }
}
