import SwiftUI

/// Screens in the sidebar. Import is part of Library (SD cards and folders are a Library source).
enum Pane: String, CaseIterable, Identifiable {
    case library = "Library"
    case backup = "Backup"
    case camera = "Camera"
    case practice = "Practice"
    case shots = "Shot list"
    case live = "Live"
    case publish = "Publish"
    case agents = "Agents"
    case settings = "Settings"
    var id: String { rawValue }
    var icon: String {
        switch self {
        case .library: return "photo.on.rectangle"
        case .camera: return "camera"
        case .practice: return "person.wave.2"
        case .shots: return "list.bullet.rectangle"
        case .backup: return "externaldrive.badge.checkmark"
        case .publish: return "square.and.arrow.up"
        case .live: return "dot.radiowaves.left.and.right"
        case .agents: return "sparkles"
        case .settings: return "gearshape"
        }
    }
    /// ⌘1…⌘9 in sidebar order.
    var shortcut: KeyEquivalent { KeyEquivalent(Character(String((Pane.allCases.firstIndex(of: self) ?? 0) + 1))) }
    /// Screens with their own ⌘R refresh.
    var hasOwnRefresh: Bool { [.library, .camera, .publish, .agents].contains(self) }
}

struct PaneGroup: Identifiable {
    let title: String
    let panes: [Pane]
    var id: String { title }
    static let all: [PaneGroup] = [
        PaneGroup(title: "Media", panes: [.library, .backup]),
        PaneGroup(title: "Create", panes: [.camera, .practice, .shots, .live]),
        PaneGroup(title: "Share", panes: [.publish]),
        PaneGroup(title: "Agents", panes: [.agents]),
        PaneGroup(title: "Settings", panes: [.settings]),
    ]
}

struct ContentView: View {
    @EnvironmentObject var model: AppModel
    @ObservedObject private var live = LiveModel.shared
    @ObservedObject private var link = AgentLinkModel.shared
    @State private var pane: Pane? = .library

    var body: some View {
        NavigationSplitView {
            VStack(spacing: 0) {
                ConnectionCard()
                    .padding(.horizontal, DS.s3).padding(.top, DS.s2).padding(.bottom, DS.s1)
                List(selection: $pane) {
                    ForEach(PaneGroup.all) { g in
                        Section(g.title) {
                            ForEach(g.panes) { p in
                                HStack {
                                    Label(p.rawValue, systemImage: p.icon).labelStyle(.titleAndIcon)
                                    Spacer()
                                    if p == .live && live.session != nil { StatusChip("On air", state: .error, icon: "dot.radiowaves.left.and.right") }
                                    if p == .agents && !link.pending.isEmpty {
                                        StatusChip("\(link.pending.count)", state: .warn, icon: "hand.raised.fill")
                                    }
                                }
                                .tag(p)
                                .help("\(p.rawValue) (⌘\((Pane.allCases.firstIndex(of: p) ?? 0) + 1))")
                            }
                        }
                        // Group titles are labels only: clicking one must not hide its pages.
                        .collapsible(false)
                    }
                }
                .listStyle(.sidebar)
            }
            .navigationSplitViewColumnWidth(min: 180, ideal: 200, max: 260)
            .background(shortcuts)
        } detail: {
            VStack(spacing: 0) {
                ApprovalBanner()
                Group {
                    switch pane ?? .library {
                    case .library: LibraryView()
                    case .camera: CameraView()
                    case .practice: PracticeView()
                    case .shots: ShotListView()
                    case .backup:
                        VStack(spacing: 0) {
                            PageHeader("Backup", subtitle: "Where Kshan keeps safe copies of your clips: a folder or drive, a network drive (NAS) or cloud storage.",
                                       overline: "Media", term: .verifiedBackup)
                            BackupView()
                        }
                    case .publish: PublishView()
                    case .live: LiveView()
                    case .agents: AgentsView()
                    case .settings: SettingsView()
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                Divider()
                StatusBar()
            }
            .background(DS.background)
        }
        .tint(DS.accent)
        .onChange(of: link.paneRequest) { _, p in
            guard let p else { return }
            pane = p
            link.paneRequest = nil
        }
    }

    /// Invisible buttons that carry the window-wide keyboard shortcuts.
    private var shortcuts: some View {
        ZStack {
            ForEach(Pane.allCases) { p in
                Button("") { pane = p }.keyboardShortcut(p.shortcut, modifiers: .command)
            }
            if !(pane ?? .library).hasOwnRefresh {
                Button("") { Task { await model.connect() } }.keyboardShortcut("r", modifiers: .command)
            }
        }
        .opacity(0).allowsHitTesting(false).accessibilityHidden(true)
    }
}

/// Small camera connection card at the top of the sidebar.
struct ConnectionCard: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        HStack(spacing: DS.s2) {
            ZStack {
                Circle().fill((model.isConnected ? DS.good : DS.textFaint).opacity(0.15)).frame(width: 26, height: 26)
                Image(systemName: model.isConnected ? "camera.fill" : "camera").font(.system(size: 11))
                    .foregroundStyle(model.isConnected ? DS.good : DS.textFaint)
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(model.info?.model ?? "Camera").font(.system(size: 12, weight: .semibold)).lineLimit(1)
                if model.isConnected, let s = model.status {
                    Text("\(s.batteryPercent)% battery · \(s.sdFreeBytes.gigabytes) free")
                        .font(DS.meta.monospacedDigit()).foregroundStyle(DS.textMuted).lineLimit(1)
                } else {
                    Text(model.isConnected ? "Connected" : "Not connected").font(DS.meta).foregroundStyle(DS.textMuted)
                }
            }
            Spacer(minLength: 0)
            if model.status?.encoding == true { StatusChip("REC", state: .error, icon: "record.circle.fill") }
        }
        .padding(DS.s2)
        .background(DS.surface.opacity(0.6), in: RoundedRectangle(cornerRadius: DS.radiusInput))
        .overlay(RoundedRectangle(cornerRadius: DS.radiusInput).stroke(DS.border))
        .accessibilityElement(children: .combine)
        .accessibilityLabel(model.connectionMessage)
    }
}
