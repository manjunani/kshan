import SwiftUI
import AppKit
import CamHubCore

/// Backup destinations and the Back up action (R-006, R-026 to R-031).
@MainActor
final class BackupModel: ObservableObject {
    @Published var destinations: [Destination] = []
    @Published var testResults: [String: TestResult] = [:]
    @Published var report: BackupReport?
    @Published var running = false
    @Published var progressLabel = ""
    @Published var progress: Double = 0
    @Published var error: String?
    private var reporter: ProgressReporter?

    func load() {
        do { destinations = try listDestinations() } catch { self.error = friendlyError(error) }
    }

    func test(_ d: Destination) async {
        let id = d.id
        do { testResults[id] = try await runCore { try testDestination(id: id) } }
        catch { testResults[id] = TestResult(ok: false, message: friendlyError(error)) }
    }

    func toggle(_ d: Destination, _ on: Bool) {
        do { try setDestinationEnabled(id: d.id, enabled: on); load() } catch { self.error = friendlyError(error) }
    }

    func remove(_ d: Destination) {
        do { try removeDestination(id: d.id); load() } catch { self.error = friendlyError(error) }
    }

    func run(camera: Camera) async {
        running = true; error = nil; report = nil; progress = 0
        let r = ProgressReporter { label, done, total in
            Task { @MainActor [weak self] in
                self?.progressLabel = label
                self?.progress = total > 0 ? Double(done) / Double(total) : 0
            }
        }
        reporter = r
        do { report = try await runCore { try runBackup(camera: camera, sink: r) } }
        catch { self.error = friendlyError(error) }
        running = false
        reporter = nil
        BackupBadgeCache.shared.invalidate()
    }

    func cancel() { reporter?.cancel() }
}

struct BackupView: View {
    @EnvironmentObject var app: AppModel
    @StateObject private var model = BackupModel()
    @State private var adding: AddKind?

    enum AddKind: String, Identifiable { case folder, smb, s3; var id: String { rawValue } }

    var body: some View {
        Form {
            Section("Destinations") {
                if model.destinations.isEmpty {
                    Text("No backup destination yet. Add a folder, a NAS share or S3-compatible storage.")
                        .foregroundStyle(.secondary)
                }
                ForEach(model.destinations, id: \.id) { d in
                    HStack(alignment: .top) {
                        Toggle("", isOn: Binding(get: { d.enabled }, set: { model.toggle(d, $0) })).labelsHidden()
                        VStack(alignment: .leading, spacing: 2) {
                            Text(d.name).bold()
                            Text(describe(d.kind)).font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
                            if let r = model.testResults[d.id] {
                                Label(r.message, systemImage: r.ok ? "checkmark.circle.fill" : "xmark.octagon.fill")
                                    .font(.caption).foregroundStyle(r.ok ? .green : .red)
                            }
                        }
                        Spacer()
                        Button("Test") { Task { await model.test(d) } }
                        Button(role: .destructive) { model.remove(d) } label: { Image(systemName: "trash") }
                            .buttonStyle(.borderless)
                            .help("Remove this destination from Kshan (the files already there stay)")
                    }
                }
                HStack {
                    Button("Add folder or drive…") { adding = .folder }
                    Button("Add NAS (SMB)…") { adding = .smb }
                    Button("Add S3 storage…") { adding = .s3 }
                }
            }
            Section("Automatic") {
                Toggle("Back up new clips when the camera is plugged in", isOn: Binding(
                    get: { autoBackupEnabled() },
                    set: { try? setAutoBackupEnabled(enabled: $0); model.objectWillChange.send() }))
                Text("Runs once each time you connect the camera, to every enabled destination, after checking free space.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            Section("Back up") {
                HStack {
                    if model.running {
                        ProgressView(model.progressLabel, value: model.progress).frame(maxWidth: 400)
                        Button("Stop") { model.cancel() }
                    } else {
                        Button {
                            if let cam = app.camera { Task { await model.run(camera: cam) } }
                        } label: { Label("Back up new clips", systemImage: "externaldrive.badge.plus") }
                        .buttonStyle(.borderedProminent)
                        .disabled(app.camera == nil || !model.destinations.contains(where: { $0.enabled }))
                    }
                    Spacer()
                }
                if app.camera == nil { Text("Connect the camera to back up.").foregroundStyle(.secondary) }
                if let r = model.report {
                    Text("Copied \(r.copied), already backed up \(r.skipped), failed \(r.failed)\(r.cancelled ? " (stopped)" : "")")
                    ForEach(r.pendingByDestination, id: \.destinationId) { p in
                        if p.count > 0 {
                            Label("\(p.destinationName): Pending \(p.count) clips\(p.reachable ? "" : " (offline)")",
                                  systemImage: "clock.badge.exclamationmark").foregroundStyle(.orange)
                        }
                    }
                    ForEach(r.errors, id: \.self) { Text($0).font(.caption).foregroundStyle(.red).textSelection(.enabled) }
                }
                if let e = model.error { Text(e).foregroundStyle(.red).textSelection(.enabled) }
            }
        }
        .formStyle(.grouped)
        .textFieldStyle(.roundedBorder)
        .onAppear { model.load() }
        .sheet(item: $adding) { kind in
            AddDestinationSheet(kind: kind) { model.load() }
        }
    }

    private func describe(_ k: DestinationKind) -> String {
        switch k {
        case .folder(let path): return "Folder · \(path)"
        case .smb(let url, let user): return "NAS (SMB) · \(url) · \(user)"
        case .s3(let endpoint, let bucket, _, let prefix, _): return "S3 · \(endpoint) · \(bucket)/\(prefix)"
        }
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
            TextField("Name", text: $name, prompt: Text("e.g. Home NAS"))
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
                TextField("Share URL", text: $url, prompt: Text("smb://nas.local/share/GoPro"))
                TextField("Username", text: $username)
                SecureField("Password (stored in Keychain)", text: $password)
            case .s3:
                TextField("Endpoint", text: $endpoint, prompt: Text("https://s3.us-west-004.backblazeb2.com"))
                TextField("Bucket", text: $bucket)
                TextField("Region", text: $region)
                TextField("Path prefix", text: $prefix)
                TextField("Access key ID", text: $accessKey)
                SecureField("Secret key (stored in Keychain)", text: $secretKey)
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

/// Which destinations hold a verified copy of a clip (R-031). Cached per refresh.
@MainActor
final class BackupBadgeCache: ObservableObject {
    static let shared = BackupBadgeCache()
    @Published private(set) var version = 0
    private var names: [String: String] = [:]
    private var cache: [String: [String]] = [:]

    func invalidate() { cache = [:]; names = [:]; version += 1 }

    func copies(_ path: String) -> [String] {
        if let c = cache[path] { return c }
        if names.isEmpty, let ds = try? listDestinations() { names = Dictionary(uniqueKeysWithValues: ds.map { ($0.id, $0.name) }) }
        let ids = (try? clipCopies(paths: [path]))?.first?.verifiedDestinationIds ?? []
        let n = ids.map { names[$0] ?? $0 }
        cache[path] = n
        return n
    }
}

struct BackupBadges: View {
    let path: String
    @ObservedObject private var cache = BackupBadgeCache.shared

    var body: some View {
        let names = cache.copies(path)
        HStack(spacing: 4) {
            if names.isEmpty {
                Label("Not backed up", systemImage: "exclamationmark.circle").foregroundStyle(.orange)
            } else {
                ForEach(names, id: \.self) { Label($0, systemImage: "checkmark.seal.fill").foregroundStyle(.green) }
            }
        }
        .font(.callout)
        .labelStyle(.titleAndIcon)
    }
}

func clipHasVerifiedCopy(_ path: String) -> Bool {
    (try? hasVerifiedCopy(path: path)) ?? false
}
