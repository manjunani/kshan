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
