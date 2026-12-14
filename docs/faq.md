# FAQ

## Is Kshan free?

Yes. Kshan is free and open-source software under the GNU General Public License v3.0 or later
([LICENSE](../LICENSE)). There is no paid tier, no account and no subscription.

Some things you connect Kshan to may cost money on their side: Anthropic API use for Shot list
planning, a paid X API tier for posting to X, and S3 storage fees. Kshan itself charges nothing.

## Which cameras does it work with?

- **GoPro HERO12 Black:** the camera Kshan is developed and tested against. All camera features
  (Library, Camera, Backup, Live, Practice recording, Agent Link) use the Open GoPro HTTP API over a
  USB-C cable in GoPro Connect mode.
- **Other GoPro models:** not tested yet. Models that support the same Open GoPro USB API may work.
  Reports are welcome.
- **Any other camera or drone:** in **Library**, add it under **SD cards and folders**. It reads `.mp4`, `.mov`, `.jpg`, `.jpeg`
  and `.dng` files from SD cards, USB drives and folders, recognises DJI clips (and reads their
  `.SRT` flight logs) and Insta360 files. Insta360 `.insv` 360° files must first be exported to a
  flat MP4 in Insta360 Studio.
- **Mac cameras:** the Live director rehearsal can use the Mac's built-in camera, a USB webcam or
  Continuity Camera instead of the GoPro.

Kshan does not connect to cameras over Wi-Fi or Bluetooth yet.

## Which Macs does it run on?

Macs with Apple silicon (M1 or later) on macOS 14 or later.

## Does Kshan upload my footage?

No, not unless you ask it to. Kshan has no servers, no analytics and no telemetry.

- Practice transcripts, eye contact, clip labels and the Live director all run on your Mac.
- Backups go only to destinations you add (a folder, your NAS, your own S3 storage).
- Video goes to YouTube, Instagram or X only when you publish or go live.
- Shot list planning sends only the scene description you typed to Anthropic's Claude API, with your
  own key. No video, audio or frames.
- Agent Link is off by default; when on, taking a snapshot or recording waits for your approval.

Full details: [Privacy](privacy.md).

## Why is it not in the Mac App Store?

Kshan needs things the App Store sandbox makes hard or impossible: it runs bundled `ffmpeg` and
`ffprobe` programs, mounts network shares, talks to the camera over its USB network, listens for
the camera's video stream, and ships a separate MCP server (`kshan-mcp`) that other apps start.
It is also licensed under the GPL, whose terms do not fit well with App Store distribution.
Kshan is distributed as a DMG on GitHub Releases instead.

## Why does macOS say it cannot check the app?

Releases are not signed with an Apple Developer ID or notarized yet. Use **Open Anyway** once in
System Settings → Privacy & Security; see [Getting started](getting-started.md#first-launch-open-anyway).
Signing and notarization are on the [roadmap](../ROADMAP.md). You can also build Kshan yourself from
source ([Building](building.md)).

## Is Kshan made by GoPro?

No. Kshan is an independent project, not affiliated with, endorsed by or sponsored by GoPro, Inc.
GoPro and HERO are trademarks of GoPro, Inc. DJI and Insta360 are trademarks of their owners. Their
names are used only to say which cameras Kshan works with. See [TRADEMARKS.md](../TRADEMARKS.md).

## Do I need accounts to use it?

No. Library (including SD cards and folders), Camera, Practice, Backup to a folder or NAS, and exports work without any
account. You need your own developer apps or keys only for publishing, live streaming, Shot list
planning and S3 storage. See [Accounts setup](accounts-setup.md).

## What does "Kshan" mean?

It is Sanskrit for "a moment".

## Can my AI agent control the camera?

Yes, with your permission, through Agent Link: a local MCP server that any MCP client can use. It is
off by default (turn it on in the **Agents** screen), and anything that captures an image or records waits for you to approve
it in the app. See [Agent Link](agent-link.md).

## Where are my files?

App data is in `~/Library/Application Support/Kshan`, logs in `~/Library/Logs/Kshan`, and secrets
in the macOS Keychain. See [Getting started](getting-started.md#where-your-data-lives).

## How do I uninstall it?

Quit Kshan and move it from Applications to the Trash. To also remove its data and secrets, follow
"Deleting your data" in [Privacy](privacy.md#deleting-your-data). Your clips and backups stay where
you put them.

## How can I support Kshan?

- Star the repository and tell other camera owners.
- Report bugs and test with cameras other than the HERO12 Black ([CONTRIBUTING.md](../CONTRIBUTING.md)).
- Improve the docs or send code.
- Sponsor development: the links are in the [main README](../README.md#support-kshan) and in
  Settings → About.

For help, see [SUPPORT.md](../SUPPORT.md) and [Troubleshooting](troubleshooting.md).
