import SwiftUI
import AppKit
import CamHubCore

/// Camera control: live viewfinder, record/photo, presets, heat banner, clock sync.
@MainActor
final class CameraControlModel: ObservableObject {
    @Published var frame: NSImage?
    @Published var fps: Double = 0
    @Published var viewfinderOn = false
    @Published var presets: [CameraPreset] = []
    @Published var rec: RecordingStatus?
    @Published var message: String?
    @Published var busy = false
    private var viewfinder: Viewfinder?
    private var frameTimer: Timer?
    private var statusTimer: Timer?
    private var lastCount: UInt64 = 0
    private var lastTick = Date()
    private var startedAt = Date()
    private var retries = 0
    private weak var cameraRef: Camera?

    func appear(camera: Camera?) {
        guard let camera else { return }
        Task { await loadPresets(camera) }
        statusTimer?.invalidate()
        statusTimer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            Task { @MainActor in
                self?.rec = try? await runCore { try camera.recordingStatus() }
            }
        }
    }

    func disappear() {
        statusTimer?.invalidate(); statusTimer = nil
        stopViewfinder()
    }

    func loadPresets(_ camera: Camera) async {
        do { presets = try await runCore { try camera.presets() } } catch { message = report("presets", error) }
    }

    func startViewfinder(_ camera: Camera, isRetry: Bool = false) async {
        if !isRetry { retries = 0 }
        cameraRef = camera
        startedAt = Date()
        let vf = Viewfinder()
        do {
            try await runCore { try vf.start(camera: camera) }
            viewfinder = vf; viewfinderOn = true
            lastCount = 0; lastTick = Date()
            frameTimer = Timer.scheduledTimer(withTimeInterval: 1.0 / 12, repeats: true) { [weak self] _ in
                Task { @MainActor in self?.pullFrame() }
            }
        } catch { message = report("viewfinder", error) }
    }

    private func pullFrame() {
        guard let vf = viewfinder else { return }
        if let data = vf.latestFrame(), let img = NSImage(data: data) { frame = img }
        let now = Date()
        // Watchdog: ffmpeg can give up when it joins the camera stream mid-way; restart it (up to 3 times).
        if vf.framesReceived() == 0, now.timeIntervalSince(startedAt) > 4, retries < 3, let cam = cameraRef {
            retries += 1
            stopViewfinder()
            Task { try? await Task.sleep(nanoseconds: 1_000_000_000); await startViewfinder(cam, isRetry: true) }
            return
        }
        if now.timeIntervalSince(lastTick) >= 1 {
            let n = vf.framesReceived()
            fps = Double(n - lastCount) / now.timeIntervalSince(lastTick)
            lastCount = n; lastTick = now
        }
    }

    func stopViewfinder() {
        frameTimer?.invalidate(); frameTimer = nil
        let vf = viewfinder
        Task.detached { vf?.stop() }
        viewfinder = nil
        viewfinderOn = false; frame = nil; fps = 0
    }

    func run(_ label: String, _ work: @escaping @Sendable () throws -> Void) async {
        busy = true; message = nil
        do { try await runCore(work); message = label } catch { message = report(label, error) }
        busy = false
    }
}

/// Logs an error to ~/Library/Logs/Kshan/camhub.log and returns the text to show.
func report(_ context: String, _ error: Error) -> String {
    let text = friendlyError(error)
    appLog(level: "error", context: context, message: text)
    return text
}

struct CameraView: View {
    @EnvironmentObject var app: AppModel
    @StateObject private var model = CameraControlModel()

    var body: some View {
        VStack(spacing: 12) {
            if app.camera == nil {
                ContentUnavailableView("No camera connected", systemImage: "camera",
                                       description: Text("Connect the GoPro to this Mac with a USB cable and turn it on."))
            } else {
                if model.rec?.systemHot == true {
                    HStack {
                        Image(systemName: "thermometer.high")
                        Text("The camera reports it is too hot. Stop recording and let it cool down.")
                        Spacer()
                        if model.rec?.encoding == true, let cam = app.camera {
                            Button("Stop recording") { Task { await model.run("Recording stopped") { try cam.shutterStop() } } }
                        }
                    }
                    .padding(10).background(Color.red.opacity(0.85), in: RoundedRectangle(cornerRadius: 8)).foregroundStyle(.white)
                }
                ZStack {
                    RoundedRectangle(cornerRadius: 10).fill(.black)
                    if let img = model.frame {
                        Image(nsImage: img).resizable().scaledToFit()
                    } else {
                        VStack(spacing: 8) {
                            Image(systemName: "video").font(.largeTitle)
                            Text(model.viewfinderOn ? "Waiting for picture…" : "Viewfinder is off").font(.title3)
                        }.foregroundStyle(.secondary)
                    }
                    if model.rec?.encoding == true {
                        VStack {
                            HStack {
                                Label("REC \(format(model.rec?.elapsedS ?? 0))", systemImage: "record.circle.fill")
                                    .font(.title3.monospacedDigit().bold())
                                    .padding(8).background(.red, in: Capsule()).foregroundStyle(.white)
                                Spacer()
                            }
                            Spacer()
                        }.padding()
                    }
                }
                .frame(minHeight: 320)

                HStack(spacing: 12) {
                    if model.viewfinderOn {
                        Button("Stop viewfinder") { model.stopViewfinder() }
                        Text(String(format: "%.0f fps", model.fps)).foregroundStyle(.secondary).monospacedDigit()
                            .help("Frames per second: how many pictures the live view shows each second")
                    } else {
                        Button("Start viewfinder") { if let c = app.camera { Task { await model.startViewfinder(c) } } }
                        HelpTip(term: .viewfinder)
                    }
                    Divider().frame(height: 20)
                    if model.rec?.encoding == true {
                        Button { if let c = app.camera { Task { await model.run("Recording stopped") { try c.shutterStop() }; await app.loadMedia() } } } label: {
                            Label("Stop recording", systemImage: "stop.circle.fill")
                        }.tint(.red).buttonStyle(.borderedProminent)
                    } else {
                        Button { if let c = app.camera { Task {
                            // The camera cannot record while it is in webcam mode for the viewfinder.
                            if model.viewfinderOn { model.stopViewfinder(); try? await Task.sleep(nanoseconds: 1_500_000_000) }
                            await model.run("Recording started") { try c.shutterStart() }
                        } } } label: {
                            Label("Record", systemImage: "record.circle")
                        }.tint(.red).buttonStyle(.borderedProminent).disabled(model.busy)
                    }
                    Spacer()
                    Picker("Shooting mode", selection: Binding(
                        get: { model.presets.first(where: { $0.active })?.id ?? -1 },
                        set: { id in if let c = app.camera { Task { await model.run("Shooting mode changed") { try c.loadPreset(id: id) }; await model.loadPresets(c) } } })) {
                        ForEach(["video", "photo", "timelapse"], id: \.self) { group in
                            Section(group == "timelapse" ? "Time-lapse" : group.capitalized) {
                                ForEach(model.presets.filter { $0.group == group }, id: \.id) { p in Text(p.name).tag(p.id) }
                            }
                        }
                    }
                    .frame(width: 280)
                    .disabled(model.rec?.encoding == true)
                    HelpTip(term: .preset)
                    Button("Set camera clock") {
                        if let c = app.camera {
                            let now = Int64(Date().timeIntervalSince1970)
                            let tz = Int32(TimeZone.current.secondsFromGMT() / 60)
                            let dst = TimeZone.current.isDaylightSavingTime()
                            Task { await model.run("Camera clock set to this Mac's time") { try c.setClock(unixSeconds: now, tzOffsetMinutes: tz, dst: dst) } }
                        }
                    }
                    .help("Set the camera's date, time and time zone to this Mac's")
                }
                ForecastRow()
                if let m = model.message { Text(m).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading) }
                Text("To take a photo, set the shooting mode to a Photo mode, then press Record. The viewfinder closes while the camera records.").font(.callout).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding()
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .onAppear { model.appear(camera: app.camera) }
        .onDisappear { model.disappear() }
    }

    private func format(_ s: UInt32) -> String { String(format: "%d:%02d", s / 60, s % 60) }
}

/// Turns `CamHubCore.CamError.Ffmpeg(msg: "…")` into just the message.
func friendlyError(_ error: Error) -> String {
    let raw = String(describing: error)
    if let r = raw.range(of: #"msg: "(.*)"\)$"#, options: .regularExpression) {
        var s = String(raw[r]).replacingOccurrences(of: "msg: \"", with: "")
        s.removeLast(2)
        return s.replacingOccurrences(of: "\\\"", with: "\"")
    }
    return error.localizedDescription
}

/// Heat and battery forecast for the current settings.
struct ForecastRow: View {
    @EnvironmentObject var app: AppModel
    var body: some View {
        HStack(spacing: 18) {
            if let f = app.heatForecast {
                if let m = f.minutesToShutdown {
                    Label(String(format: "About %.0f min until it overheats", m), systemImage: "thermometer.high")
                        .foregroundStyle(m < 10 ? .red : (m < 20 ? .orange : .primary))
                } else if f.plateauC >= 60 {
                    Label(String(format: "Runs warm: settles near %.0f °C. A hot room or direct sun can still make it switch off", f.plateauC), systemImage: "thermometer.medium")
                        .foregroundStyle(.orange)
                } else {
                    Label(String(format: "Stays cool: settles near %.0f °C", f.plateauC), systemImage: "thermometer.low").foregroundStyle(.green)
                }
            } else {
                Label("Record a clip of 20 seconds or more to see a heat forecast", systemImage: "thermometer.medium").foregroundStyle(.secondary)
            }
            if let b = app.batteryMinutes { Label(String(format: "Battery about %.0f min", b), systemImage: "battery.50") }
            if let l = app.heatLabel { Text("based on your recent clips at \(l)").foregroundStyle(.secondary) }
            HelpTip(term: .heatForecast)
            Spacer()
        }
        .font(.callout)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
