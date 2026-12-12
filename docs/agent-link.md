# Agent Link

Agent Link lets your own AI agents use Kshan's camera, with you in control. `kshan-mcp` is a standard
local MCP server (stdio), so any agent that speaks MCP can use it.

- **Off by default.** Open the **Agents** screen in the sidebar and turn on **Let my agents use Kshan**. With the switch off every Agent Link action fails with "Agent Link is off".
- **Approval.** `snapshot`, `record_clip` and `render_edit` wait for Approve or Deny in the app. No
  answer within 60 seconds counts as a denial.
- **Audit.** Every request is logged with time, caller, tool, decision and result size, and shown in
  the app.
- **Storage.** Settings, pending approvals and the audit log are in
  `~/Library/Application Support/Kshan/agentlink.db`.

## Any MCP client (Claude Code, Claude Desktop, Cursor and others)

The app bundles the server at `Kshan.app/Contents/MacOS/kshan-mcp`. To build it from source:

```sh
cargo build --release -p camhub-mcp
```

The **Agents** screen shows ready-to-copy setup for each client, with the right path filled in.

Claude Code (user scope, so it works in every project):

```sh
claude mcp add kshan --scope user -- /Applications/Kshan.app/Contents/MacOS/kshan-mcp
```

Claude Desktop (`~/Library/Application Support/Claude/claude_desktop_config.json`, then restart Claude)
and Cursor (`~/.cursor/mcp.json`):

```json
{
  "mcpServers": {
    "kshan": { "command": "/Applications/Kshan.app/Contents/MacOS/kshan-mcp" }
  }
}
```

| Tool | Approval | Returns |
|---|---|---|
| `camera_status` | no | battery, free SD space, recording, heat, preset (JSON text) |
| `list_clips` | no | clip names, paths, sizes, creation times (JSON text) |
| `latest_take_feedback` | no | the latest practice take's numbers and transcript |
| `snapshot` | yes | JPEG image block (live viewfinder frame, else the newest clip's thumbnail) |
| `record_clip {seconds}` | yes | records 1 to 60 seconds, returns the new clip name |
| `find_highlights {path}` | no | best moments of a local clip: start, end, score and reason (JSON text) |
| `propose_edit {plan}` | no | the checked edit plan with its total duration, or the list of problems; renders nothing |
| `render_edit {plan}` | yes | renders the plan into a new MP4 in Kshan's exports folder, returns its path |

The caller shown in the prompt and the audit log is the MCP client's `clientInfo.name`, marked
"(self-reported)" because it is not verified. Keep the Kshan app open: it shows the prompts.

## Agent editing

Give your agent a camera and the skills to edit: it finds the best moments, proposes a cut, and Kshan
renders it only after you tap Approve.

1. `find_highlights {path}` reads a local clip (downloaded from the camera or imported) and returns up
   to 8 highlights from GoPro motion telemetry and audio loudness, best first.
2. `propose_edit {plan}` checks an edit plan and returns it with its total length, or every problem
   found. Nothing is rendered.
3. `render_edit {plan}` checks the plan again, then asks you, for example "my-agent (self-reported)
   wants to render a 42-second 9:16 edit from 3 clips". After Approve it trims each segment, joins
   them and returns the new file's path.

An edit plan is JSON:

```json
{
  "name": "Beach day",
  "aspect": "9:16",
  "segments": [
    { "path": "/path/to/GX010001.MP4", "in_s": 12.5, "out_s": 18.0 },
    { "path": "/path/to/DJI_0042.MP4", "in_s": 3.0, "out_s": 9.0 }
  ]
}
```

Rules: `name` is 1 to 80 letters, digits, spaces, `-`, `_` or `.`; `aspect` is `"16:9"` (1920x1080,
letterboxed) or `"9:16"` (1080x1920, centre crop); 1 to 20 segments, played in order, at most 10
minutes in total. Each `path` is an absolute path of an existing local video file (`mp4`, `mov`, `m4v`,
`mts`, `m2ts`, `ts`, `mkv`, `avi`, `insv`), and `0 <= in_s < out_s <=` the clip's length.

Edits are non-destructive: source clips are only read. The output is H.264 (Apple VideoToolbox) with
AAC audio at 30 fps, written to `<data folder>/exports/studio/<name>.mp4` (`<name> 2.mp4` and so on
when the name is taken; nothing is overwritten). ffmpeg runs with an argument list, never a shell.
Rendered edits appear under **Activity** on the Agents screen.

Environment overrides: `CAMHUB_DATA_DIR` (must match the app), `CAMHUB_CAMERA_URL` (fixed camera
address, for example `http://172.2X.1YZ.51:8080`), `CAMHUB_APPROVAL_TIMEOUT_S` (default 60).

## Tests

`cargo test -p camhub_core --test mcp --test agentlink --test mcp_studio --test studio` runs offline
against a fake camera. The rendering parts need `ffmpeg` (Homebrew's works) and are skipped without it.
