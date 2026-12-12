# Changelog

All notable changes are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/),
and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- Agent editing studio: Agent Link tools `find_highlights`, `propose_edit` and `render_edit`. An agent
  finds the best moments in local clips, proposes a non-destructive edit plan (16:9 or 9:16, up to 20
  segments and 10 minutes), and Kshan renders it into the exports folder only after you approve.
- Agents screen lists recently rendered edits with Show in Finder.

## [0.1.0] - 2026-12-12

### Added
- First public release of the source code under GPL-3.0-or-later.
- Library, Camera, Practice, Shot list, Backup, Publish, Live and Settings screens; full USB-C control for the GoPro HERO12.
- Import from SD card, folders and USB drives for any camera; DJI flight logs; Insta360 flat MP4.
- Bundled LGPL ffmpeg build; all encoding through Apple VideoToolbox.
- Agent Link: local MCP server (`kshan-mcp`) so your own AI agents can use the camera with approval.
- Community files: code of conduct, contributing guide, security policy, support, issue templates.
