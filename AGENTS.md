# AGENTS.md

## Architecture decisions

Read the ADRs in [`docs/adr`](docs/adr/README.md) before changing or reviewing
code, and follow them. A change that goes against an ADR first adds a new ADR that
supersedes it.

- [0001](docs/adr/0001-rust-module-conventions.md) Rust module conventions
- [0002](docs/adr/0002-prefer-std-over-crates.md) Prefer std over new crates
- [0003](docs/adr/0003-tests-mock-tmux.md) Tests mock tmux and never run it
- [0004](docs/adr/0004-isolated-tmux-server.md) Run the nested session on its own tmux server
- [0005](docs/adr/0005-tmux-trait-and-command-executor.md) Talk to tmux through the `Tmux` trait and a `CommandExecutor`
- [0006](docs/adr/0006-presentation-in-frontends.md) Presentation belongs to frontends; ANSI colors only
- [0007](docs/adr/0007-mcp-server-over-unix-socket.md) MCP server over a unix socket with a stdio shim
- [0008](docs/adr/0008-agent-visible-mcp-text.md) Agent-visible MCP text and tmux field names
- [0009](docs/adr/0009-stable-window-ids-and-targets.md) Stable window ids and `id`/`index` targets

## Commands

- `cargo build` — build the `aot` binary
- `cargo run` — run `aot`
- `cargo run -- --tui` — run with the TUI frontend
- `cargo test` — run all tests
- `cargo test <name>` — run a single test or filter by name
- `cargo clippy --all-targets -- -D warnings` — lint, tests included
- `cargo fmt --check` — format check
- Verify order: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`

## Testing

- Always write tests for new code; see [0003](docs/adr/0003-tests-mock-tmux.md).
- Never run the code (`cargo run`, the `aot` binary, or real tmux commands) during
  implementation — it would interact with existing tmux sessions. Only run tests with
  mocked tmux. The user will do the final (manual) testing.

## Git operations

- Don't make write git operations (commit, push, rebase, etc.) unless explicitly asked by the user.
- Commit messages should be a single line; use bullets for additional changes only when needed.

## Architecture

Binary crate (`aot`, package name `agents-on-tmux`).

Two top-level modules under `src/`:

- `backends/` — tmux communication interface
  - `Tmux` trait defines the contract (session management, watch_events, window CRUD, split_window, resize_pane, list_keys, show_options, prompt_rename_window, capture_pane, window_for_pane, send_keys, paste_buffer, rename_window, set_window_option)
  - `TmuxDriver<E: CommandExecutor>` implements `Tmux` with dependency injection
  - `CommandExecutor` trait abstracts tmux command execution (real `ShellCommandExecutor` + mock for tests)
  - `watch_events` streams a session's control-mode events (`TmuxEvent`) from a background thread
  - `Window` struct represents tmux window state (id `@N`, index, name, running_command, started_at, notification_pending, is_active, current_dir, and the `@aot_created_by`/`@aot_prompted_by` relation options)
  - `KeyBinding` struct represents a tmux key binding (key, command)
  - `TmuxError` enum for error handling
  - `agents.rs` identifies agents by name and command
  - `shell.rs` builds shell-quoted command lines from argv
  - `process.rs` `Processes` trait looks up process start times (`SystemProcesses`, via sysinfo)
  - `logger.rs` std-only global file logger (`init`, lazy `debug!`/`info!`/`error!` macros used as `logger::debug!(...)`)

- `frontends/` — interfaces to AOT features
  - `tui/` terminal UI (app, event, icons, mouse, path, theme, ui)
    - `app/` the `App`: `state.rs` (TUI state and user actions), `run_loop.rs` (event loop and input dispatch), `hints.rs` (nested-session key hints); `test_fixtures.rs` builds test apps
    - `key_to_action` maps keyboard input to `Action` enum
    - `Theme` defines visual styles
    - `ui::draw` renders the interface
  - `mcp/` MCP server for agents running inside AOT
    - `server.rs` unix socket server running in a background thread of the main process
    - `shim.rs` the `aot mcp` stdio bridge agents spawn
    - `protocol.rs` hand-rolled JSON-RPC/MCP handler (`McpHandler`, `Protocol` trait)
    - `tools/` one file per tool implementing the `Tool` trait, registered in `registry.rs`; shared argument and target helpers in `tool.rs`

Entry point: `main.rs` parses CLI args with clap (`aot mcp` runs only the MCP bridge and returns), sets up logging, then calls `run`. `run` gets its process-wide effects from a `Launcher` (`SystemLauncher` for real, `MockLauncher` in tests): it gets the parent session driver (default server) and the nested driver (isolated server), ensures the nested session exists, and starts the MCP server. Without `--tui`, it splits a pane in the parent session to launch the TUI and attaches to the nested session. With `--tui`, it runs the TUI directly.
