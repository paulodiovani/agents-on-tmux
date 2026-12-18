# Split windows spec

Date: 2026-12-17

Agents can open shells, commands and other agents as **splits** of their own
window instead of separate windows. Splits suit small tasks: a code check, a
script, an exploration. The feature is MCP-only; the TUI is unchanged.

## Decisions

- **`split` argument.** `new_window` and `new_agent` take an optional boolean
  `split` (default `false`). With `true`, the new entry opens as a split of the
  caller's own window. The caller never chooses the target window or the
  direction.
- **Caller required.** A split always goes in the caller's window. A caller
  outside AOT gets the existing "your own window is unknown" error; there is no
  fallback to a full window.
- **Layout.** AOT owns the layout: the window's first pane is the main pane on
  the left at 50% width, splits stack in a column on the right with equal
  heights (tmux `main-vertical`, `main-pane-width 50%`). The layout is
  re-applied after each split AOT opens or ends, which resets manual resizes in
  that window.
- **Nested splits.** A caller that is itself a split adds the new split to the
  same window's right column.
- **No focus.** AOT never focuses a split; the caller's pane stays active. The
  user can still focus panes with tmux key bindings.
- **Every entry is identified by its pane id.** Windows and splits alike have
  an id `%N` (the tmux pane id) in tool arguments, results and prompt headers.
  `@N` window ids leave the MCP. Pane ids stay the same when tmux moves a pane
  (`break-pane`, `join-pane`), so identities and relations survive those moves.
  The TUI keeps tracking windows by `@N` internally.
- **Agents see split windows as windows.** "Split" is how a window was opened
  and that it has no index, nothing more: agent-visible text never calls a
  split something other than a window, and every window has a name.
- **Window vs. split is structural.** The first pane of a tmux window is that
  window's entry; every other pane is a split window. A window entry has an
  `index`; a split window has none.
  - `break-pane`: the pane becomes a window and gains an index, keeping its
    id. Its name becomes the tmux window name.
  - `join-pane`: a window's pane becomes a split window and loses its index,
    keeping its id. Its name falls back to its command.
  - The main pane exits while splits remain: the first split becomes the
    window entry (same id, gains an index, takes the tmux window name).
- **Flat lists.** `list_windows` and `list_agents` list windows and splits
  together, filtered by kind as today (a shell split in an agent's window is
  listed by `list_windows`). There is no `split` flag and no host window field;
  split windows simply carry no `index`.
- **Targeting.** Tools take `id`, `index` or both, as in ADR 0009, with `id`
  now `%N`. An index names a window entry. Both given: they must name the same
  entry; a split id with any index is refused.
- **Window tools act on the main pane**, never on whatever pane is active:
  read, send and the "is yourself" checks address the entry's own pane.
- **Kill.** The ownership rule is unchanged (only entries you created; never
  yourself). Killing a split ends that pane only. Killing a window entry ends
  the whole tmux window, including splits other agents created in it.
- **Names for every window.** A window entry's name is its tmux window name. A
  split window's name is stored in an `@aot_name` pane option; without one it
  is the split's running command (like tmux's automatic window names).
  `name` works with `split: true`, and `rename_window`/`rename_agent` rename
  split windows too. Renaming a window entry resolves its pane to its
  `window_id` and renames the tmux window.
- **Relations per pane.** `@aot_created_by` and `@aot_prompted_by` are stored
  as pane options and hold pane ids, so they move with the pane. The caller is
  identified by its own pane (`CallContext.pane`), not its window.
- **Breaking MCP change.** Ids change from `@9` to `%9`. Agents re-read schemas
  each session, so only ids kept across sessions break. Relations recorded
  before the upgrade hold `@N` values and match nothing afterwards: older
  children can no longer be killed and `reply_prompt` finds no pending prompt
  from them. Accepted.

## Step 1: pane-level backend

`src/backends/tmux/commands.rs`:

- New `Pane` struct for the MCP: `id` (`%N`), `window_id` (`@N`),
  `index: Option<u32>` (set only for the first pane of its window), `name`
  (the window name for the first pane, else `@aot_name` or the running
  command), `pane_pid`, `running_command`, `current_dir`, `is_active`,
  `aot_created_by`, `aot_prompted_by`.
- `Tmux::list_panes()`: `list-panes -s -t <session> -F <pane format>`, reading
  `#{pane_id}`, `#{window_id}`, `#{window_index}`, `#{window_name}`,
  `#{pane_pid}`, `#{pane_current_command}`, `#{pane_current_path}`,
  `#{pane_active}`, `@aot_name` and the relation options. The first pane listed per
  `window_id` is the window entry (tmux lists panes in pane-index order).
- `Tmux::split_pane(window_id, dir, command) -> Pane`: `split-window -d -t
  <last pane of the window> -c <dir> -P -F <pane format> [-- command]`, then
  `select-layout -t <window_id> main-vertical` with `main-pane-width 50%` set
  on the window. A tmux "no space for new pane" failure maps to its own
  `TmuxError` variant.
- `Tmux::kill_pane(pane_id)`, followed by re-applying the layout on the host
  window when panes remain.
- `Tmux::set_pane_option(pane_id, name, value)`: `set-option -p -t %N`.
  Replaces `set_window_option` for the relation options.
- Pane option lookups fall back to the window's options. `split_pane` writes
  both relation options with empty values on the new pane, so a split never
  inherits its window's relations; `parse_relation` reads empty as `None`.
  `@aot_name` is only ever set on panes, so it has nothing to inherit.
- `capture_pane`, `send_keys` and `paste_buffer` already take a `-t` target;
  they are called with pane ids.
- `kill_window`, `rename_window` and `list_windows` stay for the TUI and for
  window entries (`window_id`); split windows are renamed with
  `set_pane_option(id, "@aot_name", name)`.
- Pane options need tmux 3.0; percentage `main-pane-width` needs a newer
  tmux. Check the man page and note the minimum in the user manual.

Tests (mocked executor): command args for each new command; pane-line
parsing, including first-pane detection, empty relation options and a window
with several splits; the no-space error mapping.

## Step 2: pane ids in the MCP

`src/frontends/mcp/tools/tool.rs`:

- Targets resolve against `list_panes`. `target_schema` id pattern becomes
  `^%[0-9]+$`, description "Window id, e.g. %9; give id, index or both"
  (agent wording keeps "window"/"agent").
- `id_argument` accepts `%N` only; error "Window ids start with %, e.g. %33".
- An index finds the window entry with that index. A split window's id with
  an index is refused ("Split window %3 has no index; target it by id").
- `caller_window` becomes `caller_pane`: the caller's pane from
  `CallContext.pane`, looked up in `list_panes`.
- `record_parent` sets `@aot_created_by` = caller pane id on the new pane.
- `send_target`/`kill_target` compare pane ids; `kill_target` checks
  `aot_created_by` against the caller's pane id.

Tools:

- `list_windows`/`list_agents`: one entry per pane, filtered by kind;
  `index` only on window entries, `name` on all.
- `read_*`, `send_command`, `send_prompt`, `reply_prompt`: act on the pane
  id. The `<aot from="%12 me">` header carries the sender's pane id and name;
  `@aot_prompted_by` is set on the target pane.
- `kill_window`/`kill_agent`: window entry → `kill_window(window_id)`; split →
  `kill_pane(id)`.
- `rename_window`/`rename_agent`: window entry → `rename_window(window_id)`;
  split window → `@aot_name` pane option.
- `new_agent`'s `check_still_running` compares pane id and pid.
- Server `INSTRUCTIONS` (`protocol.rs`): ids become e.g. `%9`; a split
  window opens beside its opener and has no index.

Tests: every tool against a mixed list (windows, splits, a promoted split);
id/index rules for splits; caller inside a split; kill split vs. window;
rename of a window and of a split window; split names falling back to the
command; prompt header from a split.

## Step 3: `split` argument

`new_window` and `new_agent`:

- Schema: `"split": { "type": "boolean", "default": false, "description":
  "Open as a split of your window, beside you, instead of a separate window" }`.
- Descriptions add `split` to the optional arguments, e.g. new_window:
  "... Optional: command, name, dir and split. Returns {\"id\", \"index\",
  \"name\", \"current_dir\"}; split windows have no index."
- `split: true`: resolve the caller's pane (error when unknown);
  `split_pane(caller.window_id, dir, command)`; set `@aot_name` when `name` is
  given; record the parent; return the entry without `index`.
- No room: "No room for another split window beside you".

Tests: split from a main pane, from a split, without a caller, with and
without a name, with no room; the layout is re-applied; focus is never changed (no
`select-pane`/`select-window` calls).

Wording checks with several agents (ADR 0008) before merging.

## Step 4: docs

- ADR 0010 "Pane ids and splits": supersedes ADR 0009's id format (`@N` →
  `%N`), records the structural window/split rule and per-pane relations;
  mark 0009 as partially superseded and list 0010 in `docs/adr/README.md` and
  `AGENTS.md`. ADR 0008's agent-visible rules apply unchanged.
- `docs/user-manual/mcp.md`: `split` argument, layout, ids, kill and naming
  of split windows, minimum tmux version.
- `AGENTS.md` architecture: `Pane`, `list_panes`, `split_pane`, `kill_pane`,
  `set_pane_option`.
- `CHANGELOG.md` `[Unreleased]`:
  - Added: "MCP `new_window` and `new_agent` can open splits of the caller's
    window with `split: true`"
  - Changed: "MCP ids are now pane ids (`%9` instead of `@9`), so they stay
    the same when panes move; relations recorded before the upgrade are lost"

## Out of scope

- TUI listing, commands or key bindings for splits; the TUI keeps listing
  windows.
- Caller-chosen split direction, size or target window.
