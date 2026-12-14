# Roadmap

What is planned for Kshan. Each item has a GitHub issue; comment there or open a new
[feature request](https://github.com/manjunani/kshan/issues/new/choose). Pull requests welcome.

## Install and reach

- Developer ID signing and Apple notarization, so the app opens without "Open Anyway".
- Post-quantum update signatures: an ML-DSA-65 signature next to the Ed25519 one (hybrid), checked by
  the app before an update installs.
- Intel Mac support (universal build, including the bundled ffmpeg).
- Homebrew cask: `brew install --cask kshan`.
- Accessibility: VoiceOver labels for camera controls and the timeline, keyboard shortcuts, Reduce Motion.
- Translations (Spanish, German, Japanese, Hindi to start).

## Bring your own agent

- More MCP tools: import, export, highlights and trim, all behind the same approvals.
- Agent editing studio: more edit steps (captions, speed, music bed) on top of today's trim, reorder
  and 9:16 reframe.
- Agent crew: more roles (captions, thumbnail, music bed), custom role lists per job, and publishing
  a job to Instagram and X as well as YouTube.

## Storage and backup

- Back up from an SD card reader or a drone without the camera connected.
- Folder rules for backups (by date, trip or camera).
- Native Google Drive, Dropbox and OneDrive destinations.
- SFTP and WebDAV destinations.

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
- Publishing without your own developer apps (a shared, verified sign-in). Later, once enough people
  use publishing; today each user signs in with their own free developer app.
- Live: a cloud relay option (one upload, the server fans out to every platform).

## Practice coach

- Count filler words ("um", "uh") with an on-device speech model; Apple speech drops them today.

## Companions

- Apple Watch remote: record, stop, presets, battery and heat, with haptic Live director cues.
- iPhone companion: library, remote viewfinder, and approvals on the go.

## Quality

- Keep live stream keys off the ffmpeg command line.

- Opt-in crash and issue reports (no clips, no transcripts, no personal data).
- Performance checks: scrubbing under 200 ms, no dropped frames at 4K, bitrate drop within 5 seconds
  on a slow network.

## Done recently

- 0.1.3: backups go straight from the camera to every chosen destination at once and are checked;
  redesigned Backup page with Free up space on the camera; backup tools for agents; SD cards and
  folders moved into Library; new look; lighter on the Mac.
- 0.1.2: plain language on every screen, help tips and a glossary.
- 0.1.1: Agents screen with copy-paste setup, agent editing studio, one prompt for many agents with
  YouTube upload after your approval, fixed sign-in return address with a setup guide, Upload manually,
  build provenance.
