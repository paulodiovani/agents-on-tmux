# 0003. Tests mock tmux and never run it

## Status

Accepted

## Context

AOT drives the user's tmux servers. Running AOT or real tmux commands during
development or tests would interfere with live sessions.

## Decision

- New code always comes with tests; coverage aims for 100%.
- Tests mock the `Tmux` trait with the mockall-generated `MockTmux`
  (`#[cfg_attr(test, mockall::automock)]`, exported from `backends::tmux` in
  test builds), with expectations set per test.
- TUI tests use `FakeTmux` (`frontends/tui/test_fake_tmux.rs`), a `MockTmux`
  backed by shared window state.
- Test-only support files are named `test_*.rs` and start with
  `#![cfg(test)]`.
- Nobody runs `cargo run`, the `aot` binary, or real tmux commands while
  implementing; the user does the final manual testing.

## Consequences

- Tests are fast and safe to run anywhere.
- Behavior that only real tmux shows is checked by hand, through each PR's
  How to test section.
