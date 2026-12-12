# Roadmap

What is planned for Kshan. Each item has a GitHub issue; comment there or open a new
[feature request](https://github.com/manjunani/kshan/issues/new/choose). Pull requests welcome.

## Install and reach

- Developer ID signing and Apple notarization, so the app opens without "Open Anyway".
- Automatic updates (Sparkle 2, signed appcast on GitHub Releases).
- Intel Mac support (universal build, including the bundled ffmpeg).
- Homebrew cask: `brew install --cask kshan`.
- Accessibility: VoiceOver labels for camera controls and the timeline, keyboard shortcuts, Reduce Motion.
- Translations (Spanish, German, Japanese, Hindi to start).

## Bring your own agent

- A visible "Connect your agent" screen (Agent Link is hidden behind Option-click today).
- Copy-paste MCP setup for Claude Code, Claude Desktop, Cursor and other MCP clients.
- More MCP tools: import, backup, export, highlights and trim, all behind the same approvals.
- Agent editing studio: agents propose a non-destructive edit plan (trim, reorder, captions, 9:16
  reframe, speed, music bed); you approve before anything renders or posts.

## Cameras

The aim: one native Mac app for every action camera and drone. Camera and drone owners can help by
testing and sharing sample files ([camera support request](https://github.com/manjunani/kshan/issues/new?template=camera_support.yml)).

- Sony, Akaso, DJI Osmo Action and other action cameras: import, metadata and backup.
- DJI drones: richer flight-log support (map, speed and altitude overlays).
- Test and support other GoPro models (HERO 9, 10, 11, 13) with Open GoPro.
- Imported clips (DJI, Insta360, any camera) work with Backup, Edit and publish, and Shot list.
- GoPro control over Bluetooth, for recording without a USB cable.

## Editing and publishing

- Captions from the on-device transcript: burned in or as SRT, styled for Reels and Shorts.
- Publishing without your own developer apps for YouTube, Instagram and X.
- Live: a cloud relay option (one upload, the server fans out to every platform).

## Practice coach

- Count filler words ("um", "uh") with an on-device speech model; Apple speech drops them today.

## Companions

- Apple Watch remote: record, stop, presets, battery and heat, with haptic Live director cues.
- iPhone companion: library, remote viewfinder, and approvals on the go.

## Quality

- Opt-in crash and issue reports (no clips, no transcripts, no personal data).
- Performance checks: scrubbing under 200 ms, no dropped frames at 4K, bitrate drop within 5 seconds
  on a slow network.
