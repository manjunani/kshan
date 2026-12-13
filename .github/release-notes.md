## Install

1. Download `Kshan-<version>.dmg`, open it, and drag **Kshan** to **Applications**.
2. This build is not notarized by Apple yet, so macOS blocks the first launch. Open Kshan once, then go to
   **System Settings → Privacy & Security** and click **Open Anyway** next to the Kshan message.
3. Plug in your GoPro over USB-C with the camera on. On the camera, set
   Preferences → Connections → USB Connection to **GoPro Connect**.

Requires a Mac with Apple silicon (M1 or later) and macOS 14 or later.

Check the download is genuine (needs the GitHub CLI):
`gh attestation verify Kshan-<version>.dmg -R manjunani/kshan`

Changes: see [CHANGELOG.md](https://github.com/manjunani/kshan/blob/main/CHANGELOG.md).
Source code for the bundled LGPL ffmpeg is attached to this release.
