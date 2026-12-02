# Agent relations, kill tools and tool access plan

Date: 2026-12-01

Covers #68 (stable window ids), #92 (kill tools) and #93 (tool access list),
plus a new piece: AOT keeps track of how agents relate to each other. That
state lets AOT:

- limit `kill_agent`/`kill_window` to windows the caller created;
- let `reply_prompt` find its target on its own.

#68 and #92 are related: relations and ownership must be keyed by something
that does not change when windows move, and the window index does (e.g. with
tmux `renumber-windows on`, closing a window shifts every index after it).

## Tracker

| Step | Issue | Status | PR |
|---|---|---|---|
| 1. Stable window ids | #68 | ⬜ To do | |
| 2. Relations and target-free `reply_prompt` | | ⬜ To do | |
| 3. Kill tools | #92 | ⬜ To do | |
| 4. Tool access list | #93 | ⬜ To do | |

Status: ⬜ To do, 🚧 In progress, ✅ Done (date). Each step's PR updates its
row.

## Decisions

- **Relations are stored in tmux user options on each window**, so they
  survive AOT restarts (the nested tmux server keeps running) and disappear
  with their window. AOT keeps no relation state of its own and needs no
  pruning.
  - `@aot_parent`: stable id of the window whose agent created this one.
  - `@aot_prompted_by`: stable id of the last agent that prompted this one.
    Only the last sender is kept: an agent answers one prompt at a time.
- **Windows have two references.** The index is what the user sees and types
  ("send hello to agent 4"); it is resolved once, at call time. The stable id
  (`@N`) is what agents keep to refer to a window later. Tools accept either,
  results and message headers carry both.
- **Only direct children can be killed.** When a window closes, its children
  keep a dangling `@aot_parent` that matches no live window: no agent can kill
  them.
- **Caller identity** still comes from the pane id the shim sends in its
  handshake. Ownership is a guardrail, not a security boundary.

## Step 1: stable window ids (#68)

Backend (`src/backends/tmux/commands.rs`):

- `Window.id` holds `#{window_id}` as a number (the `@` stripped); new field
  `Window.index` holds `#{window_index}`.
- `list_windows` and `create_window` add `#{window_id}` to their formats;
  `parse_window_line` reads the extra field.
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

- Every tool that targets a window takes exactly one of `index` (integer) or
  `id` (string `@N`). The window is looked up right before acting; an unknown
  id is an error, never a fallback to an index. Shared helper in `tool.rs`
  (replaces `index_argument`/`find_window`).
- `list_windows`, `list_agents`, `new_window` and `new_agent` return both
  `index` and `id`. Descriptions say the `id` keeps pointing at the same
  window when indexes change.
- `send_target`'s self check compares stable ids.

Tests: fixtures, `FakeTmux` and `MockTmux` expectations get the new field and
the `@N` targets. Cover a window whose index and id differ, targeting by id
after a renumber, and an unknown id.

Docs: `docs/user-manual/mcp.md` (`index`/`id` arguments). Changelog (Changed):
"Windows are tracked by their stable tmux id, so moving or renumbering windows
no longer confuses AOT; MCP tools accept a window `id` as well as an `index`."

## Step 2: relations and target-free `reply_prompt`

Backend:

- New `Tmux` method `set_window_option(id, name, value)` (`set-option -w -t @N`).
- `list_windows` (and `create_window`) read the relations with self-describing
  fields, e.g. `@aot_parent=#{@aot_parent}\t@aot_prompted_by=#{@aot_prompted_by}`;
  empty values mean unset. `Window` gets `aot_parent: Option<u32>` and
  `aot_prompted_by: Option<u32>`.

Recording:

- `new_window` and `new_agent` set `@aot_parent` on the created window when
  the caller's window is known. Windows created from the TUI or by the user
  have none.
- `send_prompt` and `reply_prompt` set `@aot_prompted_by` on the receiver
  after a successful delivery, overwriting the previous sender. A reply can
  be replied to.

Message header (replaces `[from agent N]`):

```
<aot-message from="@9" index="4" agent="claude" type="prompt">
Review the changes in src/main.rs and tell me what breaks.
</aot-message>
```

- `from`: sender's stable id; `index`: sender's index at send time; `agent`:
  sender's agent name; `type`: `prompt` or `reply`.
- `<aot-message` and `</aot-message>` inside the body are escaped, so a body
  cannot fake a header. Control characters are still stripped.

`reply_prompt`:

- No target argument: the reply goes to the receiver's `@aot_prompted_by`,
  checked to still be a live agent.
- Errors: nothing to reply to; the sender has closed.
- Description (draft): "Reply to the last agent that sent you a prompt."
- Known limit: if a second agent prompts while the first prompt is being
  handled, the reply goes to the second one. The header names the original
  sender, so the agent can reach it with `send_prompt` and its `id`.

Tests: option parsing (set, unset, dangling); parent recorded by
`new_window`/`new_agent`; sender recorded by `send_prompt`/`reply_prompt`;
header format and escaping; `reply_prompt` to the last sender, nothing to
reply to, closed sender, reply to a reply.

Docs: `docs/user-manual/mcp.md` (message header, reply rule). Changelog
(Changed): "Prompts between agents carry an `<aot-message>` header, and
`reply_prompt` answers the last sender without a target."

## Step 3: kill tools (#92)

New tools `kill_window` and `kill_agent` (`tools/kill_window.rs`,
`tools/kill_agent.rs`), mirroring `read_window`/`read_agent`, with a shared
helper in `tool.rs`:

- Argument: `index` or `id`, as the other targeting tools.
- `kill_agent` only targets agents; `kill_window` only targets non-agent
  windows.
- Allowed when the target is the caller's own window, or its `@aot_parent` is
  the caller's window.
- Refused when the target is the session's last window.
- Calls `tmux.kill_window(target.id)`. Not `read_only`.
- Killing your own window ends the calling agent, so its result may never be
  delivered. Accepted.
- Agent-visible text does not promise that every process ends (`nohup`,
  `setsid` and SIGHUP-ignoring processes survive). Description drafts: "End
  an agent you started, or yourself." / "End a window you opened."

Registry: add both after `reply_prompt`; update `test_all_tools_names_in_order`.

Tests: kills own child; kills itself; refuses a window the user opened,
another agent's child, an orphan with a dangling parent, the last window, and
the wrong kind (agent vs. window); unknown caller.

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

- An on-disk event log of relations, as a base for saving and restoring
  sessions. Window ids reset with the tmux server, so a log must be tied to
  one server run.
- Showing relations in the TUI (e.g. a child marker or a tree view).
- Killing grandchildren, or re-parenting orphans to the grandparent.
- `new_agent` args allowlists and per-agent tool rules (#93).
