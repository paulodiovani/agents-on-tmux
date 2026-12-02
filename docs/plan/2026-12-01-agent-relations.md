# Agent relations, kill tools and tool access plan

Date: 2026-12-01

Covers #68 (stable window ids), #92 (kill tools) and #93 (tool access list),
plus a new piece: AOT keeps track of how agents relate to each other. That
state lets AOT:

- limit `kill_agent`/`kill_window` to windows the caller created;
- let `reply_prompt` find its target without an index.

#68 and #92 are related: relations and ownership must be keyed by something
that does not change when windows move, and the window index does.

## Tracker

| Step | Issue | Status | PR |
|---|---|---|---|
| 1. Stable window ids | #68 | ⬜ To do | |
| 2. Relations state and target-free `reply_prompt` | | ⬜ To do | |
| 3. Kill tools | #92 | ⬜ To do | |
| 4. Tool access list | #93 | ⬜ To do | |

Status: ⬜ To do, 🚧 In progress, ✅ Done (date). Each step's PR updates its
row.

## Decisions

- **Relations live in AOT, not in tmux.** #92 proposed tagging windows with a
  tmux window option (`@aot_owner`) so AOT keeps no state. Relations are kept in
  the MCP server's memory instead, as requested, keyed by the stable tmux window
  id (`@N`). Window ids are never reused while the tmux server runs, which also
  removes #92's pane-id reuse limitation.
- **Relations are lost when AOT restarts** (the nested tmux server and its
  windows keep running). Afterwards, kills of earlier windows are refused and
  `reply_prompt` needs an explicit index. This is the safe failure; persisting
  relations (e.g. in tmux window options) is left for later.
- **Agents keep addressing windows by index.** Indexes are what the TUI and
  the tmux status bar show. Tools resolve an index to a window once, then act
  on its stable id. Prompt signatures stay `[from agent N]` with the index.
- **Only direct children can be killed.** When a window closes, the windows it
  created become unowned: no agent can kill them.
- **Caller identity** still comes from the pane id the shim sends in its
  handshake. Ownership is a guardrail, not a security boundary.

## Step 1: stable window ids (#68)

Backend (`src/backends/tmux/commands.rs`):

- `Window.id` holds `#{window_id}` as a number (the `@` stripped); new field
  `Window.index` holds `#{window_index}`.
- `list_windows` and `create_window` add `#{window_id}` to their formats;
  `parse_window_line` reads 8 fields.
- Window commands (`select_window`, `kill_window`, `rename_window`,
  `prompt_rename_window`, `capture_pane`, `send_keys`, `paste_buffer`) target
  `@N` instead of `<session>:<index>`.
- `window_for_pane` returns `#{window_id}`.

TUI:

- Selection, focus and `last_focused_id` keep using `id`, which now survives
  moves and renumbering.
- `ui.rs` shows `window.index` next to the name.
- Debug logs keep `@{}`, which now prints a real window id.

MCP:

- `find_window` matches `window.index`. Tools take and report indexes as they
  do today, and call tmux with `window.id`.
- `send_target`'s self check compares stable ids.

Tests: fixtures, `FakeTmux` and `MockTmux` expectations get the new field and
the `@N` targets. Add a test for a window whose index and id differ.

Changelog (Changed): "Windows are tracked by their stable tmux id, so moving
or renumbering windows no longer confuses AOT."

## Step 2: relations state and target-free `reply_prompt`

New module `src/frontends/mcp/relations.rs`:

- Trait `Relations` with an in-memory implementation `RelationStore`
  (`Mutex` inside, shared as `Arc<dyn Relations + Send + Sync>` with the tools
  that need it, built in `all_tools`).
- Data, keyed by stable window id:
  - `parents: HashMap<u32, u32>`: child window → the window whose agent
    created it.
  - `messages`: ordered list of `{ from, to, replied }`, one per delivered
    prompt or reply.
- Operations:
  - `record_created(parent, child)`;
  - `parent_of(child) -> Option<u32>`;
  - `record_message(from, to)`;
  - `pending_from(to, from: Option<u32>) -> Option<u32>`: the latest unreplied
    message to `to`, from a given sender or from anyone;
  - `mark_replied(from, to)`: marks the latest unreplied message from `from`
    to `to` as replied;
  - `prune(live_ids)`: drops windows that no longer exist, so unowned
    children lose their parent and old messages are freed.
- Pruning runs at the start of each relation-aware call, against the
  `list_windows` result it already fetches. No control-mode listener needed.

Recording:

- `new_window` and `new_agent` record `caller → created` when the caller's
  window is known. Windows created from the TUI or by the user have no parent.
- `send_prompt` and `reply_prompt` record `sender → target` after a
  successful delivery, so the receiver can reply to a reply.

`reply_prompt`:

- `index` becomes optional. Without it, the reply goes to the agent whose
  latest prompt to the caller has no reply yet. With it, that agent must have
  a prompt to the caller with no reply yet.
- The answered message is marked replied, so the next `reply_prompt` without
  an index goes to the next waiting agent.
- Errors: no prompt waiting for a reply; the given agent has no prompt
  waiting for a reply; the agent has closed since.
- Description (draft): "Reply to the latest prompt from another agent, signed
  with your index. Takes the reply, and optionally the index N from
  \"[from agent N]\" to reply to an earlier prompt."

Tests: `RelationStore` unit tests for each operation and pruning;
`new_window`/`new_agent` record the parent; `send_prompt` records the message;
`reply_prompt` with and without index, nothing pending, closed sender, and
reply to a reply.

Docs: `docs/user-manual/mcp.md` (`reply_prompt` arguments, how replies are
matched, relations lost on restart). Changelog (Changed): "`reply_prompt`
replies to the latest waiting prompt when no index is given."

## Step 3: kill tools (#92)

New tools `kill_window` and `kill_agent` (`tools/kill_window.rs`,
`tools/kill_agent.rs`), mirroring `read_window`/`read_agent`, with a shared
helper in `tool.rs`:

- Argument: `index` (required).
- `kill_agent` only targets agents; `kill_window` only targets non-agent
  windows.
- Allowed when the target is the caller's own window, or its parent in
  `Relations` is the caller's window.
- Refused when the target is the session's last window.
- Calls `tmux.kill_window(target.id)`, then prunes relations.
- Not `read_only`.
- Killing your own window ends the calling agent, so its result may never be
  delivered. Accepted.
- Agent-visible text does not promise that every process ends (`nohup`,
  `setsid` and SIGHUP-ignoring processes survive). Description draft: "End an
  agent you started, or yourself." / "End a window you opened."

Registry: add both after `reply_prompt`; update `test_all_tools_names_in_order`.

Tests: kills own child; kills itself; refuses a window the user opened,
another agent's child, an unowned orphan, the last window, and the wrong kind
(agent vs. window); unknown caller.

Docs: `docs/user-manual/mcp.md` rows and the ownership rule. Changelog
(Added): "MCP `kill_window` and `kill_agent` tools, limited to windows the
caller created and its own window."

## Step 4: tool access list (#93)

Config (`src/backends/config.rs`) and CLI (`src/main.rs`):

- `mcp_disabled_tools: Option<Vec<String>>`, CLI `--mcp-disabled-tools=a,b`,
  env `AOT_MCP_DISABLED_TOOLS` (comma separated).
- `mcp_read_only: Option<bool>`, CLI `--mcp-read-only`, env
  `AOT_MCP_READ_ONLY`: leaves only tools whose `read_only()` is true.
- Both merge like the other settings; both are logged with the resolved config.

MCP (`tools/registry.rs`):

- `all_tools` takes the access settings and drops disabled tools before
  `McpHandler::new`. Dropped tools are missing from `tools/list` and a call
  gets the existing "Unknown tool" error.
- New `pub fn tool_names()` for validation.

Validation: `main` checks `mcp_disabled_tools` against `tool_names()` after
merging the config and fails with a config error on an unknown name, before
anything starts.

Note for the docs: only the first AOT instance runs the MCP server, so its
settings apply to every agent, including those in later instances.

Tests: config parse and merge, CLI and env parsing, unknown name error,
disabled tools missing from the list, read-only keeps only `list_*`/`read_*`.

Docs: README config section, `docs/user-manual/mcp.md`. Changelog (Added):
"`mcp_disabled_tools` and `mcp_read_only` settings to restrict the MCP tools
agents can use."

## Order and PRs

One PR per step, in order. Step 4 is independent and can go at any point.
Each PR closes its issue (#68, none, #92, #93) and has a manual How to test
section.

## Out of scope

- Persisting relations across AOT restarts.
- Showing relations in the TUI (e.g. a child marker or a tree view).
- Killing grandchildren, or re-parenting orphans to the grandparent.
- `new_agent` args allowlists and per-agent tool rules (#93).
