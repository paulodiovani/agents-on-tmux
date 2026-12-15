# Agents on TMUX

A TMUX-based AI Agents orchestrator.

<p align="center">
  <img src="assets/media/screenshot.png" />
</p>

> [!NOTE]
> The project is in early development and subject to change or evolve. Expect new features soon.

## Design

`agents-on-tmux`, or just `aot`, works as a thin wrapper over tmux and a TUI control panel. Its features are divided into four primary modules:

- `tui` The terminal interface provides a control panel for running agents, including actions to focus, rename, stop, or start a new agent.
  The TUI run on its own TMUX pane, window, or popup, it does not highjack or wrap your terminal to run agents inside its interface.
  - Windows are organized into two tabs: **Agents** (running AI coding agents) and **Windows** (regular tmux windows).
- `mcp` An MCP server that lets agents running inside AOT list, start, read, rename, and send commands or prompts to other windows and agents. See [MCP Server](./docs/user-manual/mcp.md).
- `tmux` The TMUX communication interface, allowing to start and control a dedicated TMUX session.
- `agents` The `agents` interface, supporting popular terminal-based AI Agents and interact with them.

### Architecture

```
┌──────────────────────────────────────────────────────────────────┐
│                          aot (main.rs)                           │
├──────────────────────────────┬───────────────────────────────────┤
│         frontends/           │            backends/              │
│                              │                                   │
│       ┌────────────┐         │         ┌────────────┐            │
│       │    tui     │         │         │    tmux    │            │
│       └────────────┘         │         └────────────┘            │
│       ┌────────────┐         │         ┌────────────┐            │
│       │    mcp     │         │         │   agents   │            │
│       └────────────┘         │         └────────────┘            │
└──────────────────────────────┴───────────────────────────────────┘

┌──────────────────────────────────────────────────────────────────┐
│                      Parent TMUX Server                          │
│  ┌────────────┐   ┌──────────────────────────────────────────┐   │
│  │  TUI Pane  │   │  Isolated TMUX Server (-L agents-on-tmux)│   │
│  │            │   │   ┌──────────┐ ┌──────────┐ ┌──────────┐ │   │
│  │            │   │   │  Agent   │ │  Agent   │ │  Agent   │ │   │
│  │            │   │   │  Window  │ │  Window  │ │  Window  │ │   │
│  │            │   │   └──────────┘ └──────────┘ └──────────┘ │   │
│  └────────────┘   └──────────────────────────────────────────┘   │
└──────────────────────────────────────────────────────────────────┘
```

## Requirements

- [TMUX](https://tmux.app/)

Optional dependencies:

- [Nerd Font](https://www.nerdfonts.com/) 3+ for agent icons
- [Font Awesome](https://fontawesome.com/) 7+ for agent icons

When both icon fonts are enabled, Nerd Font custom icons take precedence.

Also check the [Recommended TMUX Config settings](./docs/user-manual/recommended-tmux-config.md).

### Dev Dependencies

Required only to build from source:

- [Rust](https://www.rust-lang.org/) 1.85+ (edition 2024)

## Install

Build and install the `aot` binary from source:

```sh
cargo install --path .
```

## Configuration

`aot` supports configuration via CLI arguments, environment variables, and a TOML config file.

**Priority chain:** CLI arguments > environment variables > config file > defaults

### Config File

Create `~/.config/aot/aot.conf` to set default values:

```toml
tui = false
no_tui = false
tui_width = 35
nerd_font = true
font_awesome = true
debug = false
mcp_disabled_tools = ["send_command", "kill_agent"]
mcp_read_only = false
```

All fields are optional. Omitted fields use their defaults (`false`, no disabled MCP tools).

### CLI Arguments

| Flag                            | Description                              |
| ------------------------------- | ---------------------------------------- |
| `--tui`                         | Launch only the terminal UI              |
| `--no-tui`                      | Do not launch the terminal UI pane       |
| `--tui-width <N>`               | TUI panel width in columns (default: 35) |
| `--nerd-font[=true\|false]`     | Enable Nerd Font icons                   |
| `--font-awesome[=true\|false]`  | Enable Font Awesome icons                |
| `--debug[=true\|false]`         | Enable debug logging to a file           |
| `--mcp-disabled-tools=<a,b>`    | MCP tools agents cannot use              |
| `--mcp-read-only[=true\|false]` | Serve only read-only MCP tools           |

### Environment Variables

| Variable                 | Description                                               |
| ------------------------ | --------------------------------------------------------- |
| `NERD_FONT`              | Enable Nerd Font icons (`1`, `true`, `yes`, `on`)         |
| `FONT_AWESOME`           | Enable Font Awesome icons (`1`, `true`, `yes`, `on`)      |
| `AOT_DEBUG`              | Enable debug logging (`1`, `true`, `yes`, `on`)           |
| `AOT_MCP_DISABLED_TOOLS` | MCP tools agents cannot use, comma separated              |
| `AOT_MCP_READ_ONLY`      | Serve only read-only MCP tools (`1`, `true`, `yes`, `on`) |

### Logging

Debug logging is disabled by default. Enable it with `--debug` or `AOT_DEBUG=1`.

Logs are written to `<cache_dir>/aot/aot.log`:

| OS      | Path                           |
| ------- | ------------------------------ |
| macOS   | `~/Library/Caches/aot/aot.log` |
| Linux   | `~/.cache/aot/aot.log`         |
| Windows | `%LOCALAPPDATA%\aot\aot.log`   |

Nothing is logged if the cache directory cannot be determined.

## How does it work

1. Start the application with `aot`.
1. The application checks if a parent TMUX session is running or stops if not.
1. Creates an isolated TMUX server using `tmux -L agents-on-tmux` and starts a dedicated session named `agents-on-tmux` on it.
1. The TUI control panel is started by default on a left panel. Can also be started with `aot --tui` or skipped with `aot --no-tui`. The panel retains its width (`tui_width`, 35 columns by default) when the terminal is resized.
1. User can interact with the dedicated session using the TUI control or standard TMUX bindings.
   The TUI footer shows its own keybindings while the TUI pane is focused, and the TMUX bindings for the nested session (resolved from your own `list-keys`) when it is not — including how to reach the nested session's prefix: typed twice (`C-b C-b`) when both sessions share a prefix, or just once (`C-b`) when they differ.

## MCP Server

While AOT runs, agents inside it can orchestrate other windows and agents through the AOT MCP server: add a stdio MCP server running `aot mcp` to each agent. See [MCP Server](./docs/user-manual/mcp.md) for per-agent configuration and the available tools.

## Supported Agents

| AI Agent    | Detect | Start | Send messages | Respond messages | Read output |
| :---------- | :----: | :---: | :-----------: | :--------------: | :---------: |
| Aider       |   -    |   -   |       -       |        -         |      -      |
| Claude Code |   ✔️   |   ✔️  |       ✔️      |        ✔️        |      ✔️     |
| Codex       |   -    |   -   |       -       |        -         |      -      |
| Copilot     |   -    |   -   |       -       |        -         |      -      |
| Cursor      |   -    |   -   |       -       |        -         |      -      |
| Devin       |   ✔️   |   -   |       -       |        -         |      -      |
| Hermes      |   -    |   -   |       -       |        -         |      -      |
| omp         |   ✔️   |   ✔️  |       ✔️      |        ✔️        |      ✔️     |
| OpenCode    |   ✔️   |   ✔️  |       ✔️      |        ✔️        |      ✔️     |
| Pi          |   ✔️   |   ✔️  |       ✔️      |        ✔️        |      ✔️     |

✔️ supported, `-` untested, ❌ unsupported.
