import Foundation
import SwiftUI
import CamHubCore

/// Holds the camera connection and refreshes status every few seconds.
/// Every core call runs off the main thread; reconnect attempts back off while no camera is plugged in.
@MainActor
final class AppModel: ObservableObject {
    @Published var camera: Camera?
    @Published var info: CameraInfo?
    @Published var status: CameraStatus?
    @Published var connectionMessage = "Looking for camera…"
    @Published var media: [MediaItem] = []
    @Published var mediaError: String?
    @Published var loadingMedia = false
    /// Temperature summary of the newest clip.
    @Published var temperature: TempSummary?
    /// Verified copies on folder or mounted NAS destinations, for the offline library.
    @Published var backups: [LocalBackup] = []
    /// Heat and battery forecast.
    @Published var heatForecast: ThermalForecast?
    @Published var heatLabel: String?
    @Published var batteryMinutes: Double?
    private var batteryPoints: [BatteryPoint] = []
    private var heatRecorded: Set<String> = []
    private var detailsCache: [String: MediaDetails] = [:]
    private var temperatureFor: String?
    private var forecastFor: String?
    private let launched = Date()

    private var timer: Timer?
    private var connecting = false
    private var refreshing = false
    private var backupsLoaded = false
    private var loadingBackups = false
    /// Next time a reconnect may be tried while disconnected (5 s, then every 15 s).
    private var nextConnectAttempt = Date.distantPast
    private var failedAttempts = 0

    init() {
        Paths.pruneDownloads()
        HarnessHooks.start()
        Task { await connect() }
        timer = Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [weak self] _ in
            Task { @MainActor in await self?.refreshStatus() }
        }
    }

    var isConnected: Bool { camera != nil && info != nil }

    func connect() async {
        guard !connecting else { return }
        connecting = true
        defer { connecting = false }
        let wasConnected = isConnected
        let result: Result<(Camera, CameraInfo), Error> = await withCheckedContinuation { cont in
            DispatchQueue.global(qos: .userInitiated).async {
                do {
                    let cam = try Camera.discover()
                    let info = try cam.info()
                    cont.resume(returning: .success((cam, info)))
                } catch {
                    cont.resume(returning: .failure(error))
                }
            }
        }
        switch result {
        case .success(let (cam, info)):
            let newlyConnected = camera == nil
            failedAttempts = 0
            camera = cam
            self.info = info
            connectionMessage = "\(info.model) connected"
            if newlyConnected { startAutoBackup(cam); HarnessHooks.cameraConnected("\(info.serial)-\(UUID().uuidString)") }
            await refreshStatus()
            await loadMedia()
        case .failure:
            markDisconnected(wasConnected: wasConnected)
        }
    }

    private func markDisconnected(wasConnected: Bool) {
        camera = nil; info = nil; status = nil; temperature = nil
        connectionMessage = "No camera connected"
        failedAttempts += 1
        nextConnectAttempt = Date().addingTimeInterval(failedAttempts <= 1 ? 5 : 15)
        if wasConnected || !backupsLoaded { loadBackups() }
    }

    func refreshStatus() async {
        guard let cam = camera else {
            if Date() >= nextConnectAttempt { await connect() }
            return
        }
        guard !refreshing else { return }
        refreshing = true
        defer { refreshing = false }
        let s: CameraStatus? = try? await runCore { try cam.status() }
        if let s {
            status = s
            batteryPoints.append(BatteryPoint(tS: Date().timeIntervalSince(launched), percent: Double(s.batteryPercent)))
            if batteryPoints.count > 900 { batteryPoints.removeFirst(batteryPoints.count - 900) }
            let points = batteryPoints
            batteryMinutes = try? await runCore(qos: .utility) { forecastBattery(points: points) }
        } else {
            markDisconnected(wasConnected: true)
        }
    }

    /// Learns heating from the newest clips (once per clip) and forecasts minutes to shutdown
    /// for the settings of the newest clip. Cached per newest clip: nothing is fetched twice.
    func updateHeatForecast(_ cam: Camera) async {
        let videos = Array(media.filter { $0.kind == .video }.prefix(5))
        guard let newest = videos.first?.path, newest != forecastFor else { return }
        forecastFor = newest
        var newestLabel: String?
        for v in videos {
            let path = v.path
            let d: MediaDetails
            if let cached = detailsCache[path] { d = cached }
            else {
                guard let fetched = try? await runCore(qos: .utility, { try cam.mediaDetails(path: path) }) else { continue }
                detailsCache[path] = fetched; d = fetched
            }
            let label = "\(d.width ?? 0)×\(d.height ?? 0) \(Int((d.fps ?? 0).rounded())) fps"
            if newestLabel == nil { newestLabel = label }
            if heatRecorded.contains(path) { continue }
            heatRecorded.insert(path)
            let dur = Double(d.durationS ?? 0)
            if dur < 20 { continue }
            _ = try? await runCore(qos: .utility) {
                let bytes = try cam.telemetry(path: path)
                let temps = gpmfTemperatures(gpmf: bytes)
                if temps.count > 10 { _ = try recordClipHeat(clipPath: path, presetLabel: label, durationS: dur, samples: temps) }
            }
        }
        heatLabel = newestLabel
        if let label = newestLabel {
            let current = temperature?.lastC ?? 40
            heatForecast = try? await runCore(qos: .utility) { try forecastPreset(presetLabel: label, currentTempC: current, shutdownC: 72) }
        }
    }

    /// Auto-backup on plug-in: once per connection, after the free-space check.
    @Published var autoBackupStatus: String?
    @Published var autoBackupRunning = false
    private func startAutoBackup(_ cam: Camera) {
        Task {
            guard (try? await runCore({ autoBackupEnabled() })) == true else { return }
            let connection = UUID().uuidString
            autoBackupStatus = "Auto-backup: checking for new clips…"
            autoBackupRunning = true
            let sink = ProgressReporter { label, _, _ in Task { @MainActor in self.autoBackupStatus = "Auto-backup: \(label)" } }
            let report = try? await runCore(qos: .utility) { autoBackupOnConnect(camera: cam, connectionId: connection, sink: sink) }
            autoBackupRunning = false
            if let r = report ?? nil {
                autoBackupStatus = "Auto-backup: copied \(r.copied), already safe \(r.skipped)\(r.failed > 0 ? ", failed \(r.failed)" : "")"
                BackupStatusStore.shared.invalidate()
                loadBackups()
                HarnessHooks.backupFinished()
            } else {
                autoBackupStatus = nil
            }
        }
    }

    /// Reloads the list of verified local backup copies off the main thread.
    func loadBackups() {
        guard !loadingBackups else { backupsDirty = true; return }
        loadingBackups = true
        Task {
            let list = (try? await runCore(qos: .utility) { try localBackups() }) ?? backups
            backups = list
            backupsLoaded = true
            loadingBackups = false
            if backupsDirty { backupsDirty = false; loadBackups() }
        }
    }
    private var backupsDirty = false

    func loadMedia() async {
        if !backupsLoaded { loadBackups() }
        guard let cam = camera else { return }
        loadingMedia = true
        defer { loadingMedia = false }
        let r: Result<[MediaItem], Error>
        do { r = .success(try await runCore { try cam.mediaList() }) } catch { r = .failure(error) }
        switch r {
        case .success(let items):
            media = items.sorted { $0.createdUnix > $1.createdUnix }
            mediaError = nil
            BackupStatusStore.shared.load(paths: media.map(\.path))
            if let newest = media.first(where: { $0.kind == .video }), newest.path != temperatureFor {
                let path = newest.path
                temperatureFor = path
                temperature = try? await runCore(qos: .utility) { try cam.temperature(path: path) }
            }
            await updateHeatForecast(cam)
        case .failure(let e):
            mediaError = friendlyError(e)
        }
    }
}
