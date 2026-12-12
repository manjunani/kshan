# Agent Link

Agent Link lets your own AI agents use Kshan's camera, with you in control. `kshan-mcp` is a standard
local MCP server (stdio), so any agent that speaks MCP can use it.

- **Off by default.** Open the **Agents** screen in the sidebar and turn on **Let my agents use Kshan**. With the switch off every Agent Link action fails with "Agent Link is off".
- **Approval.** `snapshot` and `record_clip` wait for Approve or Deny in the app. No answer within
  60 seconds counts as a denial.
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

The caller shown in the prompt and the audit log is the MCP client's `clientInfo.name`, marked
"(self-reported)" because it is not verified. Keep the Kshan app open: it shows the prompts.

Environment overrides: `CAMHUB_DATA_DIR` (must match the app), `CAMHUB_CAMERA_URL` (fixed camera
address, for example `http://172.2X.1YZ.51:8080`), `CAMHUB_APPROVAL_TIMEOUT_S` (default 60).

## Tests

`cargo test -p camhub_core --test mcp --test agentlink` runs offline against a fake camera.
