# 0009. Stable window ids and `id`/`index` targets

## Status

Accepted

## Context

A window index changes when windows move: with tmux `renumber-windows on`,
closing a window shifts every index after it. Tracking windows by index made
the TUI selection and the MCP tools act on the wrong window after a move, and
gave nothing stable to key relations between agents on. tmux also gives each
window an id (`@N`) that stays the same for as long as the window is open.

Users and agents refer to windows by the index shown in the TUI, so the index
stays useful as a reference too.

## Decision

- Windows are tracked by their tmux id. `Window.id` holds it as tmux prints
  it (`"@9"`), never parsed to a number; `Window.index` holds the index.
- tmux commands target a window by its id (`-t @9`), never by
  `<session>:<index>`.
- An id always carries its `@` and an index is always a plain integer, in
  tool arguments, tool results and agent-visible text, so the two are never
  mistaken for each other ("window 2" is an index, "window @2" an id).
- Tools that target a window take `id`, `index` or both, with `anyOf`
  requiring at least one. Formats are strict: an id without `@` or an index
  that is not a JSON integer is refused.
- The window is looked up right before acting: by id when given, else by
  index. An unknown id never falls back to the index. When both are given and
  point at different windows, the call is refused.
- Tool results carry both `id` and `index`.

## Consequences

- Relations and ownership can be keyed by the id (e.g. tmux user options on
  the window).
- Ids reset when the tmux server restarts, so they cannot outlive it.
- Clients that sent an index as a string (`"3"`) must send an integer.
- The mismatch error names `list_agents`/`list_windows`, an accepted
  exception to the "no pointers to other tools" rule of
  [0008](0008-agent-visible-mcp-text.md).
