#!/usr/bin/env bash
# Builds the LGPL-2.1 ffmpeg + ffprobe that ship inside Kshan.app (R-073).
#
# - No --enable-gpl, no --enable-nonfree, no --enable-version3: the result is LGPL-2.1-or-later.
# - No x264/x265: Kshan encodes with Apple VideoToolbox (h264_videotoolbox, hevc_videotoolbox).
# - Static ffmpeg libraries, so the two binaries depend only on /usr/lib and /System/Library.
#
# Source:  vendor/ffmpeg-src/ffmpeg-$VERSION   (git-ignored, kept for LGPL source offer)
# Output:  build/ffmpeg-lgpl/{bin,lib,include,share}, build/ffmpeg-lgpl/BUILDINFO.txt
# Usage:   scripts/build-ffmpeg-lgpl.sh            (build + verify)
#          scripts/build-ffmpeg-lgpl.sh --verify   (verify an existing build only)
# See docs/ffmpeg-build.md.
set -euo pipefail

VERSION="9.0.2"
TARBALL="ffmpeg-$VERSION.tar.xz"
URL="https://ffmpeg.org/releases/$TARBALL"
# Pinned after the first download on 2026-11-29 (signature verified with the key below).
SHA256="8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e"
# FFmpeg release signing key <ffmpeg-devel@ffmpeg.org>, https://ffmpeg.org/ffmpeg-devel.asc
SIGNING_KEY_FPR="FCF986EA15E6E293A5644F10B4322F04D67658D8"

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VENDOR="$ROOT/vendor"
DL="$VENDOR/download"
SRC_PARENT="$VENDOR/ffmpeg-src"
SRC="$SRC_PARENT/ffmpeg-$VERSION"
PREFIX="$ROOT/build/ffmpeg-lgpl"

CONFIGURE_FLAGS=(
  --prefix="$PREFIX"
  --arch=arm64 --target-os=darwin --cc=clang
  --extra-cflags=-mmacosx-version-min=13.0 --extra-ldflags=-mmacosx-version-min=13.0
  --disable-gpl --disable-nonfree --disable-version3
  --enable-static --disable-shared
  --disable-doc --disable-ffplay --disable-debug
  --disable-autodetect
  --enable-pthreads
  --enable-videotoolbox --enable-audiotoolbox
  --enable-securetransport
  --enable-zlib
  --disable-sdl2 --disable-xlib --disable-libxcb
)

die() { echo "error: $*" >&2; exit 1; }

fetch_and_verify() {
  mkdir -p "$DL"
  if [[ ! -f "$DL/$TARBALL" ]]; then
    echo "downloading $URL"
    curl -fsSL --proto '=https' -o "$DL/$TARBALL.part" "$URL"
    mv "$DL/$TARBALL.part" "$DL/$TARBALL"
  fi
  local got
  got="$(shasum -a 256 "$DL/$TARBALL" | awk '{print $1}')"
  if [[ -n "$SHA256" && "$got" != "$SHA256" ]]; then
    die "SHA-256 mismatch for $TARBALL: got $got, pinned $SHA256"
  fi
  [[ -n "$SHA256" ]] || echo "SHA-256 of $TARBALL: $got  (pin this in SHA256=)"

  if command -v gpg >/dev/null 2>&1; then
    curl -fsSL --proto '=https' -o "$DL/$TARBALL.asc" "$URL.asc"
    curl -fsSL --proto '=https' -o "$DL/ffmpeg-devel.asc" "https://ffmpeg.org/ffmpeg-devel.asc"
    # Private keyring inside vendor/, so the user's own keyring is never touched.
    local gh="$VENDOR/gnupg"
    mkdir -p "$gh"; chmod 700 "$gh"
    GNUPGHOME="$gh" gpg --batch --quiet --import "$DL/ffmpeg-devel.asc" 2>/dev/null
    GNUPGHOME="$gh" gpg --batch --status-fd 1 --verify "$DL/$TARBALL.asc" "$DL/$TARBALL" 2>/dev/null \
      | grep -q "^\[GNUPG:\] VALIDSIG $SIGNING_KEY_FPR " \
      || die "gpg signature check failed for $TARBALL (expected key $SIGNING_KEY_FPR)"
    echo "gpg: good signature from $SIGNING_KEY_FPR"
  else
    echo "gpg not found: relying on the pinned SHA-256 only"
  fi
}

extract() {
  [[ -f "$SRC/configure" ]] && { echo "source tree present: $SRC"; return; }
  mkdir -p "$SRC_PARENT"
  # Untrusted archive: list it first, refuse absolute paths and '..', extract into a fresh directory.
  if tar -tJf "$DL/$TARBALL" | grep -Eq '(^/|(^|/)\.\.(/|$))'; then
    die "$TARBALL contains absolute or '..' paths"
  fi
  local tmp
  tmp="$(mktemp -d "$SRC_PARENT/extract.XXXXXX")"
  tar -xJf "$DL/$TARBALL" -C "$tmp" --no-same-owner --no-same-permissions
  [[ -f "$tmp/ffmpeg-$VERSION/configure" ]] || die "unexpected archive layout"
  mv "$tmp/ffmpeg-$VERSION" "$SRC"
  rmdir "$tmp"
}

build() {
  cd "$SRC"
  echo "configure ${CONFIGURE_FLAGS[*]}"
  ./configure "${CONFIGURE_FLAGS[@]}"
  make -j"$(sysctl -n hw.ncpu)"
  rm -rf "$PREFIX"
  make install
  # Keep only the source tree and the install prefix (disk is limited).
  make clean
  cd "$ROOT"
}

write_buildinfo() {
  local info="$PREFIX/BUILDINFO.txt"
  {
    echo "FFmpeg $VERSION, LGPL-2.1-or-later build for Kshan (R-073)"
    echo "Built:   $(date -u +%Y-%m-%dT%H:%M:%SZ) on $(sw_vers -productName) $(sw_vers -productVersion) $(uname -m)"
    echo "Source:  $URL"
    echo "Source SHA-256: $SHA256"
    echo "Signing key:    $SIGNING_KEY_FPR"
    echo "Compiler: $(clang --version | head -1)"
    echo
    echo "Configure line:"
    echo "  ./configure ${CONFIGURE_FLAGS[*]//$ROOT/<repo>}"
    echo
    echo "ffmpeg -buildconf:"
    "$PREFIX/bin/ffmpeg" -hide_banner -buildconf | sed "s|$ROOT|<repo>|g"
    echo
    echo "ffmpeg -L (license):"
    "$PREFIX/bin/ffmpeg" -hide_banner -L | head -3
    echo
    echo "SHA-256 of binaries:"
    (cd "$PREFIX/bin" && shasum -a 256 ffmpeg ffprobe)
  } > "$info"
  echo "wrote $info"
}

verify() {
  local ff="$PREFIX/bin/ffmpeg" fp="$PREFIX/bin/ffprobe" fail=0
  [[ -x "$ff" && -x "$fp" ]] || die "binaries missing under $PREFIX/bin"
  local conf; conf="$("$ff" -hide_banner -buildconf)"
  for bad in "--enable-gpl" "--enable-nonfree" "libx264" "libx265"; do
    if grep -q -- "$bad" <<<"$conf"; then echo "FAIL: buildconf contains $bad"; fail=1; fi
  done
  "$ff" -hide_banner -L | grep -q "Lesser General Public License" \
    || { echo "FAIL: ffmpeg -L does not report LGPL"; fail=1; }

  for b in "$ff" "$fp"; do
    local bad_libs
    bad_libs="$(otool -L "$b" | tail -n +2 | awk '{print $1}' | grep -Ev '^(/usr/lib/|/System/Library/)' || true)"
    if [[ -n "$bad_libs" ]]; then echo "FAIL: $(basename "$b") links non-system libraries: $bad_libs"; fail=1; fi
  done

  # Everything Kshan's ffmpeg arguments rely on (core/src/edit.rs, viewfinder.rs, live/rtmp.rs, shotlist.rs).
  local enc dec mux dmx flt prt
  enc="$("$ff" -hide_banner -encoders)"; dec="$("$ff" -hide_banner -decoders)"
  mux="$("$ff" -hide_banner -muxers)";   dmx="$("$ff" -hide_banner -demuxers)"
  flt="$("$ff" -hide_banner -filters)";  prt="$("$ff" -hide_banner -protocols)"
  need() { # kind list name
    grep -Eq "^ [A-Z. ]{2,8} ([a-z0-9_]+,)*$3([ ,]|$)" <<<"$2" || { echo "FAIL: missing $1 $3"; fail=1; }
  }
  for e in h264_videotoolbox hevc_videotoolbox aac mjpeg; do need encoder "$enc" "$e"; done
  for d in h264 hevc aac mjpeg mp3 pcm_s16le; do need decoder "$dec" "$d"; done
  for m in mp4 mov mpegts flv image2pipe null; do need muxer "$mux" "$m"; done
  for m in mov mpegts flv image2pipe mjpeg; do need demuxer "$dmx" "$m"; done
  need "input device" "$("$ff" -hide_banner -devices)" lavfi
  for f in scale crop pad fps format aformat setsar volume astats ametadata ebur128 concat aresample anullsrc testsrc sine; do
    need filter "$flt" "$f"
  done
  for p in file pipe udp rtmp rtmps tls tcp https; do
    grep -Eq "^  $p$" <<<"$prt" || { echo "FAIL: missing protocol $p"; fail=1; }
  done

  # Smoke test: 3 s testsrc + sine, h264_videotoolbox + aac, into mp4, then ffprobe it.
  local tmp; tmp="$(mktemp -d)"
  if "$ff" -hide_banner -loglevel error -nostdin -y \
      -f lavfi -i testsrc=size=1280x720:rate=30:duration=3 \
      -f lavfi -i sine=frequency=440:sample_rate=48000:duration=3 \
      -c:v h264_videotoolbox -b:v 4M -tag:v avc1 -pix_fmt yuv420p \
      -c:a aac -b:a 128k -movflags +faststart -progress pipe:1 "$tmp/smoke.mp4" >/dev/null; then
    local probe; probe="$("$fp" -v error -show_entries stream=codec_name:format=duration -of csv=p=0 "$tmp/smoke.mp4")"
    echo "smoke test ffprobe: $(tr '\n' ' ' <<<"$probe")"
    grep -q h264 <<<"$probe" && grep -q aac <<<"$probe" || { echo "FAIL: smoke output streams wrong"; fail=1; }
  else
    echo "FAIL: smoke encode (h264_videotoolbox + aac) failed"; fail=1
  fi
  rm -rf "$tmp"

  if (( fail )); then die "verification failed"; fi
  echo "verification passed: LGPL, no x264/x265, system-only dylibs, Kshan components present, smoke test ok"
  ls -lh "$ff" "$fp" | awk '{print $5, $NF}'
}

if [[ "${1:-}" == "--verify" ]]; then verify; exit 0; fi
fetch_and_verify
extract
build
write_buildinfo
verify
