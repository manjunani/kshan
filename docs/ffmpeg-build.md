# Bundled ffmpeg (LGPL build)

Kshan.app ships its own `ffmpeg` and `ffprobe` in `Contents/MacOS/` (R-073). They are built from
the official FFmpeg release source under LGPL-2.1-or-later, so Kshan can be sold closed-source.
Licence notices: `THIRD_PARTY_NOTICES.md`.

**Never ship the Homebrew ffmpeg.** It is built with `--enable-gpl --enable-libx264 --enable-libx265`
and is GPL. `scripts/build-app.sh` only copies `build/ffmpeg-lgpl/bin/*`; if those are missing it prints
a warning and the app falls back to ffmpeg on PATH, which is fine for development but not for a release.

## Rebuild

```bash
scripts/build-ffmpeg-lgpl.sh            # download, verify, configure, build, install, verify (~10 min on 8 cores)
scripts/build-ffmpeg-lgpl.sh --verify   # re-run only the checks on an existing build
scripts/build-app.sh                    # bundles the two binaries into build/Kshan.app
```

Needs Xcode command line tools (clang, make). No Homebrew packages and nothing system-wide.

What the script does:

1. Downloads `https://ffmpeg.org/releases/ffmpeg-9.0.2.tar.xz` into `vendor/download/` and checks it
   against the pinned SHA-256 (`8c3850283eb25fa026482078a04051e0be17347b09ef81a0849bec15a96e002e`).
   If `gpg` is installed it also checks the `.asc` signature against FFmpeg's release key
   `FCF986EA15E6E293A5644F10B4322F04D67658D8`, using a private keyring in `vendor/gnupg/`.
2. Refuses archive entries with absolute or `..` paths, extracts into a fresh directory and moves the tree
   to `vendor/ffmpeg-src/ffmpeg-9.0.2/`.
3. Configures, runs `make -j$(sysctl -n hw.ncpu)` and `make install` into `build/ffmpeg-lgpl/`, then
   `make clean` so only the source tree and the install prefix stay on disk.
4. Writes `build/ffmpeg-lgpl/BUILDINFO.txt`: version, source hash, configure line, `ffmpeg -buildconf`,
   SHA-256 of both binaries.
5. Verifies: `-buildconf` has no `--enable-gpl`, `--enable-nonfree`, `libx264` or `libx265`; `ffmpeg -L`
   says LGPL; `otool -L` lists only `/usr/lib` and `/System/Library`; every encoder, decoder, muxer,
   demuxer, filter and protocol Kshan uses is present; a 3 s testsrc + sine clip encodes with
   `h264_videotoolbox` + `aac` to mp4 and ffprobe reads it back.

`vendor/` and `build/` are git-ignored.

## Configure flags

```
--prefix=<repo>/build/ffmpeg-lgpl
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
```

- `--disable-autodetect` stops configure from picking up anything installed on the build Mac (Homebrew
  libraries included); only what is listed is enabled. `--enable-pthreads` is needed because threads are
  in the autodetect group.
- `--disable-version3` keeps the result LGPL-2.1 rather than LGPL-3.
- `--enable-securetransport` gives the `tls`/`https`/`rtmps` protocols through macOS Security.framework.
- `--enable-zlib` uses the system `/usr/lib/libz`.
- All of FFmpeg's own (LGPL) decoders, encoders, muxers, demuxers, filters and protocols stay enabled.

What Kshan relies on (from `core/src/edit.rs`, `viewfinder.rs`, `live/rtmp.rs`, `shotlist.rs`):
encoders `h264_videotoolbox`, `hevc_videotoolbox`, `aac`, `mjpeg`; decoders `h264`, `hevc`, `aac`;
formats `mp4`/`mov`, `mpegts`, `flv`, `image2pipe`, `lavfi`; protocols `file`, `pipe`, `udp`, `rtmp`,
`rtmps`; filters `scale`, `crop`, `pad`, `setsar`, `fps`, `format`, `aformat`, `aresample`, `concat`,
`anullsrc`, `volume`, `astats`, `ametadata`, `ebur128`; options `-progress pipe:1`, `-fps_mode`,
`-flvflags`. Not available by design: `libx264`, `libx265`.

## Source for LGPL compliance

The binaries in a given Kshan release are built from the unmodified `ffmpeg-9.0.2.tar.xz` at
https://ffmpeg.org/releases/ (SHA-256 above) with exactly the flags above. To meet the LGPL source offer:

- ship the LGPL-2.1 text and an FFmpeg notice with the app (THIRD_PARTY_NOTICES, R-074);
- state the version, the download URL, the hash and the configure line (the bundled
  `Contents/Resources/ffmpeg-BUILDINFO.txt` has all four);
- keep a copy of the tarball with each release (or host it next to the download) so the exact source
  stays available even if ffmpeg.org moves it.

Kshan never modifies FFmpeg's source. If a patch is ever needed, the patched source must be published too.

## Upgrading FFmpeg

Change `VERSION` in the script, clear `SHA256=""`, run it once: it prints the new hash after the
signature check passes. Pin that hash, delete the old `vendor/ffmpeg-src/ffmpeg-<old>/`, update this file
and rebuild.
