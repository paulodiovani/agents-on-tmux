# Architecture Decision Records

Each file records one design decision: why it was made and what follows from
it. Code changes must follow the accepted ADRs; a change that goes against
one first adds a new ADR that supersedes it.

| ADR | Decision | Status |
|---|---|---|
| [0001](0001-rust-module-conventions.md) | Rust module conventions | Accepted |
| [0002](0002-prefer-std-over-crates.md) | Prefer std over new crates | Accepted |
| [0003](0003-tests-mock-tmux.md) | Tests mock tmux and never run it | Accepted |
| [0004](0004-isolated-tmux-server.md) | Run the nested session on its own tmux server | Accepted |
| [0005](0005-tmux-trait-and-command-executor.md) | Talk to tmux through the `Tmux` trait and a `CommandExecutor` | Accepted |
| [0006](0006-presentation-in-frontends.md) | Presentation belongs to frontends; ANSI colors only | Accepted |
| [0007](0007-mcp-server-over-unix-socket.md) | MCP server over a unix socket with a stdio shim | Accepted |
| [0008](0008-agent-visible-mcp-text.md) | Agent-visible MCP text and tmux field names | Accepted |
| [0009](0009-stable-window-ids-and-targets.md) | Stable window ids and `id`/`index` targets | Accepted |

## Format

`NNNN-short-title.md`, numbered in order, with these sections:

- **Status**: Proposed, Accepted, or Superseded by ADR NNNN.
- **Context**: the problem and the forces behind the decision.
- **Decision**: what was decided, stated as rules.
- **Consequences**: what follows, good and bad.
