# Agent relations, kill tools, tool hints and tool access plan

Date: 2026-12-01

Covers #68 (stable window ids), #92 (kill tools), MCP tool hints and #93 (tool
access list), plus a new piece: AOT keeps track of how agents relate to each other. That
state lets AOT:

- limit `kill_agent`/`kill_window` to windows the caller created;
- let `reply_prompt` find its target on its own.

#68 and #92 are related: relations and ownership must be keyed by something
that does not change when windows move, and the window index does (e.g. with
tmux `renumber-windows on`, closing a window shifts every index after it).

## Tracker

| Task                                                        | Issue | Status   | PR  |
| ----------------------------------------------------------- | ----- | -------- | --- |
| 1. Stable window ids and `id` targets                       | #68   | ✅ Done (2026-12-08) | #100 |
| 2. Relations, message header and target-free `reply_prompt` |       | ✅ Done (2026-12-08) | #102 |
| 2.1 Reply envelope points at `send_prompt`                  |       | ✅ Done | #106 |
| 3. Kill tools                                               | #92   | ✅ Done (2026-12-09) | #111 |
| 4. Tool hints                                               |       | ✅ Done (2026-12-14) | #115 |
| 5. Tool access list                                         | #93   | ✅ Done (2026-12-14) | #116 |

Status: ⬜ To do, 🚧 In progress, 🔍 In review, ✅ Done (date). Each task's PR
updates its row. A task is done only after its [review](#review-after-each-task)
has run and every finding is addressed; the next task does not start before
that.

## Decisions

- **Relations are stored in tmux user options on each window**, so they
  survive AOT restarts (the nested tmux server keeps running) and disappear
  with their window. AOT keeps no relation state of its own and needs no
  pruning.
  - `@aot_created_by`: stable id of the window whose agent created this one,
    its parent.
  - `@aot_prompted_by`: stable id of the last agent that prompted this one.
    Only the last sender is kept: an agent answers one prompt at a time.
- **Windows have two references.** The index is what the user sees and types
  ("send hello to agent 4"). The stable id (`@N`) is what agents keep to refer
  to a window later. Targeting tools take `id`, `index` or both; results carry
  both.
- **An id always carries its `@`.** `Window.id` stores the tmux id as is
  (`"@9"`), and every tool result and argument uses that form; an index is
  always a plain integer. Agents never convert between forms, and the two can
  never be mistaken for each other, also in user instructions: "read window 2"
  means index 2, "read window @2" means id @2.
- **Both given must agree.** When `id` and `index` point at different windows,
  the agent cannot know which one it means, so the call is refused. This error
  names `list_agents`/`list_windows`, an accepted exception to the "no
  pointers to other tools" rule.
- **One purpose per tool.** `send_prompt` starts a conversation and
  `reply_prompt` answers one; neither description mentions the other.
- **Only direct children can be killed.** When a window closes, its children
  keep a dangling `@aot_created_by` that matches no live window: no agent can
  kill them.
- **Caller identity** still comes from the pane id the shim sends in its
  handshake. Ownership is a guardrail, not a security boundary.

## Target arguments

Every tool that targets a window or agent gets the same two arguments, `id`
and `index`, with `anyOf` requiring at least one (`oneOf` would forbid giving
both). Agent tools describe them as "Agent id"/"Agent index", window tools as
"Window id"/"Window index". The full schema of each tool is in its task.

Formats are strict, with no coercion:

- `id` is a string matching `^@[0-9]+$`. `33` or `"33"` is refused: "Window
  ids start with @, e.g. @33" ("Agent ids …" for agent tools).
- `index` is a JSON integer. `"3"` or `"@3"` is refused: "Window index is an
  integer, e.g. 3" (today's `index_argument` also accepts `"3"`; that goes).

Resolution (shared helper in `tool.rs`, replacing `index_argument` and
`find_window`):

- Look the window up right before acting, by id when given, else by index.
- Neither given (a client that dropped `anyOf`): "Give the agent id or index".
- Unknown id: "No agent with id @9". An id never falls back to an index.
- Both given and not the same window: "Index 4 is agent @12, not @9; call
  list_agents to check the target" (`list_windows` for window tools).

The `anyOf` is to be checked against several agents during review. If an
agent refuses the tool because of it, drop the `anyOf` and keep the runtime
check; if a client drops it silently, that is fine.

## Task 1: stable window ids and `id` targets (#68)

Backend (`src/backends/tmux/commands.rs`):

- `Window.id: String` holds `#{window_id}` as tmux prints it (`"@9"`), never
  parsed to a number; new field `Window.index: u32` holds `#{window_index}`.
- `list_windows` and `create_window` add `#{window_id}` to their formats;
  `parse_window_line` reads the extra field.
- Window commands (`select_window`, `kill_window`, `rename_window`,
  `prompt_rename_window`, `capture_pane`, `send_keys`, `paste_buffer`) target
  the id as is (`-t @9`) instead of `<session>:<index>`.
- `window_for_pane` returns `#{window_id}`.

TUI:

- Selection, focus and `last_focused_id` keep using `id` (now a `String`),
  which survives moves and renumbering.
- `ui.rs` shows `window.index` next to the name.
- Debug logs print the id as is (`{}` instead of `@{}`).

MCP:

- `send_target`'s self check compares stable ids.
- Every result carries `id` as the `"@9"` string and `index` as an integer.
- The server instructions (`INSTRUCTIONS` in `protocol.rs`) say windows and
  agents have an id (e.g. @9) that stays the same and an index (e.g. 3) that
  can change when windows move.
- The prompt signature stays `[from agent N]` until task 2 replaces it.

Tool changes:

`list_windows` (arguments unchanged; results gain `id`):

```json
{
  "name": "list_windows",
  "description": "List windows running a shell or a command. Returns {\"windows\": [{\"id\", \"index\", \"name\", \"command\", \"current_dir\", \"active\"}]}.",
  "inputSchema": { "type": "object", "additionalProperties": false }
}
```

`list_agents` (arguments unchanged; results gain `id`):

```json
{
  "name": "list_agents",
  "description": "List agents: windows running an AI coding agent. Returns {\"agents\": [{\"id\", \"index\", \"name\", \"agent\", \"command\", \"current_dir\", \"active\"}]}.",
  "inputSchema": { "type": "object", "additionalProperties": false }
}
```

`new_window` (arguments unchanged; result gains `id`):

```json
{
  "name": "new_window",
  "description": "Open a window in the background running a shell, or the given command until it exits. Optional: command (program and arguments), name, and dir (absolute or relative to AOT's working directory). Returns {\"id\", \"index\", \"name\", \"current_dir\"}.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "command": {
        "type": "array",
        "items": { "type": "string" },
        "minItems": 1,
        "description": "Program followed by its arguments"
      },
      "name": {
        "type": "string",
        "description": "Window name, a single line"
      },
      "dir": {
        "type": "string",
        "description": "Working directory, absolute or relative to AOT's working directory"
      }
    },
    "additionalProperties": false
  }
}
```

`new_agent` (arguments unchanged; result gains `id`; the `command` enum is
built from the known agents at runtime):

```json
{
  "name": "new_agent",
  "description": "Start an AI coding agent in a new background window. Optional: command (the agent, defaults to your own), args (passed to the agent as-is), name, and dir (absolute or relative to AOT's working directory). Returns {\"id\", \"index\", \"name\", \"agent\", \"current_dir\"}.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "command": {
        "type": "string",
        "enum": ["claude", "codex", "..."],
        "description": "Agent to start; defaults to your own agent"
      },
      "args": {
        "type": "array",
        "items": { "type": "string" },
        "description": "Arguments passed to the agent as-is, e.g. [\"--model\", \"o3\"]"
      },
      "name": {
        "type": "string",
        "description": "Agent name, a single line"
      },
      "dir": {
        "type": "string",
        "description": "Working directory, absolute or relative to AOT's working directory"
      }
    },
    "additionalProperties": false
  }
}
```

`read_window`:

```json
{
  "name": "read_window",
  "description": "Read the latest output of a window as plain text. Takes the window id or index and an optional number of lines (default 50, max 2000).",
  "inputSchema": {
    "type": "object",
    "properties": {
      "id": {
        "type": "string",
        "pattern": "^@[0-9]+$",
        "description": "Window id, e.g. @9; give id, index or both"
      },
      "index": {
        "type": "integer",
        "minimum": 0,
        "description": "Window index; give id, index or both"
      },
      "lines": {
        "type": "integer",
        "minimum": 1,
        "maximum": 2000,
        "default": 50,
        "description": "How many of the latest lines to return"
      }
    },
    "anyOf": [{ "required": ["id"] }, { "required": ["index"] }],
    "additionalProperties": false
  }
}
```

`read_agent`:

```json
{
  "name": "read_agent",
  "description": "Read the latest output of an agent as plain text. Takes the agent id or index and an optional number of lines (default 50, max 2000).",
  "inputSchema": {
    "type": "object",
    "properties": {
      "id": {
        "type": "string",
        "pattern": "^@[0-9]+$",
        "description": "Agent id, e.g. @9; give id, index or both"
      },
      "index": {
        "type": "integer",
        "minimum": 0,
        "description": "Agent index; give id, index or both"
      },
      "lines": {
        "type": "integer",
        "minimum": 1,
        "maximum": 2000,
        "default": 50,
        "description": "How many of the latest lines to return"
      }
    },
    "anyOf": [{ "required": ["id"] }, { "required": ["index"] }],
    "additionalProperties": false
  }
}
```

`rename_window`:

```json
{
  "name": "rename_window",
  "description": "Rename a window. Takes the window id or index and the new name, a single line. Returns {\"id\", \"index\", \"name\"}.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "id": {
        "type": "string",
        "pattern": "^@[0-9]+$",
        "description": "Window id, e.g. @9; give id, index or both"
      },
      "index": {
        "type": "integer",
        "minimum": 0,
        "description": "Window index; give id, index or both"
      },
      "name": {
        "type": "string",
        "description": "New name, a single line"
      }
    },
    "required": ["name"],
    "anyOf": [{ "required": ["id"] }, { "required": ["index"] }],
    "additionalProperties": false
  }
}
```

`rename_agent`:

```json
{
  "name": "rename_agent",
  "description": "Rename an agent, including yourself. Takes the agent id or index and the new name, a single line. Returns {\"id\", \"index\", \"name\"}.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "id": {
        "type": "string",
        "pattern": "^@[0-9]+$",
        "description": "Agent id, e.g. @9; give id, index or both"
      },
      "index": {
        "type": "integer",
        "minimum": 0,
        "description": "Agent index; give id, index or both"
      },
      "name": {
        "type": "string",
        "description": "New name, a single line"
      }
    },
    "required": ["name"],
    "anyOf": [{ "required": ["id"] }, { "required": ["index"] }],
    "additionalProperties": false
  }
}
```

`send_command`:

```json
{
  "name": "send_command",
  "description": "Run a command in a window running a shell. Takes the window id or index and the command as an array: the program followed by its arguments, e.g. [\"cargo\", \"test\"]; each element is passed as one argument. Returns once the command is sent.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "id": {
        "type": "string",
        "pattern": "^@[0-9]+$",
        "description": "Window id, e.g. @9; give id, index or both"
      },
      "index": {
        "type": "integer",
        "minimum": 0,
        "description": "Window index; give id, index or both"
      },
      "command": {
        "type": "array",
        "items": { "type": "string" },
        "minItems": 1,
        "description": "Program followed by its arguments, e.g. [\"ls\", \"-la\"]"
      }
    },
    "required": ["command"],
    "anyOf": [{ "required": ["id"] }, { "required": ["index"] }],
    "additionalProperties": false
  }
}
```

`send_prompt`:

```json
{
  "name": "send_prompt",
  "description": "Give another agent a prompt, signed \"[from agent N]\" with your index N. Takes the agent id or index and the prompt; multi-line prompts are fine.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "id": {
        "type": "string",
        "pattern": "^@[0-9]+$",
        "description": "Agent id, e.g. @9; give id, index or both"
      },
      "index": {
        "type": "integer",
        "minimum": 0,
        "description": "Agent index; give id, index or both"
      },
      "prompt": {
        "type": "string",
        "description": "Prompt to submit to the agent"
      }
    },
    "required": ["prompt"],
    "anyOf": [{ "required": ["id"] }, { "required": ["index"] }],
    "additionalProperties": false
  }
}
```

`reply_prompt` keeps taking `index` until task 2 drops its target.

Tests: fixtures, `FakeTmux` and `MockTmux` expectations get the new field and
the `@N` targets. Cover a window whose index and id differ, targeting by id
after a renumber, an unknown id, both given and matching, both given and not
matching, and neither given; ids without `@` (`33`, `"33"`) and non-integer
indexes (`"3"`, `"@3"`) refused; results carry `"@N"` ids.

Docs: `docs/user-manual/mcp.md` (`id`/`index` arguments and results); a new
ADR records stable window ids and `id`/`index` targets, and AGENTS.md lists
it.
Changelog (Changed): "Windows are tracked by their stable tmux id, so moving
or renumbering windows no longer confuses AOT; MCP tools take a window `id`
as well as an `index`."

## Task 2: relations, message header and target-free `reply_prompt`

Backend:

- New `Tmux` method `set_window_option(id, name, value)` (`set-option -w -t @N`).
- `list_windows` (and `create_window`) read the relations with self-describing
  fields matching the option names, e.g.
  `@aot_created_by=#{@aot_created_by}\t@aot_prompted_by=#{@aot_prompted_by}`; empty
  values mean unset. `Window` gets `aot_created_by: Option<String>` and
  `aot_prompted_by: Option<String>`, holding ids as `"@9"`.

Recording:

- `new_window` and `new_agent` set `@aot_created_by` on the created window when
  the caller's window is known. Windows created from the TUI or by the user
  have none.
- `send_prompt` and `reply_prompt` set `@aot_prompted_by` on the receiver
  after a successful delivery, overwriting the previous sender. A reply can
  be replied to. (Changed by [task 2.1](#task-21-reply-envelope-points-at-send_prompt):
  only `send_prompt` sets it.)

Message header (replaces `[from agent N]`):

```
<aot-message from="@9" name="reviewer" type="prompt" reply-with="reply_prompt">
Review the changes in src/main.rs and tell me what breaks.
</aot-message>
```

- `from`: sender's stable id.
- `name`: sender's window name (the role given with `rename_agent`); the agent
  kind is available from `list_agents`.
- `type`: set by the tool, `prompt` from `send_prompt`, `reply` from
  `reply_prompt`; not an argument.
- `reply-with`: points the receiver at `reply_prompt` where it decides how to
  answer. Agents tend to answer with `send_prompt`, whose name matches "send
  my answer"; the hint is in the message, not in a tool description. To be
  validated in review; drop it if it does not help.
- Attribute values are escaped, and `<aot-message` / `</aot-message>` inside
  the body are escaped, so a body cannot fake a header. Control characters are
  still stripped.

`reply_prompt` (target removed):

```json
{
  "name": "reply_prompt",
  "description": "Reply to the last agent that gave you a prompt, signed with your id.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "prompt": {
        "type": "string",
        "description": "Reply to send"
      }
    },
    "required": ["prompt"],
    "additionalProperties": false
  }
}
```

- The reply goes to the caller's `@aot_prompted_by`, checked to still be a
  live agent.
- Errors: nothing to reply to; the sender has closed.
- Known limit: if a second agent prompts while the first prompt is being
  handled, the reply goes to the second one. The header names the original
  sender, so the agent can still reach it by id.

## Task 2.1: reply envelope points at `send_prompt`

An orchestrator that gets replies from several agents can only answer the
last one with `reply_prompt`, and each reply overwrites its `@aot_prompted_by`,
so its own `reply_prompt` goes to the child that replied last instead of the
agent that prompted it. Each envelope now says on its own how to answer it:

```
<aot-message from="@9" name="reviewer" type="prompt" reply-with="reply_prompt">
<aot-message from="@12" name="worker" type="reply" reply-with="send_prompt" reply-to="@12">
```

- A prompt keeps `reply-with="reply_prompt"`.
- A reply says `reply-with="send_prompt"` and `reply-to` with the sender's id,
  in the same form as `send_prompt`'s `id` argument.
- Only `send_prompt` sets `@aot_prompted_by`; `reply_prompt` leaves the
  receiver's unchanged, so `reply_prompt` always answers the last prompt.
- Tool names and descriptions are unchanged.

Tests: header per message type; a reply records no sender and the receiver's
next `reply_prompt` still reaches its own prompter.

Docs: `docs/user-manual/mcp.md` (both header forms, `reply-to`, reply rule).
No changelog entry while the MCP server is unreleased.

Tests: option parsing (set, unset, dangling); parent recorded by
`new_window`/`new_agent`; sender recorded by `send_prompt`/`reply_prompt`;
header format, `type` per tool, attribute and body escaping; `reply_prompt` to
the last sender, nothing to reply to, closed sender, reply to a reply.

Docs: `docs/user-manual/mcp.md` (message header, reply rule). Changelog
(Changed): "Prompts between agents carry an `<aot-message>` header, and
`reply_prompt` answers the last sender without a target."

## Task 3: kill tools (#92)

New tools `kill_window` and `kill_agent` (`tools/kill_window.rs`,
`tools/kill_agent.rs`), mirroring `read_window`/`read_agent`, with a shared
helper in `tool.rs`:

`kill_agent`:

```json
{
  "name": "kill_agent",
  "description": "End an agent you started. Takes the agent id or index.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "id": {
        "type": "string",
        "pattern": "^@[0-9]+$",
        "description": "Agent id, e.g. @9; give id, index or both"
      },
      "index": {
        "type": "integer",
        "minimum": 0,
        "description": "Agent index; give id, index or both"
      }
    },
    "anyOf": [{ "required": ["id"] }, { "required": ["index"] }],
    "additionalProperties": false
  }
}
```

`kill_window`:

```json
{
  "name": "kill_window",
  "description": "End a window you opened. Takes the window id or index.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "id": {
        "type": "string",
        "pattern": "^@[0-9]+$",
        "description": "Window id, e.g. @9; give id, index or both"
      },
      "index": {
        "type": "integer",
        "minimum": 0,
        "description": "Window index; give id, index or both"
      }
    },
    "anyOf": [{ "required": ["id"] }, { "required": ["index"] }],
    "additionalProperties": false
  }
}
```

- `kill_agent` only targets agents; `kill_window` only targets non-agent
  windows.
- Allowed only when the target's `@aot_created_by` is the caller's window;
  the tool checks it. An agent never ends itself, so the session's last
  window (always the caller's) is never a target.
- Calls `tmux.kill_window(target.id)`. Not `read_only`.
- Agent-visible text does not promise that every process ends (`nohup`,
  `setsid` and SIGHUP-ignoring processes survive).

Registry: add both after `reply_prompt`; update `test_all_tools_names_in_order`.

Tests: kills own child; refuses itself, a window the user opened, another
agent's child, an orphan with a dangling parent, and the wrong kind (agent vs.
window); unknown caller; target resolution as in task 1.

Docs: `docs/user-manual/mcp.md` rows and the ownership rule. No changelog
entry while the MCP server is unreleased.

## Task 4: tool hints

Clients decide which tools run without asking from the MCP tool annotations.
Today `tools/list` sends only `readOnlyHint`, and the spec defaults for the
missing hints (`destructiveHint: true`, `openWorldHint: true`) make every tool
that changes something look destructive and open-world.

`Tool` trait (`tools/tool.rs`): next to `read_only()`, add defaulted methods,
each documented as the hint it advertises:

- `destructive()`, default `false`: may delete or overwrite.
- `idempotent()`, default `false`: a repeated call with the same arguments has
  no further effect.
- `open_world()`, default `false`: reaches things outside the AOT session.

`list_tools` (`protocol.rs`) sends all four as `readOnlyHint`,
`destructiveHint`, `idempotentHint` and `openWorldHint`.

Overrides:

| Tool                            | readOnly | destructive | idempotent | openWorld |
| ------------------------------- | -------- | ----------- | ---------- | --------- |
| `list_*`, `read_*`              | true     | false       | false      | false     |
| `new_window`, `new_agent`       | false    | false       | false      | false     |
| `rename_window`, `rename_agent` | false    | false       | true       | false     |
| `send_prompt`, `reply_prompt`   | false    | false       | false      | false     |
| `send_command`                  | false    | true        | false      | true      |
| `kill_window`, `kill_agent`     | false    | true        | true       | false     |

- `send_command` runs any shell command, so it can delete data and reach the
  network.
- `send_prompt`/`reply_prompt` only add a prompt; what the receiving agent does
  is up to its own permissions.
- `kill_*` is idempotent: a second call on the same id has no further effect,
  even though it fails.

Tests: `tools/list` returns the four hints (update
`test_tools_list_returns_registered_tools`); each tool's hints match the
table.

Docs: `docs/user-manual/mcp.md` notes which tools are marked destructive, so
users know which ones their agent asks about. No changelog entry while the MCP
server is unreleased.

## Task 5: tool access list (#93)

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

Each task produces a single branch and PR, stacked: task 1 branches from
`main`, each later task from the previous task's branch. Tasks 4 and 5 do not
depend on the others and can move up the stack.
Each PR closes its issue (#68, none, #92, none, #93) and has a manual How to test
section, including a check of the new schemas with several agents. Each
task's PR is opened as soon as its code is committed, then the task goes
through the [review](#review-after-each-task); the next task starts only once
that review is addressed.

## Review after each task

When a task's code is committed and pushed and its PR is opened, the
implementing agent asks a reviewer agent to check it through AOT's MCP
tools.

1. Start the reviewer with `new_agent`:

   ```json
   {
     "command": "omp",
     "args": ["--model", "opencode-go/qwen3.7-plus"],
     "name": "aot-review",
     "dir": "<absolute path of the repository>"
   }
   ```

   `opencode-go/qwen3.7-plus` is Qwen 3.7 Plus from the OpenCode Go provider,
   as `omp` names it.

2. Give it the review with `send_prompt`, targeting the `aot-review` agent
   returned by `new_agent`. Fill in the task and its base branch: `main` for
   task 1, otherwise the previous task's branch.

   ```text
   Review the local branch <branch> against its base <base>
   (git diff <base>...HEAD, git log <base>..HEAD). It implements task <N>
   of docs/plan/2026-12-01-agent-relations.md.

   - Do not change any file, commit, or switch branches.
   - Do not build, run tests, linters or the app; CI does that.
   - Check code quality, and that the change follows the plan task, the
     rules in AGENTS.md, and the ADRs in docs/adr.
   - List each finding with file:line, the rule or reason, and a suggested
     fix; say so when there are none.

   When done, send your feedback back with reply_prompt.
   ```

3. Wait for the reply, fix what holds up, push the fixes to the PR, and note
   in the PR description which findings were addressed or set aside and
   why.

The task is complete only when the review has run and every finding is
addressed (fixed, or set aside with a reason). Until then its tracker row
stays 🔍 In review and the next task does not start.

Until task 2 lands, `reply_prompt` takes a target: the reviewer replies to
the index in the prompt's signature. From task 2 on, it replies to the
implementing agent without a target.

## Out of scope

- An on-disk event log of relations, as a base for saving and restoring
  sessions. Window ids reset with the tmux server, so a log must be tied to
  one server run.
- Showing relations in the TUI (e.g. a child marker or a tree view).
- Killing grandchildren, or re-parenting orphans to the grandparent.
- `new_agent` args allowlists and per-agent tool rules (#93).
