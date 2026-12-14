# Agent Link

Agent Link lets your own AI agents use Kshan's camera, with you in control. `kshan-mcp` is a standard
local MCP server (stdio), so any agent that speaks MCP can use it.

- **Off by default.** Open the **Agents** screen in the sidebar and turn on **Let my agents use Kshan**. With the switch off every Agent Link action fails with "Agent Link is off".
- **Approval.** `snapshot`, `record_clip`, `render_edit` and `publish_video` wait for Approve or Deny
  in the app. No answer within 60 seconds counts as a denial. Nothing is ever posted without a tap.
  `delete_from_camera` does not wait: it leaves a delete request that stays until you approve or
  decline it on the **Backup** page; only then are clips deleted.
- **Audit.** Every request is logged with time, caller, tool, decision and result size, and shown in
  the app (Agents screen → **Request history (audit log)…**).
- **Storage.** Settings, pending approvals and the audit log are in
  `~/Library/Application Support/Kshan/agentlink.db`.

## Any MCP client (Claude Code, Claude Desktop, Cursor and others)

![The Agents screen with copy-paste setup for each client](images/agents.png)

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
| `render_edit {plan}` or `{job_id}` | yes | renders the plan (or a video job's editor plan) into a new MP4 in Kshan's exports folder, returns its path |
| `start_video_job {prompt, clips?, aspect?}` | no | a new video job with one open task per role (JSON text) |
| `get_video_job {job_id}` | no | the job: version, each role's status, agent and result, render and upload state |
| `claim_task {job_id, role, agent}` | no | the job after the claim, or a claim conflict |
| `submit_task {job_id, role, agent, result, expected_version}` | no | the job after the submit, or a version conflict |
| `publish_video {job_id, privacy?}` | yes | uploads the job's rendered edit to YouTube, returns the video URL |
| `list_destinations` | no | backup destinations: id, name, kind, enabled, reachable, free space, last backup (no secrets) |
| `backup_status {paths?}` | no | per clip: path, name, size, verified and missing destination ids |
| `start_backup {paths?, destination_ids?}` | no | starts one background backup, returns a `job_id` |
| `backup_progress {job_id}` | no | state, clips by phase, current clip, bytes and speed per destination, final report |
| `cancel_backup {job_id}` | no | stops the job; no partial file is left under a clip's name |
| `delete_from_camera {paths}` | request | never deletes: sends a delete request that you approve or decline on the Backup page; only clips with a verified backup copy are accepted, and each is checked again when you approve |

The server also offers one MCP prompt, `one_prompt_video` (see below).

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
letterboxed), `"9:16"` (1080x1920, centre crop) or `"1:1"` (1080x1080, centre crop); 1 to 20 segments, played in order, at most 10
minutes in total. Each `path` is an absolute path of an existing local video file (`mp4`, `mov`, `m4v`,
`mts`, `m2ts`, `ts`, `mkv`, `avi`, `insv`), and `0 <= in_s < out_s <=` the clip's length.

Edits are non-destructive: source clips are only read. The output is H.264 (Apple VideoToolbox) with
AAC audio at 30 fps, written to `<data folder>/exports/studio/<name>.mp4` (`<name> 2.mp4` and so on
when the name is taken; nothing is overwritten). ffmpeg runs with an argument list, never a shell.
Rendered edits appear under **Activity** on the Agents screen.

Environment overrides: `CAMHUB_DATA_DIR` (must match the app), `CAMHUB_CAMERA_URL` (fixed camera
address, for example `http://172.2X.1YZ.51:8080`), `CAMHUB_APPROVAL_TIMEOUT_S` (default 60).

## One prompt, many agents

You type one request. Your agent client splits it across several agents that work at the same time.
Kshan keeps the shared state and the safety gates. You still approve the render and the upload.

Kshan does not run agents itself. Your agent client (Claude Code, Claude Desktop, Cursor and others)
starts them, with your own subscription or keys.

### The video job

`start_video_job` creates a job. A job holds your prompt, the clips, the aspect and one task per role:

| Role | Does | Submits |
|---|---|---|
| `scout` | runs `find_highlights` on each clip | `{"highlights": [...]}` |
| `editor` | builds an edit plan from the highlights | `{"plan": <edit plan>, "notes": "..."}` |
| `writer` | writes the YouTube text | `{"title": "...", "description": "...", "tags": ["..."]}` |
| `reviewer` | checks the plan and the text against the prompt | `{"passed": true, "notes": "..."}` |

The rules:

- An agent calls `claim_task` with its own name before it works on a role.
- A claim held by another agent blocks the role for 15 minutes. After that the claim is stale and
  another agent may take the role over.
- Every change raises the job's `version`. `submit_task` must pass the version the agent last read.
  If another agent wrote first, the submit fails with a version conflict. The agent then calls
  `get_video_job` and submits again. Two agents never overwrite each other.
- The editor's plan is checked against the clips on disk before it is saved.
- The reviewer can submit only after the editor and the writer. A new plan or new text reopens the
  review.
- The title is at most 100 characters. Tags are single words and are added to the description as
  hashtags.

### Render and upload

1. `render_edit {"job_id": "..."}` renders the editor's plan. You approve it in the app.
2. `publish_video {"job_id": "...", "privacy": "private"}` uploads the rendered file to YouTube. It
   is refused when the reviewer has not passed the job, when nothing is rendered, or when the plan
   changed after rendering. The approval card shows the title, the privacy and the file. Privacy is
   `private` (the default), `unlisted` or `public`.

The upload uses the normal publish queue and your YouTube sign-in from the **Publish** screen. Only
that one upload runs; other queued jobs are not started. The rendered file stays in the exports
folder. Each attempt (refused, denied, expired, uploaded or failed) is in the audit log. There is no
way to publish without your tap.

The **Agents** screen lists video jobs with each role's status and agent name, the rendered edit and
the YouTube link.

macOS may ask once whether `kshan-mcp` may read Kshan's YouTube sign-in from the Keychain. Allow it
to publish from an agent.

### Example

In Claude Code, with Kshan connected, use the prompt from the slash menu (`/mcp__kshan__one_prompt_video`)
or just ask:

> Make a 45-second 16:9 recap of today's ride from /Users/me/Movies/GX010042.MP4 and
> /Users/me/Movies/GX010043.MP4. Upbeat, no music. Put it on YouTube as unlisted.

The agent client then:

1. starts a video job;
2. runs a scout, an editor and a writer in parallel, each claiming its role;
3. runs a reviewer once the plan and the text are in, and loops back on a fail;
4. calls `render_edit` (you tap Approve);
5. calls `publish_video` with `unlisted` (you tap Approve) and reports the link.

### From the app

You can also start a job in Kshan: pick clips in the Library and click **Edit with an agent…**. Type
what the video should be and pick the shape (`16:9`, `9:16` or `1:1`). Camera clips are copied to
this Mac first, because agents work on local files. The job is recorded as started by `you`.

- **Let my connected agent do it** only posts the job. Your agent client finds it with
  `get_video_job` (give it the job id from the job page) and works through the roles as above.
- **Let Kshan do it now** (needs a Claude key in Settings) runs the built-in crew. It claims every
  open or stale role as `Kshan (built-in)` and submits each result to the board like any other
  agent: the scout runs `find_highlights` on each clip, the editor asks Claude for a plan from the
  highlights and the request (checked like `propose_edit`, one retry when it has problems), the
  writer asks Claude for the title, description and tags, and the reviewer checks the plan and the
  text. Roles another agent holds are left alone. **Stop** gives the claimed roles back. It never
  renders or uploads.

The job page in the app shows each role's work and the plan. You can trim, reorder or remove parts
and change the shape. Your plan is checked with the same rules as `propose_edit`, saved only when it
passes, recorded on the job (`owner_edits`, and `"edited_by": "you"` in the editor's result) and
reopens the review. **Render video** renders the current plan; your click is the approval, and the
file is recorded on the job, so `publish_video` can upload it after the review passes. **Cancel
job** stops the job: `claim_task`, `submit_task`, `render_edit` with its `job_id` and
`publish_video` then fail with "this job was cancelled by the owner".

Jobs are stored as JSON in `<data folder>/crew/`, one file per job. Writes are atomic (temp file
plus rename, under a file lock).

## Tests

`cargo test -p camhub_core --test mcp --test agentlink --test mcp_studio --test studio --test crew
--test crew_publish --test crew_app --test mcp_crew --test mcp_backup` runs offline against a fake camera and a mock YouTube server on
127.0.0.1 (`crew_app` uses a mock Claude server for the built-in crew). Nothing is uploaded for real. The rendering parts need `ffmpeg` (Homebrew's works) and are skipped without it.
