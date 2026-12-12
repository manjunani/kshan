import SwiftUI
import AppKit
import CamHubCore

/// App settings. The live route shows the cloud relay as a disabled future option (R-025).
struct SettingsView: View {
    @ObservedObject private var agentLink = AgentLinkModel.shared
    @State private var settings: LiveSettings?
    @State private var error: String?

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
                    LabeledContent("X", value: s.xServer.isEmpty ? "Set in X Media Studio Producer" : s.xServer)
                }
            }
            AIKeySection()
            PublishAccountsSection()
            DownloadsSection()
            if agentLink.unlocked {
                AgentLinkSection()
                Text("Option-click Core version again to hide this section.").font(.callout).foregroundStyle(.secondary)
            }
            Section("About") {
                LabeledContent("Core version", value: coreVersion())
                    .contentShape(Rectangle())
                    // Hidden: Option-click unlocks Agent Link (R-056).
                    .gesture(TapGesture().modifiers(.option).onEnded { AgentLinkModel.shared.toggleUnlock() })
                LabeledContent("Data folder", value: "~/Library/Application Support/Kshan")
                LabeledContent("Secrets", value: "macOS Keychain, service in.kshan.app")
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
            do { settings = try liveSettingsGet() } catch { self.error = friendlyError(error) }
        }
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
