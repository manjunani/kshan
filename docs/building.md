# Building from source

How to build Kshan, run the tests, regenerate the Swift bindings, build the bundled ffmpeg and cut
a release. For how the parts fit together, see [Architecture](architecture.md).

## Requirements

- A Mac with Apple silicon and macOS 14 or later.
- Xcode 16 or later (Swift 6 toolchain), with its command line tools (`xcodebuild`, `clang`, `make`).
- Rust, stable toolchain (`rustup` recommended).
- For development without the bundled build: Homebrew's ffmpeg (`brew install ffmpeg`). The core
  tests for export and highlights also call ffmpeg.
- Optional: `gpg`, so the ffmpeg build script can check the FFmpeg release signature.

## Build the app

```sh
scripts/build-ffmpeg-lgpl.sh   # once: builds the bundled LGPL ffmpeg into build/ffmpeg-lgpl (about 10 min)
scripts/build-app.sh           # builds the core, kshan-mcp and build/Kshan.app
open build/Kshan.app
```

`scripts/build-app.sh` does the following:

1. Runs `scripts/build-core.sh` (Rust core and Swift bindings, below).
2. `cargo build --release -p camhub-mcp` (the `kshan-mcp` binary).
3. `swift build -c release` in `app/`.
4. Assembles `build/Kshan.app`: the `Kshan` and `kshan-mcp` executables, `Info.plist`, the icon,
   `THIRD_PARTY_NOTICES.md` and `docs/privacy.md` (opened from Settings → About).
5. Copies `ffmpeg`, `ffprobe` and `BUILDINFO.txt` from `build/ffmpeg-lgpl/` when they exist. If they
   do not, it prints a warning and the app falls back to ffmpeg on the system (fine for development,
   not for a release).
6. Signs the bundle ad hoc (`codesign --sign -`).

`build/` and `vendor/` are git-ignored.

## Build the Rust core and Swift bindings

```sh
scripts/build-core.sh              # release (default)
PROFILE=debug scripts/build-core.sh
```

The script:

1. Builds `camhub_core` (static library and dylib) and the `uniffi-bindgen` tool.
2. Runs `uniffi-bindgen generate --library` on the dylib to produce the Swift file, C header and
   module map in `build/generated/`.
3. Packages the static library and headers as `build/CamHubCoreFFI.xcframework`, which
   `app/Package.swift` uses as a binary target.
4. Copies the generated Swift file to `app/Sources/CamHubCore/camhub_core.swift`.

### Regenerate the Swift bindings

Run `scripts/build-core.sh` after any change to an exported Rust item (`#[uniffi::export]`,
`uniffi::Record`, `uniffi::Enum`, `uniffi::Object`, `uniffi::Error`). Commit the updated
`app/Sources/CamHubCore/camhub_core.swift`; never edit it by hand. CI regenerates it and fails if the
committed file differs.

## Build only the app or the MCP server

```sh
cd app && swift build              # debug build of the SwiftUI app (needs build/CamHubCoreFFI.xcframework)
cargo build --release -p camhub-mcp   # target/release/kshan-mcp
```

## Run the tests

```sh
cargo test -p camhub_core
```

The tests run offline. They use recorded camera responses in `core/tests/fixtures/`, local mock
servers (camera, YouTube, Instagram, X, Claude API) and in-process fakes, and never contact a real
camera or service. Some tests need ffmpeg (bundled build, `CAMHUB_FFMPEG`, or Homebrew).

Run one area, for example Agent Link and the MCP server:

```sh
cargo test -p camhub_core --test mcp --test agentlink
```

### Performance checks

```sh
cargo test -p camhub_core --test performance -- --test-threads=1 --nocapture
```

These measure the budgets from the roadmap and print the numbers they saw:

- **Scrubbing under 200 ms:** median wall time of a random-access seek plus decoding the frame
  that lands there, after warmups. Scrubbing itself is an AVPlayer seek in the app, which cannot
  run in a Rust test; this seek-and-decode is the equivalent core-side work and also pays the
  ffmpeg process start, so it is the conservative side.
- **No dropped frames at 4K:** a generated 3840x2160 30 fps clip must decode completely (every
  frame counted) in no more wall time than its own duration, so a player never has to drop a
  frame to stay in sync.
- **Bitrate drop within 5 seconds:** the live supervisor, on a manual clock ticked once a second
  as in the app, must lower the bitrate within 5 seconds of the upload turning slow.

They run on their own in the `perf` CI job (serially, with `--nocapture` so the measured values
are in the log). The median, not the worst sample, is checked for scrubbing, so one slow moment
on a shared runner does not fail the build; all samples are printed.

Note the fixtures are generated at test time (VideoToolbox on macOS, like the other test clips),
so a 4K clip is synthetic testsrc2 footage at a fixed bitrate, not a real camera file: the check
guards decode throughput and frame counts, not camera-specific encoding artifacts.

Before sending a pull request, also run `swift build` in `app/`. See
[CONTRIBUTING.md](../CONTRIBUTING.md).

### Continuous integration

`.github/workflows/ci.yml` runs on every push to `main` and every pull request, on `macos-15`:

- **Rust core and MCP server:** installs ffmpeg with Homebrew, runs `cargo test -p camhub_core`,
  builds `camhub-mcp`, and runs `cargo audit`.
- **Performance checks:** installs ffmpeg with Homebrew and runs the `performance` test binary
  above, serially and with `--nocapture`, on its own runner.
- **SwiftUI app:** runs `PROFILE=debug scripts/build-core.sh`, checks that
  `app/Sources/CamHubCore/camhub_core.swift` has no uncommitted changes, then `swift build` in `app/`.

## Build the LGPL ffmpeg

Kshan ships its own `ffmpeg` and `ffprobe`, built from the official FFmpeg source as LGPL-2.1 with
VideoToolbox and without x264, x265 or any GPL or non-free part.

```sh
scripts/build-ffmpeg-lgpl.sh            # download, verify, configure, build, install, verify
scripts/build-ffmpeg-lgpl.sh --verify   # re-run only the checks on an existing build
```

The script downloads the pinned FFmpeg release into `vendor/download/`, checks its SHA-256 (and its
signature when `gpg` is installed), builds into `build/ffmpeg-lgpl/`, writes `BUILDINFO.txt`, and
verifies that the result is LGPL, links only system libraries, and has every encoder, format, filter
and protocol Kshan uses. Never bundle Homebrew's ffmpeg: it is built with GPL parts.

Full details, configure flags and how to upgrade FFmpeg: [ffmpeg-build.md](ffmpeg-build.md).

## Environment variables

Kshan reads these at run time. They are mostly for tests and development; a normal user needs none.

| Variable | Used by | Effect |
|---|---|---|
| `CAMHUB_DATA_DIR` | core, `kshan-mcp` | Data folder instead of `~/Library/Application Support/Kshan`. The app and `kshan-mcp` must use the same one. |
| `CAMHUB_LOG_DIR` | core | Log folder instead of `~/Library/Logs/Kshan`. |
| `CAMHUB_FFMPEG` | core | Path of the `ffmpeg` binary. |
| `CAMHUB_FFPROBE` | core | Path of the `ffprobe` binary. |
| `CAMHUB_CAMERA_URL` | `kshan-mcp` | Fixed camera base URL (for example `http://172.2X.1YZ.51:8080`) instead of USB discovery. |
| `CAMHUB_APPROVAL_TIMEOUT_S` | `kshan-mcp` | Seconds to wait for Approve/Deny (default 60). |
| `CAMHUB_ANTHROPIC_URL` | core | Base URL of the Claude API (default `https://api.anthropic.com`). |
| `ANTHROPIC_API_KEY` | core | Anthropic API key, used only when none is saved in the Keychain. |
| `CAMHUB_GOOGLE_AUTH_URL`, `CAMHUB_GOOGLE_TOKEN_URL`, `CAMHUB_YOUTUBE_UPLOAD_URL` | core | YouTube sign-in and upload endpoints. |
| `CAMHUB_X_AUTH_URL`, `CAMHUB_X_TOKEN_URL`, `CAMHUB_X_API_URL` | core | X sign-in and API endpoints. |
| `CAMHUB_INSTAGRAM_AUTH_URL`, `CAMHUB_INSTAGRAM_TOKEN_URL`, `CAMHUB_INSTAGRAM_GRAPH_URL`, `CAMHUB_INSTAGRAM_RUPLOAD_URL` | core | Instagram (Facebook Login and Graph API) endpoints. |
| `CAMHUB_INSTAGRAM_VERSION` | core | Graph API version (default `v24.0`). |
| `PROFILE` | `scripts/build-core.sh` | `release` (default) or `debug`. |

ffmpeg lookup order when `CAMHUB_FFMPEG` / `CAMHUB_FFPROBE` are not set: next to the running
executable (`Kshan.app/Contents/MacOS/`), then Homebrew's install folders, then the first match on
`PATH`.

## Release process

Releases are built by `.github/workflows/release.yml` on a clean `macos-15` runner.

1. Update `CHANGELOG.md`, the version in `app/Resources/Info.plist` (`CFBundleShortVersionString`)
   and the crate versions as needed, and merge to `main`.
2. Tag the commit and push the tag:

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

3. The workflow then:
   - restores or builds the LGPL ffmpeg (cached by the build script's hash) and runs
     `scripts/build-ffmpeg-lgpl.sh --verify`;
   - runs `scripts/build-app.sh` with build-machine paths removed from the binaries;
   - makes `Kshan-<version>.dmg` (the app, an Applications link and `LICENSE.txt`) and its
     `.sha256` file;
   - creates the GitHub Release `v<version>` with `.github/release-notes.md` as notes, if it does
     not exist, and attaches the DMG, the checksum and the exact FFmpeg source tarball (for the LGPL
     source offer).

You can also run the workflow by hand from the Actions tab with a tag name; that creates a draft
release.

The DMG is signed ad hoc and not notarized, so users must use "Open Anyway" on first launch (see
[Getting started](getting-started.md#first-launch-open-anyway)). Developer ID signing and
notarization are on the [roadmap](../ROADMAP.md).

## Signing and notarization

Release builds are ad-hoc signed unless the repository has these GitHub Actions secrets. With them,
`.github/workflows/release.yml` signs every executable with a Developer ID (hardened runtime, entitlements
in `app/Resources/Kshan.entitlements`), then notarizes and staples the DMG using
`scripts/sign-and-notarize.sh`.

| Secret | What it is |
|---|---|
| `MACOS_CERT_P12` | The Developer ID Application certificate and key, exported as .p12, base64-encoded |
| `MACOS_CERT_PASSWORD` | The password used when exporting the .p12 |
| `MACOS_SIGN_IDENTITY` | The certificate name, e.g. `Developer ID Application: Example (TEAMID1234)` |
| `NOTARY_KEY_P8` | An App Store Connect API key (.p8), base64-encoded |
| `NOTARY_KEY_ID` | That key's ID |
| `NOTARY_ISSUER_ID` | The issuer ID shown on the App Store Connect API keys page |

