# Changelog

All notable changes are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/),
and versions follow [Semantic Versioning](https://semver.org/).

## [0.1.8] - 2026-12-14

### Added
- Library, SD cards and folders: pick several clips (checkbox, ⌘-click, ⇧-click or **Select all**)
  and hand them to an agent in one go with **Edit with an agent (N)…**, the same as for camera clips.
- Automatic updates: **Kshan → Check for Updates…** and **Settings → Updates** (check daily, on by
  default; download and install automatically, off by default). Updates must carry the Kshan EdDSA
  signature; see [docs/updates.md](docs/updates.md).
- Back up from an SD card reader, a drone's card or any folder, with no camera connected: a
  **Back up from** picker on the Backup page, **Back up (N)** and backup chips in Library's card view,
  backed-up files moved to the Trash on request, and a banner offering to add a newly inserted card.
- Kshan as its own agent harness: **Agents → Rules** (Allow / Ask me / Never per tool, per agent, with
  a daily GB limit, quiet hours and allowed backup places), **Recipes** (When → Then automations,
  three ready ones, off by default), **Timeline** (one feed with Undo), and new MCP tools
  `list_sources`, `add_source`, `remove_source`, `list_library`, `export_clip`, `list_recipes`,
  `set_recipe_enabled` and `get_rules`.

### Security
- Agent names cannot borrow more rights: an agent's own rules can only be stricter than the rules
  for everyone, the daily limit for everyone counts all agents together (a new name does not reset
  it), and names that look like a recipe, like you or like Kshan are shown as "unknown agent".
- Renders and exports count an estimate against the daily limit before they run, checked and
  counted in one step, so parallel calls cannot slip past it; the real size replaces it after.
- Adding a folder: the approval shows the real folder (links resolved, hidden characters removed);
  the whole disk, your home folder, its Library and system folders are refused, and a folder
  already added is refused instead of being changed.
- Export approvals show the full real path of the source clip; clips that are links to non-video
  files are refused, and ffmpeg reads agent-supplied clips as local files only.
- Before a clip is deleted from the camera, its backup copy on a folder or SMB share is checked on
  disk again (right file, right size).
- The released `kshan-mcp` ignores `CAMHUB_DATA_DIR`, so a client cannot point it at rules and
  approvals of its own.
- Release workflow: the update signing key is only handed to `sign_update`; openssl is set up in an
  earlier step without it.

### Fixed
- Sidebar groups (Media, Create, Share, Agents, Settings) no longer collapse when their title is
  clicked, so pages like Camera and Publish can no longer disappear from the sidebar.

## [0.1.7] - 2026-12-14

### Changed
- One meaning of "backed up" everywhere: a clip is **Backed up** in Library and on the Backup page only
  when every switched-on destination has a checked copy; **On 1 of 2** shows when only some do.
- One switch per destination: the switch on a destination card now decides where backups go, both
  the ones you start and automatic ones (the separate automatic-backup setting is gone).
- Picked clips are shared between Library and the Backup page.

### Fixed
- Checks on GitHub now run as one job, so a run needs one Mac build machine instead of two and no longer gets stuck in the queue as often.
- An interrupted backup to a folder or network drive (app quit or crashed, cable pulled) no longer
  starts the clip again from the beginning: the next backup checks the part already copied and
  continues from there. Leftover half-copies (".part" files) are removed once their clip is safely
  backed up, or after a day when they belong to no clip on the camera.

## [0.1.6] - 2026-12-14

### Added
- Backup page: **Free up camera space…** lists every camera clip with a checked copy on all the
  destinations you picked, all ticked, and deletes them from the camera after one confirmation.
- Video job page: **Copy job ID** to hand a job to your agent.
- Library: **Edit with an agent…** in a video's detail (camera clips and SD card or folder clips)
  and in the bar for picked camera clips. Say what the video should be (or click an example), pick
  Wide 16:9, Vertical 9:16 or Square 1:1, then let a connected agent do it or, with a Claude key,
  let Kshan do it now. Camera clips are copied to this Mac first. Backed-up copies have the button too.
- Video job page on the Agents screen (click a job): each role's work in plain words, the plan with
  start and end times, reorder and remove, total length against the length asked for,
  **Check and save**, **Render video** with progress, play, **Reveal in Finder**, **Publish…** and
  **Cancel job…**. It refreshes every 3 seconds while open and the job is active.
- Built-in crew: Kshan's own Claude finds the moments, plans the cut (checked, one retry), writes
  the title and description and checks the plan, as "Kshan (built-in)". It never renders or uploads.
- Edit plans and video jobs accept the square 1:1 shape (1080×1080).

### Changed
- A cancelled video job refuses claims, results, renders and uploads from agents.

## [0.1.5] - 2026-12-14

### Changed
- Backup page: each destination card has a **…** button with **Test connection**, automatic backups
  on or off, **Show in Finder** and **Remove destination…**. Removing asks first and keeps the files
  already copied there.

## [0.1.4] - 2026-12-14

### Fixed
- Library: the clip grid was squeezed to one column because the preview panel always took up room.
  The panel now opens only when you pick a clip and closes with its **×** button or Esc, so the grid
  uses the full window.

## [0.1.3] - 2026-12-14

### Added
- Backup page redesigned: a card per destination with a switch to choose where this backup goes,
  showing online or not reachable, free space and last copy. Right-click a card for
  **Test connection**, **Use in automatic backups** / **Leave out of automatic backups**,
  **Show in Finder** and **Remove**. An **Add a destination** card offers **Folder or drive**,
  **Network drive** and **Cloud (S3)**.
- Clip list on the Backup page with a thumbnail, name, date, size and a chip per chosen destination;
  filter **Not backed up** / **All** / **Backed up**; **Select all** (⌘A), click and Shift-click to
  pick; a bottom bar with **Back up all new clips** or **Back up N selected** (⌘B) showing the count,
  size and destinations.
- Live progress per destination with speed and time left, plus **Pause**, **Resume** and **Stop**.
- **Activity** list on the Backup page: what you and your agents did.
- When a backup finishes, a popup shows copied, already safe and failed, and offers
  **Free up space on the camera**: the clips that now have a checked copy on every chosen
  destination, all ticked, with **Delete N from camera…** and a confirmation. Clips without a checked
  copy are never offered.
- Agent Link backup tools: `list_destinations`, `backup_status`, `start_backup`, `backup_progress`,
  `cancel_backup` and `delete_from_camera`. `delete_from_camera` never deletes by itself: it creates
  a request you approve or decline on the Backup page.
- Library sources on the left: **Clips on the camera**, **SD cards and folders** (SD cards, USB
  drives and folders of clips from DJI, Insta360 or other cameras, with the highlight finder in the
  clip detail) and **Backed-up copies**.
- Library picking: click, ⌘-click, Shift-click, a checkbox on hover and **Select all** (⌘A); a
  floating bar with **Back up (N)** (⌘B) and **Delete from camera (N)…**; right-click a tile for
  **Back up**, **Reveal backup**, **Pick** and **Delete**.
- **Keep it safe** card in the clip detail with a **Back up** button and progress.
- Keyboard shortcuts: ⌘1 to ⌘9 switch pages; ⇧⌘R starts and stops recording.

### Changed
- Backups copy each clip straight from the camera to every chosen destination at the same time, with
  no copy on the Mac's own disk first, then read each copy back and check its size and SHA-256.
  Only one backup runs at a time.
- The Import screen is gone; its features now live in Library under **SD cards and folders**.
- Library tiles show **Backed up** or **Not backed up**.
- New look on every page. The sidebar starts with a camera card and groups pages as Media, Create,
  Share, Agents and Settings.

### Fixed
- The app could freeze or slow the Mac when loading many thumbnails. At most 2 load at once, and
  they are cached.
- The app could freeze or slow the Mac during background work and video processing. Background work
  and ffmpeg now run at low priority.
- The app could slow the Mac while the viewfinder was open. It now uses the Mac's video hardware at
  12 fps.
- The app could fill the Mac's disk with downloaded clips. The downloads folder is capped at 20 GB;
  the oldest downloads are removed first, and Practice takes are kept.
- The app log could grow without limit. It now rotates at 5 MB.

## [0.1.2] - 2026-12-13

### Docs
- README opens with a 26-second tour recorded with a GoPro HERO12 connected, plus screenshots of
  Library, Agents, Backup and Settings (clip previews blurred).

### Added
- Help tips: a small **?** next to every remaining technical term opens a short, plain-English
  explanation (what it is, why you would want it, an example). All explanations live in one place
  in the app so the wording stays consistent.
- [Glossary](docs/glossary.md): every technical word in the app and the docs, in alphabetical order,
  explained in plain English. Linked from the README, docs/README.md, the user guide, getting started
  and accounts setup.
- Add-destination sheets now open with a title and one sentence on what a folder, network drive or
  cloud storage is and what you need.

### Changed
- Plain-language pass over every screen for people new to the technology. Notable renames:
  **Add NAS (SMB)…** → **Add network drive (NAS)…**; **Add S3 storage…** → **Add cloud storage (S3)…**;
  **Share URL** → **Network address**; **Endpoint** → **Server address (endpoint)**; **Path prefix** →
  **Folder inside the bucket**; **Callback URL** → **Sign-in return address**; **Callback port** →
  **Return address port**; **MCP server** → **Connection for AI apps (MCP)**; **Audit log…** →
  **Request history (audit log)…**; **Preset** → **Shooting mode**; **Sync clock** → **Set camera clock**;
  **Preview (LRV)** → **Quick preview**; **Run queue** → **Start uploads**; **Set to playhead** →
  **Use current position**; **Export trimmed / vertical** → **Export wide (16:9)… / Export tall (9:16)…**;
  **Settings → AI** → **Settings → AI shot planning**, with the key called **Claude key (Anthropic API key)**;
  **Firmware** → **Camera software**; "SD card" → "camera's memory card"; "wpm" → "words/min".
- Publish queue statuses read Waiting, Preparing video, Uploading, Site is processing, Done, Failed
  and Cancelled.
- The agent approval banner names the action in words (for example "wants to record a clip") instead
  of the tool name, and video job roles show waiting, working, done or stalled.
- Descriptions and empty states rewritten as short, everyday sentences. Docs updated so every quoted
  label matches the app.

### Fixed
- Accounts setup no longer says there is no field for the X live server address; it is in
  **Settings → Live streaming: server addresses**.

## [0.1.1] - 2026-12-13

### Added
- Publishing setup guide in Settings → Publishing accounts: a numbered checklist per platform,
  buttons that open the right developer console pages, the callback URL with a Copy button, and
  **Test sign-in**, which reports clearly whether sign-in worked.
- **Upload manually** in Edit & publish: after an export, shows the file in Finder and opens the
  YouTube, Instagram or X upload page. No account or API needed.
- **Callback port** setting (default 47863), stored in `publish.json`.
- Agent editing studio: Agent Link tools `find_highlights`, `propose_edit` and `render_edit`. An agent
  finds the best moments in local clips, proposes a non-destructive edit plan (16:9 or 9:16, up to 20
  segments and 10 minutes), and Kshan renders it into the exports folder only after you approve.
- Agents screen lists recently rendered edits with Show in Finder.
- Agent crew: one prompt, many agents, ending in a YouTube upload. New Agent Link tools
  `start_video_job`, `get_video_job`, `claim_task`, `submit_task` and `publish_video`, plus the MCP
  prompt `one_prompt_video`. Your agent client runs a scout, an editor, a writer and a reviewer in
  parallel on one shared video job. Claims go stale after 15 minutes; every write checks the job's
  version, so agents never overwrite each other. `publish_video` uploads the rendered edit through
  the publish queue only after the reviewer passed it and you tap Approve (private by default).
- `render_edit` accepts a `job_id` to render that job's editor plan.
- Agents screen shows video jobs with each role's status and agent name.

### Changed
- Sign-in now uses a fixed callback URL, `http://127.0.0.1:47863/callback`, instead of a random port,
  so X and Meta accept it once registered. If the port is busy, sign-in fails with an error that
  names the port and says how to change it.
- `scripts/build-app.sh` and release builds of `scripts/build-core.sh` strip local build paths from
  the binaries, like the release workflow.

### Fixed
- The publish queue no longer deletes a source file kept in the exports folder after uploading it.

### Security
- Release builds carry a signed build provenance attestation (`gh attestation verify`), workflow
  actions are pinned to commit hashes, and local build paths are stripped from the binaries.

## [0.1.0] - 2026-12-12

### Added
- First public release of the source code under GPL-3.0-or-later.
- Library, Camera, Practice, Shot list, Backup, Publish, Live and Settings screens; full USB-C control for the GoPro HERO12.
- Import from SD card, folders and USB drives for any camera; DJI flight logs; Insta360 flat MP4.
- Bundled LGPL ffmpeg build; all encoding through Apple VideoToolbox.
- Agent Link: local MCP server (`kshan-mcp`) so your own AI agents can use the camera with approval.
- Community files: code of conduct, contributing guide, security policy, support, issue templates.
