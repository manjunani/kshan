import SwiftUI
import CamHubCore

extension Platform: Identifiable, CaseIterable {
    public static var allCases: [Platform] { [.youtube, .instagram, .x] }
    public var id: String { label }
    var label: String {
        switch self { case .youtube: return "YouTube"; case .instagram: return "Instagram"; case .x: return "X" }
    }
    var aspect: String { self == .instagram ? "Tall (9:16)" : "Wide (16:9)" }
}

/// Go Live settings and live dashboard. One instance for the whole app, so switching screens
/// never stops or orphans a running stream.
@MainActor
final class LiveModel: ObservableObject {
    static let shared = LiveModel()
    @Published var selected: Set<Platform> = []
    @Published var instagramURL = ""
    @Published var instagramKey = ""
    @Published var savedKeys: [Platform: Bool] = [:]
    @Published var uploadMbps: Double?
    @Published var plan: [PlannedOutput] = []
    @Published var statuses: [OutputStatus] = []
    @Published var session: LiveSession?
    @Published var startedAt: Date?
    @Published var busy: String?
    @Published var error: String?
    private var poll: Timer?
    private var loaded = false

    deinit { poll?.invalidate() }

    /// Reads settings and which stream keys are saved (Keychain reads run off the main thread).
    func load() {
        guard !loaded else { return }
        loaded = true
        Task {
            let r: (Set<Platform>, [Platform: Bool])? = try? await runCore {
                let sel = Set((try? liveSettingsGet())?.platforms ?? [])
                var keys: [Platform: Bool] = [:]
                for p in Platform.allCases where p != .instagram { keys[p] = (try? hasSavedStreamKey(platform: p)) ?? false }
                return (sel, keys)
            }
            if let (sel, keys) = r { selected = sel; savedKeys = keys }
        }
    }

    func toggle(_ p: Platform, _ on: Bool) {
        if on { selected.insert(p) } else { selected.remove(p) }
        let platforms = Platform.allCases.filter { selected.contains($0) }
        Task {
            _ = try? await runCore {
                var s = try liveSettingsGet()
                s.platforms = platforms
                try liveSettingsSet(settings: s)
            }
        }
        refreshPlan()
    }

    func saveKey(_ p: Platform, _ key: String) {
        Task {
            do {
                try await runCore { try setStreamKey(platform: p, key: key, persist: true) }
                savedKeys[p] = true
            } catch { self.error = friendlyError(error) }
        }
    }

    func measure() async {
        busy = "Measuring upload speed…"
        do {
            uploadMbps = try await runCore(qos: .utility) { try measureUploadMbps() }
            refreshPlan()
        } catch { self.error = friendlyError(error) }
        busy = nil
    }

    func refreshPlan() {
        guard let mbps = uploadMbps else { plan = []; return }
        plan = planPreview(uploadMbps: mbps, platforms: Platform.allCases.filter { selected.contains($0) })
    }

    func goLive(camera: Camera) async {
        error = nil
        if uploadMbps == nil { await measure() }
        guard let mbps = uploadMbps else { return }
        let platforms = Platform.allCases.filter { selected.contains($0) }
        let ig = selected.contains(.instagram)
        busy = "Starting live…"
        do {
            let s = try LiveSession(platforms: platforms,
                                    instagramUrl: ig ? instagramURL : nil,
                                    instagramKey: ig ? instagramKey : nil)
            try await runCore { try s.start(camera: camera, uploadMbps: mbps) }
            session = s
            startedAt = Date()
            poll?.invalidate()
            poll = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
                Task { @MainActor in
                    guard let self, let s = self.session else { return }
                    let snap = (try? await runCore { s.snapshot() }) ?? []
                    self.statuses = snap
                }
            }
        } catch { self.error = friendlyError(error) }
        busy = nil
    }

    func stop() async {
        poll?.invalidate(); poll = nil
        if let s = session { try? await runCore { try s.stop() } }
        session = nil
        startedAt = nil
        statuses = []
        instagramKey = ""
    }
}

struct LiveView: View {
    @EnvironmentObject var app: AppModel
    @ObservedObject private var live = LiveModel.shared
    @State private var keyDrafts: [Platform: String] = [:]

    var body: some View {
        VStack(spacing: 0) {
            PageHeader("Live", subtitle: live.session == nil
                       ? "Stream the camera to YouTube, Instagram and X at the same time, straight from this Mac."
                       : "You are live. Keep an eye on each stream's health below.",
                       overline: "Create", term: .streamURL) {
                if live.session != nil {
                    StatusChip("On air", state: .error, icon: "dot.radiowaves.left.and.right")
                }
            }
            Form {
                if live.session == nil { setup } else { dashboard }
            }
            .dsForm()
        }
        .pageBackground()
        .onAppear { live.load() }
    }

    @ViewBuilder private var setup: some View {
        if app.camera == nil {
            Section { Banner("Connect the camera with a USB cable to go live.", state: .info) }
        }
        Section("Go live on") {
            ForEach(Platform.allCases) { p in
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(p.label).font(.body.weight(.medium))
                        Text(p.aspect).font(.callout).foregroundStyle(DS.textMuted)
                    }
                    Spacer()
                    if p == .instagram {
                        StatusChip("Paste a new key each time", state: .neutral, icon: "key")
                    } else if live.savedKeys[p] == true {
                        StatusChip("Stream key saved", state: .ok, icon: "key.fill")
                    } else {
                        StatusChip("Stream key needed", state: .warn, icon: "key")
                    }
                    Toggle(p.label, isOn: Binding(get: { live.selected.contains(p) }, set: { live.toggle(p, $0) }))
                        .toggleStyle(.switch)
                        .labelsHidden()
                }
            }
        }
        if live.selected.contains(.instagram) {
            Section("Instagram (this session only)") {
                LabeledContent {
                    TextField("Server address", text: $live.instagramURL, prompt: Text("rtmps://… from Live Producer")).labelsHidden()
                } label: { TermLabel("Server address (stream URL)", term: .streamURL) }
                LabeledContent {
                    SecureField("Stream key", text: $live.instagramKey, prompt: Text("Paste this stream's key")).labelsHidden()
                } label: { TermLabel("Stream key", term: .streamKey) }
                Text("Copy both from Instagram Live Producer on instagram.com. Kshan keeps them only until the stream ends.")
                    .font(.callout).foregroundStyle(DS.textMuted)
            }
        }
        ForEach([Platform.youtube, .x]) { p in
            if live.selected.contains(p) && live.savedKeys[p] != true {
                Section {
                    HStack {
                        SecureField("Stream key", text: Binding(get: { keyDrafts[p] ?? "" }, set: { keyDrafts[p] = $0 }), prompt: Text("Paste the stream key"))
                        Button("Save to Keychain") { live.saveKey(p, keyDrafts[p] ?? ""); keyDrafts[p] = nil }
                            .disabled((keyDrafts[p] ?? "").isEmpty)
                        HelpTip(term: .keychain)
                    }
                } header: {
                    TermLabel("\(p.label) stream key", term: .streamKey)
                }
            }
        }
        Section("Video quality (set automatically)") {
            HStack {
                if let mbps = live.uploadMbps {
                    MetricTile(title: "Upload speed", value: String(format: "%.1f Mbps", mbps), systemImage: "arrow.up.circle", term: .uploadSpeed)
                        .frame(maxWidth: 220)
                } else {
                    Text("Upload speed not measured yet").foregroundStyle(DS.textMuted)
                    HelpTip(term: .uploadSpeed)
                }
                Spacer()
                Button("Measure speed") { Task { await live.measure() } }.disabled(live.busy != nil)
            }
            HStack(spacing: 4) {
                Text("Kshan picks the picture size and quality each site can get from your connection.")
                    .font(.callout).foregroundStyle(DS.textMuted)
                HelpTip(term: .bitrate)
            }
            ForEach(live.plan, id: \.platform) { p in
                HStack {
                    Text(p.platform.label)
                    Spacer()
                    if let reason = p.pausedReason {
                        StatusChip("Paused: \(reason)", state: .error)
                    } else {
                        Text("\(p.width)×\(p.height) · \(p.videoKbps) kbps").font(DS.body.monospacedDigit()).foregroundStyle(DS.textMuted)
                    }
                }
            }
        }
        Section {
            HStack {
                if let busy = live.busy { ProgressView().controlSize(.small); Text(busy) }
                if let e = live.error { Text(e).foregroundStyle(DS.bad).textSelection(.enabled) }
                Spacer()
                Button {
                    if let cam = app.camera { Task { await live.goLive(camera: cam) } }
                } label: { Label("Go Live", systemImage: "dot.radiowaves.left.and.right").frame(minWidth: 90) }
                .buttonStyle(.borderedProminent).tint(DS.bad).controlSize(.large)
                .disabled(!canGoLive)
            }
            if let why = blockedReason { Text(why).font(.callout).foregroundStyle(DS.textMuted) }
        }
    }

    @ViewBuilder private var dashboard: some View {
        Section {
            ForEach(live.statuses, id: \.platform) { s in
                HStack(spacing: DS.s3) {
                    StatusChip(healthText(s.state), state: healthState(s.state))
                    Text(s.platform.label).frame(width: 90, alignment: .leading)
                    Text("\(s.bitrateKbps) kbps").monospacedDigit().frame(width: 100, alignment: .leading)
                    Text(s.message).foregroundStyle(DS.textMuted)
                    Spacer()
                }
            }
            if live.statuses.isEmpty { Text("Connecting to the sites…").foregroundStyle(DS.textMuted) }
            HStack(spacing: DS.s2) {
                if let start = live.startedAt {
                    TimelineView(.periodic(from: start, by: 1)) { ctx in
                        MetricTile(title: "On air for", value: duration(ctx.date.timeIntervalSince(start)), systemImage: "timer")
                    }
                }
                if let t = app.temperature {
                    MetricTile(title: "Camera (latest clip)", value: String(format: "%.0f °C", t.maxC), systemImage: "thermometer.medium",
                               state: t.hot ? .error : .neutral)
                }
            }
            if let s = app.status, s.systemHot {
                Banner("The camera reports it is hot. Consider ending the stream to let it cool.", state: .error)
            }
        } header: {
            TermLabel("Live now", term: .bitrate)
        }
        Section {
            Button(role: .destructive) { Task { await live.stop() } } label: {
                Label("End stream", systemImage: "stop.circle")
            }
        }
    }

    private var canGoLive: Bool { blockedReason == nil && live.busy == nil }

    private var blockedReason: String? {
        if app.camera == nil { return "Connect the camera to go live." }
        if live.selected.isEmpty { return "Switch on at least one site above." }
        if live.selected.contains(.instagram) && (live.instagramKey.isEmpty || live.instagramURL.isEmpty) {
            return "Paste Instagram's server address and stream key."
        }
        for p in [Platform.youtube, .x] where live.selected.contains(p) && live.savedKeys[p] != true {
            return "Save the \(p.label) stream key first."
        }
        return nil
    }

    private func duration(_ s: TimeInterval) -> String {
        let t = Int(s); return String(format: "%d:%02d:%02d", t / 3600, (t / 60) % 60, t % 60)
    }

    private func healthState(_ h: Health) -> StatusState {
        switch h { case .green: return .ok; case .yellow: return .warn; case .red: return .error }
    }
    private func healthText(_ h: Health) -> String {
        switch h { case .green: return "Healthy"; case .yellow: return "Unsteady"; case .red: return "Problem" }
    }
}
