#!/usr/bin/env bash
# Builds the Rust core, the SwiftUI app, and assembles build/Kshan.app (ad-hoc signed).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
# Keep local build paths out of the binaries, like the release workflow does. Appended to any
# RUSTFLAGS already set. rustc applies the last matching prefix, so the more specific $ROOT
# comes after $HOME.
case "${RUSTFLAGS:-}" in
  *"--remap-path-prefix=$ROOT="*) ;;
  *) export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$HOME=~ --remap-path-prefix=$ROOT=." ;;
esac
scripts/build-core.sh
cargo build --release -p camhub-mcp
( cd app && swift build -c release -Xswiftc -debug-prefix-map -Xswiftc "$ROOT=." )
APP="build/Kshan.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp app/.build/release/Kshan "$APP/Contents/MacOS/Kshan"
# Sparkle.framework (automatic updates, docs/updates.md) from the SwiftPM binary artifact.
# ditto keeps the framework's symlinks intact.
SPARKLE_FW="$(find app/.build/artifacts -type d -path '*/Sparkle.xcframework/macos-*/Sparkle.framework' -prune -print | head -n 1)"
if [[ -z "$SPARKLE_FW" ]]; then echo "error: Sparkle.framework not found under app/.build/artifacts" >&2; exit 1; fi
mkdir -p "$APP/Contents/Frameworks"
ditto "$SPARKLE_FW" "$APP/Contents/Frameworks/Sparkle.framework"
# The binary loads @rpath/Sparkle.framework: point @rpath at Contents/Frameworks and drop
# absolute build-machine rpaths that SwiftPM adds.
RPATHS="$(otool -l "$APP/Contents/MacOS/Kshan" | awk '/LC_RPATH/{getline; getline; print $2}')"
while IFS= read -r rp; do
  if [[ "$rp" == /* && "$rp" == *PackageFrameworks* ]]; then
    install_name_tool -delete_rpath "$rp" "$APP/Contents/MacOS/Kshan"
  fi
done <<< "$RPATHS"
if ! grep -qx '@executable_path/../Frameworks' <<< "$RPATHS"; then
  install_name_tool -add_rpath '@executable_path/../Frameworks' "$APP/Contents/MacOS/Kshan"
fi
cp target/release/kshan-mcp "$APP/Contents/MacOS/kshan-mcp"
cp app/Resources/Info.plist "$APP/Contents/Info.plist"
cp THIRD_PARTY_NOTICES.md docs/privacy.md "$APP/Contents/Resources/"
cp app/Resources/Kshan.icns "$APP/Contents/Resources/Kshan.icns"
# Bundled LGPL ffmpeg/ffprobe; built by scripts/build-ffmpeg-lgpl.sh. Never ship the GPL Homebrew build.
FF="build/ffmpeg-lgpl/bin"
if [[ -x "$FF/ffmpeg" && -x "$FF/ffprobe" ]]; then
  cp "$FF/ffmpeg" "$FF/ffprobe" "$APP/Contents/MacOS/"
  cp build/ffmpeg-lgpl/BUILDINFO.txt "$APP/Contents/Resources/ffmpeg-BUILDINFO.txt" 2>/dev/null || true
else
  echo "warning: $FF/ffmpeg or ffprobe missing; the app will fall back to ffmpeg on PATH. Run scripts/build-ffmpeg-lgpl.sh" >&2
fi
# --deep also re-signs Sparkle's nested helpers (Autoupdate, Updater.app, XPC services).
codesign --force --deep --sign - "$APP" >/dev/null
echo "built $APP"
