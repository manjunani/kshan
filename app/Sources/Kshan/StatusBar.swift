import SwiftUI
import CamHubCore

/// Bottom bar: connection, model, firmware, battery, free space, temperature.
struct StatusBar: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        HStack(spacing: 16) {
            Circle()
                .fill(model.isConnected ? Color.green : Color.secondary)
                .frame(width: 8, height: 8)
            Text(model.connectionMessage)
            if let info = model.info {
                Text("Camera software \(info.firmware)").foregroundStyle(.secondary)
                    .help("The software built into the camera (firmware). GoPro updates it through its Quik phone app.")
            }
            if let s = model.status {
                Label("\(s.batteryPercent)%", systemImage: "battery.75")
                Label(s.sdFreeBytes.gigabytes + " free", systemImage: "sdcard").help("Free space on the camera's memory card")
                if s.encoding { Label("Recording", systemImage: "record.circle").foregroundStyle(.red) }
                if s.systemHot { Label("Camera hot", systemImage: "thermometer.high").foregroundStyle(.red) }
            }
            if let t = model.temperature {
                Label(String(format: "%.0f °C", t.maxC), systemImage: "thermometer.medium")
                    .foregroundStyle(t.hot ? Color.red : Color.primary)
                    .help("Highest temperature in the latest clip (\(t.samples) samples)")
            }
            if let a = model.autoBackupStatus { Label(a, systemImage: "externaldrive.badge.timemachine").foregroundStyle(.secondary) }
            Spacer()
            Button {
                Task { await model.connect() }
            } label: { Image(systemName: "arrow.clockwise") }
            .buttonStyle(.borderless)
            .help("Reconnect")
        }
        .font(.callout)
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(.bar)
    }
}
