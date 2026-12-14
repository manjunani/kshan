# Security policy

Kshan controls a camera, stores platform tokens in the macOS Keychain, and runs a local MCP server
(`kshan-mcp`) that lets AI agents use the camera after you approve each sensitive action. Please
report security problems privately.

## Supported versions

Kshan is young. Only the latest release (and `main`) gets security fixes.

| Version | Supported |
|---|---|
| Latest release | Yes |
| Older releases | No, please update |

## How to report

Use GitHub's **Report a vulnerability** button on this repository's
[Security tab](https://github.com/manjunani/kshan/security) (private vulnerability reporting).
Please do not open a public issue for security problems.

Include what you found, how to reproduce it, and the Kshan version. You should get a first reply
within 7 days. Once a fix is released you will be credited in the release notes, unless you prefer
not to be.

## Check that a download is genuine

Every release is built by GitHub Actions on a clean GitHub runner, never on a personal machine.
Each release has two checks you can run yourself:

1. **Checksum.** Compare the DMG with its `.sha256` file:

   ```bash
   shasum -a 256 -c Kshan-<version>.dmg.sha256
   ```

2. **Build provenance.** GitHub signs a record that the DMG was built by this repository's
   release workflow from a specific commit. Check it with the GitHub CLI:

   ```bash
   gh attestation verify Kshan-<version>.dmg -R manjunani/kshan
   ```

   If this fails, do not open the file. Releases from v0.1.1 onward carry this record.

## Automatic updates

Kshan installs an update only when it passes the checks in [docs/updates.md](docs/updates.md):

- The update feed comes over HTTPS from this repository's latest GitHub Release.
- Every update DMG is signed with an Ed25519 (EdDSA) key. The public key is built into the app, and
  Sparkle refuses an update whose signature does not match it. The private key lives only in the
  maintainer's Keychain and in the release workflow's encrypted secret.
- The same DMG carries the build provenance attestation above.

You can turn automatic checks off in **Settings → Updates**. Reports about ways to get an update
installed without a valid signature are in scope.

How the build is protected:

- Workflow actions are pinned to exact commit hashes, so a changed third-party action cannot
  change the build. Dependabot proposes updates as pull requests.
- `main` only changes through pull requests that pass CI.
- Signing keys live only in GitHub's encrypted repository secrets and are used only by the release
  workflow.
- Workflows get the least permissions they need.

## In scope

- Ways for an agent or another local process to use `kshan-mcp` tools that need approval
  (`snapshot`, `record_clip`) without the user approving them.
- Leaks of Keychain secrets, OAuth tokens or stream keys to logs, files or the network.
- Publishing, uploading or streaming without the user's approval.
- Path traversal or command injection through camera-supplied file names, metadata or imports.
- Problems in how Kshan talks to the camera over the USB network or to platform APIs.

## Known limitations

- While a live stream runs, the RTMP URL with the stream key is passed to ffmpeg on its command line,
  so other users of the same Mac can see it with `ps`. Use a stream key you can reset after streaming
  on a shared Mac.
- Approval prompts show the name an MCP client reports about itself, marked "(self-reported)"; it is
  not verified.

## Out of scope

- Bugs in GoPro firmware, ffmpeg or platform APIs themselves (report those upstream).
- Attacks that need an attacker who already controls the user's macOS account.
- Builds that are not from this repository.
