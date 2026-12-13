import SwiftUI
import AppKit
import AVKit
import CamHubCore

/// Import from any camera or drone and the highlight finder.
@MainActor
final class ImportModel: ObservableObject {
    @Published var sources: [ClipSource] = []
    @Published var selectedSource: String?
    @Published var clips: [ImportedClip] = []
    @Published var selectedClip: String?
    @Published var busy: String?
    @Published var message: String?

    func load() {
        sources = (try? listSources()) ?? []
        if selectedSource == nil { selectedSource = sources.first?.id }
        loadClips()
    }

    func loadClips() {
        guard let id = selectedSource else { clips = []; return }
        busy = "Reading clips…"
        Task {
            clips = (try? await runCore { try sourceClips(id: id) }) ?? []
            busy = nil
        }
    }

    func addFolder() {
        let p = NSOpenPanel()
        p.canChooseDirectories = true; p.canChooseFiles = false
        p.message = "Choose an SD card, USB drive or folder with clips from any camera or drone"
        guard p.runModal() == .OK, let url = p.url else { return }
        do {
            let s = try addSource(path: url.path, label: url.lastPathComponent)
            selectedSource = s.id
            load()
        } catch { message = report("import", error) }
    }

    func remove(_ s: ClipSource) {
        try? removeSource(id: s.id)
        if selectedSource == s.id { selectedSource = nil }
        load()
    }
}

struct ImportView: View {
    @StateObject private var model = ImportModel()
    private let columns = [GridItem(.adaptive(minimum: 160, maximum: 240), spacing: 12)]

    var body: some View {
        HSplitView {
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Text("Import").font(.title2.bold())
                    Spacer()
                    Button { model.addFolder() } label: { Label("Add folder or card", systemImage: "plus") }
                }
                Text("Clips from any camera or drone: SD cards, USB drives or folders. Files stay where they are.")
                    .foregroundStyle(.secondary)
                List(model.sources, id: \.id, selection: Binding(get: { model.selectedSource }, set: { model.selectedSource = $0; model.selectedClip = nil; model.loadClips() })) { s in
                    HStack {
                        Image(systemName: "externaldrive")
                        VStack(alignment: .leading) {
                            Text(s.label).bold()
                            Text(s.path).font(.callout).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                        }
                        Spacer()
                        Button(role: .destructive) { model.remove(s) } label: { Image(systemName: "minus.circle") }
                            .buttonStyle(.borderless).help("Remove from Kshan (the files stay)")
                    }.tag(s.id)
                }
                .frame(minHeight: 120, maxHeight: 220)
                .overlay { if model.sources.isEmpty { ContentUnavailableView("No folders yet", systemImage: "externaldrive.badge.plus", description: Text("Click Add folder or card to choose a memory card, USB drive or folder.")) } }
                if let b = model.busy { ProgressView(b).controlSize(.small) }
                if let m = model.message { Text(m).foregroundStyle(.red).textSelection(.enabled) }
                ScrollView {
                    LazyVGrid(columns: columns, spacing: 12) {
                        ForEach(model.clips, id: \.path) { c in
                            ImportTile(clip: c, selected: model.selectedClip == c.path)
                                .onTapGesture { model.selectedClip = c.path }
                        }
                    }
                }
            }
            .padding().frame(minWidth: 380, idealWidth: 760, maxHeight: .infinity)

            Group {
                if let p = model.selectedClip, let c = model.clips.first(where: { $0.path == p }) {
                    ImportedClipDetail(clip: c).id(c.path)
                } else {
                    ContentUnavailableView("Select a clip", systemImage: "film")
                }
            }
            .frame(minWidth: 320, idealWidth: 480, maxWidth: 640, maxHeight: .infinity)
        }
        .onAppear { model.load() }
    }
}

struct ImportTile: View {
    let clip: ImportedClip
    let selected: Bool
    @State private var image: NSImage?

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ZStack {
                Rectangle().fill(.quaternary)
                if let image { Image(nsImage: image).resizable().scaledToFill() }
                else { Image(systemName: clip.kind == .photo ? "photo" : "film").font(.largeTitle).foregroundStyle(.secondary) }
            }
            .frame(height: 100).clipShape(RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).stroke(selected ? Color.accentColor : .clear, lineWidth: 3))
            Text(clip.name).font(.caption.monospaced()).lineLimit(1)
            HStack {
                Text(clip.sourceLabel).font(.caption).padding(.horizontal, 5).background(.quaternary, in: Capsule())
                if clip.flightLog != nil { Image(systemName: "location.fill").font(.caption).help("Has a drone flight log: height, speed and position") }
                Spacer()
                Text(clip.sizeBytes.megabytes).font(.caption).foregroundStyle(.secondary)
            }
            if let note = clip.note { Text(note).font(.caption).foregroundStyle(.orange).lineLimit(2) }
        }
        .task {
            guard image == nil, clip.note == nil else { return }
            let path = clip.path
            if let d = try? await runCore({ try clipThumbnail(path: path) }) { image = NSImage(data: d) }
        }
    }
}

struct ImportedClipDetail: View {
    let clip: ImportedClip
    @State private var player: AVPlayer?
    @State private var flight: [FlightSample] = []
    @State private var highlights: [Highlight] = []
    @State private var picked: Set<Int> = []
    @State private var busy: String?
    @State private var progress: Double = 0
    @State private var message: String?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                if let player { VideoPlayer(player: player).frame(height: 260) }
                Text(clip.name).font(.title3.monospaced())
                HStack(spacing: 12) {
                    Text(clip.sourceLabel)
                    if let w = clip.width, let h = clip.height { Text("\(w)×\(h)") }
                    if let f = clip.fps { Text(String(format: "%.0f fps", f)) }
                    if let d = clip.durationS { Text(String(format: "%.0f s", d)) }
                    Text(clip.sizeBytes.megabytes)
                    if clip.width != nil || clip.fps != nil { HelpTip(term: .resolution) }
                }.foregroundStyle(.secondary)
                if let note = clip.note { Text(note).foregroundStyle(.orange) }
                if !flight.isEmpty {
                    GroupBox {
                        let maxAlt = flight.map(\.altM).max() ?? 0
                        let maxSpeed = flight.compactMap(\.speedMps).max() ?? 0
                        HStack(spacing: 18) {
                            Label(String(format: "Max altitude %.0f m", maxAlt), systemImage: "arrow.up")
                            Label(String(format: "Top speed %.1f m/s (%.0f km/h)", maxSpeed, maxSpeed * 3.6), systemImage: "speedometer")
                            Label("\(flight.count) s logged", systemImage: "location")
                        }.frame(maxWidth: .infinity, alignment: .leading)
                    } label: { TermLabel("Flight log", term: .flightLog) }
                }
                if clip.note == nil && clip.kind == .video {
                    HStack {
                        Button("Find highlights") { Task { await find() } }.buttonStyle(.borderedProminent).disabled(busy != nil)
                        HelpTip(term: .highlights)
                        Button("Make reel from picked (\(picked.count))") { Task { await reel() } }.disabled(picked.isEmpty || busy != nil)
                        HelpTip(term: .reel)
                        Spacer()
                        Button("Reveal in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: clip.path)]) }
                    }
                }
                if let b = busy { ProgressView(b, value: progress) }
                if let m = message { Text(m).foregroundStyle(.secondary).textSelection(.enabled) }
                ForEach(Array(highlights.enumerated()), id: \.offset) { i, h in
                    HStack {
                        Toggle("", isOn: Binding(get: { picked.contains(i) }, set: { if $0 { picked.insert(i) } else { picked.remove(i) } })).labelsHidden()
                        Text(String(format: "%.1f–%.1f s", h.startS, h.endS)).monospacedDigit()
                        Text(h.reason.capitalized).foregroundStyle(.secondary)
                        Spacer()
                        Text(String(format: "%.0f%%", h.score * 100)).monospacedDigit().help("How strong this moment looks, out of 100")
                        Button("Play") { player?.seek(to: CMTime(seconds: h.startS, preferredTimescale: 600)); player?.play() }
                    }
                }
            }.padding()
        }
        .onAppear {
            if clip.note == nil { player = AVPlayer(url: URL(fileURLWithPath: clip.path)) }
            if let log = clip.flightLog { flight = (try? readFlightLog(path: log)) ?? [] }
        }
        .onDisappear { player?.pause() }
    }

    private func find() async {
        busy = "Looking for the best moments…"; progress = 0; message = nil
        let r = ProgressReporter { _, d, t in Task { @MainActor in progress = t > 0 ? Double(d) / Double(t) : 0 } }
        let path = clip.path, log = clip.flightLog
        do {
            highlights = try await runCore { try findHighlights(path: path, gpmf: nil, flightLog: log, sink: r) }
            picked = Set(highlights.indices.prefix(3))
            message = highlights.isEmpty ? "No strong moments found in this clip." : "Found \(highlights.count) moments; the top 3 are picked."
        } catch { message = report("highlights", error) }
        busy = nil
    }

    private func reel() async {
        let p = NSSavePanel()
        p.nameFieldStringValue = (clip.name as NSString).deletingPathExtension + "-reel.mp4"
        guard p.runModal() == .OK, let out = p.url?.path else { return }
        let parts = picked.sorted().map { ReelPart(path: clip.path, startS: highlights[$0].startS, endS: highlights[$0].endS) }
        busy = "Making the reel…"; progress = 0
        let r = ProgressReporter { _, d, t in Task { @MainActor in progress = t > 0 ? Double(d) / Double(t) : 0 } }
        do {
            try await runCore { try makeReel(clips: parts, output: out, sink: r) }
            message = "Saved \(out)"
            NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: out)])
        } catch { message = report("reel", error) }
        busy = nil
    }
}
