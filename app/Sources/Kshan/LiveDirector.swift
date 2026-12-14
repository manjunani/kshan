import SwiftUI
import AVFoundation
import Speech
import Vision
import CamHubCore

/// Live director: during a rehearsal take it watches the viewfinder and listens on
/// this Mac, and speaks short cues. The take is saved from the camera stream plus the Mac microphone.
@MainActor
final class RehearsalModel: ObservableObject {
    @Published var frame: NSImage?
    @Published var running = false
    @Published var elapsed: Double = 0
    @Published var lastCue: String?
    @Published var cuesSpoken: [String] = []
    @Published var status: String?
    @Published var faceState = "–"
    @Published var words = 0
    @Published var finishedTake: URL?

    let targetS: Double
    private let engine = DirectorEngine()
    private let speaker = AVSpeechSynthesizer()
    private var viewfinder: Viewfinder?
    private var timer: Timer?
    private var start = Date()
    private var lastFaceCheck = Date.distantPast
    private let audioEngine = AVAudioEngine()
    private var audioFile: AVAudioFile?
    private var recognitionTask: SFSpeechRecognitionTask?
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var videoPath = ""
    private var audioURL: URL?
    private var visionBusy = false
    private var decoding = false
    /// "gopro" or the uniqueID of a Mac camera (built-in, USB webcam, camera in webcam mode).
    @Published var sourceID = "gopro"
    let macCameras = MacCameraSource.devices()
    private var mac: MacCameraSource?
    private var macTake: URL?

    init(targetS: Double) {
        self.targetS = targetS
        if let first = MacCameraSource.devices().first { sourceID = first.uniqueID }
    }

    var usingGoPro: Bool { sourceID == "gopro" }

    /// Starts a rehearsal from a Mac camera; no GoPro needed.
    private func beginMac() async {
        guard await AVCaptureDevice.requestAccess(for: .video) else {
            status = "Allow the camera for Kshan in System Settings → Privacy & Security."
            return
        }
        guard let device = macCameras.first(where: { $0.uniqueID == sourceID }) else { status = "Camera not found."; return }
        let src = MacCameraSource()
        let req = SFSpeechAudioBufferRecognitionRequest()
        req.requiresOnDeviceRecognition = true
        req.shouldReportPartialResults = true
        request = req
        let recognizer = SFSpeechRecognizer(locale: Locale(identifier: "en-US")) ?? SFSpeechRecognizer()
        recognitionTask = recognizer?.recognitionTask(with: req) { [weak self] result, _ in
            guard let result else { return }
            let count = result.bestTranscription.segments.count
            Task { @MainActor in self?.onWords(count) }
        }
        src.onAudio = { sb in req.appendAudioSampleBuffer(sb) }
        do { try src.start(device: device) } catch { status = report("mac camera", error); return }
        let url = Paths.downloads.appendingPathComponent("rehearsal-\(Int(Date().timeIntervalSince1970)).mov")
        src.startRecording(to: url)
        mac = src; macTake = url
        engine.reset()
        start = Date(); elapsed = 0; running = true; cuesSpoken = []; words = 0
        status = "Rehearsing with \(device.localizedName). Talk to the lens."
        timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
    }

    func begin(camera: Camera?) async {
        guard await CoachEngine.requestSpeechPermission() else {
            status = "Allow Speech Recognition for Kshan in System Settings → Privacy & Security."
            return
        }
        guard await AVCaptureDevice.requestAccess(for: .audio) else {
            status = "Allow the microphone for Kshan in System Settings → Privacy & Security."
            return
        }
        if !usingGoPro { await beginMac(); return }
        let stamp = Int(Date().timeIntervalSince1970)
        videoPath = Paths.downloads.appendingPathComponent("rehearsal-\(stamp).ts").path
        audioURL = Paths.downloads.appendingPathComponent("rehearsal-\(stamp).m4a")
        guard let camera else { status = "Connect the GoPro or pick a Mac camera."; return }
        let vf = Viewfinder()
        vf.setRecordPath(path: videoPath)
        status = "Starting the camera…"
        do { try await runCore { try vf.start(camera: camera) } }
        catch { status = report("director", error); return }
        viewfinder = vf
        do { try startAudio() } catch { status = report("director audio", error); Task.detached { vf.stop() }; viewfinder = nil; return }
        engine.reset()
        start = Date(); elapsed = 0; running = true; cuesSpoken = []; words = 0
        status = "Rehearsing. Talk to the lens."
        timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
    }

    private func startAudio() throws {
        let input = audioEngine.inputNode
        let format = input.outputFormat(forBus: 0)
        audioFile = try AVAudioFile(forWriting: audioURL!, settings: [
            AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: format.sampleRate,
            AVNumberOfChannelsKey: format.channelCount, AVEncoderBitRateKey: 128_000,
        ])
        let req = SFSpeechAudioBufferRecognitionRequest()
        req.requiresOnDeviceRecognition = true
        req.shouldReportPartialResults = true
        request = req
        let recognizer = SFSpeechRecognizer(locale: Locale(identifier: "en-US")) ?? SFSpeechRecognizer()
        recognitionTask = recognizer?.recognitionTask(with: req) { [weak self] result, _ in
            guard let result else { return }
            let count = result.bestTranscription.segments.count
            Task { @MainActor in self?.onWords(count) }
        }
        let file = audioFile
        input.installTap(onBus: 0, bufferSize: 4096, format: format) { buffer, _ in
            req.append(buffer)
            try? file?.write(from: buffer)
        }
        audioEngine.prepare()
        try audioEngine.start()
    }

    private func onWords(_ count: Int) {
        words = count
        speak(engine.words(tS: elapsed, totalWords: UInt32(count)))
    }

    private func tick() {
        guard running else { return }
        elapsed = Date().timeIntervalSince(start)
        speak(engine.tick(tS: elapsed, targetS: targetS))
        if elapsed >= targetS + 10 { Task { await finish() }; return }
        // Frame fetch and decode run off the main thread; skip a tick while the last one is busy.
        guard !decoding else { return }
        decoding = true
        let vf = viewfinder, m = mac
        Task {
            let cg: CGImage? = try? await runCore {
                if let vf { return vf.latestFrame().flatMap(decodeFrame) }
                return m?.latestFrame()
            }
            decoding = false
            guard running, let cg = cg ?? nil else { return }
            frame = NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
            checkFace(cg)
        }
    }

    private func checkFace(_ cg: CGImage) {
        guard Date().timeIntervalSince(lastFaceCheck) > 0.25, !visionBusy else { return }
        lastFaceCheck = Date(); visionBusy = true
        let t = elapsed
        DispatchQueue.global(qos: .userInitiated).async {
            let req = VNDetectFaceRectanglesRequest()
            try? VNImageRequestHandler(cgImage: cg).perform([req])
            let face = req.results?.max(by: { $0.boundingBox.width < $1.boundingBox.width })
            let present = face != nil
            let looking = face.map { abs($0.yaw?.doubleValue ?? 1) < 0.35 && abs($0.pitch?.doubleValue ?? 1) < 0.35 } ?? false
            Task { @MainActor in
                self.visionBusy = false
                self.faceState = !present ? "No face" : (looking ? "Looking at lens" : "Looking away")
                self.speak(self.engine.face(tS: t, present: present, lookingAtLens: looking))
            }
        }
    }

    private func speak(_ cues: [Cue]) {
        for c in cues {
            lastCue = c.text
            cuesSpoken.append(String(format: "%.0f s · %@", c.tS, c.text))
            speaker.speak(AVSpeechUtterance(string: c.text))
        }
    }

    func finish() async {
        guard running else { return }
        running = false
        timer?.invalidate(); timer = nil
        if let m = mac {
            request?.endAudio(); recognitionTask?.cancel()
            status = "Saving the take…"
            let url: URL? = await withCheckedContinuation { c in m.stop { c.resume(returning: $0) } }
            mac = nil
            if let url { finishedTake = url; status = "Take saved. Analysing…" } else { status = "The take could not be saved." }
            return
        }
        audioEngine.inputNode.removeTap(onBus: 0)
        audioEngine.stop()
        request?.endAudio(); recognitionTask?.cancel()
        audioFile = nil
        let vf = viewfinder; viewfinder = nil
        status = "Saving the take…"
        // Stopping ffmpeg waits for it to exit; never on the main thread.
        _ = try? await runCore { vf?.stop() }
        let out = Paths.downloads.appendingPathComponent("rehearsal-\(Int(Date().timeIntervalSince1970)).mp4")
        let v = videoPath, a = audioURL?.path ?? "", o = out.path
        do {
            try await runCore { try muxTake(video: v, audio: a, output: o) }
            try? FileManager.default.removeItem(atPath: v)
            if let au = audioURL { try? FileManager.default.removeItem(at: au) }
            finishedTake = out
            status = "Take saved. Analysing…"
        } catch {
            status = report("director save", error)
            // Do not leave the raw video and audio parts behind.
            try? FileManager.default.removeItem(atPath: v)
            if let au = audioURL { try? FileManager.default.removeItem(at: au) }
            try? FileManager.default.removeItem(atPath: o)
        }
    }

    func cancel() {
        running = false
        timer?.invalidate(); timer = nil
        mac?.stop { _ in }; mac = nil
        if audioEngine.isRunning { audioEngine.inputNode.removeTap(onBus: 0); audioEngine.stop() }
        request?.endAudio(); recognitionTask?.cancel()
        let vf = viewfinder; viewfinder = nil
        Task.detached { vf?.stop() }
    }
}

struct RehearsalSheet: View {
    @EnvironmentObject var app: AppModel
    @Environment(\.dismiss) private var dismiss
    @StateObject private var model: RehearsalModel
    var onTake: (URL) -> Void

    init(targetS: Double, onTake: @escaping (URL) -> Void) {
        _model = StateObject(wrappedValue: RehearsalModel(targetS: targetS))
        self.onTake = onTake
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Rehearse with the Live director").font(.title2.bold())
                HelpTip(term: .liveDirector)
                Spacer()
                Text(String(format: "%.0f / %.0f s", model.elapsed, model.targetS)).font(.title3.monospacedDigit())
            }
            if !model.running && model.finishedTake == nil {
                Picker("Camera", selection: $model.sourceID) {
                    Text("GoPro (USB)").tag("gopro")
                    ForEach(model.macCameras, id: \.uniqueID) { d in Text(d.localizedName).tag(d.uniqueID) }
                }
                .frame(width: 360)
            }
            ZStack(alignment: .bottom) {
                RoundedRectangle(cornerRadius: 10).fill(.black)
                if let f = model.frame { Image(nsImage: f).resizable().scaledToFit() }
                else { Text(model.running ? "Waiting for picture…" : "Press Start").foregroundStyle(.secondary) }
                if let cue = model.lastCue, model.running {
                    Text(cue).font(.title2.bold()).padding(10)
                        .background(.black.opacity(0.65), in: Capsule()).foregroundStyle(.white).padding()
                }
            }
            .frame(minHeight: 360)
            HStack(spacing: 16) {
                Label(model.faceState, systemImage: "face.smiling")
                Label("\(model.words) words", systemImage: "waveform")
                if model.elapsed > 5 {
                    Label(String(format: "%.0f words/min", Double(model.words) / model.elapsed * 60), systemImage: "speedometer")
                }
                Spacer()
            }.foregroundStyle(.secondary)
            if let s = model.status { Text(s).foregroundStyle(.secondary) }
            HStack {
                Button("Close") { model.cancel(); dismiss() }
                Spacer()
                if model.running {
                    Button("Finish take") { Task { await model.finish() } }.buttonStyle(.borderedProminent)
                } else if model.finishedTake == nil {
                    Button("Start") { Task { await model.begin(camera: app.camera) } }
                        .buttonStyle(.borderedProminent).disabled(model.usingGoPro && app.camera == nil)
                }
            }
            Text("Kshan speaks short tips (cues) while you talk, through your Mac's sound output. AirPods or other headphones work best. Nothing leaves this Mac.")
                .font(.callout).foregroundStyle(.secondary)
        }
        .padding()
        .frame(width: 760)
        .onChange(of: model.finishedTake) { _, url in if let url { onTake(url); dismiss() } }
        .onDisappear { model.cancel() }
    }
}
