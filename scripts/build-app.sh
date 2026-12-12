#!/usr/bin/env bash
# Builds the Rust core, the SwiftUI app, and assembles build/Kshan.app (ad-hoc signed).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
scripts/build-core.sh
cargo build --release -p camhub-mcp
( cd app && swift build -c release )
APP="build/Kshan.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp app/.build/release/Kshan "$APP/Contents/MacOS/Kshan"
cp target/release/kshan-mcp "$APP/Contents/MacOS/kshan-mcp"
cp app/Resources/Info.plist "$APP/Contents/Info.plist"
cp THIRD_PARTY_NOTICES.md docs/privacy.md "$APP/Contents/Resources/"
cp app/Resources/Kshan.icns "$APP/Contents/Resources/Kshan.icns"
# Bundled LGPL ffmpeg/ffprobe (R-073); built by scripts/build-ffmpeg-lgpl.sh. Never ship the GPL Homebrew build.
FF="build/ffmpeg-lgpl/bin"
if [[ -x "$FF/ffmpeg" && -x "$FF/ffprobe" ]]; then
  cp "$FF/ffmpeg" "$FF/ffprobe" "$APP/Contents/MacOS/"
  cp build/ffmpeg-lgpl/BUILDINFO.txt "$APP/Contents/Resources/ffmpeg-BUILDINFO.txt" 2>/dev/null || true
else
  echo "warning: $FF/ffmpeg or ffprobe missing; the app will fall back to ffmpeg on PATH. Run scripts/build-ffmpeg-lgpl.sh" >&2
fi
codesign --force --deep --sign - "$APP" >/dev/null
echo "built $APP"
