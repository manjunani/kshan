#!/usr/bin/env bash
# Builds the Rust core as a static library, generates the Swift bindings with UniFFI
# and packages both as build/CamHubCoreFFI.xcframework for the Swift package in app/.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROFILE="${PROFILE:-release}"
# Note: do not export MACOSX_DEPLOYMENT_TARGET here. On this toolchain it also applies to
# build-time proc-macro libraries and produces dylibs that fail to load ("mis-aligned LINKEDIT").
# The resulting "built for newer macOS" linker warnings are harmless on this Mac.
cd "$ROOT"

FLAG=""; [ "$PROFILE" = "release" ] && FLAG="--release"
if [ "$PROFILE" = "release" ]; then
  # Keep local build paths out of the binaries, like the release workflow does. Appended to any
  # RUSTFLAGS already set. rustc applies the last matching prefix, so the more specific $ROOT
  # comes after $HOME.
  case "${RUSTFLAGS:-}" in
    *"--remap-path-prefix=$ROOT="*) ;;
    *) export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$HOME=~ --remap-path-prefix=$ROOT=." ;;
  esac
fi
cargo build -p camhub_core $FLAG
cargo build -p uniffi-bindgen

# Honour a shared CARGO_TARGET_DIR (relative paths are taken from the repo root).
TARGET="${CARGO_TARGET_DIR:-target}"
LIB="$TARGET/$PROFILE/libcamhub_core.a"
DYLIB="$TARGET/$PROFILE/libcamhub_core.dylib"
GEN="build/generated"
rm -rf "$GEN" build/CamHubCoreFFI.xcframework
mkdir -p "$GEN/headers"

# Library mode reads the UniFFI metadata from the compiled library.
"$TARGET"/debug/uniffi-bindgen generate --library "$DYLIB" --language swift --out-dir "$GEN"

mv "$GEN"/*.h "$GEN/headers/"
# Swift Package Manager wants the module map named module.modulemap.
cat "$GEN"/*.modulemap > "$GEN/headers/module.modulemap"
rm -f "$GEN"/*.modulemap

xcodebuild -create-xcframework -library "$LIB" -headers "$GEN/headers" \
  -output build/CamHubCoreFFI.xcframework >/dev/null

cp "$GEN"/camhub_core.swift app/Sources/CamHubCore/camhub_core.swift
echo "built build/CamHubCoreFFI.xcframework and app/Sources/CamHubCore/camhub_core.swift"
