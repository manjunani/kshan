import SwiftUI
import AppKit
import CamHubCore

/// Agent Link: lets the user's own AI agents use the camera through kshan-mcp (off by default).
@MainActor
final class AgentLinkModel: ObservableObject {
    static let shared = AgentLinkModel()
    @Published var settings: AgentLinkSettings?
    @Published var pending: [ApprovalRequest] = []
    @Published var audit: [AuditEntry] = []
    @Published var message: String?
    private var timer: Timer?

    init() {
        settings = try? agentLinkSettings()
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.poll() }
        }
    }

    var enabled: Bool { settings?.enabled == true }

    func save(_ s: AgentLinkSettings) {
        do { try setAgentLinkSettings(s: s); settings = try agentLinkSettings(); message = "Saved." }
        catch { message = report("agent link", error) }
    }

    /// Shows approval prompts for requests from the MCP server.
    private func poll() {
        pending = ((try? pendingApprovals()) ?? []).filter { $0.status == "pending" }
    }

    func decide(_ r: ApprovalRequest, _ approve: Bool) {
        try? decideApproval(id: r.id, approve: approve)
        pending.removeAll { $0.id == r.id }
    }

    func loadAudit() { audit = (try? auditLog(limit: 200)) ?? [] }

    /// Output files of edits agents rendered with approval (newest first), from the audit log.
    var renderedEdits: [String] {
        audit.filter { $0.tool == "render_edit" && $0.decision == "approved" && $0.note.hasPrefix("rendered ") }
            .map { String($0.note.dropFirst("rendered ".count)) }
            .filter { FileManager.default.fileExists(atPath: $0) }
    }

}

/// Approve / Deny prompt for agent requests, shown over the whole app.
struct ApprovalBanner: View {
    @ObservedObject var link = AgentLinkModel.shared
    var body: some View {
        if let r = link.pending.first {
            HStack(spacing: 12) {
                Image(systemName: "hand.raised.fill").font(.title2).foregroundStyle(.orange)
                VStack(alignment: .leading, spacing: 2) {
                    Text("\(r.caller) wants to use \(r.tool)").bold()
                    Text(r.summary).font(.callout).foregroundStyle(.secondary).lineLimit(2)
                }
                Spacer()
                if link.pending.count > 1 { Text("+\(link.pending.count - 1) more").foregroundStyle(.secondary) }
                Button("Deny") { link.decide(r, false) }
                Button("Approve") { link.decide(r, true) }.buttonStyle(.borderedProminent)
            }
            .padding(12)
            .background(.orange.opacity(0.15))
        }
    }
}

/// The "Agents" screen: bring your own agent over MCP, with copy-paste setup for common clients.
struct AgentsView: View {
    @ObservedObject var link = AgentLinkModel.shared
    @State private var showAudit = false
    @State private var copied: String?

    var body: some View {
        Form {
            Section("Connect your agent") {
                Toggle("Let my agents use Kshan", isOn: Binding(
                    get: { link.enabled },
                    set: { on in link.save(AgentLinkSettings(enabled: on)) }))
                Text("Off by default. When on, any MCP client you run on this Mac (Claude Code, Claude Desktop, Cursor and others) can read camera status, clips and practice feedback, find highlights and propose edits. Snapshots, recordings and rendering an edit always ask you first, and every request is logged.")
                    .font(.callout).foregroundStyle(.secondary)
                LabeledContent("MCP server") {
                    Text(Self.mcpPath).font(.callout.monospaced()).textSelection(.enabled)
                }
            }
            Section("Setup") {
                ForEach(Self.clients, id: \.name) { c in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Text(c.name).bold()
                            Spacer()
                            Button(copied == c.name ? "Copied" : "Copy") { copy(c) }
                        }
                        Text(c.hint).font(.callout).foregroundStyle(.secondary)
                        Text(c.text).font(.callout.monospaced()).textSelection(.enabled)
                            .padding(8).frame(maxWidth: .infinity, alignment: .leading)
                            .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 6))
                    }
                    .padding(.vertical, 4)
                }
            }
            Section("Activity") {
                Text(link.pending.isEmpty ? "No requests waiting." : "\(link.pending.count) request(s) waiting for your approval (see the banner above).")
                    .foregroundStyle(.secondary)
                Button("Audit log…") { link.loadAudit(); showAudit = true }
                ForEach(link.renderedEdits.prefix(5), id: \.self) { path in
                    HStack {
                        Label((path as NSString).lastPathComponent, systemImage: "film")
                        Spacer()
                        Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)]) }
                    }
                }
                if let m = link.message { Text(m).font(.callout).foregroundStyle(.secondary) }
            }
        }
        .formStyle(.grouped)
        .onAppear { link.loadAudit() }
        .sheet(isPresented: $showAudit) { AuditSheet() }
    }

    struct Client { let name: String; let hint: String; let text: String }

    static var mcpPath: String {
        Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/kshan-mcp").path
    }

    static var jsonConfig: String {
        "{\n  \"mcpServers\": {\n    \"kshan\": { \"command\": \"\(mcpPath)\" }\n  }\n}"
    }

    static var clients: [Client] {
        [
            Client(name: "Claude Code", hint: "Run in Terminal (adds Kshan for all your projects):",
                   text: "claude mcp add kshan --scope user -- \"\(mcpPath)\""),
            Client(name: "Claude Desktop", hint: "Add to ~/Library/Application Support/Claude/claude_desktop_config.json, then restart Claude:",
                   text: jsonConfig),
            Client(name: "Cursor", hint: "Add to ~/.cursor/mcp.json:", text: jsonConfig),
            Client(name: "Other MCP clients", hint: "Start this command as a stdio MCP server:", text: mcpPath),
        ]
    }

    private func copy(_ c: Client) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(c.text, forType: .string)
        copied = c.name
    }
}

struct AuditSheet: View {
    @ObservedObject var link = AgentLinkModel.shared
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        VStack(alignment: .leading) {
            HStack { Text("Agent Link audit log").font(.title2.bold()); Spacer(); Button("Close") { dismiss() } }
            Table(link.audit) {
                TableColumn("Time") { Text(Date(timeIntervalSince1970: TimeInterval($0.at)).formatted(date: .abbreviated, time: .standard)) }.width(170)
                TableColumn("Caller") { Text($0.caller) }.width(120)
                TableColumn("Tool") { Text($0.tool) }.width(140)
                TableColumn("Decision") { e in
                    Text(e.decision).foregroundStyle(e.decision == "denied" || e.decision == "expired" ? .orange : .primary)
                }.width(90)
                TableColumn("Bytes") { Text("\($0.resultBytes)") }.width(70)
                TableColumn("Note") { Text($0.note).lineLimit(1) }
            }
            .overlay { if link.audit.isEmpty { ContentUnavailableView("No agent requests yet", systemImage: "list.bullet.clipboard") } }
        }
        .padding().frame(width: 900, height: 480)
    }
}

extension AuditEntry: Identifiable {}
