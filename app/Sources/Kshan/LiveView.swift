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

/// Go Live sheet and live dashboard.
@MainActor
final class LiveModel: ObservableObject {
    @Published var selected: Set<Platform> = []
    @Published var instagramURL = ""
    @Published var instagramKey = ""
    @Published var savedKeys: [Platform: Bool] = [:]
    @Published var uploadMbps: Double?
    @Published var plan: [PlannedOutput] = []
    @Published var statuses: [OutputStatus] = []
    @Published var session: LiveSession?
    @Published var busy: String?
    @Published var error: String?
    private var poll: Timer?

    func load() {
        if let s = try? liveSettingsGet() { selected = Set(s.platforms) }
        for p in Platform.allCases where p != .instagram {
            savedKeys[p] = (try? hasSavedStreamKey(platform: p)) ?? false
        }
    }

    func toggle(_ p: Platform, _ on: Bool) {
        if on { selected.insert(p) } else { selected.remove(p) }
        if let s = try? liveSettingsGet() {
            var s2 = s
            s2.platforms = Platform.allCases.filter { selected.contains($0) }
            try? liveSettingsSet(settings: s2)
        }
        refreshPlan()
    }

    func saveKey(_ p: Platform, _ key: String) {
        do {
            try setStreamKey(platform: p, key: key, persist: true)
            savedKeys[p] = true
        } catch { self.error = friendlyError(error) }
    }

    func measure() async {
        busy = "Measuring upload speed…"
        do {
            uploadMbps = try await runCore { try measureUploadMbps() }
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
            poll = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.statuses = self?.session?.snapshot() ?? [] }
            }
        } catch { self.error = friendlyError(error) }
        busy = nil
    }

    func stop() async {
        poll?.invalidate(); poll = nil
        if let s = session { try? await runCore { try s.stop() } }
        session = nil
        statuses = []
        instagramKey = ""
    }
}

struct LiveView: View {
    @EnvironmentObject var app: AppModel
    @StateObject private var live = LiveModel()
    @State private var keyDrafts: [Platform: String] = [:]

    var body: some View {
        Form {
            if live.session == nil {
                Section("Go live on") {
                    ForEach(Platform.allCases) { p in
                        HStack(spacing: 12) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(p.label).font(.body.weight(.medium))
                                Text(p.aspect).font(.callout).foregroundStyle(.secondary)
                            }
                            Spacer()
                            if p == .instagram {
                                Text("Paste a new key each time").font(.callout).foregroundStyle(.secondary)
                            } else if live.savedKeys[p] == true {
                                Label("Stream key saved", systemImage: "key.fill").font(.callout).foregroundStyle(.green)
                            } else {
                                Text("Stream key needed").font(.callout).foregroundStyle(.orange)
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
                            .font(.callout).foregroundStyle(.secondary)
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
                            Text(String(format: "Upload speed: %.1f Mbps", mbps))
                            HelpTip(term: .uploadSpeed)
                        } else {
                            Text("Upload speed not measured yet").foregroundStyle(.secondary)
                            HelpTip(term: .uploadSpeed)
                        }
                        Spacer()
                        Button("Measure speed") { Task { await live.measure() } }.disabled(live.busy != nil)
                    }
                    HStack(spacing: 4) {
                        Text("Kshan picks the picture size and quality each site can get from your connection.")
                            .font(.callout).foregroundStyle(.secondary)
                        HelpTip(term: .bitrate)
                    }
                    ForEach(live.plan, id: \.platform) { p in
                        HStack {
                            Text(p.platform.label)
                            Spacer()
                            if let reason = p.pausedReason {
                                Text("Paused: \(reason)").foregroundStyle(.red)
                            } else {
                                Text("\(p.width)×\(p.height) · \(p.videoKbps) kbps").foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                Section {
                    HStack {
                        if let busy = live.busy { ProgressView().controlSize(.small); Text(busy) }
                        if let e = live.error { Text(e).foregroundStyle(.red).textSelection(.enabled) }
                        Spacer()
                        Button {
                            if let cam = app.camera { Task { await live.goLive(camera: cam) } }
                        } label: { Label("Go Live", systemImage: "dot.radiowaves.left.and.right") }
                        .buttonStyle(.borderedProminent).tint(.red)
                        .disabled(!canGoLive)
                    }
                    if app.camera == nil { Text("Connect the camera to go live.").foregroundStyle(.secondary) }
                }
            } else {
                Section {
                    ForEach(live.statuses, id: \.platform) { s in
                        HStack {
                            Circle().fill(color(s.state)).frame(width: 12, height: 12)
                            Text(s.platform.label).frame(width: 90, alignment: .leading)
                            Text("\(s.bitrateKbps) kbps").monospacedDigit().frame(width: 100, alignment: .leading)
                            Text(s.message).foregroundStyle(.secondary)
                            Spacer()
                        }
                    }
                    if let t = app.temperature {
                        Label(String(format: "Camera %.0f °C (latest clip)", t.maxC), systemImage: "thermometer.medium")
                            .foregroundStyle(t.hot ? .red : .primary)
                    }
                    if let s = app.status, s.systemHot {
                        Label("Camera reports it is hot", systemImage: "exclamationmark.triangle.fill").foregroundStyle(.red)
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
        }
        .formStyle(.grouped)
        .textFieldStyle(.roundedBorder)
        .onAppear { live.load() }
    }

    private var canGoLive: Bool {
        guard app.camera != nil, !live.selected.isEmpty, live.busy == nil else { return false }
        if live.selected.contains(.instagram) && (live.instagramKey.isEmpty || live.instagramURL.isEmpty) { return false }
        for p in [Platform.youtube, .x] where live.selected.contains(p) && live.savedKeys[p] != true { return false }
        return true
    }

    private func color(_ h: Health) -> Color {
        switch h { case .green: return .green; case .yellow: return .yellow; case .red: return .red }
    }
}
