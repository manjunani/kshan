import SwiftUI
import AppKit
import CamHubCore

/// Setup facts per platform: the checklist shown in Settings and the pages the buttons open.
/// Keep the steps in step with docs/accounts-setup.md.
extension PublishPlatform {
    var setupSteps: [String] {
        switch self {
        case .youTube:
            return [
                "Create a Google Cloud project, or pick one you already have. A project is a free container for your settings.",
                "Turn on (enable) YouTube Data API v3 for the project. This lets apps upload to YouTube.",
                "Set up the OAuth consent screen (the \"Sign in with Google\" page). Choose External and add yourself as a test user.",
                "Create an OAuth client ID and choose the type Desktop app.",
                "Paste the Client ID and Client secret below, click Save, then click Sign in.",
            ]
        case .instagram:
            return [
                "Switch your Instagram account to a Business or Creator account and link it to a Facebook Page.",
                "Create an app in Meta for Developers. Add the Facebook Login for Business and Instagram products.",
                "In Facebook Login for Business settings, paste the sign-in return address below into Valid OAuth Redirect URIs.",
                "Copy the App ID (your Client ID) and the App secret from App settings > Basic.",
                "Paste both below, click Save, then click Sign in and pick the linked Page.",
            ]
        case .x:
            return [
                "Create a project and an app in the X Developer Portal.",
                "In User authentication settings, turn on OAuth 2.0 and choose Read and write.",
                "Paste the sign-in return address below into Callback URI, exactly as shown.",
                "Copy the OAuth 2.0 Client ID. For a Web App, copy the Client Secret too.",
                "Paste them below, click Save, then click Sign in.",
            ]
        }
    }

    /// A caveat the user must know before starting.
    var setupNote: String {
        switch self {
        case .youTube: return "YouTube needs no sign-in return address: the Desktop app type accepts any port on this Mac."
        case .instagram: return "Needs an Instagram Business or Creator account linked to a Facebook Page."
        case .x: return "X charges for posting video from apps: you need a paid X API plan."
        }
    }

    /// Whether the callback URL must be registered in the developer console.
    var needsRegisteredCallback: Bool { self != .youTube }

    /// Console pages for the setup buttons.
    var consoleLinks: [(String, URL)] {
        switch self {
        case .youTube:
            return [
                ("YouTube Data API", URL(string: "https://console.cloud.google.com/apis/library/youtube.googleapis.com")!),
                ("Consent screen", URL(string: "https://console.cloud.google.com/apis/credentials/consent")!),
                ("Credentials", URL(string: "https://console.cloud.google.com/apis/credentials")!),
            ]
        case .instagram:
            return [("Meta for Developers apps", URL(string: "https://developers.facebook.com/apps/")!)]
        case .x:
            return [("X Developer Portal", URL(string: "https://developer.x.com/en/portal/dashboard")!)]
        }
    }

    /// The platform's own upload page, for uploading by hand without an account link.
    var manualUploadURL: URL {
        switch self {
        case .youTube: return URL(string: "https://www.youtube.com/upload")!
        case .instagram: return URL(string: "https://www.instagram.com/")!
        case .x: return URL(string: "https://x.com/compose/post")!
        }
    }

    var manualUploadHint: String {
        switch self {
        case .youTube: return "YouTube Studio opens on its upload page. Drag the file in."
        case .instagram: return "On instagram.com click Create, then drag the file in."
        case .x: return "The X post box opens. Click the media button and pick the file."
        }
    }
}

func copyToPasteboard(_ s: String) {
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(s, forType: .string)
}

/// Shows a file in Finder and opens the platform's upload page in the default browser.
func uploadManually(file: String, to p: PublishPlatform) {
    NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: file)])
    NSWorkspace.shared.open(p.manualUploadURL)
}

/// The callback URL to register, with a Copy button.
struct CallbackURLRow: View {
    let url: String
    @State private var copied = false
    var body: some View {
        HStack {
            Text(url).font(.body.monospaced()).textSelection(.enabled)
            Button(copied ? "Copied" : "Copy") {
                copyToPasteboard(url); copied = true
                DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { copied = false }
            }
            .controlSize(.small)
        }
    }
}

/// Numbered checklist, console buttons and the callback URL for one platform.
struct PlatformSetupGuide: View {
    let platform: PublishPlatform
    let callbackURL: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(platform.setupNote).font(.callout).foregroundStyle(.orange)
            ForEach(Array(platform.setupSteps.enumerated()), id: \.offset) { i, step in
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text("\(i + 1).").monospacedDigit().foregroundStyle(.secondary)
                    Text(step)
                }
                .font(.callout)
            }
            HStack(spacing: 12) {
                Text("Words you will see:").foregroundStyle(.secondary)
                TermLabel("OAuth", term: .oauth)
                TermLabel("API", term: .api)
                TermLabel("Client ID", term: .clientID)
            }
            .font(.callout)
            HStack {
                ForEach(platform.consoleLinks, id: \.0) { label, url in
                    Button("Open \(label)") { NSWorkspace.shared.open(url) }.controlSize(.small)
                }
            }
            if platform.needsRegisteredCallback {
                TermLabel("Sign-in return address to add:", term: .callbackURL).font(.callout)
                CallbackURLRow(url: callbackURL)
            }
        }
        .padding(.leading, 4)
    }
}

/// The sign-in callback port. X and Meta compare the callback URL exactly, so it is fixed.
struct CallbackPortRow: View {
    @Binding var callbackURL: String
    @State private var portText = ""
    @State private var status: String?

    var body: some View {
        LabeledContent {
            HStack(spacing: 8) {
                TextField("Return address port", text: $portText)
                    .labelsHidden()
                    .multilineTextAlignment(.trailing)
                    .frame(width: 80)
                Button("Save") { save() }.disabled(UInt16(portText) == nil)
            }
        } label: { TermLabel("Return address port", term: .callbackPort) }
        .onAppear { load() }
        LabeledContent {
            CallbackURLRow(url: callbackURL)
        } label: { TermLabel("Sign-in return address", term: .callbackURL) }
        Text("Change the port only if another app already uses it. Then add the new return address to your X and Meta developer apps.")
            .font(.caption).foregroundStyle(.secondary)
        if let status { Text(status).font(.caption).foregroundStyle(.secondary) }
    }

    private func load() {
        if let p = try? getCallbackPort() { portText = String(p) }
        if let u = try? publishCallbackUrl() { callbackURL = u }
    }

    private func save() {
        guard let p = UInt16(portText) else { return }
        do {
            try setCallbackPort(port: p)
            status = "Saved."
            load()
        } catch { status = friendlyError(error) }
    }
}

/// "Upload manually" buttons for a finished export: no account or API needed.
struct ManualUploadRow: View {
    let file: String
    let platforms: [PublishPlatform]
    let signedIn: [PublishPlatform: Bool]

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Upload manually").bold()
            Text("Shows \(URL(fileURLWithPath: file).lastPathComponent) in Finder and opens the upload page in your browser. No account setup needed.")
                .font(.callout).foregroundStyle(.secondary)
            HStack {
                ForEach(platforms) { p in
                    let notSignedIn = signedIn[p] != true
                    Button("Upload to \(p.label)…") { uploadManually(file: file, to: p) }
                        .buttonStyle(ManualUploadButtonStyle(prominent: notSignedIn))
                        .help(p.manualUploadHint)
                }
            }
        }
    }
}

/// Bordered-prominent when the platform is not signed in (the manual way is the way), else bordered.
struct ManualUploadButtonStyle: PrimitiveButtonStyle {
    let prominent: Bool
    func makeBody(configuration: Configuration) -> some View {
        if prominent {
            Button(role: configuration.role, action: configuration.trigger) { configuration.label }
                .buttonStyle(.borderedProminent)
        } else {
            Button(role: configuration.role, action: configuration.trigger) { configuration.label }
                .buttonStyle(.bordered)
        }
    }
}
