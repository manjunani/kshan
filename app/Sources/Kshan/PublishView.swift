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

/// Runs the publish queue in the background.
@MainActor
final class PublishQueue: ObservableObject {
    static let shared = PublishQueue()
    @Published var jobs: [PublishJob] = []
    @Published var running = false
    @Published var label = ""
    @Published var error: String?
    private var reporter: ProgressReporter?
    private var timer: Timer?

    private var refreshing = false

    /// Reads the job list off the main thread; skips if a read is already running.
    func refresh() {
        guard !refreshing else { return }
        refreshing = true
        Task {
            do {
                let j = try await runCore { try listJobs() }
                if j != jobs { jobs = j }
            } catch { self.error = friendlyError(error) }
            refreshing = false
        }
    }

    func start() {
        guard !running else { return }
        running = true; error = nil
        let r = ProgressReporter { label, _, _ in Task { @MainActor [weak self] in self?.label = label } }
        reporter = r
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in Task { @MainActor in self?.refresh() } }
        Task {
            do { try await runCore(qos: .utility) { try runQueue(sink: r) } } catch { self.error = friendlyError(error) }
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

    private var pending: Bool { queue.jobs.contains { [.queued, .exporting, .uploading, .processing].contains($0.status) } }

    var body: some View {
        VStack(spacing: 0) {
            PageHeader("Publish", subtitle: "Clips waiting to go to YouTube, Instagram and X. Uploads keep going while you use other screens.",
                       overline: "Share", term: .publishQueue) {
                Button { queue.refresh() } label: { Label("Refresh", systemImage: "arrow.clockwise") }
                    .keyboardShortcut("r", modifiers: .command).help("Read the queue again (⌘R)")
                if queue.running {
                    Button("Pause") { queue.pause() }
                } else {
                    Button { queue.start() } label: { Label("Start uploads", systemImage: "arrow.up.circle.fill") }
                        .buttonStyle(.borderedProminent).disabled(!pending)
                }
            }
            VStack(alignment: .leading, spacing: DS.s3) {
                HStack(spacing: DS.s2) {
                    MetricTile(title: "Waiting or uploading", value: "\(queue.jobs.filter { [.queued, .exporting, .uploading, .processing].contains($0.status) }.count)", systemImage: "clock")
                    MetricTile(title: "Done", value: "\(queue.jobs.filter { $0.status == .done }.count)", systemImage: "checkmark.circle", state: .ok)
                    MetricTile(title: "Failed", value: "\(queue.jobs.filter { $0.status == .failed }.count)", systemImage: "xmark.octagon",
                               state: queue.jobs.contains { $0.status == .failed } ? .error : .neutral)
                }
                if queue.running { Card(hoverLift: false) { LiveProgress(label: queue.label.isEmpty ? "Uploading…" : queue.label, done: 0, total: 0) } }
                if let e = queue.error { Banner(e, state: .error) }
                Table(queue.jobs) {
                    TableColumn("Clip") { Text(URL(fileURLWithPath: $0.sourcePath).lastPathComponent).font(.body.monospaced()) }
                    TableColumn("Platform") { Text($0.platform.label) }.width(80)
                    TableColumn("Title") { Text($0.title.isEmpty ? $0.caption : $0.title).lineLimit(1) }
                    TableColumn("Status") { job in
                        HStack {
                            StatusChip(statusText(job.status), state: state(job.status))
                            if job.status == .uploading, job.totalBytes > 0 {
                                ProgressView(value: Double(job.bytesSent), total: Double(job.totalBytes)).frame(width: 70)
                            }
                        }
                    }.width(200)
                    TableColumn("") { job in
                        HStack {
                            if let u = job.url, let url = URL(string: u) { Link("Open", destination: url) }
                            if job.status == .failed { Button("Retry") { act { try retryJob(id: job.id) } } }
                            if [.queued, .failed].contains(job.status) { Button("Cancel") { act { try cancelJob(id: job.id) } } }
                        }
                        .help(job.error ?? "")
                    }.width(150)
                }
                .clipShape(RoundedRectangle(cornerRadius: DS.radiusCard))
                .overlay(RoundedRectangle(cornerRadius: DS.radiusCard).stroke(DS.border))
                .overlay {
                    if queue.jobs.isEmpty {
                        EmptyState(icon: "square.and.arrow.up", title: "Nothing queued yet",
                                   message: "Open Library, pick a clip, then choose Edit & publish. It shows up here while it uploads.")
                    }
                }
            }
            .padding(.horizontal, DS.s5).padding(.bottom, DS.s5)
        }
        .pageBackground()
        .onAppear { queue.refresh() }
    }

    private func act(_ work: @escaping @Sendable () throws -> Void) {
        Task { _ = try? await runCore(work); queue.refresh() }
    }

    private func statusText(_ s: PublishJobStatus) -> String {
        switch s {
        case .queued: return "Waiting"; case .exporting: return "Preparing video"; case .uploading: return "Uploading"
        case .processing: return "Site is processing"; case .done: return "Done"; case .failed: return "Failed"; case .cancelled: return "Cancelled"
        }
    }
    private func state(_ s: PublishJobStatus) -> StatusState {
        switch s {
        case .done: return .ok; case .failed: return .error; case .cancelled: return .neutral
        case .queued: return .info; default: return .running
        }
    }
}

extension PublishJob: Identifiable {}

/// Trim, preview and publish one clip to any mix of platforms.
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
    @State private var lastExport: String?
    @State private var hasLocal = true

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Edit & publish \(item.name)").font(DS.pageTitle)
            if !hasLocal {
                ContentUnavailableView {
                    Label("Download the clip first", systemImage: "arrow.down.circle")
                } description: {
                    Text("Editing needs the full-quality file on this Mac. Download copies it from the camera.")
                } actions: {
                    Button("Download") { Task { await download() } }.disabled(busy != nil)
                }
                if let busy { ProgressView(busy, value: progress) }
            } else {
                if let player { VideoPlayer(player: player).frame(height: 240) }
                if let info {
                    HStack {
                        Text("Start \(fmt(start))")
                        Slider(value: $start, in: 0...max(info.durationS, 0.1)) { _ in seek(start) }
                        Button("Use current position") { start = player?.currentTime().seconds ?? start }
                            .help("Sets the start to where the video is paused now")
                    }
                    HStack {
                        Text("End \(fmt(end))")
                        Slider(value: $end, in: 0...max(info.durationS, 0.1)) { _ in seek(end) }
                        Button("Use current position") { end = player?.currentTime().seconds ?? end }
                            .help("Sets the end to where the video is paused now")
                    }
                    HStack(spacing: 4) {
                        Text("Length \(fmt(max(0, end - start))) · original \(info.width)×\(info.height), \(Int(info.fps.rounded())) fps")
                        HelpTip(term: .resolution)
                    }
                    .font(.callout).foregroundStyle(.secondary)
                }
                Divider()
                HStack(alignment: .top, spacing: 24) {
                    VStack(alignment: .leading) {
                        TermLabel("Publish to", term: .aspectRatio).bold()
                        ForEach(PublishPlatform.allCases) { p in
                            Toggle(isOn: Binding(get: { selected.contains(p) }, set: { if $0 { selected.insert(p) } else { selected.remove(p) } })) {
                                HStack {
                                    Text(p.label)
                                    Text(p == .instagram ? "tall 9:16" : "wide 16:9").font(.callout).foregroundStyle(.secondary)
                                    if signedIn[p] != true { Text("not signed in").font(.caption).foregroundStyle(.orange) }
                                }
                            }
                        }
                        if selected.contains(.instagram) {
                            Text("Part of the picture to keep in the tall video").font(.callout)
                            Slider(value: $cropX, in: 0...1) { Text("Part of the picture to keep") } minimumValueLabel: { Text("Left") } maximumValueLabel: { Text("Right") }
                                .labelsHidden()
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
                            HStack(spacing: 4) {
                                Picker("YouTube privacy", selection: $privacy) {
                                    Text("Private").tag(PublishPrivacy.private)
                                    Text("Unlisted").tag(PublishPrivacy.unlisted)
                                    Text("Public").tag(PublishPrivacy.public)
                                }.frame(width: 260)
                                HelpTip(term: .youtubePrivacy)
                            }
                        }
                    }
                }
                if let busy { ProgressView(busy, value: progress) }
                if let message { Text(message).foregroundStyle(.secondary).textSelection(.enabled) }
                manualUpload
                HStack {
                    Button("Export wide (16:9)…") { Task { await export(vertical: false) } }.disabled(busy != nil || end <= start)
                    Button("Export tall (9:16)…") { Task { await export(vertical: true) } }.disabled(busy != nil || end <= start)
                    HelpTip(term: .export)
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

    /// No-setup fallback: export, then upload by hand. Prominent when a chosen platform is not signed in.
    @ViewBuilder private var manualUpload: some View {
        let chosen = PublishPlatform.allCases.filter { selected.contains($0) }
        let missing = chosen.filter { signedIn[$0] != true }
        if let file = lastExport, FileManager.default.fileExists(atPath: file) {
            ManualUploadRow(file: file, platforms: PublishPlatform.allCases, signedIn: signedIn)
                .padding(8)
                .background(RoundedRectangle(cornerRadius: 8).fill(missing.isEmpty ? Color.clear : Color.accentColor.opacity(0.08)))
        } else if !missing.isEmpty {
            Label("You are not signed in to \(missing.map(\.label).joined(separator: ", ")). That is fine: export the clip below, then use Upload manually.",
                  systemImage: "arrow.up.doc")
                .font(.callout)
                .padding(8)
                .background(RoundedRectangle(cornerRadius: 8).fill(Color.accentColor.opacity(0.08)))
        }
    }

    private func fmt(_ s: Double) -> String { String(format: "%d:%05.2f", Int(s) / 60, s.truncatingRemainder(dividingBy: 60)) }
    private func seek(_ s: Double) { player?.seek(to: CMTime(seconds: s, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: .zero) }

    private func load() async {
        signedIn = (try? await runCore { signedInStates() }) ?? [:]
        let file = localFile
        hasLocal = (try? await runCore { FileManager.default.fileExists(atPath: file) }) == true
        guard hasLocal else { return }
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
        do { _ = try await runCore(qos: .utility) { try cam.downloadTo(path: path, destFile: dest, sink: r) }; Paths.pruneDownloads() } catch { message = friendlyError(error) }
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
            if vertical { try await runCore(qos: .utility) { try exportVertical(input: input, output: out, startS: s, endS: e, cropX: cx, sink: r) } }
            else { try await runCore(qos: .utility) { try exportTrim(input: input, output: out, startS: s, endS: e, sink: r) } }
            message = "Exported to \(out)"
            lastExport = out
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

/// Sign-in and app credentials per platform, shown in Settings, with a setup guide per platform.
struct PublishAccountsSection: View {
    @State private var signedIn: [PublishPlatform: Bool] = [:]
    @State private var clientIds: [PublishPlatform: String] = [:]
    @State private var secrets: [PublishPlatform: String] = [:]
    @State private var status: [PublishPlatform: String] = [:]
    @State private var testResult: [PublishPlatform: (ok: Bool, text: String)] = [:]
    @State private var busy: Set<PublishPlatform> = []
    @State private var callbackURL = "http://127.0.0.1:47863/callback"

    var body: some View {
        Section {
            HStack(alignment: .firstTextBaseline, spacing: 4) {
                Text("To post straight from Kshan, each site needs a free developer app that you create once. Open a site's setup guide below for the steps. Prefer no setup? Export a clip, then use Upload manually in Edit & publish.")
                    .fixedSize(horizontal: false, vertical: true)
                HelpTip(term: .developerApp)
            }
            .font(.callout).foregroundStyle(.secondary)
            CallbackPortRow(callbackURL: $callbackURL)
        } header: {
            Text("Publishing accounts")
        } footer: {
            Text("Sign-ins and secrets are kept only in your Mac's Keychain. The full guide is in docs/accounts-setup.md.")
                .font(.caption).foregroundStyle(.secondary)
        }
        .onAppear { refresh() }
        ForEach(PublishPlatform.allCases) { p in
            Section {
                LabeledContent("Status") {
                    HStack(spacing: 8) {
                        if busy.contains(p) { ProgressView().controlSize(.small) }
                        if signedIn[p] == true {
                            Label("Signed in", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                        } else {
                            Text("Not signed in").foregroundStyle(.secondary)
                        }
                        Button("Test sign-in") { Task { await signIn(p, test: true) } }
                            .disabled(busy.contains(p))
                            .help("Runs the full sign-in in your browser and reports whether it worked.")
                        if signedIn[p] == true {
                            Button("Sign out") { try? signOut(platform: p); testResult[p] = nil; refresh() }
                        } else {
                            Button("Sign in…") { Task { await signIn(p, test: false) } }.disabled(busy.contains(p))
                        }
                    }
                }
                LabeledContent {
                    HStack(spacing: 8) {
                        TextField("Client ID", text: Binding(get: { clientIds[p] ?? "" }, set: { clientIds[p] = $0 }),
                                  prompt: Text("From the site's developer page"))
                            .labelsHidden()
                            .frame(maxWidth: 360)
                        Button("Save") {}.hidden().accessibilityHidden(true) // keeps both fields the same width
                    }
                } label: { TermLabel("Client ID", term: .clientID) }
                LabeledContent {
                    HStack(spacing: 8) {
                        SecureField("Client secret", text: Binding(get: { secrets[p] ?? "" }, set: { secrets[p] = $0 }),
                                    prompt: Text("Only if the platform gives one"))
                            .labelsHidden()
                            .frame(maxWidth: 360)
                        Button("Save") {
                            do {
                                let s = secrets[p] ?? ""
                                try setClientConfig(platform: p, clientId: clientIds[p] ?? "", clientSecret: s.isEmpty ? nil : s)
                                secrets[p] = ""; status[p] = "Saved. The secret is in your Keychain."
                            } catch { status[p] = friendlyError(error) }
                        }
                        .disabled((clientIds[p] ?? "").isEmpty)
                    }
                } label: { TermLabel("Client secret", term: .clientSecret) }
                if let r = testResult[p] {
                    Label(r.text, systemImage: r.ok ? "checkmark.circle.fill" : "xmark.octagon.fill")
                        .foregroundStyle(r.ok ? .green : .red)
                        .font(.callout).textSelection(.enabled)
                } else if let s = status[p] {
                    Text(s).font(.callout).foregroundStyle(.secondary)
                }
                DisclosureGroup("Setup guide") {
                    PlatformSetupGuide(platform: p, callbackURL: callbackURL)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            } header: {
                Text(p.label)
            }
        }
    }

    private func refresh() {
        Task { signedIn = (try? await runCore { signedInStates() }) ?? signedIn }
    }

    /// Sign-in; with `test`, the outcome is shown as a clear pass or fail line.
    private func signIn(_ p: PublishPlatform, test: Bool) async {
        busy.insert(p); testResult[p] = nil
        defer { busy.remove(p); refresh() }
        do {
            let s = try await runCore { try beginSignIn(platform: p) }
            if let url = URL(string: s.authUrl) { NSWorkspace.shared.open(url) }
            status[p] = "Finish signing in in your browser…"
            try await runCore { try completeSignIn(platform: p) }
            status[p] = "Signed in."
            if test { testResult[p] = (true, "Sign-in works. Kshan is connected and saved the sign-in in your Keychain.") }
        } catch {
            let msg = friendlyError(error)
            if test {
                testResult[p] = (false, "Sign-in failed: \(msg). Check the setup guide. For X and Instagram, the sign-in return address must match exactly.")
            } else {
                status[p] = msg
            }
        }
    }
}

/// Which platforms are signed in (Keychain reads; call off the main thread).
func signedInStates() -> [PublishPlatform: Bool] {
    var out: [PublishPlatform: Bool] = [:]
    for p in PublishPlatform.allCases { out[p] = (try? isSignedIn(platform: p)) ?? false }
    return out
}
