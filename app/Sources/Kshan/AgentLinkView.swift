import SwiftUI
import AppKit
import CamHubCore

/// Hidden Agent Link (R-056 to R-062): unlocked by Option-clicking the core version in Settings.
@MainActor
final class AgentLinkModel: ObservableObject {
    static let shared = AgentLinkModel()
    /// Shown only after an Option-click in this run of the app; never remembered (R-056).
    @Published var unlocked = false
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

    /// Option-click on the core version shows the section; another Option-click hides it again.
    func toggleUnlock() {
        unlocked.toggle()
        UserDefaults.standard.removeObject(forKey: "agentLinkUnlocked")
    }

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

struct AgentLinkSection: View {
    @ObservedObject var link = AgentLinkModel.shared
    @State private var draft: AgentLinkSettings?
    @State private var showAudit = false

    var body: some View {
        Section("Agent Link (hidden)") {
            if let d = Binding($draft) {
                Toggle("Let my agents use Kshan", isOn: d.enabled)
                Text("Off by default. When on, your own agents (any MCP client, such as Claude Code) can read camera status, clips and practice feedback. Snapshots and recordings always ask you first, and everything is logged.")
                    .font(.callout).foregroundStyle(.secondary)
                HStack {
                    Button("Save settings") { if let s = draft { link.save(s) } }.buttonStyle(.borderedProminent)
                    Spacer()
                    Button("Audit log…") { link.loadAudit(); showAudit = true }
                }
                Text("Your agent: add the MCP server `\(mcpPath)` (see docs/agent-link.md).")
                    .font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
                if let m = link.message { Text(m).font(.callout).foregroundStyle(.secondary).textSelection(.enabled) }
            }
        }
        .onAppear { draft = link.settings ?? (try? agentLinkSettings()) }
        .sheet(isPresented: $showAudit) { AuditSheet() }
    }

    private var mcpPath: String {
        Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/kshan-mcp").path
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
