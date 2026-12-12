import SwiftUI
import AppKit
import CamHubCore

/// App settings. The live route shows the cloud relay as a disabled future option.
struct SettingsView: View {
    @State private var settings: LiveSettings?
    @State private var error: String?
    @State private var xServer = ""

    var body: some View {
        Form {
            Section("Live: route") {
                Picker("Route", selection: Binding(
                    get: { settings?.route ?? "direct" },
                    set: { _ in })) {
                    Text("Direct from Mac").tag("direct")
                    Text("Cloud relay (coming later)").tag("relay").disabled(true)
                }
                .pickerStyle(.radioGroup)
                Text("Direct sends one stream per platform from this Mac. A cloud relay, sending once and fanning out from a server, is planned.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            if let s = settings {
                Section("Live: server URLs") {
                    LabeledContent("YouTube", value: s.youtubeServer)
                    HStack {
                        TextField("X server URL", text: $xServer, prompt: Text("rtmps://… from X Media Studio Producer"))
                        Button("Save") { saveXServer() }.disabled(xServer == s.xServer)
                    }
                }
            }
            AIKeySection()
            PublishAccountsSection()
            DownloadsSection()
            Section("About") {
                LabeledContent("Core version", value: coreVersion())
                LabeledContent("Data folder", value: "~/Library/Application Support/Kshan")
                LabeledContent("Secrets", value: "macOS Keychain, service io.github.manjunani.kshan")
                HStack {
                    Button("Open-source licenses") { openDoc("THIRD_PARTY_NOTICES.md") }
                    Button("Privacy") { openDoc("privacy.md") }
                }
                HStack {
                    Link("Source code", destination: URL(string: "https://github.com/manjunani/kshan")!)
                    Link("Report a problem", destination: URL(string: "https://github.com/manjunani/kshan/issues/new/choose")!)
                    Link("Buy me a coffee", destination: URL(string: "https://buymeacoffee.com/manjunathauppu")!)
                    Link("Sponsor", destination: URL(string: "https://github.com/sponsors/manjunani")!)
                }
                Text("Kshan is free and open source. If it saves you time, you can support its development.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            if let error { Text(error).foregroundStyle(.red) }
        }
        .formStyle(.grouped)
        .textFieldStyle(.roundedBorder)
        .onAppear {
            do { settings = try liveSettingsGet(); xServer = settings?.xServer ?? "" } catch { self.error = friendlyError(error) }
        }
    }

    /// Saves the X live server URL (rtmp:// or rtmps://; the core validates it).
    private func saveXServer() {
        guard var s = settings else { return }
        s.xServer = xServer.trimmingCharacters(in: .whitespaces)
        do { try liveSettingsSet(settings: s); settings = try liveSettingsGet(); error = nil }
        catch { self.error = friendlyError(error) }
    }
}

/// Anthropic API key for shot planning (stored only in the Keychain).
struct AIKeySection: View {
    @State private var key = ""
    @State private var has = hasAnthropicKey()
    @State private var msg: String?
    var body: some View {
        Section("AI") {
            HStack {
                SecureField("Anthropic API key", text: $key, prompt: Text(has ? "Saved in Keychain — paste to replace" : "sk-ant-…"))
                Button("Save") {
                    do { try setAnthropicKey(key: key); key = ""; has = hasAnthropicKey(); msg = has ? "Saved in the Keychain." : "Removed." }
                    catch { msg = report("ai key", error) }
                }.disabled(key.isEmpty)
                if has { Button("Remove") { try? setAnthropicKey(key: ""); has = hasAnthropicKey(); msg = "Removed." } }
            }
            Text("Used only by Shot list planning. Kshan sends your scene description, never audio or video. Live director, transcripts, eye contact and clip labels run on this Mac.")
                .font(.callout).foregroundStyle(.secondary)
            if let msg { Text(msg).font(.callout).foregroundStyle(.secondary) }
        }
    }
}

/// Opens a document bundled in Kshan.app/Contents/Resources.
func openDoc(_ name: String) {
    if let url = Bundle.main.url(forResource: (name as NSString).deletingPathExtension, withExtension: (name as NSString).pathExtension) {
        NSWorkspace.shared.open(url)
    }
}
