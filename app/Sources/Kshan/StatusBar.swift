import SwiftUI
import CamHubCore

/// Bottom bar: connection, firmware, battery, free space, temperature and background work.
struct StatusBar: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        HStack(spacing: DS.s3) {
            StatusChip(model.connectionMessage, state: model.isConnected ? .ok : .neutral,
                       icon: model.isConnected ? "cable.connector" : "cable.connector.slash")
            if let info = model.info {
                Text("Camera software \(info.firmware)").foregroundStyle(DS.textMuted)
                    .help("The software built into the camera (firmware). GoPro updates it through its Quik phone app.")
            }
            if let s = model.status {
                Label("\(s.batteryPercent)%", systemImage: batteryIcon(s.batteryPercent))
                    .foregroundStyle(s.batteryPercent < 15 ? DS.bad : DS.textMuted)
                Label(s.sdFreeBytes.gigabytes + " free", systemImage: "sdcard").foregroundStyle(DS.textMuted)
                    .help("Free space on the camera's memory card")
                if s.encoding { StatusChip("Recording", state: .error, icon: "record.circle.fill") }
                if s.systemHot { StatusChip("Camera hot", state: .error, icon: "thermometer.high") }
            }
            if let t = model.temperature {
                Label(String(format: "%.0f °C", t.maxC), systemImage: "thermometer.medium")
                    .foregroundStyle(t.hot ? DS.bad : DS.textMuted)
                    .help("Highest temperature in the latest clip (\(t.samples) samples)")
            }
            if let a = model.autoBackupStatus {
                StatusChip(a, state: model.autoBackupRunning ? .running : .info, icon: "externaldrive.badge.timemachine")
            }
            Spacer()
            Button {
                Task { await model.connect() }
            } label: { Image(systemName: "arrow.clockwise") }
            .buttonStyle(.borderless)
            .help("Reconnect to the camera")
            .accessibilityLabel("Reconnect to the camera")
        }
        .font(DS.meta)
        .labelStyle(.titleAndIcon)
        .padding(.horizontal, DS.s3)
        .padding(.vertical, 5)
        .background(.bar)
    }

    private func batteryIcon(_ p: UInt8) -> String {
        p > 75 ? "battery.100" : p > 50 ? "battery.75" : p > 25 ? "battery.50" : p > 10 ? "battery.25" : "battery.0"
    }
}
