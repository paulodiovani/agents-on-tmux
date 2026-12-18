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
- **Window vs. split is structural.** The first live pane of a tmux window is
  that window's entry; every other live pane is a split window. Dead panes
  (`#{pane_dead}`, only kept when a user enables `remain-on-exit`) are not
  listed. "Main pane" always means the window entry; with a retained dead
  pane, the visual left pane of the layout can differ. A window whose panes
  are all dead has no entry, so the MCP cannot kill or rename it; accepted. A window entry has an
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
- **`active`** means the user is looking at it: the window is the session's
  active window and the pane is its window's active pane
  (`#{window_active}` and `#{pane_active}`). Today it means the window alone.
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
  `index: Option<u32>` (set only for the window entry), `name` (the window
  name for the window entry, else `@aot_name` or the running command),
  `pane_pid`, `running_command`, `current_dir`, `is_active`,
  `aot_created_by`, `aot_prompted_by`.
- `Tmux::list_panes()`: `list-panes -s -t <session> -F <pane format>`, reading
  `#{pane_id}`, `#{window_id}`, `#{window_index}`, `#{window_name}`,
  `#{pane_pid}`, `#{pane_current_command}`, `#{pane_current_path}`,
  `#{window_active}`, `#{pane_active}`, `#{pane_dead}`, `@aot_name` and the
  relation options. Dead panes are dropped; the first remaining pane per
  `window_id` is the window entry (`list-panes -s` groups panes by window in
  pane-index order, and `main-vertical` also takes the lowest-index pane as
  main).
- `Tmux::new_window_pane(name, dir, command) -> Pane`: `new-window -d -P -F
  <pane format>`, so `new_window`/`new_agent` without `split` get the new
  window's pane id directly; it sets `index = Some(window_index)` and the
  name from `#{window_name}`. The TUI keeps `create_window`.
- `Tmux::split_pane(window_id, dir, command: Option<&[String]>) -> Pane`:
  argv like `create_window`; it lists the window's panes to find the last live
  one and runs `split-window -d -t <last live pane> -c <dir> -P -F <pane format> [-- argv...]`; then, on every split,
  `set-option -w -t <window_id> main-pane-width 50%` and `select-layout -t
  <window_id> main-vertical`. The returned `Pane` has `index = None`.
- `split_pane` maps a `CommandFailed` whose stderr contains `no space for a
  new pane` (tmux: "create pane failed: no space for a new pane") to a new
  `TmuxError::NoSpace` variant.
- `Tmux::kill_pane(pane_id, window_id)`: `kill-pane -t <pane_id>`, then
  re-applies the layout on `window_id` when panes remain.
- `Tmux::set_pane_option(pane_id, name, value)`: `set-option -p -t %N`.
  Replaces `set_window_option` for the relation options; its two callers move
  over: `record_parent` (`tool.rs`, `@aot_created_by`) and
  `send_prompt.rs::deliver` (`@aot_prompted_by`). `set_window_option` is
  removed when nothing else uses it.
- `parse_relation` validates values with a new `is_pane_id` (`%N`) instead of
  `is_window_id`; old `@N` values are logged and read as unset.
- Pane option lookups fall back to the window's options. `split_pane` and
  `new_window_pane` write both relation options with empty values on the new
  pane, so it never inherits window-level relations; `parse_relation` reads
  empty as `None`. `@aot_name` is only ever set on panes, so it has nothing to
  inherit.
- A split window's name returned right after creation: the given name, else
  the program (`argv[0]` basename), else the basename of the `default-shell`
  option, since `#{pane_current_command}` can still be empty right after the
  split. It is a creation-time value: later listings use
  `#{pane_current_command}`, which can differ (as tmux's automatic window names
  do).
- `capture_pane`, `send_keys` and `paste_buffer` already take a `-t` target;
  they are called with pane ids.
- `kill_window`, `rename_window` and `list_windows` stay for the TUI and for
  window entries (`window_id`); split windows are renamed with
  `set_pane_option(id, "@aot_name", name)`.
- Pane options need tmux 3.0 and a percentage `main-pane-width` tmux 3.2, so
  the minimum is tmux 3.2.

Tests (mocked executor): command args for each new command; pane-line
parsing, including first-pane detection, dead panes, `active`, empty and old
`@N` relation options and a window with several splits; the no-space error
mapping; the immediate name fallbacks.

## Step 2: pane ids in the MCP

`src/frontends/mcp/tools/tool.rs`:

- Targets resolve against `list_panes`. `target_schema` id pattern becomes
  `^%[0-9]+$`, description "Window id, e.g. %9; give id, index or both"
  (agent wording keeps "window"/"agent").
- `id_argument` accepts `%N` only (`is_pane_id`); error "Window ids start
  with %, e.g. %33".
- An index finds the window entry with that index. A split window's id with
  an index is refused ("Target window %3 by id").
- `caller_window` becomes `caller_pane`: the caller's pane from
  `CallContext.pane`, looked up in `list_panes`. `send_target`'s self check
  compares `CallContext.pane` directly, so `window_for_pane` has no callers
  left and is removed.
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
  `kill_pane(id, window_id)`.
- `rename_window`/`rename_agent`: window entry → `rename_window(window_id)`;
  split window → `@aot_name` pane option. Results omit `index` for split
  windows, as every result does.
- `new_window`/`new_agent` without `split` use `new_window_pane`;
  `record_parent` and `new_agent`'s `check_still_running` use the returned
  pane id (and its pid).
- Server `INSTRUCTIONS` (`protocol.rs`): ids become e.g. `%9`; a split
  window opens next to the window that opened it and is targeted by id.

Tests: every tool against a mixed list (windows, splits, a promoted split);
id/index rules for splits; caller inside a split; kill split vs. window;
rename of a window and of a split window; split names falling back to the
command; prompt header from a split.

## Step 3: `split` argument

`new_window` and `new_agent`:

- Schema: `"split": { "type": "boolean", "default": false, "description":
  "Open as a split window next to your own" }`.
- Descriptions add `split` to the optional arguments, e.g. new_window:
  "... Optional: command, name, dir and split. Returns {\"id\", \"index\",
  \"name\", \"current_dir\"}; split windows return an id without index."
- `split: true`: resolve the caller's pane (error when unknown);
  `split_pane(caller.window_id, dir, command)`; set `@aot_name` when `name` is
  given; record the parent; return the entry without `index`.
- `TmuxError::NoSpace`: "Your window is full; open a separate window".

Tests: split from a main pane, from a split, without a caller, with and
without a name, with no room; the layout is re-applied; focus is never changed (no
`select-pane`/`select-window` calls).

Wording checks with several agents (ADR 0008) before merging.

## Step 4: docs

- ADR 0010 "Pane ids and splits": supersedes ADR 0009's id format (`@N` →
  `%N`), records the structural window/split rule and per-pane relations;
  mark 0009 as partially superseded and list 0010 in `docs/adr/README.md` and
  `AGENTS.md`. ADR 0008's agent-visible rules apply unchanged.
- `docs/user-manual/mcp.md`: `split` argument, layout, ids, `active`, kill
  and naming of split windows, minimum tmux version 3.2 (also in
  `README.md` requirements).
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
