# Changelog

All notable changes are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/),
and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- Performance checks in CI: scrubbing seek and decode median under 200 ms, 4K decode with no
  dropped frames at real-time speed, and live bitrate drop within 5 seconds on a slow network
  (`core/tests/performance.rs`, `perf` CI job).

## [0.1.0] - 2026-12-12

### Added
- First public release of the source code under GPL-3.0-or-later.
- Library, Camera, Practice, Shot list, Backup, Publish, Live and Settings screens for the GoPro HERO12.
- Import from SD card, folders and USB drives for any camera; DJI flight logs; Insta360 flat MP4.
- Bundled LGPL ffmpeg build; all encoding through Apple VideoToolbox.
- Agent Link: local MCP server (`kshan-mcp`) so your own AI agents can use the camera with approval.
- Community files: code of conduct, contributing guide, security policy, support, issue templates.
