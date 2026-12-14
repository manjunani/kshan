# Kshan

[![CI](https://github.com/manjunani/kshan/actions/workflows/ci.yml/badge.svg)](https://github.com/manjunani/kshan/actions/workflows/ci.yml)
[![License: GPL v3+](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
![macOS 14+](https://img.shields.io/badge/macOS-14%2B-lightgrey.svg)
[![Sponsor](https://img.shields.io/badge/Sponsor-%E2%9D%A4-db61a2?logo=githubsponsors)](https://github.com/sponsors/manjunani)
[![Buy Me a Coffee](https://img.shields.io/badge/Buy%20me%20a%20coffee-FFDD00?logo=buymeacoffee&logoColor=black)](https://buymeacoffee.com/manjunathauppu)

*Kshan* (Sanskrit: a moment). One free, open-source Mac app for your action cameras and drones: bring in
footage from any camera, card or drone (GoPro, DJI, Insta360 and more), back it up straight to the folder you
choose (an external SSD, a NAS, a cloud-synced folder or S3-compatible storage) with every copy verified,
find highlights, export, and go live. GoPro cameras get full control over USB-C (live viewfinder, record,
presets, heat forecast), and your own AI agents can use the camera with your permission.

- [Download](https://github.com/manjunani/kshan/releases/latest) · Roadmap: [ROADMAP.md](ROADMAP.md) · Changelog: [CHANGELOG.md](CHANGELOG.md)
- Documentation: [docs/README.md](docs/README.md) · plain-English [glossary](docs/glossary.md)
- Agent Link: [docs/agent-link.md](docs/agent-link.md) · Privacy: [docs/privacy.md](docs/privacy.md)

![A 26-second tour of Kshan with a GoPro HERO12 connected: Library, Camera, Agents, Backup, Publish and Settings](docs/images/tour.gif)

[Watch the tour as a video (MP4)](docs/images/kshan-demo.mp4)

| Library (clips on a GoPro HERO12) | Agents (connect your own AI agent) |
|---|---|
| ![Library](docs/images/library.png) | ![Agents](docs/images/agents.png) |
| **Backup** (folder, NAS or S3, every copy verified) | **Settings** (your own publishing apps) |
| ![Backup](docs/images/backup.png) | ![Settings](docs/images/settings.png) |

Clip previews in the tour and screenshots are blurred on purpose.

## Help wanted: camera and drone owners

Kshan's goal is one fast, native Mac app (Rust core + SwiftUI) for **every** action camera and drone:
GoPro, DJI, Insta360, Sony, Akaso and more. It is built and tested on a GoPro HERO12 Black today.

If you own another camera or drone, you can help without writing code:

- **Test it:** try Kshan with your camera and tell us what works and what doesn't
  ([camera support request](https://github.com/manjunani/kshan/issues/new?template=camera_support.yml)).
- **Share a sample:** a short clip, a flight log (SRT), or the camera's file listing helps add support.
  Remove anything private first (location, faces, serial numbers).
- **Write code:** pick an issue labelled [`cameras`](https://github.com/manjunani/kshan/labels/cameras)
  or [`good first issue`](https://github.com/manjunani/kshan/labels/good%20first%20issue).

## What it does

| Screen | What you get |
|---|---|
| **Library** | Every clip on the camera with thumbnails, low-res preview, full-quality playback, backup badges, click or Shift-click to pick, then Back up (⌘B); SD cards and folders from any camera; with the camera unplugged, clips from your backups |
| **Camera** | Live viewfinder, Record / Stop, shooting mode (preset) picker, Set camera clock, heat and battery forecast, overheat banner |
| **Practice** | Camera-fear coach: record or pick a take; on-device transcript, pace, filler words, pauses, eye contact; confidence ladder (6 levels); Live director rehearsals with spoken cues |
| **Shot list** | Claude plans the shots for a story; your clips are checked on this Mac; missing shots flagged; Arrange joins them in order |
| **Backup** | Folder or drive, network drive (NAS) and cloud storage (S3) destinations; each clip copied straight from the camera to every chosen destination at once, then checked (SHA-256); live progress per destination; free up space on the camera afterwards |
| **Publish** | Trim, 16:9 / 9:16 export, queue for YouTube, Instagram and X that survives restarts |
| **Live** | Pick platforms per stream; automatic bitrate; per-platform health; relay option planned |
| **Agents** | Connect your own AI agent (Claude Code, Claude Desktop, Cursor, any MCP client) with copy-paste setup, approvals and an audit log |
| **Settings** | Accounts, AI key, live server URLs, downloads |

Privacy: transcripts, eye contact, clip labels and the Live director run on the Mac. Only a
shot-list scene description goes to Claude, and only when you ask. Secrets live in the macOS
Keychain (service `io.github.manjunani.kshan`). Agent requests that use the camera or post anything ask you
first and are logged.

## Layout

| Path | What |
|---|---|
| `core/` | Rust library (`camhub_core`): camera, media, GPMF telemetry, backup, export, publishing, live, coach, director, forecast, shot list, ladder, Agent Link. Exported to Swift with UniFFI. |
| `camhub-mcp/` | The `kshan-mcp` binary: Agent Link as a local MCP server (stdio). |
| `uniffi-bindgen/` | Generates the Swift bindings from the compiled library. |
| `app/` | SwiftUI app (Swift package). `Sources/CamHubCore/camhub_core.swift` is generated; do not edit. |
| `scripts/build-core.sh` | Builds the Rust library, generates bindings, packages `build/CamHubCoreFFI.xcframework`. |
| `scripts/build-app.sh` | Builds everything and assembles `build/Kshan.app` (ad-hoc signed). |

Internal names (`camhub_core`, `CamHubCore`, `CAMHUB_*` test variables) keep the old working name.

## Build and run

Needs Rust (stable), Xcode 16 or later, and ffmpeg (`brew install ffmpeg`).

```bash
scripts/build-app.sh
```

```bash
open build/Kshan.app
```

Rust tests: `cargo test -p camhub_core`. They run offline against recorded camera fixtures in
`core/tests/fixtures/` and local mock servers; they never contact the real camera or platforms.

## Camera connection

Plug the GoPro in over USB-C with the camera on. On the camera, Preferences → Connections →
USB Connection must be **GoPro Connect** (not MTP). The camera appears as a network interface
(`172.2X.1YZ.55` on the Mac, camera at `.51:8080`). The first viewfinder start asks macOS to let
ffmpeg accept incoming connections: allow it.

## Accounts needed for publishing, live and AI

| Service | Needed |
|---|---|
| YouTube | Google Cloud project with YouTube Data API v3 and an OAuth "Desktop app" client. Live: stream key from YouTube Studio. |
| Instagram | Business or Creator account and a Meta app. Live: stream URL and key from Instagram Live Producer, pasted each session. |
| X | Developer app with OAuth 2.0 (write access usually needs a paid tier). Live: RTMP URL and key from X Media Studio Producer. |
| Claude | A Claude key (Anthropic API key, Settings → AI shot planning), used only by Shot list planning. |
| Your own AI agents (any MCP client) | See [docs/agent-link.md](docs/agent-link.md). |

## Download

Get the latest `Kshan-<version>.dmg` from [Releases](https://github.com/manjunani/kshan/releases/latest),
open it and drag Kshan to Applications. Needs a Mac with Apple silicon and macOS 14 or later.

The app is not notarized by Apple yet, so macOS blocks the first launch: open Kshan once, then go to
System Settings → Privacy & Security and click **Open Anyway**. Or build it yourself from source (above).

## Support Kshan

Kshan is free and will stay free. If it saves you time, you can support its development:

- [GitHub Sponsors](https://github.com/sponsors/manjunani)
- [Buy Me a Coffee](https://buymeacoffee.com/manjunathauppu)

Starring the repository, reporting bugs and telling other camera owners help just as much.

## Community

- Questions and ideas: [Discussions](https://github.com/manjunani/kshan/discussions) · Help: [SUPPORT.md](SUPPORT.md)
- Contributing: [CONTRIBUTING.md](CONTRIBUTING.md) · Code of conduct: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)
- Security reports: [SECURITY.md](SECURITY.md) · Governance: [GOVERNANCE.md](GOVERNANCE.md)

## Licence

Kshan is free software under the GNU General Public License v3.0 or later ([LICENSE](LICENSE)). Anyone
who shares a copy or a modified version of Kshan must share it under the same licence, with its full
source code. The bundled ffmpeg is an LGPL-2.1 build; third-party notices are in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). The name and icon: [TRADEMARKS.md](TRADEMARKS.md).

Kshan is an independent project, not affiliated with or endorsed by GoPro, Inc. GoPro and HERO are
trademarks of GoPro, Inc.
