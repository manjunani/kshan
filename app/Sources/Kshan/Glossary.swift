import SwiftUI

/// Every technical term the app shows, with a plain-English explanation.
/// One place for the wording, so help tips stay consistent. Keep in step with docs/glossary.md.
enum GlossaryTerm: String, CaseIterable {
    // Backup
    case nas, smbAddress, s3, endpoint, bucket, region, prefix, accessKey, secretKey, keychain, verifiedBackup
    // Camera and clips
    case sdCard, firmware, preset, viewfinder, quickPreview, resolution, heatForecast
    // Import
    case highlights, reel, flightLog
    // Practice
    case confidenceLadder, liveDirector, fillerWords, wordsPerMinute, eyeContact, transcript
    // Publish and accounts
    case export, aspectRatio, youtubePrivacy, publishQueue, developerApp, clientID, clientSecret,
         callbackURL, callbackPort, oauth, api, apiKey
    // Live
    case streamKey, streamURL, bitrate, uploadSpeed
    // Agents
    case agent, mcp, terminal, videoJob, auditLog, editPlan, builtinCrew
    case agentRules, recipe, timeline
}

struct GlossaryEntry {
    let title: String
    let text: String
}

enum Glossary {
    static let entries: [GlossaryTerm: GlossaryEntry] = [
        // Backup
        .nas: GlossaryEntry(title: "Network drive (NAS)",
            text: "A storage box on your home or office network. Every computer on that network can save files to it. Example: a Synology box next to your Wi-Fi router."),
        .smbAddress: GlossaryEntry(title: "Network address (SMB)",
            text: "How Kshan finds your network drive. It starts with smb:// and then the drive and folder name. Example: smb://nas.local/share/GoPro."),
        .s3: GlossaryEntry(title: "Cloud storage (S3)",
            text: "Online storage you rent from a company and reach over the internet. S3 is a common standard many providers use. Examples: Amazon S3, Backblaze B2, Cloudflare R2."),
        .endpoint: GlossaryEntry(title: "Server address (endpoint)",
            text: "The web address of your cloud storage provider. Their website shows it in your account. Example: https://s3.us-west-004.backblazeb2.com."),
        .bucket: GlossaryEntry(title: "Bucket",
            text: "A named storage area in your cloud account, like a main folder. Create it on the provider's website first. Example: my-gopro-backups."),
        .region: GlossaryEntry(title: "Region",
            text: "The part of the world where the provider keeps your files. The provider shows it next to the bucket. If unsure, keep the default."),
        .prefix: GlossaryEntry(title: "Folder inside the bucket (prefix)",
            text: "The folder inside the bucket where Kshan puts your clips. Example: gopro/ keeps everything in a folder called gopro."),
        .accessKey: GlossaryEntry(title: "Access key ID",
            text: "Works like a user name for your cloud storage. You create it with the secret key on the provider's website. It lets Kshan in without your account password."),
        .secretKey: GlossaryEntry(title: "Secret key",
            text: "Works like a password and goes with the access key ID. Providers often show it only once, so copy it straight away. Kshan keeps it in your Keychain."),
        .keychain: GlossaryEntry(title: "Keychain",
            text: "The built-in password store on every Mac. Kshan saves passwords, keys and sign-ins there, not in ordinary files. Only your Mac account can read them."),
        .verifiedBackup: GlossaryEntry(title: "Verified backup",
            text: "A backup copy that Kshan read back and compared with the original. A verified copy is complete, so it is safe to delete the clip from the camera."),

        // Camera and clips
        .sdCard: GlossaryEntry(title: "Memory card (SD card)",
            text: "The small card inside the camera that stores your clips. Deleting clips from it makes room for new recordings."),
        .firmware: GlossaryEntry(title: "Camera software (firmware)",
            text: "The software built into the camera itself. GoPro sends updates through its Quik phone app."),
        .preset: GlossaryEntry(title: "Shooting mode (preset)",
            text: "A saved group of camera settings, such as video, photo or time-lapse. Picking one changes all those settings at once."),
        .viewfinder: GlossaryEntry(title: "Viewfinder",
            text: "A live picture from the camera on your Mac screen, so you can line up the shot. It closes while the camera records."),
        .quickPreview: GlossaryEntry(title: "Quick preview",
            text: "A small, lower-quality copy the camera makes of each video, so you can skim it fast. GoPro calls it an LRV file. Play full quality shows the real clip."),
        .resolution: GlossaryEntry(title: "Picture size and frame rate",
            text: "3840×2160 is the picture size in dots (pixels); bigger is sharper, and this size is called 4K. fps means frames per second: 60 looks smoother than 30."),
        .heatForecast: GlossaryEntry(title: "Heat and battery forecast",
            text: "Kshan estimates how long the camera can record before it gets too hot or the battery runs out. It learns from your recent clips with the same settings."),

        // Import
        .highlights: GlossaryEntry(title: "Highlights",
            text: "The most interesting moments in a clip, found on this Mac. Kshan scores each moment and lists the best first. Tick the ones you like."),
        .reel: GlossaryEntry(title: "Reel",
            text: "A short video made by joining the moments you picked, one after another. Ready to share."),
        .flightLog: GlossaryEntry(title: "Flight log",
            text: "A file many drones save with each flight. It records height, speed and position. Kshan shows the highest and fastest points."),

        // Practice
        .confidenceLadder: GlossaryEntry(title: "Confidence ladder",
            text: "Six levels that build your comfort on camera step by step. Pass three takes at one level to unlock the next, a little longer each time."),
        .liveDirector: GlossaryEntry(title: "Live director",
            text: "A practice mode that watches and listens while you talk. It speaks short tips, like \"slow down\", through your speakers or headphones. It all runs on this Mac."),
        .fillerWords: GlossaryEntry(title: "Filler words",
            text: "Words like \"um\", \"uh\" or \"like\" that fill a silence. A few are normal. Fewer usually sounds more confident."),
        .wordsPerMinute: GlossaryEntry(title: "Words per minute",
            text: "How fast you speak. Around 130 to 160 words a minute feels natural to most listeners."),
        .eyeContact: GlossaryEntry(title: "Eye contact",
            text: "How much of the time you looked at the lens. To a viewer, looking at the lens feels like looking at them."),
        .transcript: GlossaryEntry(title: "Transcript",
            text: "The words you said, written out. Kshan makes it on this Mac with Apple's speech recognition. Nothing is sent online."),

        // Publish and accounts
        .export: GlossaryEntry(title: "Export",
            text: "Saves a finished copy of the clip as a new video file on your Mac. The original clip stays as it was."),
        .aspectRatio: GlossaryEntry(title: "Wide (16:9) and tall (9:16)",
            text: "The shape of the video. Wide 16:9 suits YouTube and computer screens. Tall 9:16 fills a phone held upright, as on Instagram."),
        .youtubePrivacy: GlossaryEntry(title: "YouTube privacy",
            text: "Private: only you can watch. Unlisted: anyone with the link can watch, but nobody can find it by searching. Public: anyone can find and watch it."),
        .publishQueue: GlossaryEntry(title: "Publish queue",
            text: "The list of videos waiting to be prepared and uploaded. Kshan works through it one at a time, even while you use other screens."),
        .developerApp: GlossaryEntry(title: "Developer app",
            text: "A free registration you make once on the YouTube (Google), Meta or X developer website. It lets Kshan post for you after you sign in."),
        .clientID: GlossaryEntry(title: "Client ID",
            text: "The public name of your developer app. The site shows it after you create the app. Paste it here so the site knows Kshan is your app."),
        .clientSecret: GlossaryEntry(title: "Client secret",
            text: "A password that belongs to your developer app. Some sites give one, some do not. Kshan keeps it in your Keychain."),
        .callbackURL: GlossaryEntry(title: "Sign-in return address",
            text: "After you sign in on the website, it sends you back to this address on your own Mac. Sites may call it a callback URL or redirect URI. X and Instagram need it copied exactly."),
        .callbackPort: GlossaryEntry(title: "Return address port",
            text: "The number near the end of the sign-in return address. Change it only if another app on this Mac already uses it. Then update the address in your developer apps."),
        .oauth: GlossaryEntry(title: "OAuth",
            text: "The standard \"Sign in with…\" process. You type your password on the site itself, so Kshan never sees it."),
        .api: GlossaryEntry(title: "API",
            text: "A way for one app to talk to a website directly. Kshan uses each site's API to upload videos for you."),
        .apiKey: GlossaryEntry(title: "Claude key (Anthropic API key)",
            text: "A secret code that lets Kshan use Claude, Anthropic's AI, on your account. Create one at console.anthropic.com. Anthropic charges a small amount for each use."),

        // Live
        .streamKey: GlossaryEntry(title: "Stream key",
            text: "A secret code that tells the site which live stream is yours. Copy it from the site's live page, such as YouTube Studio. Keep it private: anyone with it can stream to your channel."),
        .streamURL: GlossaryEntry(title: "Server address (stream URL)",
            text: "Where Kshan sends your live video. The site shows it next to the stream key. It starts with rtmp:// or rtmps://, the usual way to send live video."),
        .bitrate: GlossaryEntry(title: "Bitrate (kbps)",
            text: "How much data each second of video uses. Higher looks sharper but needs a faster connection. kbps means thousands of bits per second."),
        .uploadSpeed: GlossaryEntry(title: "Upload speed (Mbps)",
            text: "How fast your internet can send data out. Going live on several sites needs enough for all of them at once. Mbps means millions of bits per second."),

        // Agents
        .agent: GlossaryEntry(title: "AI agent",
            text: "An AI assistant that can take steps for you, not just chat. Examples: Claude Desktop, Claude Code and Cursor. Kshan asks you before anything important."),
        .mcp: GlossaryEntry(title: "Connection for AI apps (MCP)",
            text: "MCP is a common way for AI apps to use other apps. Kshan includes a small helper program for it. Example: once set up, Claude Desktop can list your clips."),
        .terminal: GlossaryEntry(title: "Terminal",
            text: "The Mac app for typing commands. Find it in Applications > Utilities, or press Command-Space and type Terminal."),
        .videoJob: GlossaryEntry(title: "Video job",
            text: "One video that several AI agents make together from a single request. Each agent takes a role: finding moments, editing, writing or reviewing."),
        .auditLog: GlossaryEntry(title: "Request history (audit log)",
            text: "A list of every request AI agents sent to Kshan. It shows when, which app, what it asked for and whether it was allowed."),
        .editPlan: GlossaryEntry(title: "Edit plan",
            text: "The list of parts that make up an edited video: which clip, where each part starts and ends, and in what order. Kshan makes the video from it; your clips are never changed."),
        .builtinCrew: GlossaryEntry(title: "Built-in crew",
            text: "Kshan's own Claude doing the roles of a video job for you: it finds the best moments, plans the cut, writes the title and checks the plan. It uses your Claude key and never saves or uploads the video; you do that."),
        .agentRules: GlossaryEntry(title: "Rules for agents",
            text: "What each AI app may do in Kshan: Allow (it just happens and is logged), Ask me (you tap Approve first) or Never. Limits add a daily maximum, quiet hours and which backup places may be used. Example: let Claude Code back up clips, but never record."),
        .recipe: GlossaryEntry(title: "Recipe",
            text: "Something Kshan does by itself when something happens. Example: when the camera is plugged in, back up new clips. Recipes follow the same rules as agents and never delete anything."),
        .timeline: GlossaryEntry(title: "Timeline",
            text: "Everything that happened, newest first: what you did, what agents did and what recipes did. Some things can be undone, such as turning a recipe off. Deleted clips cannot be brought back."),
    ]

    static func entry(_ term: GlossaryTerm) -> GlossaryEntry {
        entries[term] ?? GlossaryEntry(title: term.rawValue, text: "")
    }
}

/// A small "?" button that explains a term in a popover.
struct HelpTip: View {
    let term: GlossaryTerm
    @State private var shown = false

    var body: some View {
        let entry = Glossary.entry(term)
        Button { shown.toggle() } label: {
            Image(systemName: "questionmark.circle").foregroundStyle(.secondary)
        }
        .buttonStyle(.borderless)
        .help("What is \(entry.title)?")
        .accessibilityLabel("What is \(entry.title)?")
        .popover(isPresented: $shown, arrowEdge: .bottom) {
            VStack(alignment: .leading, spacing: 6) {
                Text(entry.title).font(.headline)
                Text(entry.text).fixedSize(horizontal: false, vertical: true)
            }
            .padding(12)
            .frame(width: 300, alignment: .leading)
        }
    }
}

/// A label followed by its help tip, for form rows and section headers.
struct TermLabel: View {
    let text: String
    let term: GlossaryTerm
    init(_ text: String, term: GlossaryTerm) { self.text = text; self.term = term }

    var body: some View {
        HStack(spacing: 4) {
            Text(text)
            HelpTip(term: term)
        }
    }
}
