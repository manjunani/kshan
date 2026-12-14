# Automatic updates

Kshan updates itself with [Sparkle 2](https://sparkle-project.org) (MIT, version pinned in
`app/Package.swift`). This page explains what happens, how an update is checked before it is
installed, how to turn updates off, and the one-time setup the maintainer does.

## What you see

- **Kshan → Check for Updates…** looks for a new version now.
- **Settings → Updates**:
  - **Check for updates automatically** (on by default): Kshan asks GitHub once a day whether a
    newer release exists. When one does, a window shows the version and its notes, with
    **Install Update**, **Remind Me Later** and **Skip This Version**.
  - **Download and install automatically** (off by default): the update is downloaded quietly and
    put in place the next time you quit Kshan.
  - **Check now** and the version you are running.
- A build without the signing key set up (for example your own `swift run` or a build from a fork)
  shows "Updates are not set up in this build" and never checks.

## How an update is checked

1. **Feed over HTTPS.** Kshan reads
   `https://github.com/manjunani/kshan/releases/latest/download/appcast.xml`. The address is fixed in
   the app's `Info.plist` (`SUFeedURL`). GitHub always serves this file from the newest published
   release (drafts and pre-releases are skipped).
2. **EdDSA signature.** The release workflow signs every DMG with a private Ed25519 key that exists
   only in the maintainer's login Keychain and in the repository secret `SPARKLE_ED_PRIVATE_KEY`.
   The matching public key is built into the app (`SUPublicEDKey`). Sparkle downloads the DMG and
   refuses to install it unless its signature checks out with that public key. Someone who could
   change the feed or swap the download still cannot get a different file installed.
   Before the feed is published, the workflow itself checks the signature against the public key in
   the app it just built, so a key mismatch never reaches users.
3. **Build provenance.** Every DMG also carries a GitHub attestation that it was built by this
   repository's release workflow from a specific commit. You can check any download by hand, see
   [SECURITY.md](../SECURITY.md#check-that-a-download-is-genuine).

What is sent: an ordinary HTTPS request to github.com (your IP address and a user agent with the
app name and version). Sparkle's optional system profile is off; nothing about your camera, clips
or accounts is sent.

## Turn updates off

Switch off **Settings → Updates → Check for updates automatically**. Kshan then only looks for
updates when you choose **Check for Updates…**. The same setting from Terminal:

```sh
defaults write io.github.manjunani.kshan SUEnableAutomaticChecks -bool NO
```

You can always download a release by hand from
[GitHub Releases](https://github.com/manjunani/kshan/releases) instead.

## Maintainer: one-time setup

Do this once. The private key never goes into the repository, a chat or a log.

1. Get Sparkle's tools (they come with the Swift package):

   ```sh
   cd app && swift package resolve
   SPARKLE_BIN="$PWD/.build/artifacts/sparkle/Sparkle/bin"
   ```

2. Make the key pair. The private key is stored in your login Keychain; the command prints the
   public key.

   ```sh
   "$SPARKLE_BIN/generate_keys" --account kshan-updates
   ```

   Keep a backup of the private key (for example in your password manager). If it is lost,
   installed copies can never be updated automatically again; users would have to download a new
   version by hand.

3. Put the private key into the repository secret, through a private temporary file that is
   deleted right away:

   ```sh
   KEYFILE="$(mktemp -d)/sparkle_key"
   "$SPARKLE_BIN/generate_keys" --account kshan-updates -x "$KEYFILE"
   gh secret set SPARKLE_ED_PRIVATE_KEY -R manjunani/kshan < "$KEYFILE"
   rm -f "$KEYFILE"
   ```

4. Put the public key into `app/Resources/Info.plist`, replacing `REPLACE_WITH_PUBLIC_ED_KEY`:

   ```sh
   "$SPARKLE_BIN/generate_keys" --account kshan-updates -p     # prints the public key only
   ```

   Commit that change through a pull request. The public key is not secret.

5. Release as usual (`docs/building.md`, "Release process"). The release workflow signs the DMG,
   checks the signature against the app's public key, and uploads `appcast.xml` next to the DMG.
   If the secret is missing or does not match, the release still goes out, with a warning and
   without `appcast.xml`.

The first release that contains the public key cannot update itself from an older build: copies
from before that release have no key and must be updated by hand once. From then on updates are
automatic.

## Notes and limits

- **Version numbers.** Sparkle compares `CFBundleVersion` (the build number). Raise it with every
  release, together with `CFBundleShortVersionString`, or installed copies will not see the update.
- **Ad-hoc signing.** Until Kshan has a Developer ID, releases are ad-hoc signed. Updates still
  install, and the EdDSA signature is what protects them. Because each ad-hoc build has a new code
  identity, macOS may ask again for camera, microphone or Keychain access after an update.
- **Developer ID later.** When `scripts/sign-and-notarize.sh` starts signing with a Developer ID it
  must also sign Sparkle's nested code (`Sparkle.framework/Versions/B/XPCServices/*.xpc`,
  `Autoupdate`, `Updater.app`, then the framework) before the app, or notarization fails.
- **Not sandboxed.** Kshan is not a sandboxed app, so Sparkle's installer launcher service and XPC
  settings are not needed.
