import Foundation
import SwiftUI
import CamHubCore

/// Holds the camera connection and refreshes status every few seconds (R-001, R-002).
@MainActor
final class AppModel: ObservableObject {
    @Published var camera: Camera?
    @Published var info: CameraInfo?
    @Published var status: CameraStatus?
    @Published var connectionMessage = "Looking for camera…"
    @Published var media: [MediaItem] = []
    @Published var mediaError: String?
    /// Temperature summary of the newest clip (R-009).
    @Published var temperature: TempSummary?
    /// Verified copies on folder or mounted NAS destinations, for the offline library (R-033).
    @Published var backups: [LocalBackup] = []
    /// Heat and battery forecast (R-051).
    @Published var heatForecast: ThermalForecast?
    @Published var heatLabel: String?
    @Published var batteryMinutes: Double?
    private var batteryPoints: [BatteryPoint] = []
    private var heatRecorded: Set<String> = []
    private let launched = Date()

    private var timer: Timer?

    init() {
        Task { await connect() }
        timer = Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [weak self] _ in
            Task { @MainActor in await self?.refreshStatus() }
        }
    }

    var isConnected: Bool { camera != nil && info != nil }

    func connect() async {
        let result: Result<(Camera, CameraInfo), Error> = await Task.detached {
            do {
                let cam = try Camera.discover()
                let info = try cam.info()
                return .success((cam, info))
            } catch {
                return .failure(error)
            }
        }.value
        switch result {
        case .success(let (cam, info)):
            let newlyConnected = camera == nil
            camera = cam
            self.info = info
            connectionMessage = "\(info.model) connected"
            if newlyConnected { startAutoBackup(cam) }
            await refreshStatus()
            await loadMedia()
        case .failure:
            camera = nil
            info = nil
            status = nil
            temperature = nil
            connectionMessage = "No camera connected"
            loadBackups()
        }
    }

    func refreshStatus() async {
        guard let cam = camera else {
            await connect()
            return
        }
        let s: CameraStatus? = await Task.detached { try? cam.status() }.value
        if let s {
            status = s
            batteryPoints.append(BatteryPoint(tS: Date().timeIntervalSince(launched), percent: Double(s.batteryPercent)))
            if batteryPoints.count > 900 { batteryPoints.removeFirst(batteryPoints.count - 900) }
            batteryMinutes = forecastBattery(points: batteryPoints)
        } else {
            camera = nil; info = nil; status = nil; temperature = nil
            connectionMessage = "No camera connected"
            loadBackups()
        }
    }

    /// Learns heating from the newest clips (once per clip) and forecasts minutes to shutdown
    /// for the settings of the newest clip.
    func updateHeatForecast(_ cam: Camera) async {
        let videos = Array(media.filter { $0.kind == .video }.prefix(5))
        var newestLabel: String?
        for v in videos {
            let path = v.path
            guard let d = try? await runCore({ try cam.mediaDetails(path: path) }) else { continue }
            let label = "\(d.width ?? 0)×\(d.height ?? 0) \(Int((d.fps ?? 0).rounded())) fps"
            if newestLabel == nil { newestLabel = label }
            if heatRecorded.contains(path) { continue }
            heatRecorded.insert(path)
            let dur = Double(d.durationS ?? 0)
            if dur < 20 { continue }
            if let bytes = try? await runCore({ try cam.telemetry(path: path) }) {
                let temps = gpmfTemperatures(gpmf: bytes)
                if temps.count > 10 { _ = try? recordClipHeat(clipPath: path, presetLabel: label, durationS: dur, samples: temps) }
            }
        }
        heatLabel = newestLabel
        if let label = newestLabel {
            heatForecast = try? forecastPreset(presetLabel: label, currentTempC: temperature?.lastC ?? 40, shutdownC: 72)
        }
    }

    /// Auto-backup on plug-in (R-068): once per connection, after the free-space check.
    @Published var autoBackupStatus: String?
    private func startAutoBackup(_ cam: Camera) {
        guard autoBackupEnabled() else { return }
        let connection = UUID().uuidString
        autoBackupStatus = "Auto-backup: checking for new clips…"
        let sink = ProgressReporter { label, _, _ in Task { @MainActor in self.autoBackupStatus = "Auto-backup: \(label)" } }
        Task {
            let report = await Task.detached { autoBackupOnConnect(camera: cam, connectionId: connection, sink: sink) }.value
            if let r = report {
                autoBackupStatus = "Auto-backup: copied \(r.copied), already safe \(r.skipped)\(r.failed > 0 ? ", failed \(r.failed)" : "")"
                BackupBadgeCache.shared.invalidate()
                loadBackups()
            } else {
                autoBackupStatus = nil
            }
        }
    }

    func loadBackups() {
        backups = (try? localBackups()) ?? []
    }

    func loadMedia() async {
        loadBackups()
        guard let cam = camera else { return }
        let r: Result<[MediaItem], Error> = await Task.detached {
            do { return .success(try cam.mediaList()) } catch { return .failure(error) }
        }.value
        switch r {
        case .success(let items):
            media = items.sorted { $0.createdUnix > $1.createdUnix }
            mediaError = nil
            if let newest = media.first(where: { $0.kind == .video }) {
                let path = newest.path
                temperature = try? await runCore { try cam.temperature(path: path) }
            }
            await updateHeatForecast(cam)
        case .failure(let e):
            mediaError = e.localizedDescription
        }
    }
}
