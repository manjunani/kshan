# Getting started

This page takes you from download to your first verified backup.

## Requirements

- A Mac with Apple silicon (M1 or later). Intel Macs are not supported yet.
- macOS 14 (Sonoma) or later.
- A GoPro HERO12 Black for the camera features (Library, Camera, Backup, Live). Kshan is developed
  against this model. Other GoPro models may work but are not tested yet.
- A USB-C cable that carries data, not only power.
- Footage from any other camera or drone works in the **Import** screen without a GoPro.

## Install from the DMG

1. Download the latest `Kshan-<version>.dmg` from the project's GitHub Releases page (linked from the
   [main README](../README.md#download)).
2. Open the DMG and drag **Kshan** to **Applications**.
3. Open Kshan from Applications.

### First launch: "Open Anyway"

Kshan is not notarized by Apple yet, so macOS blocks the first launch.

1. Open Kshan once. macOS shows a message that it cannot check the app. Close the message.
2. Open **System Settings → Privacy & Security**.
3. Scroll to the Security section. Next to the message about Kshan, click **Open Anyway**.
4. Confirm with your password or Touch ID, then click **Open**.

You only need to do this once per installed version. If you prefer, you can
[build Kshan from source](building.md) instead.

### Permissions Kshan may ask for

macOS asks the first time a feature needs them. You can change them later in
System Settings → Privacy & Security.

| Permission | Asked when | Used for |
|---|---|---|
| Local Network | Kshan first talks to the camera | Talking to the GoPro over its USB network connection |
| Incoming connections (firewall) | The viewfinder starts the first time | Letting the bundled ffmpeg receive the camera's video stream. Allow it. |
| Speech Recognition | You analyse a practice take | Turning the take into text on this Mac |
| Microphone | You rehearse with the Live director | Recording your voice and measuring pace |
| Camera | You rehearse with a Mac camera | Using a built-in or USB camera instead of the GoPro |

## Connect a GoPro over USB-C

1. On the camera, go to **Preferences → Connections → USB Connection** and choose **GoPro Connect**
   (not MTP). Kshan talks to the camera over a small network that the GoPro creates on the USB cable;
   MTP mode does not create it.
2. Turn the camera on.
3. Plug the camera into the Mac with a data USB-C cable.
4. Open Kshan. Within a few seconds the status bar at the bottom shows a green dot,
   "HERO12 Black connected" (or your model name), the camera software (firmware) version, battery and
   free space on the camera's memory card.

Kshan checks for the camera every 5 seconds. If it does not appear, click the reconnect button
(circular arrow) at the right of the status bar, or see [Troubleshooting](troubleshooting.md#camera-not-found).

## Your first backup

1. Open **Backup** in the sidebar.
2. Under **Destinations**, click **Add folder or drive…**.
3. Enter a name (for example "External SSD"), click **Choose…** and pick a folder, then click **Add**.
4. Click **Test** next to the new destination. Kshan writes a small test file, reads it back and
   deletes it. A green check means the destination works.
5. Under **Back up**, click **Back up new clips**.

Kshan first checks free space. Every folder or NAS destination must have room for the clips plus 2 GB to spare. If there is not enough space, it tells you which
destination is short and copies nothing.

Each clip is read from the camera once and sent straight to every enabled destination that does not
have it yet, all at the same time (nothing is stored on the Mac on the way), then read back. A copy only counts when its size and SHA-256 checksum match the
camera file. Clips that already have a verified copy are skipped, so you can run the backup as often
as you like.

When it finishes you see "Copied N, already backed up N, failed N". In **Library**, each clip shows a
green badge for every destination that holds a verified copy, or an orange "Not backed up" badge.

To back up automatically each time you plug in the camera, turn on
**Back up new clips when the camera is plugged in** in the **Automatic** section. It is off by default.

NAS (SMB) shares and S3-compatible storage are covered in [Accounts setup](accounts-setup.md).

## Where your data lives

| What | Where |
|---|---|
| App data: settings, backup index, practice takes, shot lists, publish queue, Agent Link log | `~/Library/Application Support/Kshan` |
| Full-quality clips you download or play, and practice recordings | `~/Library/Application Support/Kshan/downloads` |
| Log file | `~/Library/Logs/Kshan/kshan.log` |
| Passwords, API keys, sign-in tokens, stream keys | macOS Keychain, the Mac's built-in password store (the service name is shown in Settings → About → Passwords and keys) |
| Backups | Only the destinations you add |
| Exports and reels | Wherever you save them |

Kshan never moves or deletes the original files on the camera unless you click
**Delete from camera…**. Folders you add in Import are read where they are and never changed.

To remove everything Kshan stores, follow "Deleting your data" in [Privacy](privacy.md#deleting-your-data).

## Next steps

- Learn every screen in the [User guide](user-guide.md).
- Set up YouTube, Instagram, X or cloud storage in [Accounts setup](accounts-setup.md).
- Look up any unfamiliar word in the [Glossary](glossary.md).
