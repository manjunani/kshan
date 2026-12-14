import SwiftUI
import AppKit
import CamHubCore

/// App settings. The live route shows the cloud relay as a disabled future option.
struct SettingsView: View {
    @State private var settings: LiveSettings?
    @State private var error: String?
    @State private var xServer = ""

    var body: some View {
        VStack(spacing: 0) {
            PageHeader("Settings", subtitle: "Live streaming, AI shot planning, publishing accounts and storage. Passwords and keys stay in your Mac's Keychain.",
                       overline: "Settings")
            form
        }
        .pageBackground()
    }

    private var form: some View {
        Form {
            Section("Live streaming: how it is sent") {
                Picker("Send from", selection: Binding(
                    get: { settings?.route ?? "direct" },
                    set: { _ in })) {
                    Text("Straight from this Mac").tag("direct")
                    Text("Through a cloud server (coming later)").tag("relay").disabled(true)
                }
                .pickerStyle(.radioGroup)
                Text("This Mac sends a separate live stream to each site, so each one uses part of your upload speed. Sending once through a cloud server is planned.")
                    .font(.callout).foregroundStyle(DS.textMuted)
            }
            if let s = settings {
                Section {
                    LabeledContent("YouTube", value: s.youtubeServer)
                    LabeledContent {
                        HStack {
                            TextField("X server address", text: $xServer, prompt: Text("rtmps://… from X Media Studio Producer"))
                                .labelsHidden()
                            Button("Save") { saveXServer() }.disabled(xServer == s.xServer)
                        }
                    } label: { Text("X") }
                } header: {
                    TermLabel("Live streaming: server addresses", term: .streamURL)
                }
            }
            AIKeySection()
            PublishAccountsSection()
            DownloadsSection()
            UpdatesSection()
            Section("About") {
                LabeledContent("Engine version", value: coreVersion())
                LabeledContent("Data folder", value: "~/Library/Application Support/Kshan")
                LabeledContent {
                    Text("Kept in your Mac's Keychain (io.github.manjunani.kshan)").textSelection(.enabled)
                } label: { TermLabel("Passwords and keys", term: .keychain) }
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
            if let error { Section { Banner(error, state: .error) } }
        }
        .dsForm()
        .task {
            do { settings = try await runCore { try liveSettingsGet() }; xServer = settings?.xServer ?? "" }
            catch { self.error = friendlyError(error) }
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
    @State private var has = false
    @State private var msg: String?
    var body: some View {
        Section("AI shot planning") {
            LabeledContent {
              HStack {
                SecureField("Claude key (Anthropic API key)", text: $key, prompt: Text(has ? "Saved. Paste a new key to replace it" : "sk-ant-…"))
                    .labelsHidden()
                Button("Save") {
                    do { try setAnthropicKey(key: key); key = ""; has = hasAnthropicKey(); msg = has ? "Saved in your Keychain." : "Removed." }
                    catch { msg = report("ai key", error) }
                }.disabled(key.isEmpty)
                if has { Button("Remove") { try? setAnthropicKey(key: ""); has = hasAnthropicKey(); msg = "Removed." } }
              }
            } label: { TermLabel("Claude key", term: .apiKey) }
            if has { StatusChip("Key saved in Keychain", state: .ok, icon: "key.fill") }
            Text("Only Shot list uses this key. Kshan sends Claude your scene description, never your audio or video. Everything else runs on this Mac.")
                .font(.callout).foregroundStyle(.secondary)
            if let msg { Text(msg).font(.callout).foregroundStyle(.secondary) }
        }
        .task { has = (try? await runCore { hasAnthropicKey() }) ?? false }
    }
}

/// Opens a document bundled in Kshan.app/Contents/Resources.
func openDoc(_ name: String) {
    if let url = Bundle.main.url(forResource: (name as NSString).deletingPathExtension, withExtension: (name as NSString).pathExtension) {
        NSWorkspace.shared.open(url)
    }
}
