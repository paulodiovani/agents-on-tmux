# 0005. Talk to tmux through the `Tmux` trait and a `CommandExecutor`

## Status

Accepted

## Context

Every feature drives tmux, and tests must never touch a real tmux server
([0003](0003-tests-mock-tmux.md)).

## Decision

- The `Tmux` trait (`backends/tmux`) is the only contract frontends use to
  reach tmux.
- Trait methods that run a single tmux command are named after it (e.g.
  `capture_pane`, `send_keys`, `rename_window`).
- `TmuxDriver<E: CommandExecutor>` implements `Tmux`; the executor is
  injected.
- `CommandExecutor` builds every tmux process, control mode included.
  `ShellCommandExecutor` is the real one; tests use a mock.
- Events come from `watch_events`, which streams control-mode events
  (`TmuxEvent`) from a background thread, instead of polling.
- tmux state crosses the boundary as backend types (`Window`, `KeyBinding`,
  `TmuxError`).

## Consequences

- Frontends stay testable with `MockTmux`; no frontend spawns tmux itself.
- New tmux features start with a trait method and a driver test.
