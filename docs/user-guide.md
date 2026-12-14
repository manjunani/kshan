# User guide

Kshan has one window with a sidebar on the left and a status bar at the bottom. The sidebar starts
with a camera card, then groups the pages as Media, Create, Share, Agents and Settings. ⌘1 to ⌘9
switch between pages. This guide goes through every screen in sidebar order. Setup for online accounts is in
[Accounts setup](accounts-setup.md). New to a word? The [glossary](glossary.md) explains every term in
plain English. In the app, click the small **?** next to a term for a short explanation.

- [Status bar](#status-bar)
- [Library](#library) (with [Sources](#sources) and [Edit & publish](#edit--publish))
- [Camera](#camera)
- [Practice](#practice)
- [Shot list](#shot-list)
- [Backup](#backup)
- [Publish](#publish)
- [Live](#live)
- [Settings](#settings)
- [Agent Link](#agent-link)

## Status bar

Always visible at the bottom of the window.

- **Dot and message:** green with the camera model when a camera is connected, grey with
  "No camera connected" otherwise. Kshan checks every 5 seconds.
- **Camera software** (firmware) version, **battery %** and **free space** on the camera's memory card.
- **Recording** (red) while the camera records, and **Camera hot** when the camera reports overheating.
- **Temperature:** the highest temperature recorded in the newest clip (from the camera's own
  telemetry). Red when it is hot.
- **Auto-backup** progress, when automatic backup is on.
- **Reconnect** (circular arrow): looks for the camera again right away.

When an agent asks to use the camera through [Agent Link](#agent-link), an orange approval banner
appears at the top of every screen.

## Library

![The Library screen with clips from a GoPro (previews blurred)](images/library.png)

Shows your clips, newest first. The **Sources** list on the left picks where they come from.

### Sources

- **Clips on the camera:** everything on the camera's [memory card](glossary.md#sd-card-memory-card),
  with the camera connected over USB.
- **SD cards and folders:** clips from any camera or drone. Click to add an SD card, a USB drive or
  any folder of clips from DJI, Insta360 or other cameras. Files stay where they are; Kshan only
  reads them. Kshan looks up to 4 folders deep for `.mp4`, `.mov`, `.insv`, `.jpg`, `.jpeg` and
  `.dng` files (hidden files are skipped). Each added folder is listed with its path; removing it
  from Kshan leaves the files untouched.
- **Backed-up copies:** clips that have a [verified backup](glossary.md#verified-backup) on a folder,
  drive or mounted network drive. This works with the camera unplugged: pick a clip to play it, see
  when it was checked, and **Reveal in Finder**.

### Clips on the camera

- **Grid:** one tile per clip or photo with a thumbnail, file name, the camera's recording date and
  time, and size. Each tile shows **Backed up** or **Not backed up**.
- **Picking clips:** click a tile to pick it, ⌘-click to add or remove one, Shift-click to pick a
  range, or click the checkbox that appears when you point at a tile. **Select all** (⌘A) picks
  every clip.
- **Floating bar** (when clips are picked): **Back up (N)** (⌘B) backs up only those clips, and
  **Delete from camera (N)…** removes them after a confirmation.
- **Right-click a tile:** **Back up**, **Reveal backup**, **Pick** or **Delete**.
- **Refresh** (toolbar): reloads the list from the camera.

**Clip detail (right side)**

- **Player:** plays a small, lower-quality copy straight from the camera, so skimming is fast
  ([quick preview](glossary.md#quick-preview-lrv)). The tag above the buttons says
  **Quick preview** or **Full quality**.
- Resolution, frame rate, length and size.
- **Keep it safe:** shows whether the clip has a checked copy, with a **Back up** button and a
  progress bar while it copies.
- **Play full quality:** downloads the original file to
  `~/Library/Application Support/Kshan/downloads` with a progress bar, then plays it. If the file is
  already downloaded it plays at once.
- **Edit & publish…** (videos only): opens the editor described below.
- **Reveal in Finder:** shows the downloaded file. If it is not downloaded but a verified backup is
  on this Mac, the button is **Reveal backup in Finder**.
- **Delete from camera…:** removes the file from the camera's memory card after a confirmation. The
  dialog says whether a verified backup exists. Without one, the button reads
  **Delete without a backup**. Deleting cannot be undone.

### SD cards and folders

- **Grid:** one tile per file with a thumbnail, a source label (**DJI**, **Insta360**,
  **GoPro (SD card)** or **Folder**, worked out from file names, side files and the video's details),
  size, and a location icon when a DJI [flight log](glossary.md#flight-log) sits next to the clip.
- Insta360 `.insv` files show the note "360° file: export a flat MP4 from Insta360 Studio first" and
  cannot be played or analysed. Export a flat MP4 from Insta360 Studio and add that.

**Clip detail**

- Player, source, resolution, frame rate, length and size.
- **Flight log** (DJI clips with a `.SRT` file of the same name): maximum altitude, top speed and how
  many seconds were logged.
- **Find highlights:** looks for strong moments in the clip using its audio level ("loud moment")
  and, for DJI clips with a flight log, flight speed ("fast flight"). It returns up to 8
  [highlights](glossary.md#highlights) of 3 to 8 seconds each, best first, with a score. The top 3
  are ticked.
- Each highlight row: a tick box, start and end time, the reason, the score and **Play** (jumps the
  player to that moment).
- **Make reel from picked (N):** joins the ticked moments into one MP4 where you choose, then shows
  it in Finder.
- **Reveal in Finder:** shows the original file.

### Edit & publish

Opened from a video's detail in Library. Editing works on the full-quality file on the Mac.

- If the clip is not downloaded yet, click **Download** first (the camera must be connected).
- **Start / End sliders:** set where the trimmed clip starts and ends. **Use current position** takes
  the spot where the player is paused. Below them: the trimmed length and the original picture size
  and frame rate.
- **Publish to:** tick YouTube (wide 16:9), Instagram (tall 9:16) and X (wide 16:9) in any mix. A platform you have
  not signed in to shows "not signed in".
- **Part of the picture to keep in the tall video** (when Instagram is ticked): slides the tall 9:16
  window from the left to the right of the frame.
- **Title (YouTube)**, and one **caption** field per ticked platform. If the title is empty, the file
  name is used.
- **YouTube privacy:** Private, Unlisted (default) or Public.
- **Export wide (16:9)…:** saves the trimmed clip as a new file where you choose (HEVC, about the
  same quality as the original).
- **Export tall (9:16)…:** saves a 1080×1920 tall crop (H.264) where you choose.
- **Publish:** adds one job per ticked platform to the publish queue and starts it. Progress is on the
  [Publish](#publish) screen.
- **Upload manually** (no setup needed): after an export, one button per platform shows the file in
  Finder and opens the platform's upload page in your browser (YouTube Studio upload, instagram.com,
  the X post box). Drag the file in. No account link or API is used. The buttons stand out for
  platforms you have not signed in to, and before an export a note points to them.

All encoding uses Apple's VideoToolbox.

### Edit with an agent

Hands clips to AI agents to make one edited video. Open it from a video's detail (camera clips and
SD card or folder clips), or pick several camera clips and click **Edit with an agent…** in the bar
at the bottom.

- The sheet lists the picked clips. Camera clips that are not on this Mac yet are copied first.
- **What should the video be?** Type it, or click an example: "30-second highlight reel",
  "Vertical reel for Instagram with the best moments" or "Calm 1-minute recap".
- **Shape:** Wide 16:9, Vertical 9:16 or Square 1:1.
- **Let my connected agent do it:** starts a [video job](glossary.md#video-job). An AI app connected
  through Agent Link picks it up and splits the work. **Open the Agents page** to connect one.
- **Let Kshan do it now** (shown when a [Claude key](glossary.md#claude-key-anthropic-api-key) is
  set): starts the job and lets the [built-in crew](glossary.md#built-in-crew) do every role right
  away, with progress on the job page.

Either way Kshan opens the job page (see [Video job page](#video-job-page)). Nothing is saved as a
video or uploaded until you say so.

## Camera

Needs the camera connected.

- **Viewfinder:** **Start viewfinder** puts the camera in webcam mode (720p) and shows its live
  picture, with the frame rate next to the button. **Stop viewfinder** ends it and restores your
  preset. If no picture arrives within about 4 seconds, Kshan restarts the stream by itself (up to 3
  times).
- **Record / Stop recording** (⇧⌘R): starts and stops recording. The camera cannot record in webcam mode,
  so Record closes the viewfinder first. While recording, a red **REC** timer shows on the picture.
- **Photos:** set the shooting mode to a Photo mode, then press **Record** to take one.
- **Shooting mode** (preset): the camera's own saved settings, grouped as Video, Photo and
  Time-lapse. Picking one switches the camera. Disabled while recording.
- **Set camera clock:** sets the camera's date, time and time zone to the Mac's.
- **Overheat banner:** when the camera reports it is too hot, a red banner appears with a
  **Stop recording** button.
- **Forecast row:**
  - Heat: "About N min until it overheats", "Runs warm" or "Stays cool", learned from the
    temperature telemetry of your recent clips at the same resolution and frame rate. It appears
    after the camera has a clip of 20 seconds or more.
  - Battery: estimated minutes left, from how fast the battery has dropped while Kshan was open.

## Practice

A coach for talking to the camera. Everything is analysed on the Mac: speech is transcribed with
Apple's on-device speech recognition (US English), and eye contact is measured with Apple's Vision
framework. Nothing is uploaded.

- **Record a take** (needs the GoPro): starts recording. **Stop and analyse** stops it, downloads the
  new clip and analyses it.
- **Analyse a clip…:** pick any video file on the Mac to analyse instead.
- **Confidence ladder:** six levels, each with a target length:
  1. 10 s at your desk
  2. 30 s about your day
  3. 60 s about something you love
  4. 30 s standing, outdoors
  5. 60 s in a public place
  6. 2 min story, one take

  A take passes with at most 4 filler words per minute and at least 50% eye contact. Three passing
  takes at your level unlock the next one. The box shows your level, "N/3 passed" and a hint for
  the next unlock.
- **Rehearse with Live director (N s):** opens the rehearsal sheet (below).
- **Since your first take:** after two takes, shows the change in filler words per minute, words per
  minute, pauses longer than 2 seconds and eye contact. Green means better.
- **Takes:** every analysed take with its date, words per minute and fillers per minute.

**Take detail**

- Player, **Pace** (words per minute; 130 to 160 feels natural), **Filler words** per minute and in
  total, **Long pauses** (over 2 s) with the longest, and **Eye contact** (share of time looking at
  the lens).
- Which filler words you used and how often, and the full transcript.
- **Reveal in Finder** and **Delete take**.

### Live director

A rehearsal with spoken cues. The sheet shows the picture, the elapsed time against the target,
whether your face is "Looking at lens", "Looking away" or "No face", your word count and pace.

- **Camera:** "GoPro (USB)" or any Mac camera (built-in, USB webcam, Continuity Camera).
- **Start:** asks for speech recognition and microphone access the first time, then starts.
- While you talk, Kshan speaks short cues through the Mac's sound output, such as "Look at the lens",
  "You're out of frame", "Slow down a little", "Twenty seconds left, start wrapping up" and
  "Nice, keep going". Headphones such as AirPods work best.
- **Finish take:** ends the rehearsal. It also ends by itself 10 seconds after the target length.
  The take is saved to the downloads folder and analysed like any other take.
- **Close:** cancels without saving.

## Shot list

Plans the shots for a story, then checks which ones you already have.

- **Scene box and Plan shots:** describe the day or the story, then click **Plan shots**. Kshan sends
  only this text to Claude, using your own Anthropic API key, and gets back a titled plan of 5 to 10
  shots. Needs the key in Settings → AI shot planning; without it the screen says so.
- **Plans:** all your plans, newest first. Select one to open it.
- **Check my clips:** labels every video already on this Mac (downloaded clips and verified backups
  on this Mac) by looking at 3 frames of each with Apple's Vision framework, on the Mac. Then each
  shot is matched to the best clip.
- **Shot list:** each shot with its name, purpose and a tip. A green check and the clip name when a
  clip matches; "Missing — get this shot before you leave" in orange when none does. The header
  shows "N of M shots covered".
- **Arrange:** joins the matched clips in shot order into one 1920×1080 MP4 where you choose.
- **Trash button:** deletes the plan.

## Backup

![The Backup screen with folder, NAS and S3 destinations](images/backup.png)

- **Destination cards:** one card per place your clips can go. Each shows its name, whether it is
  online or not reachable, free space and when it last received a copy. The switch on the card
  decides whether backups go there, both the ones you start and automatic ones. A clip counts as
  **Backed up** (here and in Library) only when every switched-on destination has a checked copy;
  **On 1 of 2** means some do. Click **…** on the card (or right-click it) for **Test connection**
  (writes, reads back and deletes a small test file, then shows the result), **Show in Finder** and
  **Remove destination…** (asks first, then removes it from Kshan and its saved password; files
  already copied stay).
- **Picked clips are shared** between Library and the Backup page: pick clips in one, and they are
  still picked in the other.
- **Add a destination:** the last card. Choose **Folder or drive**, **Network drive (NAS)** or
  **Cloud storage (S3)**. A [network drive](glossary.md#nas-network-drive) is a storage box on your home or
  office network; [cloud storage](glossary.md#cloud-storage-s3) is online storage such as Backblaze
  B2 or Amazon S3. Setup for both is in [Accounts setup](accounts-setup.md#nas-smb).
- **Back up from:** above the clip list, choose **Camera (USB)** or any SD card, drone card or
  folder you added in Library (it says **not connected** when the card is out). With no camera
  connected, the page starts on the first card that is plugged in. Everything below works the same
  for a card: filters, picking, the bottom bar, progress and the finish popup.
- **Clips on the camera:** a list with a thumbnail, name, date and size for each clip, plus a chip
  for each chosen destination that shows whether that destination has a checked copy. Filter with
  **Not backed up**, **All** or **Backed up**.
- **Picking clips:** click a clip to pick it, Shift-click to pick a range, or **Select all** (⌘A).
- **Bottom bar:** **Back up all new clips** when nothing is picked, or **Back up N selected** (⌘B)
  when you have picked clips. It shows how many clips, their total size and which destinations they
  go to.
- **Progress:** while a backup runs, each destination shows its own progress, speed and time left.
  **Pause**, **Resume** and **Stop** control it. Only one backup runs at a time.
- **Automatic:** **Back up new clips when the camera is plugged in** runs one backup each time you
  connect the camera, to every destination marked for automatic backups, after the free-space check.
  Off by default.
- **Activity:** a list of recent backups and deletes, both yours and your agents'.

**When a backup finishes**

A popup shows how many clips were copied, how many were already safe and how many failed, with any
errors. It then offers **Free up space on the camera**: a list of the clips that now have a checked
copy on every chosen destination, all ticked. Untick any you want to keep, then click
**Delete N from camera…** and confirm. Clips without a checked copy on every chosen destination are
never offered.

**How a backup works:** first a free-space check (every folder or network drive needs room for the
clips plus 2 GB). Then each clip is copied straight from the camera to every chosen destination at
the same time; nothing is stored on the Mac's own disk on the way. Each copy is then read back and
its size and [checksum (SHA-256)](glossary.md#checksum-sha-256) compared with the camera file. Only
matching copies count as backed up. Clips that already have a checked copy are skipped, so you can
run a backup as often as you like. Clips keep the camera's folder and file names at the destination.
On S3, clips over 16 MB are sent in parts, and an interrupted upload resumes where it stopped.
If a backup to a folder or network drive is interrupted (Kshan quits, the Mac sleeps or the cable
comes out), the next backup picks up the clip where it stopped instead of starting it again.
Half-copied leftovers that can no longer be used are cleaned up on their own.

**Backing up an SD card or folder (no camera needed):** put the card in a card reader, add it in
Library (or click **Add card** on the banner that appears when a card with a DCIM folder is plugged
in; nothing is copied until you choose to). Then pick it under **Back up from**, or pick files in
Library's card view and click **Back up (N)**. Copies go to `<destination>/<card name>/<folders on
the card>`, for example `Backup/Untitled-1A2B3C4D/DCIM/100GOPRO/GX011483.MP4`: the name of the card
plus the start of its volume ID, so two cards both called "Untitled" never mix, and the same card
put in again is recognised. A folder on the Mac uses its folder name plus a short code. DJI flight
logs (.SRT) are copied with the videos. Each card file in Library shows **Backed up**, **On 1 of 2**
or **Not backed up**, by the same rule as camera clips. To free space, **Move backed-up files to
the Trash…** moves files that have a checked copy on every switched-on destination to the Trash on
that card; you can still put them back from the Trash, and the space frees up when you empty it.
Card copies and camera copies are tracked separately: a clip backed up from the camera and later
from its card in a reader is copied twice.

## Publish

The publish queue. Jobs come from Library → a clip → **Edit & publish…**.

- **Table:** clip, platform, title (or caption), status and actions.
- **Status:** Waiting, Preparing video, Uploading (with a progress bar), Site is processing, Done,
  Failed or Cancelled.
- **Open:** opens the published post or video when the platform returns a link.
- **Retry** (failed jobs) and **Cancel** (queued or failed jobs). Hover over the buttons of a failed
  job to see its error.
- **Start uploads / Pause:** starts or pauses the queue. Pausing keeps every job's state. Unfinished jobs
  resume the next time the queue runs, also after quitting and reopening Kshan. A failure in one job
  does not stop the others.

Each job first exports the trimmed clip (16:9 for YouTube and X, 9:16 for Instagram) to
`~/Library/Application Support/Kshan/exports`, then uploads it.

Publishing through the queue needs a sign-in with your own developer app on each platform. Settings →
Publishing accounts has a **Setup guide** per platform, the **Sign-in return address** (callback
URL) to register (with **Copy**)
and **Test sign-in**. See [Accounts setup](accounts-setup.md). Without a sign-in, use **Upload
manually** in Edit & publish.

## Live

Stream the camera to YouTube, Instagram and X at the same time, straight from the Mac. Needs the
camera connected.

- **Go live on:** a switch per platform, with its shape (Wide 16:9 for YouTube and X, Tall 9:16 for
  Instagram) and whether a stream key is saved ("Stream key saved" or "Stream key needed"). Your choice is remembered.
- **Instagram (this session only):** paste the **Server address (stream URL)** and **Stream key** from
  Instagram Live Producer. Kshan keeps them only until the stream ends.
- **YouTube / X stream key:** shown when a ticked platform has no saved key. Paste it and click
  **Save to Keychain**.
- **Video quality (set automatically):** **Measure speed** uploads 8 MB to a public speed test and shows your upload speed.
  Kshan then plans a resolution and bitrate per platform so all streams together use at most 80% of
  it, from 1080p at 6000 kbps down to 480p at 1000 kbps. If even the lowest rung does not fit, that
  platform shows "Paused: upload too slow".
- **Go Live:** measures upload speed if needed, puts the camera in 1080p webcam mode and starts one
  stream per platform. The button stays disabled until the camera is connected, at least one
  platform is on, and every ticked platform has its URL and key.
- **Live now:** each platform with a green, yellow or red dot, its current bitrate and a message,
  plus the camera temperature and a warning if the camera reports it is hot. When a platform's
  connection is slow, Kshan lowers its bitrate within a few seconds and raises it again after
  30 seconds of steady streaming. A platform that fails is restarted on its own after a short wait;
  the others keep going.
- **End stream:** stops every stream and takes the camera out of webcam mode.

## Settings

![Settings with the callback URL and per-platform publishing setup](images/settings.png)

- **Live streaming: how it is sent:** "Straight from this Mac" (one stream per platform from this
  Mac). "Through a cloud server" is shown as coming later and cannot be picked.
- **Live streaming: server addresses:** the YouTube server Kshan streams to, and a field for the X
  server address with **Save**.
- **AI shot planning:** paste your **Claude key** (Anthropic API key) and click **Save** (stored in the
  Keychain). **Remove** deletes
  it. Used only by Shot list planning.
- **Publishing accounts:** the **Return address port** and **Sign-in return address**, then per
  platform (YouTube, Instagram, X): **Client ID**, **Client secret**, **Save**, **Test sign-in**,
  **Sign in…** / **Sign out** and a **Setup guide**. Sign-in opens your browser. See
  [Accounts setup](accounts-setup.md).
- **Downloads:** **Full-quality copies on this Mac**: how many files are in the downloads folder
  and their size.
  **Show in Finder**, and **Clear downloads…**, which moves them to the Trash after asking (the
  originals stay on the camera and in your backups).
- **About:** engine version, the data folder, where passwords and keys are kept (the Keychain), buttons to open the
  open-source licences and the privacy page, and links to the source code, issue reporting and ways
  to support the project.

## Agent Link

Agent Link lets your own AI agents (any MCP client, such as Claude Code) use the camera through the
local `kshan-mcp` server. It lives on the **Agents** screen in the sidebar and is off by default.
Full details: [Agent Link](agent-link.md).

- **Let my agents use Kshan:** the main switch, saved as soon as you flip it. While it is off,
  every agent request fails with "Agent Link is off".
- **Connection for AI apps (MCP):** the path of the `kshan-mcp` helper program.
- **Set up an AI app:** copy-paste setup for Claude Code, Claude Desktop, Cursor and other AI apps
  (MCP), with the `kshan-mcp` path filled in.
- **Video jobs:** videos that several agents make together, with where each one stands and each
  role's status (waiting, working, done or stalled). Click a job to open its page.
- **Request history (audit log)…:** every agent request with time, AI app, action, decision (auto, approved, denied,
  expired, off or error), result size and a note.
- **Approval banner:** when an agent asks for a snapshot or to record a clip, an orange banner
  ("<caller> wants to take a snapshot from the camera", "… record a clip", and so on) appears above every screen with **Deny** and **Approve**. With no
  answer in 60 seconds, the request expires and nothing runs. The caller name is reported by the
  agent itself and is marked "(self-reported)".

Keep Kshan open while an agent uses it: the approval prompts only appear in the app.

### Video job page

- **Header:** the request, a status chip (waiting for an agent, agents at work, plan ready,
  rendered, published or cancelled), **All agents** (Esc) to go back and **Refresh** (⌘R). The page
  reads the job again every 3 seconds while it is open and the job is active.
- **The crew:** one row per role (Scout, Editor, Writer, Reviewer) with its state, the agent that
  took it and what it did in plain words. **Let Kshan do the open roles** runs the built-in crew on
  the roles no agent is working on; **Stop** gives them back.
- **The plan:** every part of the [edit plan](glossary.md#edit-plan) in order, with a small picture,
  the clip name, **Start** and **End** in seconds (type or use the arrows), its length, **↑** and
  **↓** to move it and the bin to remove it. Below: the total length next to the length the request
  asked for, and the shape. **Check and save** checks every part against its clip and saves your
  changes when they are fine; problems show in red. **Undo my changes** goes back to the saved plan.
  Saving your changes asks the reviewer to check again.
- **Title and description:** the writer's text and tags.
- **Video:** **Render video** makes one MP4 from the plan (your click is the approval; it is off
  while the plan has problems). Then play it, **Reveal in Finder** or **Publish…** (opens
  [Edit & publish](#edit--publish) for the new file).
- **Cancel job…:** agents can no longer work on the job, render it or upload it. Clips and any
  rendered video stay on this Mac.
