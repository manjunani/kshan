# Kshan privacy

Kshan is a Mac app for your camera. It works on your Mac and sends nothing anywhere unless you
ask it to. This page says what stays on your Mac, what can leave it, and how to delete it.

## What stays on your Mac

All of this is stored only on your Mac and never uploaded by Kshan:

- your video clips, backups and exports
- audio recorded for practice takes
- transcripts (speech is turned into text on the Mac with Apple's Speech framework)
- eye-contact measurements (done on the Mac with Apple's Vision framework)
- clip labels and shot lists
- the Director's notes and suggestions
- the live viewfinder frame (`live_frame.jpg`), which only the local Agent Link helper can read

Backups go only to the destinations you add yourself: a folder or disk, a network share (SMB) or
your own S3-compatible storage.

## What is sent to Claude

Only when you ask for a shot list, Kshan sends the scene description you typed (text only) to
Anthropic's Claude API, using your own API key. No video, audio, frames or transcripts are sent.
Anthropic's own privacy policy covers that request.

## What goes to YouTube, Instagram and X

Only what you choose to publish: the video file you pick and the title, caption or post text you
write. Kshan signs in with each service's official sign-in page (Instagram through Facebook Login
for Business) and keeps the sign-in tokens in your Keychain. Each service's own privacy policy
covers what you publish there.

## Agent Link

Agent Link lets your own AI agents (any MCP client you connect) work with Kshan.

- It is **off by default**. Nothing can use it until you switch it on.
- Reading camera status or the clip list is allowed while it is on. Anything that takes a picture,
  or records (snapshot, record a clip) waits for you to press
  **Approve** in Kshan; if you do not answer, the request expires.
- Every request is written to an **audit log** you can read in Kshan: who asked, what, your
  decision and how much data was returned.
- Kshan does not send anything to an agent by itself: agents only get what they ask for and you allow.

## Secrets

Passwords, API keys and sign-in tokens are kept in the macOS **Keychain** under the service
`io.github.manjunani.kshan`, never in plain files.

## No analytics

Kshan has no analytics, no telemetry, no crash reporting service and no advertising.

The one regular request it makes is the update check: once a day (if **Check for updates
automatically** is on in Settings) it downloads a small file, `appcast.xml`, from GitHub Releases to
see whether a newer version exists. Like any web request, GitHub can see your IP address; Kshan sends
nothing else about you or your clips. Turn the check off in **Settings → Updates**. See
[Updates](updates.md).

## Deleting your data

1. Quit Kshan.
2. Delete the folder `~/Library/Application Support/Kshan` (settings, backup index, practice
   takes, transcripts, shot lists, Agent Link audit log and the live frame).
3. Open **Keychain Access**, search for `io.github.manjunani.kshan`, and delete those items (sign-in tokens,
   API keys, network share and storage passwords).
4. Your clips and backups stay where you put them (camera, disks, shares, storage); delete them
   there if you want them gone. Anything you published must be deleted on that service.
