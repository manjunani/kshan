# Glossary

Plain-English explanations of the technical words used in Kshan and in these docs, in alphabetical
order. In the app, the small **?** next to a term shows the same short explanation.

[16:9 and 9:16](#169-and-916) ·
[Access key ID](#access-key-id) ·
[Agent Link](#agent-link) ·
[AI agent](#ai-agent) ·
[API](#api) ·
[Audit log](#audit-log) ·
[Bitrate](#bitrate-kbps) ·
[Bucket](#bucket) ·
[Built-in crew](#built-in-crew) ·
[Checksum](#checksum-sha-256) ·
[Claude key](#claude-key-anthropic-api-key) ·
[Client ID](#client-id) ·
[Client secret](#client-secret) ·
[Cloud storage](#cloud-storage-s3) ·
[Codec](#codec-hevc-h264) ·
[Confidence ladder](#confidence-ladder) ·
[Developer app](#developer-app) ·
[Edit plan](#edit-plan) ·
[Export](#export) ·
[Eye contact](#eye-contact) ·
[ffmpeg](#ffmpeg) ·
[Filler words](#filler-words) ·
[Firmware](#firmware-camera-software) ·
[Flight log](#flight-log) ·
[Frame rate](#frame-rate-fps) ·
[Gatekeeper](#gatekeeper-and-notarization) ·
[GoPro Connect and MTP](#gopro-connect-and-mtp) ·
[Highlights](#highlights) ·
[Keychain](#keychain) ·
[Live director](#live-director) ·
[MCP](#mcp-connection-for-ai-apps) ·
[MP4 and MOV](#mp4-and-mov) ·
[NAS](#nas-network-drive) ·
[OAuth](#oauth) ·
[Open source](#open-source-gpl-and-lgpl) ·
[Port](#port) ·
[Prefix](#prefix-folder-inside-the-bucket) ·
[Preset](#preset-shooting-mode) ·
[Publish queue](#publish-queue) ·
[Quick preview](#quick-preview-lrv) ·
[Quota](#quota) ·
[Reel](#reel) ·
[Region](#region) ·
[Resolution](#resolution-picture-size) ·
[RTMP](#rtmp-and-rtmps) ·
[Scope](#scope-permissions) ·
[SD card](#sd-card-memory-card) ·
[Secret key](#secret-key) ·
[Server address](#server-address-endpoint) ·
[Sign-in return address](#sign-in-return-address-callback-url) ·
[SMB](#smb) ·
[stdio](#stdio) ·
[Stream key](#stream-key) ·
[Stream URL](#stream-url-server-address) ·
[Take](#take) ·
[Telemetry](#telemetry) ·
[Terminal](#terminal) ·
[Test user](#test-user) ·
[Token](#token-sign-in-token) ·
[Transcript](#transcript) ·
[Upload manually](#upload-manually) ·
[Upload speed](#upload-speed-mbps) ·
[Verified backup](#verified-backup) ·
[Video job](#video-job) ·
[Viewfinder](#viewfinder) ·
[Webcam mode](#webcam-mode) ·
[Words per minute](#words-per-minute) ·
[YouTube privacy](#youtube-privacy)

### 16:9 and 9:16

The shape of a video. Wide **16:9** suits YouTube, TVs and computer screens. Tall **9:16** fills a
phone held upright, as on Instagram Reels. Kshan calls them "wide" and "tall".

### Access key ID

Works like a user name for your cloud storage. You create it together with a
[secret key](#secret-key) on your provider's website. It lets Kshan in without your account password.

### Agent Link

The Kshan feature that lets your own [AI agents](#ai-agent) use the camera and your clips. It is off
by default. Anything that records, takes a picture, saves an edit or uploads waits for you to click
**Approve**. See [Agent Link](agent-link.md).

### AI agent

An AI assistant that can take steps for you, not just chat. Examples: Claude Desktop, Claude Code
and Cursor. Kshan asks you before an agent does anything important.

### API

Short for "application programming interface": a way for one app to talk to a website directly.
Kshan uses YouTube's, Instagram's and X's APIs to upload videos for you.

### Audit log

Kshan calls it the **Request history**. It lists every request an AI agent sent to Kshan: when,
which app, what it asked for and whether it was allowed.

### Bitrate (kbps)

How much data each second of video uses. Higher looks sharper but needs a faster connection. kbps
means thousands of bits per second; 6000 kbps is a good live stream at 1080p.

### Bucket

A named storage area in your [cloud storage](#cloud-storage-s3) account, like a main folder. You
create it on the provider's website first. Example: `my-gopro-backups`.

### Built-in crew

Kshan's own Claude doing the roles of a [video job](#video-job) for you: it finds the best moments,
plans the cut, writes the title and checks the plan. It uses your [Claude key](#claude-key-anthropic-api-key).
It never saves or uploads the video; you do that.

### Checksum (SHA-256)

A long code worked out from a file's contents, like a fingerprint. If two files have the same
checksum, they are the same. Kshan uses it to make sure each backup copy is complete.

### Claude key (Anthropic API key)

A secret code that lets Kshan use Claude, Anthropic's AI, on your account. Only Shot list uses it.
Create one at console.anthropic.com. Anthropic charges a small amount for each use.

### Client ID

The public name of your [developer app](#developer-app). The site shows it after you create the
app. You paste it into Kshan so the site knows Kshan is your app.

### Client secret

A password that belongs to your [developer app](#developer-app). Some sites give one, some do not.
Kshan keeps it in your [Keychain](#keychain).

### Cloud storage (S3)

Online storage you rent from a company and reach over the internet. S3 is a common standard that
many providers use. Examples: Amazon S3, Backblaze B2, Cloudflare R2 and Wasabi.

### Codec (HEVC, H.264)

The method used to squeeze video into a smaller file. **HEVC** (also called H.265) makes smaller
files at the same quality. **H.264** is older and plays almost everywhere.

### Confidence ladder

Six practice levels that build your comfort on camera step by step. Pass three takes at one level
to unlock the next. Each level asks for a slightly longer take.

### Developer app

A free registration you make once on the YouTube (Google), Meta or X developer website. It lets
Kshan post for you after you sign in. The website where you make it is often called a "developer
console" or "developer portal".

### Edit plan

The list of parts that make up an edited video: which clip, where each part starts and ends, and in
what order. Kshan makes the video from it; your clips are never changed.

### Export

Saves a finished copy of a clip as a new video file on your Mac, for example trimmed or cut to the
tall 9:16 shape. The original clip stays as it was.

### Eye contact

How much of the time you looked at the lens during a take. To a viewer, looking at the lens feels
like looking at them.

### ffmpeg

A free, widely used program for reading and converting video. Kshan includes a copy inside the app
to make previews, exports and live streams.

### Filler words

Words like "um", "uh" or "like" that fill a silence. A few are normal. Fewer usually sounds more
confident.

### Firmware (camera software)

The software built into the camera itself. Kshan shows its version in the status bar. GoPro sends
updates through its Quik phone app.

### Flight log

A file many drones save with each flight, often with the `.SRT` ending. It records height, speed and
position over time. Kshan shows the highest and fastest points.

### Frame rate (fps)

How many pictures a video shows each second. 60 fps looks smoother than 30 fps, and is better for
fast action.

### Gatekeeper and notarization

Gatekeeper is the macOS safety check that runs when you open a downloaded app. Apps that are not yet
"notarized" (checked by Apple) need one extra click, **Open Anyway**, the first time. See
[Getting started](getting-started.md#first-launch-open-anyway).

### GoPro Connect and MTP

Two ways a GoPro can talk over USB, set in the camera's menu. **GoPro Connect** lets Kshan control the
camera. **MTP** only shows the files, so Kshan cannot find the camera.

### Highlights

The most interesting moments in a clip, found on this Mac. Kshan scores each moment and lists the
best first. You tick the ones you like and make a [reel](#reel).

### Keychain

The built-in password store on every Mac. Kshan saves passwords, keys and sign-ins there, not in
ordinary files. Only your Mac account can read them. The **Keychain Access** app shows them.

### Live director

A practice mode that watches and listens while you talk. It speaks short tips, like "slow down",
through your speakers or headphones. It all runs on this Mac.

### MCP (connection for AI apps)

Short for Model Context Protocol: a common way for AI apps to use other apps. Kshan includes a small
helper program, `kshan-mcp`, for it. Once set up, an app like Claude Desktop can list your clips.

### MP4 and MOV

The two most common video file types. Cameras, phones and drones usually save one of them. Kshan
reads both.

### NAS (network drive)

Short for network-attached storage: a storage box on your home or office network. Every computer
on that network can save files to it. Example: a Synology or QNAP box next to your Wi-Fi router.

### OAuth

The standard "Sign in with…" process. You type your password on the site itself, so Kshan never
sees it. The site then gives Kshan a [token](#token-sign-in-token). PKCE is an extra safety step in
this process.

### Open source (GPL and LGPL)

Kshan's code is public, and anyone may read, change and share it. The **GPL** licence says changed
versions must stay open too. The **LGPL** is a similar licence used by [ffmpeg](#ffmpeg).

### Port

A numbered door on a computer that one program listens on. Kshan's sign-in uses port 47863 by
default. Change it only if another app already uses that number.

### Prefix (folder inside the bucket)

The folder inside a [bucket](#bucket) where Kshan puts your clips. Example: `gopro/` keeps everything
in a folder called gopro.

### Preset (shooting mode)

A saved group of camera settings, such as video, photo or time-lapse. Kshan calls it a **shooting
mode**. Picking one changes all those settings at once.

### Publish queue

The list of videos waiting to be prepared and uploaded. Kshan works through it one at a time, even
while you use other screens or after you restart the app.

### Quick preview (LRV)

A small, lower-quality copy the camera makes of each video, so you can skim it fast. GoPro calls it
an LRV file. **Play full quality** shows the real clip.

### Quota

A limit a site sets on how much you may use it each day. YouTube, for example, limits uploads per
project per day. If you hit it, wait a day.

### Reel

A short video made by joining moments you picked, one after another. Ready to share.

### Region

The part of the world where a cloud provider keeps your files, such as `us-east-1`. The provider shows
it next to the bucket. If unsure, keep the default.

### Resolution (picture size)

The number of dots (pixels) across and down the picture. 3840×2160 is called **4K**, 1920×1080 is
**1080p** and 1280×720 is **720p**. Bigger is sharper but makes larger files.

### RTMP and RTMPS

The usual way to send live video to sites like YouTube. A live [stream URL](#stream-url-server-address)
starts with `rtmp://` or, for the secure version, `rtmps://`.

### Scope (permissions)

A specific permission an app asks for when you sign in, such as "upload videos". You see the list on
the site's sign-in page before you approve.

### SD card (memory card)

The small card inside the camera that stores your clips. Deleting clips from it makes room for new
recordings.

### Secret key

Works like a password and goes with the [access key ID](#access-key-id). Providers often show it only
once, so copy it straight away. Kshan keeps it in your [Keychain](#keychain).

### Server address (endpoint)

The web address of your [cloud storage](#cloud-storage-s3) provider. Their website shows it in your
account. Example: `https://s3.us-west-004.backblazeb2.com`.

### Sign-in return address (callback URL)

After you sign in on a website, it sends you back to this address on your own Mac, so Kshan gets the
result. Sites call it a callback URL, callback URI or redirect URI. Kshan's is
`http://127.0.0.1:47863/callback`. X and Instagram need it copied exactly.

### SMB

The file-sharing language Macs and Windows PCs use on a network. A network drive address starts with
`smb://`, for example `smb://nas.local/share/GoPro`.

### stdio

Short for "standard input and output": a simple way for one program to talk to another on the same
computer. AI apps start `kshan-mcp` this way.

### Stream key

A secret code that tells a site which live stream is yours. Copy it from the site's live page, such
as YouTube Studio. Keep it private: anyone with it can stream to your channel.

### Stream URL (server address)

Where Kshan sends your live video. The site shows it next to the [stream key](#stream-key). It starts
with `rtmp://` or `rtmps://`.

### Take

One try at recording yourself in Practice. Kshan saves each take and shows how you did.

### Telemetry

Readings the camera records alongside the video, such as temperature, speed or position. Kshan uses
the temperature readings for its heat forecast.

### Terminal

The Mac app for typing commands. Find it in Applications > Utilities, or press Command-Space and type
Terminal.

### Test user

While your [developer app](#developer-app) is in testing, only accounts you add as test users can sign
in. Add your own account.

### Token (sign-in token)

A pass a site gives Kshan after you sign in, so you do not have to sign in every time. Kshan keeps it
in your [Keychain](#keychain). **Sign out** deletes it.

### Transcript

The words you said, written out. Kshan makes it on this Mac with Apple's speech recognition. Nothing
is sent online.

### Upload manually

The no-setup way to post. Kshan shows your exported file in Finder and opens the site's upload page.
You drag the file in yourself.

### Upload speed (Mbps)

How fast your internet can send data out. Going live on several sites needs enough for all of them
at once. Mbps means millions of bits per second.

### Verified backup

A backup copy that Kshan read back and compared with the original using a
[checksum](#checksum-sha-256). A verified copy is complete, so it is safe to delete the clip from the
camera.

### Video job

One video that several AI agents make together from a single request. Each agent takes a role:
finding moments, editing, writing or reviewing.

### Viewfinder

A live picture from the camera on your Mac screen, so you can line up the shot. It closes while the
camera records.

### Webcam mode

A GoPro mode that sends a live picture over USB, like a computer webcam. Kshan uses it for the
viewfinder and for live streaming. The camera cannot record in this mode.

### Words per minute

How fast you speak. Around 130 to 160 words a minute feels natural to most listeners.

### YouTube privacy

**Private:** only you can watch. **Unlisted:** anyone with the link can watch, but nobody can find it
by searching. **Public:** anyone can find and watch it.
