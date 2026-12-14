import SwiftUI
import AppKit
import CamHubCore

/// Agent Link: lets the user's own AI agents use the camera through kshan-mcp (off by default).
/// Polls for approval requests and video jobs every 3 s, off the main thread, only while Agent Link is on.
@MainActor
final class AgentLinkModel: ObservableObject {
    static let shared = AgentLinkModel()
    @Published var settings: AgentLinkSettings?
    @Published var pending: [ApprovalRequest] = []
    @Published var audit: [AuditEntry] = []
    /// Newest agent requests, for the live Activity list on the Agents screen.
    @Published var recent: [AuditEntry] = []
    /// Video jobs agents are working on together (newest first).
    @Published var jobs: [VideoJobView] = []
    @Published var message: String?
    /// The video job the Agents page shows in full (nil shows the Agents page itself).
    @Published var openJobID: String?
    /// Asks the main window to switch screens (for example to Agents after starting a job).
    @Published var paneRequest: Pane?
    private var timer: Timer?
    private var polling = false
    /// True while a recipe is on: recipes may ask for approval even when Agent Link is off.
    var recipesOn = false { didSet { if recipesOn != oldValue { updateTimer() } } }
    /// True while the Agents screen is open; only then the activity list is refreshed.
    var watchingActivity = false { didSet { if watchingActivity { poll() } } }

    init() {
        Task {
            settings = try? await runCore { try agentLinkSettings() }
            updateTimer()
        }
    }

    deinit { timer?.invalidate() }

    var enabled: Bool { settings?.enabled == true }

    func save(_ s: AgentLinkSettings) {
        do { try setAgentLinkSettings(s: s); settings = try agentLinkSettings(); message = "Saved." }
        catch { message = report("agent link", error) }
        updateTimer()
    }

    private func updateTimer() {
        if enabled || recipesOn {
            guard timer == nil else { return }
            timer = Timer.scheduledTimer(withTimeInterval: 3, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.poll() }
            }
            poll()
        } else {
            timer?.invalidate(); timer = nil
            pending = []
        }
    }

    /// Shows approval prompts for requests from the MCP server.
    private func poll() {
        guard enabled || recipesOn, !polling else { return }
        polling = true
        let wantActivity = watchingActivity
        Task {
            let r = try? await runCore { () -> ([ApprovalRequest], [VideoJobView], [AuditEntry]?) in
                let p = ((try? pendingApprovals()) ?? []).filter { $0.status == "pending" }
                let j = (try? listVideoJobs(limit: 10)) ?? []
                let a = wantActivity ? ((try? auditLog(limit: 12)) ?? []) : nil
                return (p, j, a)
            }
            if let (p, j, a) = r {
                if p != pending { pending = p }
                if j != jobs { jobs = j }
                if let a, a != recent { recent = a }
            }
            polling = false
        }
    }

    /// Reads the video job list again, also while Agent Link is off (jobs started in the app).
    func refreshJobs() {
        Task {
            if let j = try? await runCore({ try listVideoJobs(limit: 10) }), j != jobs { jobs = j }
        }
    }

    /// Shows a job's page on the Agents screen.
    func open(job id: String) {
        openJobID = id
        paneRequest = .agents
        refreshJobs()
    }

    func decide(_ r: ApprovalRequest, _ approve: Bool) {
        let id = r.id
        pending.removeAll { $0.id == id }
        Task { _ = try? await runCore { try decideApproval(id: id, approve: approve) } }
    }

    /// Output files of edits agents rendered with approval (newest first) that still exist.
    @Published var renderedEdits: [String] = []

    func loadAudit() {
        Task {
            guard let r = try? await runCore({ () throws -> ([AuditEntry], [String]) in
                let a = try auditLog(limit: 200)
                let edits = a.filter { $0.tool == "render_edit" && $0.decision == "approved" && $0.note.hasPrefix("rendered ") }
                    .map { String($0.note.dropFirst("rendered ".count)) }
                    .filter { FileManager.default.fileExists(atPath: $0) }
                return (a, edits)
            }) else { return }
            audit = r.0; renderedEdits = r.1
        }
    }

}

/// Approve / Deny prompt for agent requests, shown over the whole app.
struct ApprovalBanner: View {
    @ObservedObject var link = AgentLinkModel.shared
    var body: some View {
        if let r = link.pending.first {
            HStack(spacing: 12) {
                Image(systemName: "hand.raised.fill").font(.title2).foregroundStyle(DS.warn)
                VStack(alignment: .leading, spacing: 2) {
                    Text("\(r.caller) wants to \(friendlyToolAction(r.tool))").bold()
                    Text(r.summary).font(.callout).foregroundStyle(.secondary).lineLimit(2)
                }
                Spacer()
                if link.pending.count > 1 { StatusChip("+\(link.pending.count - 1) more", state: .warn) }
                Button("Deny") { link.decide(r, false) }
                Button("Approve") { link.decide(r, true) }.buttonStyle(.borderedProminent)
            }
            .padding(12)
            .background(DS.warn.opacity(0.12))
            .overlay(alignment: .bottom) { Rectangle().fill(DS.warn.opacity(0.4)).frame(height: 1) }
        }
    }
}

/// The "Agents" screen: bring your own agent over MCP, with copy-paste setup for common clients.
struct AgentsView: View {
    @ObservedObject var link = AgentLinkModel.shared
    @State private var showAudit = false
    @State private var copied: String?
    @State private var tab: AgentsTab = .connect

    var body: some View {
        if let id = link.openJobID {
            VideoJobPage(id: id).id(id)
        } else {
            agentsPage
        }
    }

    private var agentsPage: some View {
        VStack(spacing: 0) {
            PageHeader("Agents", subtitle: "Let AI apps on this Mac, such as Claude Desktop, Claude Code or Cursor, work with Kshan. Risky actions always ask you first.",
                       overline: "Agents", term: .agent) {
                StatusChip(link.enabled ? "Agents allowed" : "Off", state: link.enabled ? .ok : .neutral,
                           icon: link.enabled ? "sparkles" : "pause.circle")
                Button { link.loadAudit(); showAudit = true } label: { Label("Request history", systemImage: "list.bullet.clipboard") }
                Button { link.loadAudit() } label: { Label("Refresh", systemImage: "arrow.clockwise") }
                    .keyboardShortcut("r", modifiers: .command).help("Read agent activity again (⌘R)")
            }
            AgentsTabBar(tab: $tab)
            switch tab {
            case .connect: connectForm
            case .rules: HarnessRulesView()
            case .recipes: HarnessRecipesView()
            case .timeline: HarnessTimelineView()
            }
        }
        .pageBackground()
        .onAppear { link.loadAudit(); link.refreshJobs(); link.watchingActivity = true }
        .onDisappear { link.watchingActivity = false }
        .sheet(isPresented: $showAudit) { AuditSheet() }
    }

    /// The Connect tab: the switch, live activity, video jobs and setup for AI apps.
    private var connectForm: some View {
            Form {
                Section {
                    Toggle("Let my agents use Kshan", isOn: Binding(
                        get: { link.enabled },
                        set: { on in link.save(AgentLinkSettings(enabled: on)) }))
                    Text("Off by default. When on, agents can read camera status, clips and practice results, find highlights and suggest edits. Several agents can work on one video together.")
                        .font(.callout).foregroundStyle(DS.textMuted)
                    Label("By default, taking a snapshot, recording, saving an edited video and uploading to YouTube ask you first. Change what each agent may do in Rules. Every request is logged.",
                          systemImage: "hand.raised")
                        .font(.callout).foregroundStyle(DS.textMuted)
                    LabeledContent {
                        Text(Self.mcpPath).font(.callout.monospaced()).textSelection(.enabled)
                    } label: { TermLabel("Connection for AI apps (MCP)", term: .mcp) }
                } header: {
                    TermLabel("Connect your AI agent", term: .agent)
                }
                Section {
                    if !link.enabled {
                        Text("Turn on \u{201C}Let my agents use Kshan\u{201D} to see live activity.").foregroundStyle(DS.textMuted)
                    } else if link.recent.isEmpty {
                        Text(link.pending.isEmpty ? "No agent requests yet. Connect an AI app below, then ask it to use Kshan." : "")
                            .foregroundStyle(DS.textMuted)
                    }
                    if !link.pending.isEmpty {
                        Banner("\(link.pending.count) request(s) waiting for your approval (see the bar at the top).", state: .warn)
                    }
                    ForEach(Array(link.recent.prefix(12).enumerated()), id: \.offset) { _, e in
                        HStack(spacing: DS.s2) {
                            StatusChip(decisionText(e.decision), state: decisionState(e.decision))
                            Text("\(e.caller) · \(friendlyToolAction(e.tool))").lineLimit(1)
                                .help("Agent names are self-reported: each app says who it is.")
                            Spacer()
                            Text(Date(timeIntervalSince1970: TimeInterval(e.at)), style: .relative)
                                .font(DS.meta.monospacedDigit()).foregroundStyle(DS.textFaint)
                        }
                    }
                    ForEach(link.renderedEdits.prefix(5), id: \.self) { path in
                        HStack {
                            Label((path as NSString).lastPathComponent, systemImage: "film")
                            Spacer()
                            Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)]) }
                        }
                    }
                    if let m = link.message { Text(m).font(.callout).foregroundStyle(DS.textMuted) }
                } header: {
                    HStack(spacing: 4) { Text("Activity"); HelpTip(term: .auditLog) }
                }
                if !link.jobs.isEmpty {
                    Section {
                        ForEach(link.jobs, id: \.id) { job in
                            HStack(spacing: DS.s2) {
                                VideoJobRow(job: job)
                                Button { link.openJobID = job.id } label: { Label("Open", systemImage: "chevron.right") }
                                    .help("Open this job: see each role's work, adjust the plan and render")
                            }
                            .contentShape(Rectangle())
                            .onTapGesture { link.openJobID = job.id }
                        }
                    } header: {
                        TermLabel("Video jobs", term: .videoJob)
                    } footer: {
                        Text("Start a job from the Library: pick clips, then Edit with an agent.").font(DS.meta).foregroundStyle(DS.textFaint)
                    }
                }
                Section("Set up an AI app") {
                    ForEach(Self.clients, id: \.name) { c in
                        VStack(alignment: .leading, spacing: 6) {
                            HStack {
                                Text(c.name).bold()
                                if let t = c.term { HelpTip(term: t) }
                                Spacer()
                                Button { copy(c) } label: {
                                    Label(copied == c.name ? "Copied" : "Copy", systemImage: copied == c.name ? "checkmark" : "doc.on.doc")
                                }
                            }
                            Text(c.hint).font(.callout).foregroundStyle(DS.textMuted)
                            Text(c.text).font(.callout.monospaced()).textSelection(.enabled)
                                .padding(8).frame(maxWidth: .infinity, alignment: .leading)
                                .background(DS.sunken, in: RoundedRectangle(cornerRadius: DS.radiusInput))
                        }
                        .padding(.vertical, 4)
                    }
                }
            }
            .dsForm()
    }

    private func decisionText(_ d: String) -> String {
        switch d {
        case "approved": return "Approved"; case "denied": return "Denied"; case "expired": return "Expired"
        case "auto", "allowed": return "Allowed"; case "pending": return "Waiting"
        case "blocked": return "Refused by rules"; case "requested": return "Sent to you"
        default: return d.capitalized
        }
    }
    private func decisionState(_ d: String) -> StatusState {
        switch d {
        case "approved", "auto", "allowed": return .ok
        case "denied", "expired", "blocked": return .warn
        case "pending": return .running
        default: return .info
        }
    }

    struct Client { let name: String; let hint: String; let text: String; var term: GlossaryTerm? = nil }

    static var mcpPath: String {
        Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/kshan-mcp").path
    }

    static var jsonConfig: String {
        "{\n  \"mcpServers\": {\n    \"kshan\": { \"command\": \"\(mcpPath)\" }\n  }\n}"
    }

    static var clients: [Client] {
        [
            Client(name: "Claude Code", hint: "Copy this, paste it into the Terminal app and press Return. It adds Kshan for all your projects:",
                   text: "claude mcp add kshan --scope user -- \"\(mcpPath)\"", term: .terminal),
            Client(name: "Claude Desktop", hint: "Paste this into Claude Desktop's settings file, then restart Claude. The file is ~/Library/Application Support/Claude/claude_desktop_config.json:",
                   text: jsonConfig),
            Client(name: "Cursor", hint: "Paste this into Cursor's settings file, ~/.cursor/mcp.json:", text: jsonConfig),
            Client(name: "Other AI apps (MCP)", hint: "In the app's MCP settings, add this as a command (stdio) server:", text: mcpPath, term: .mcp),
        ]
    }

    private func copy(_ c: Client) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(c.text, forType: .string)
        copied = c.name
    }
}

/// One video job: the prompt, each role's status and agent, and the upload.
struct VideoJobRow: View {
    let job: VideoJobView

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline) {
                Text(job.prompt).lineLimit(2)
                Spacer(minLength: DS.s2)
                StatusChip(VideoJobPage.statusText(job.status), state: VideoJobPage.statusState(job.status))
            }
            HStack(spacing: 8) {
                ForEach(job.tasks, id: \.role) { t in
                    Label {
                        VStack(alignment: .leading, spacing: 0) {
                            Text(t.role.capitalized).font(.caption.bold())
                            Text(t.agent.map { "\(Self.statusText(t.status)) · \($0)" } ?? Self.statusText(t.status)).font(.caption2).foregroundStyle(.secondary)
                        }
                    } icon: {
                        Image(systemName: Self.icon(t.status)).foregroundStyle(Self.color(t.status))
                    }
                    .padding(6)
                    .background(DS.sunken, in: RoundedRectangle(cornerRadius: DS.radiusInput))
                    .accessibilityElement(children: .combine)
                }
            }
            HStack {
                if job.reviewPassed { Label("Review passed", systemImage: "checkmark.seal").font(.caption) }
                if let path = job.renderedPath {
                    Button("Show edit") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)]) }
                        .font(.caption)
                }
                Spacer()
                switch job.publishStatus {
                case "done":
                    if let u = job.publishUrl, let url = URL(string: u) { Link("On YouTube", destination: url).font(.caption) }
                case "uploading": Text("Uploading to YouTube…").font(.caption).foregroundStyle(.secondary)
                case "failed": Text("Upload failed: \(job.publishError ?? "")").font(.caption).foregroundStyle(.orange).lineLimit(1)
                default: EmptyView()
                }
            }
        }
        .padding(.vertical, 4)
    }

    /// Plain words for a role's status from the core.
    static func statusText(_ status: String) -> String {
        switch status {
        case "open": return "waiting"
        case "claimed": return "working"
        case "done": return "done"
        case "stale": return "stalled"
        default: return status
        }
    }

    static func icon(_ status: String) -> String {
        switch status {
        case "done": return "checkmark.circle.fill"
        case "claimed": return "person.crop.circle.badge.clock"
        case "stale": return "exclamationmark.circle"
        default: return "circle"
        }
    }

    static func color(_ status: String) -> Color {
        switch status {
        case "done": return .green
        case "claimed": return .blue
        case "stale": return .orange
        default: return .secondary
        }
    }
}

struct AuditSheet: View {
    @ObservedObject var link = AgentLinkModel.shared
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        VStack(alignment: .leading) {
            HStack { Text("Agent request history").font(.title2.bold()); HelpTip(term: .auditLog); Spacer(); Button("Close") { dismiss() } }
            Table(link.audit) {
                TableColumn("Time") { Text(Date(timeIntervalSince1970: TimeInterval($0.at)).formatted(date: .abbreviated, time: .standard)) }.width(170)
                TableColumn("AI app (self-reported)") { Text($0.caller) }.width(150)
                TableColumn("Action") { Text($0.tool) }.width(140)
                TableColumn("Decision") { e in
                    Text(e.decision).foregroundStyle(e.decision == "denied" || e.decision == "expired" ? .orange : .primary)
                }.width(90)
                TableColumn("Data (bytes)") { Text("\($0.resultBytes)") }.width(90)
                TableColumn("Note") { Text($0.note).lineLimit(1) }
            }
            .overlay { if link.audit.isEmpty { ContentUnavailableView("No agent requests yet", systemImage: "list.bullet.clipboard") } }
        }
        .padding().frame(width: 900, height: 480)
    }
}

extension AuditEntry: Identifiable {}

/// Plain words for the Agent Link tools that need approval; other tool names pass through.
func friendlyToolAction(_ tool: String) -> String {
    switch tool {
    case "snapshot": return "take a snapshot from the camera"
    case "record_clip": return "record a clip"
    case "render_edit": return "save an edited video"
    case "publish_video": return "upload a video to YouTube"
    case "export_clip": return "export a trimmed clip"
    case "add_source": return "add an SD card or folder"
    case "remove_source": return "remove an SD card or folder"
    case "set_recipe_enabled": return "turn a recipe on or off"
    case "start_backup": return "back up clips"
    case "delete_from_camera": return "delete clips from the camera"
    default: return "use \(tool)"
    }
}
