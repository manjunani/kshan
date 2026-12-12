import SwiftUI

enum Pane: String, CaseIterable, Identifiable {
    case library = "Library"
    case imports = "Import"
    case camera = "Camera"
    case practice = "Practice"
    case shots = "Shot list"
    case backup = "Backup"
    case publish = "Publish"
    case live = "Live"
    case agents = "Agents"
    case settings = "Settings"
    var id: String { rawValue }
    var icon: String {
        switch self {
        case .library: return "photo.on.rectangle"
        case .imports: return "externaldrive.badge.plus"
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
}

struct ContentView: View {
    @EnvironmentObject var model: AppModel
    @State private var pane: Pane? = .library

    var body: some View {
        NavigationSplitView {
            List(Pane.allCases, selection: $pane) { p in
                Label(p.rawValue, systemImage: p.icon).labelStyle(.titleAndIcon).tag(p)
            }
            .listStyle(.sidebar)
            .navigationSplitViewColumnWidth(min: 170, ideal: 190, max: 260)
        } detail: {
            VStack(spacing: 0) {
                ApprovalBanner()
                switch pane ?? .library {
                case .library: LibraryView()
                case .imports: ImportView()
                case .camera: CameraView()
                case .practice: PracticeView()
                case .shots: ShotListView()
                case .backup: BackupView()
                case .publish: PublishView()
                case .live: LiveView()
                case .agents: AgentsView()
                case .settings: SettingsView()
                }
                Divider()
                StatusBar()
            }
        }
    }
}
