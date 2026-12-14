import SwiftUI
import AppKit
import AVKit
import CamHubCore

/// SD card and folder sources (any camera or drone) for the Library, plus the highlight finder.
/// Shared app-wide so scans are cached across screen switches.
@MainActor
final class ImportModel: ObservableObject {
    static let shared = ImportModel()
    @Published var sources: [ClipSource] = []
    @Published var selectedSource: String?
    @Published var clips: [ImportedClip] = []
    @Published var selectedClip: String?
    @Published var busy: String?
    @Published var message: String?
    /// Scan results by folder path.
    private var scanCache: [String: [ImportedClip]] = [:]
    private var scanning: Set<String> = []
    private var loaded = false
    private var loadingSources = false

    /// Reads the list of sources once (or again with `force`).
    func load(force: Bool = false) {
        guard force || !loaded, !loadingSources else { return }
        loadingSources = true
        Task {
            sources = (try? await runCore { try listSources() }) ?? sources
            loaded = true
            loadingSources = false
            if let id = selectedSource, !sources.contains(where: { $0.id == id }) { selectedSource = nil; clips = [] }
        }
    }

    func select(_ id: String) {
        guard id != selectedSource || clips.isEmpty else { return }
        selectedSource = id
        selectedClip = nil
        loadClips()
    }

    /// Shows the clips of the selected source, scanning it only if it was not scanned before (or `force`).
    func loadClips(force: Bool = false) {
        guard let id = selectedSource, let src = sources.first(where: { $0.id == id }) else { clips = []; return }
        let key = src.path
        if !force, let cached = scanCache[key] { clips = cached; return }
        guard !scanning.contains(key) else { return }
        scanning.insert(key)
        busy = "Reading clips…"; message = nil
        clips = []
        Task {
            do {
                let found = try await runCore(qos: .utility) { try sourceClips(id: id) }
                scanCache[key] = found
                if selectedSource == id { clips = found }
            } catch { message = report("import", error) }
            scanning.remove(key)
            busy = scanning.isEmpty ? nil : busy
        }
    }

    /// Asks for a card or folder and adds it. Returns the new source id.
    func addFolder() -> String? {
        let p = NSOpenPanel()
        p.canChooseDirectories = true; p.canChooseFiles = false
        p.message = "Choose an SD card, USB drive or folder with clips from any camera or drone"
        guard p.runModal() == .OK, let url = p.url else { return nil }
        do {
            let s = try addSource(path: url.path, label: url.lastPathComponent)
            sources.append(s)
            selectedSource = nil
            select(s.id)
            load(force: true)
            return s.id
        } catch { message = report("import", error); return nil }
    }

    func remove(_ s: ClipSource) {
        try? removeSource(id: s.id)
        scanCache[s.path] = nil
        if selectedSource == s.id { selectedSource = nil; clips = []; selectedClip = nil }
        sources.removeAll { $0.id == s.id }
        load(force: true)
    }
}

struct ImportTile: View {
    let clip: ImportedClip
    let selected: Bool
    @State private var image: NSImage?
    @State private var hovering = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ZStack {
                Rectangle().fill(DS.sunken)
                if let image { Image(nsImage: image).resizable().scaledToFill() }
                else { Image(systemName: clip.kind == .photo ? "photo" : "film").font(.title).foregroundStyle(DS.textFaint) }
            }
            .frame(height: 104).clipShape(RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(selected ? DS.accent : .clear, lineWidth: 3))
            Text(clip.name).font(.caption.monospaced()).foregroundStyle(DS.text).lineLimit(1)
            HStack(spacing: 4) {
                StatusChip(clip.sourceLabel, state: .neutral, icon: "sdcard")
                if clip.flightLog != nil {
                    Image(systemName: "location.fill").font(.caption).foregroundStyle(DS.info)
                        .help("Has a drone flight log: height, speed and position")
                }
                Spacer()
                Text(clip.sizeBytes.megabytes).font(DS.meta.monospacedDigit()).foregroundStyle(DS.textMuted)
            }
            if let note = clip.note { Text(note).font(DS.meta).foregroundStyle(DS.warn).lineLimit(2) }
        }
        .padding(DS.s2)
        .background(hovering ? DS.surface : .clear, in: RoundedRectangle(cornerRadius: DS.radiusCard))
        .contentShape(Rectangle())
        .onHover { hovering = $0 }
        .task(id: clip.path) {
            guard clip.note == nil else { return }
            let key = "file:" + clip.path
            if let hit = Thumbnails.cached(key) { image = hit; return }
            let path = clip.path
            image = await Thumbnails.load(key: key, limiter: Thumbnails.folderLimiter) { try clipThumbnail(path: path) }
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
    @State private var started: Date?
    @State private var message: String?
    @State private var showAgent = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: DS.s3) {
                if let player {
                    VideoPlayer(player: player).frame(height: 240).clipShape(RoundedRectangle(cornerRadius: DS.radiusCard))
                }
                Text(clip.name).font(.title3.monospaced()).foregroundStyle(DS.text)
                HStack(spacing: DS.s3) {
                    StatusChip(clip.sourceLabel, state: .neutral, icon: "sdcard")
                    if let w = clip.width, let h = clip.height { Text("\(w)×\(h)") }
                    if let f = clip.fps { Text(String(format: "%.0f fps", f)) }
                    if let d = clip.durationS { Text(String(format: "%.0f s", d)) }
                    Text(clip.sizeBytes.megabytes)
                    if clip.width != nil || clip.fps != nil { HelpTip(term: .resolution) }
                }
                .font(DS.body.monospacedDigit()).foregroundStyle(DS.textMuted)
                if let note = clip.note { Banner(note, state: .warn) }
                if !flight.isEmpty {
                    let maxAlt = flight.map(\.altM).max() ?? 0
                    let maxSpeed = flight.compactMap(\.speedMps).max() ?? 0
                    HStack(spacing: DS.s2) {
                        MetricTile(title: "Max altitude", value: String(format: "%.0f m", maxAlt), systemImage: "arrow.up", term: .flightLog)
                        MetricTile(title: "Top speed", value: String(format: "%.0f km/h", maxSpeed * 3.6),
                                   hint: String(format: "%.1f m/s", maxSpeed), systemImage: "speedometer")
                        MetricTile(title: "Logged", value: "\(flight.count) s", systemImage: "location")
                    }
                }
                if clip.note == nil && clip.kind == .video {
                    Card("Highlights", systemImage: "sparkles", term: .highlights, hoverLift: false) {
                        Text("Kshan looks for the strongest moments in this clip on this Mac, then can join the ones you pick into a short reel.")
                            .font(DS.meta).foregroundStyle(DS.textMuted).lineLimit(4)
                        HStack {
                            Button { Task { await find() } } label: { Label("Find highlights", systemImage: "wand.and.stars") }
                                .buttonStyle(.borderedProminent).disabled(busy != nil)
                            Button("Make reel from picked (\(picked.count))") { Task { await reel() } }
                                .disabled(picked.isEmpty || busy != nil)
                            HelpTip(term: .reel)
                        }
                        if let b = busy { LiveProgress(label: b, done: UInt64(progress * 1000), total: 1000, startedAt: started) }
                        if let m = message { Text(m).font(DS.meta).foregroundStyle(DS.textMuted).textSelection(.enabled) }
                        ForEach(Array(highlights.enumerated()), id: \.offset) { i, h in
                            HStack {
                                Toggle("", isOn: Binding(get: { picked.contains(i) }, set: { if $0 { picked.insert(i) } else { picked.remove(i) } })).labelsHidden()
                                Text(String(format: "%.1f–%.1f s", h.startS, h.endS)).monospacedDigit()
                                Text(h.reason.capitalized).foregroundStyle(DS.textMuted)
                                Spacer()
                                StatusChip(String(format: "%.0f", h.score * 100), state: h.score >= 0.7 ? .ok : (h.score >= 0.4 ? .warn : .neutral), icon: "star.fill")
                                    .help("How strong this moment looks, out of 100")
                                Button("Play") { player?.seek(to: CMTime(seconds: h.startS, preferredTimescale: 600)); player?.play() }
                            }
                        }
                    }
                }
                HStack {
                    if clip.note == nil && clip.kind == .video {
                        Button { showAgent = true } label: { Label("Edit with an agent…", systemImage: "sparkles") }
                            .help("Hand this clip to an AI agent or to Kshan's built-in crew to make an edited video")
                    }
                    Button { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: clip.path)]) } label: {
                        Label("Reveal in Finder", systemImage: "folder")
                    }
                }
            }
            .padding(DS.s4)
        }
        .sheet(isPresented: $showAgent) { AgentEditSheet(clips: [AgentClip.folder(clip)]) }
        .task {
            if clip.note == nil { player = AVPlayer(url: URL(fileURLWithPath: clip.path)) }
            if let log = clip.flightLog { flight = (try? await runCore(qos: .utility) { try readFlightLog(path: log) }) ?? [] }
        }
        .onDisappear { player?.pause() }
    }

    private func find() async {
        busy = "Looking for the best moments…"; progress = 0; message = nil; started = Date()
        let r = ProgressReporter { _, d, t in Task { @MainActor in progress = t > 0 ? Double(d) / Double(t) : 0 } }
        let path = clip.path, log = clip.flightLog
        do {
            highlights = try await runCore(qos: .utility) { try findHighlights(path: path, gpmf: nil, flightLog: log, sink: r) }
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
        busy = "Making the reel…"; progress = 0; started = Date()
        let r = ProgressReporter { _, d, t in Task { @MainActor in progress = t > 0 ? Double(d) / Double(t) : 0 } }
        do {
            try await runCore(qos: .utility) { try makeReel(clips: parts, output: out, sink: r) }
            message = "Saved \(out)"
            NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: out)])
        } catch { message = report("reel", error) }
        busy = nil
    }
}
