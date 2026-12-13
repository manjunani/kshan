import SwiftUI
import AppKit
import CamHubCore

/// Backup destinations and the Back up action.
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
                    Text("No backup destination yet. Add a folder or external drive, a network drive (NAS) or cloud storage (S3).")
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
                            .help("Checks that Kshan can reach this destination")
                        Button(role: .destructive) { model.remove(d) } label: { Image(systemName: "trash") }
                            .buttonStyle(.borderless)
                            .help("Remove this destination from Kshan (the files already there stay)")
                    }
                }
                HStack {
                    Button("Add folder or drive…") { adding = .folder }
                    Button("Add network drive (NAS)…") { adding = .smb }
                    HelpTip(term: .nas)
                    Button("Add cloud storage (S3)…") { adding = .s3 }
                    HelpTip(term: .s3)
                }
            }
            Section("Automatic") {
                Toggle("Back up new clips when the camera is plugged in", isOn: Binding(
                    get: { autoBackupEnabled() },
                    set: { try? setAutoBackupEnabled(enabled: $0); model.objectWillChange.send() }))
                Text("Runs once each time you connect the camera. It first checks there is enough space, then copies to every destination that is switched on.")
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
                            Label("\(p.destinationName): \(p.count) clips still to copy\(p.reachable ? "" : " (cannot reach it right now)")",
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
        case .smb(let url, let user): return "Network drive (NAS) · \(url) · \(user)"
        case .s3(let endpoint, let bucket, _, let prefix, _): return "Cloud storage (S3) · \(endpoint) · \(bucket)/\(prefix)"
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
            VStack(alignment: .leading, spacing: 4) {
                Text(sheetTitle).font(.title3.bold())
                Text(sheetHint).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            TextField("Name", text: $name, prompt: Text(namePrompt))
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
                LabeledContent {
                    TextField("Network address", text: $url, prompt: Text("smb://nas.local/share/GoPro")).labelsHidden()
                } label: { TermLabel("Network address", term: .smbAddress) }
                TextField("User name", text: $username)
                LabeledContent {
                    SecureField("Password", text: $password).labelsHidden()
                } label: { TermLabel("Password (kept in your Keychain)", term: .keychain) }
            case .s3:
                LabeledContent {
                    TextField("Server address", text: $endpoint, prompt: Text("https://s3.us-west-004.backblazeb2.com")).labelsHidden()
                } label: { TermLabel("Server address (endpoint)", term: .endpoint) }
                LabeledContent {
                    TextField("Bucket", text: $bucket).labelsHidden()
                } label: { TermLabel("Bucket", term: .bucket) }
                LabeledContent {
                    TextField("Region", text: $region).labelsHidden()
                } label: { TermLabel("Region", term: .region) }
                LabeledContent {
                    TextField("Folder inside the bucket", text: $prefix).labelsHidden()
                } label: { TermLabel("Folder inside the bucket", term: .prefix) }
                LabeledContent {
                    TextField("Access key ID", text: $accessKey).labelsHidden()
                } label: { TermLabel("Access key ID", term: .accessKey) }
                LabeledContent {
                    SecureField("Secret key", text: $secretKey).labelsHidden()
                } label: { TermLabel("Secret key (kept in your Keychain)", term: .secretKey) }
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

    private var sheetTitle: String {
        switch kind {
        case .folder: return "Add a folder or drive"
        case .smb: return "Add a network drive (NAS)"
        case .s3: return "Add cloud storage (S3)"
        }
    }

    private var sheetHint: String {
        switch kind {
        case .folder: return "Pick a folder on this Mac or on an external drive. Kshan copies new clips into it."
        case .smb: return "A storage box on your home or office network. Ask whoever set it up for its address, user name and password."
        case .s3: return "Online storage such as Backblaze B2 or Amazon S3. Copy these details from your provider's website."
        }
    }

    private var namePrompt: String {
        switch kind {
        case .folder: return "e.g. Backup drive"
        case .smb: return "e.g. Home NAS"
        case .s3: return "e.g. Backblaze"
        }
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

/// Which destinations hold a verified copy of a clip. Cached per refresh.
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
                ForEach(names, id: \.self) { Label($0, systemImage: "checkmark.seal.fill").foregroundStyle(.green).help("A verified copy is in this backup") }
            }
        }
        .font(.callout)
        .labelStyle(.titleAndIcon)
    }
}

func clipHasVerifiedCopy(_ path: String) -> Bool {
    (try? hasVerifiedCopy(path: path)) ?? false
}
