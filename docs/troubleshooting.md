# Troubleshooting

Find your problem below. If nothing here helps, [file a bug report](#how-to-file-a-good-bug-report).

- [Where the logs are](#where-the-logs-are)
- [Gatekeeper blocks the app](#gatekeeper-blocks-the-app)
- [Camera not found](#camera-not-found)
- [Viewfinder is black](#viewfinder-is-black)
- [Record does nothing after using the viewfinder](#record-does-nothing-after-using-the-viewfinder)
- [Backup fails](#backup-fails)
- [ffmpeg missing](#ffmpeg-missing)
- [Live stream drops or will not start](#live-stream-drops-or-will-not-start)
- [Sign-in fails](#sign-in-fails)
- [Publishing fails](#publishing-fails)
- [Practice finds no speech](#practice-finds-no-speech)
- [Shot list cannot plan](#shot-list-cannot-plan)
- [Agent Link requests fail](#agent-link-requests-fail)
- [How to file a good bug report](#how-to-file-a-good-bug-report)

## Where the logs are

Kshan writes errors it shows you, and any crash inside its core, to:

```
~/Library/Logs/Kshan/kshan.log
```

Each line is `<time> [context] message`. To open it: in Finder press Shift-Command-G, paste
`~/Library/Logs/Kshan`, and open `kshan.log` in TextEdit or Console.

The Agent Link audit log is inside the app: **Agents** screen → **Request history (audit log)…** (see
[Agent Link](agent-link.md)).

## Gatekeeper blocks the app

"Kshan can't be opened because Apple cannot check it for malicious software", or the app does not
open at all.

Kshan is not notarized by Apple yet. Open it once, then go to **System Settings → Privacy & Security**
and click **Open Anyway** next to the Kshan message. Details in
[Getting started](getting-started.md#first-launch-open-anyway).

If you see "Kshan is damaged and can't be opened", the download may be incomplete. Download the DMG
again. Each release also has a `.sha256` file you can compare with `shasum -a 256 Kshan-<version>.dmg`.

Kshan needs Apple silicon and macOS 14 or later. It does not run on Intel Macs yet.

## Camera not found

The status bar says "No camera connected", or the Camera and Live screens say to plug in the GoPro.

1. On the camera, set **Preferences → Connections → USB Connection** to **GoPro Connect**, not MTP.
   This is the most common cause.
2. Turn the camera on before or right after plugging it in, and wait a few seconds.
3. Use a USB-C cable that carries data. Many charging cables do not. Plug straight into the Mac
   rather than through a hub if you can.
4. Click the reconnect button (circular arrow) at the right of the status bar.
5. Check that macOS sees the camera's network: open **System Settings → Network**. A new interface
   should appear while the camera is plugged in, and in Terminal `ifconfig | grep "inet 172.2"`
   should print an address starting with `172.20` to `172.29`. Kshan finds the camera at the `.51`
   address on that network, port 8080.
6. If macOS asked whether Kshan may find devices on your local network and you declined, allow it in
   **System Settings → Privacy & Security → Local Network**.
7. A VPN or firewall tool that takes over all network traffic can hide the camera's network. Pause
   it and try again.
8. Kshan is developed against the GoPro HERO12 Black. Other models may not respond the same way;
   please report what you see.

## Viewfinder is black

The Camera screen says "Waiting for picture…" and stays black.

- The first time the viewfinder starts, macOS asks whether ffmpeg may accept incoming network
  connections. Click **Allow**. If you denied it, open **System Settings → Network → Firewall →
  Options** and allow incoming connections for `ffmpeg` (inside Kshan.app), or turn the firewall off
  briefly to test.
- Kshan restarts the stream by itself up to 3 times if no picture arrives within about 4 seconds.
  If it still stays black, click **Stop viewfinder**, wait a few seconds, then **Start viewfinder**.
- The viewfinder uses the camera's webcam mode, which sends video to the Mac on UDP port 8554. Quit
  other apps that use the GoPro as a webcam (for example GoPro Webcam) or that listen on that port.
- Kshan only accepts the video stream from the camera's USB network (or from the Mac itself). That
  is on purpose, so other devices on your Wi-Fi cannot inject video.
- Make sure ffmpeg is available: see [ffmpeg missing](#ffmpeg-missing).

## Record does nothing after using the viewfinder

The camera cannot record while it is in webcam mode. Kshan stops the viewfinder before recording and
retries once if the camera refuses. If Record still fails, click **Stop viewfinder**, wait a few
seconds, and press **Record** again. As a last resort, unplug the camera, turn it off and on, and
plug it back in.

## Backup fails

Read the message under **Back up** and the error lines in the report.

- **"Not enough space on …: needs … plus 2 GB headroom"**: the destination, or the Mac's own disk
  (clips are staged in `~/Library/Application Support/Kshan/staging` one at a time), is too full.
  Free space or choose another destination.
- **"folder not found"**: the external drive is not connected, or the folder was moved or renamed.
  Connect the drive, or remove the destination and add it again.
- **Network drive (NAS)**: click **Test**. Check the network address format `smb://host/share/folder`, the user name
  and password, and that the Mac and the NAS are on the same network. Try connecting in Finder
  (Go → Connect to Server) with the same URL.
- **Cloud storage (S3)**: click **Test**. Check the server address (endpoint, with `https://`), bucket, region and keys, and that the
  key may list, read, write and delete objects in the bucket.
- **"went offline, remaining clips stay pending"** or **"N clips still to copy (cannot reach it right
  now)"**: the destination
  could not be reached during the run. Nothing is lost. Run the backup again when it is back.
- **Size or checksum mismatch**: a copy that does not read back the same as the camera file is not
  counted. Run the backup again. If it keeps happening on one destination, check that disk or the
  network to it.
- **Stopped**: you clicked **Stop**. Run it again; verified clips are skipped.

Kshan never deletes clips from the camera during a backup.

## ffmpeg missing

Errors such as "ffmpeg error", "No such file" when exporting, or an encoder not found.

The release DMG includes its own `ffmpeg` and `ffprobe` in `Kshan.app/Contents/MacOS/`. If you built
Kshan from source without running `scripts/build-ffmpeg-lgpl.sh`, the app falls back to Homebrew's
ffmpeg (`brew install ffmpeg`) or the first `ffmpeg` on your PATH. To use a specific binary, set
`CAMHUB_FFMPEG` and `CAMHUB_FFPROBE` (see [Building](building.md#environment-variables)).

Kshan encodes only with Apple's VideoToolbox (`h264_videotoolbox`, `hevc_videotoolbox`). An ffmpeg
built without VideoToolbox cannot export.

## Live stream drops or will not start

**Will not start**

- **"upload too slow (… Mbps) for any stream"**: your upload cannot carry even one 480p stream.
  Use a faster connection or fewer platforms.
- **"no stream key for …"**: paste and save the key on the Live screen.
- **"no stream URL for x"**: the X server URL is not set yet. See
  [X Live](accounts-setup.md#x-live).
- **Instagram**: the URL and key change for every broadcast. Paste fresh ones from Live Producer.
- **"stream URL must start with rtmp:// or rtmps://"**: check the URL you pasted.
- The camera must be connected. Live uses the camera's 1080p webcam mode. The Camera screen's
  viewfinder stops when you leave that screen, so the two do not run at once.

**Drops or turns yellow or red**

- Each platform's dot is green when it keeps up, yellow when it is slightly behind or reconnecting,
  and red when it is far behind, failed or paused. Kshan lowers that platform's bitrate within a
  few seconds when the connection is slow and raises it again after 30 steady seconds.
- A failed platform restarts by itself after a short wait (1, 2, 5, 10, then 30 seconds). The other
  platforms keep streaming.
- Click **Measure speed** before going live for a fresh plan. A wired connection is more stable than
  Wi-Fi. Close other uploads (cloud sync, backups to S3) while streaming.
- Watch the camera temperature on the Live screen. A hot camera can shut down mid-stream.
- The incoming-connections prompt for ffmpeg applies here too: see
  [Viewfinder is black](#viewfinder-is-black).

## Sign-in fails

Use **Test sign-in** in Settings → Publishing accounts. It runs the whole sign-in and tells you
whether it worked and why not.

- **Nothing happens after approving in the browser**: Kshan waits up to 5 minutes for the browser to
  come back to the sign-in return address (default `http://127.0.0.1:47863/callback`). Click **Sign in…**
  again and finish within that time. Browser extensions that block local addresses can get in the
  way.
- **"port 47863 is already in use by another app"**: another program holds the port. Quit it, or
  change **Return address port** in Settings → Publishing accounts, click **Save**, and register
  the new sign-in return address in your X and Meta apps.
- **"redirect_uri_mismatch", "URL blocked" or a callback error**: the platform did not accept
  Kshan's sign-in return address (callback URL). For YouTube, make sure the OAuth client type is **Desktop app**. For
  Instagram (Meta) and X, the registered URL must match the one in Settings exactly: `http`, not
  `https`; `127.0.0.1`, not `localhost`; the same port; and `/callback` with no trailing slash. Use
  the **Copy** button. See [Accounts setup](accounts-setup.md#the-sign-in-return-address-callback-url).
- **X sign-in works but posting fails**: posting video through the X API needs a paid API plan.
- **"access_denied" or missing permission**: add your account as a test user (Google) or app
  role (Meta), and check the app's permissions. See [Accounts setup](accounts-setup.md).
- **Client ID not saved**: paste the Client ID, click **Save**, then **Sign in…**.
- **You just want the clip online**: skip sign-in. Export in Edit & publish and use
  **Upload manually**.

## Publishing fails

Hover over **Retry** or **Cancel** on a failed job to see its error, or check the log file.

- Sign in again if a token was revoked.
- YouTube quota errors: wait for the daily quota to reset.
- X posting usually needs a paid API tier.
- Instagram needs a Business or Creator account linked to a Facebook Page.
- Jobs keep their progress. **Retry** continues an upload where it stopped.

## Practice finds no speech

- "Take saved, but no speech was heard": speak up and keep the microphone uncovered. **Record a take**
  uses the camera's microphone; the Live director uses the Mac's microphone.
- "Speech recognition is not allowed": turn on Kshan in **System Settings → Privacy & Security →
  Speech Recognition**.
- "On-device speech recognition is not available for this language": Kshan uses US English on the
  Mac only. Download it in **System Settings → Keyboard → Dictation**.
- The Live director also needs **Microphone** access, and **Camera** access when you use a Mac camera.
- Filler words like "um" and "uh" are often dropped by Apple's speech recognition, so filler counts
  can be lower than what you said.

## Shot list cannot plan

- **Plan shots** is disabled until a Claude key (Anthropic API key) is saved in **Settings → AI shot planning**.
- Errors from the API (invalid key, no credit, rate limit) are shown under the scene box and written
  to the log.
- **Check my clips** says there are no clips: download clips (Play full quality) or back them up to
  a folder on this Mac first. Only `.mp4` and `.mov` files on this Mac are checked.

## Agent Link requests fail

- **"Agent Link is off"**: open the **Agents** screen in the sidebar and turn on **Let my agents use
  Kshan**.
- **"request expired"**: nobody pressed Approve within 60 seconds. Keep Kshan open; the prompt only
  appears in the app.
- **Camera errors**: the same rules as [Camera not found](#camera-not-found) apply.
- More in [Agent Link](agent-link.md).

## How to file a good bug report

Open an issue on the project's GitHub repository with the **Bug report** template (Settings → About →
**Report a problem** opens it). For security problems, do not open a public issue; follow
[SECURITY.md](../SECURITY.md).

Include:

1. **What happened**: what you did, what you expected, and what happened instead.
2. **Steps to reproduce**, numbered, starting from opening Kshan.
3. **Kshan version**: Settings → About → Engine version.
4. **Mac and macOS version**: for example "MacBook Air M2, macOS 15.2".
5. **Camera model and camera software (firmware)**: shown in the status bar, for example
   "HERO12 Black connected · Camera software 2.30".
   For imported clips, the camera or drone that made them.
6. **The exact error text** shown in the app.
7. **Log lines** from `~/Library/Logs/Kshan/kshan.log` around the time of the problem.

Before you paste anything, remove private details: tokens, stream keys, API keys, your user name in
file paths, and GPS locations. Never attach footage or flight logs with real locations unless you are
happy for them to be public.
