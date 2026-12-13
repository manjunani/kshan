# Changelog

All notable changes are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/),
and versions follow [Semantic Versioning](https://semver.org/).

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
