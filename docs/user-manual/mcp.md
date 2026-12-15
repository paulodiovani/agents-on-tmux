## AOT MCP Server

AOT exposes an [MCP](https://modelcontextprotocol.io/) server that lets agents running inside AOT orchestrate other windows and agents: list them, start new ones, read their output, run commands, and send prompts to each other.

The server runs inside the main `aot` process while AOT is running. Agents connect to it through the `aot mcp` command, a small stdio bridge that each agent starts as a regular MCP server.

AOT never changes agent configurations; add the MCP server to each agent you want to use it.

### Requirements

- AOT is running, and the agent runs in a window of the AOT session.
- The `aot` binary is in the agent's `PATH` (or use its absolute path as the command).

### Configuration

Every agent uses the same stdio server: command `aot`, arguments `mcp`. Only the configuration format changes.

#### Claude Code

Project scope, in `.mcp.json` at the project root:

```json
{
  "mcpServers": {
    "aot": {
      "command": "aot",
      "args": ["mcp"]
    }
  }
}
```

Or add it for all projects:

```sh
claude mcp add --scope user aot -- aot mcp
```

#### OpenCode

Project scope, in `opencode.jsonc` at the project root (see [OpenCode MCP servers](https://opencode.ai/docs/mcp-servers/)):

```jsonc
{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "servers": {
      "aot": {
        "type": "local",
        "command": ["aot", "mcp"]
      }
    }
  }
}
```

Use `opencode mcp add --global` to make it available in every project.

AOT identifies each agent by its own window, so each OpenCode instance must run its own server (see [OpenCode CLI](https://opencode.ai/docs/cli/)). Either:

- start OpenCode with `opencode --standalone` (with `new_agent`, pass `"args": ["--standalone"]`), or
- run `opencode service set disabled true` once, so every OpenCode instance runs standalone.

#### omp

User scope, in `~/.omp/agent/mcp.json` (project scope: `.omp/mcp.json`; see [omp MCP](https://omp.sh/docs/mcp)):

```json
{
  "mcpServers": {
    "aot": {
      "command": "aot",
      "args": ["mcp"]
    }
  }
}
```

Or add it with `/mcp add` in a session. omp also imports MCP servers configured for other agents, such as Claude Code, so an existing `aot` entry there works too. Run `/mcp reload` in a running session to pick up changes.

AOT identifies each agent by its own window, so each omp instance must run its own MCP servers instead of sharing them through omp's background daemon. Turn sharing off in `~/.omp/agent/config.yml`, then restart running omp instances:

```yaml
mcp:
  shared: false
```

#### Pi

User scope, in `~/.pi/agent/mcp.json` (project scope: `.pi/mcp.json`):

```json
{
  "mcpServers": {
    "aot": {
      "command": "aot",
      "args": ["mcp"]
    }
  }
}
```

Or add it with `pi mcp add aot -- aot mcp`. Run `/reload` in a running session to pick up the change.

#### Other agents

Configure a local (stdio) MCP server named `aot` that runs `aot` with the single argument `mcp`, following the agent's MCP documentation.

### Tools

A **window** is a terminal in the AOT session running a shell or a command; an **agent** is a window running an AI coding agent.

Windows and agents have two references, and every tool that targets one takes either or both:

- **id**: `@` followed by a number (e.g. `@9`). It stays the same for as long as the window is open.
- **index**: the number shown in the TUI (e.g. `3`). It can change when windows are moved or renumbered.

The two forms never overlap: "window 3" means index 3, and "window @3" means id `@3`. Ids are always given with their `@` and indexes as plain integers. When both are given, they must point to the same window, otherwise the call is refused.

| Tool             | Description                                                                              |
| ---------------- | ---------------------------------------------------------------------------------------- |
| `list_windows`   | List windows running a shell or a command: id, index, name, command, current_dir, active |
| `list_agents`    | List agents: id, index, name, agent, command, current_dir, active                        |
| `read_window`    | Read the latest output of a window (default 50 lines, max 2000)                          |
| `read_agent`     | Read the latest output of an agent                                                       |
| `new_window`     | Open a new window running a shell or a given command, with optional name and directory   |
| `new_agent`      | Start a new agent (defaults to the caller's agent), with optional arguments, name, and directory |
| `rename_window`  | Rename a window                                                                          |
| `rename_agent`   | Rename an agent, including the caller itself                                             |
| `send_command`   | Run a command (program and arguments) in a window running a shell                        |
| `send_prompt`    | Give a prompt to another agent                                                           |
| `reply_prompt`   | Reply to the last agent that gave the caller a prompt                                    |
| `kill_window`    | End a window the caller opened                                                           |
| `kill_agent`     | End an agent the caller started                                                          |

Notes:

- New windows and agents open in the background; your current view does not switch.
- A window started with a command closes when the command exits.
- `new_agent` reports an error when the agent exits right after starting (for example, when it is not installed).
- `send_command` passes each argument as-is; shell syntax such as pipes or redirection is not interpreted.
- Agents cannot send commands or prompts to their own window.
- Agents end only the windows and agents they created.
- `new_window`, `new_agent`, `rename_window` and `rename_agent` return the window's id and index.
- Each tool tells the agent how risky it is, and agents use that to decide which tools need your approval. `list_*` and `read_*` are marked read-only; `send_command`, `kill_window` and `kill_agent` are marked destructive, and `send_command` also reaches outside the AOT session, since it can run any command.

### Restricting tools

Two settings limit the tools AOT serves to agents (see [Configuration](../../README.md#configuration)):

- `mcp_disabled_tools` (`--mcp-disabled-tools=a,b`, `AOT_MCP_DISABLED_TOOLS`): tools agents cannot use, e.g. `["send_command", "kill_agent"]`. An unknown tool name stops AOT at startup.
- `mcp_read_only` (`--mcp-read-only`, `AOT_MCP_READ_ONLY`): serve only `list_*` and `read_*`.

Restricted tools are missing from the agent's tool list, and calling one fails as an unknown tool.

Only the first AOT instance runs the MCP server (see [Multiple AOT instances](#multiple-aot-instances)), so its settings apply to every agent, including those in instances started later.

### Prompts between agents

Prompts sent with `send_prompt` and `reply_prompt` arrive wrapped in a header that names the sender and how to answer:

```
<aot from="@9 reviewer" reply-with="reply_prompt">
Please review the changes in src/main.rs
</aot>
```

```
<aot from="@12 worker" reply-with="send_prompt">
The tests pass now
</aot>
```

- `from` is the sender's id followed by its window name.
- `reply-with` names the tool that answers the message: `reply_prompt` for a prompt sent with `send_prompt`, and `send_prompt` (with the id in `from`) for a reply sent with `reply_prompt`.

AOT remembers the last agent that prompted each agent with `send_prompt`, so `reply_prompt` takes only the reply and sends it to that agent. Replies leave it unchanged: an agent that gets replies from several agents answers each one with `send_prompt` and the id in its `from`, and its own `reply_prompt` still reaches the agent that prompted it. When a second agent prompts in between, the reply goes to the second one; the first can still be reached with `send_prompt` and the id in its header. Not every prompt needs a reply.

AOT also records which agent created each window or agent with `new_window` or `new_agent`.

Sending and replying to prompts requires AOT to identify the sending agent, which works when the agent starts `aot mcp` itself, from its own window. For OpenCode and omp, see their configuration above.

### Multiple AOT instances

All AOT instances share the same session, so a single MCP server is enough: the first instance owns it and the others skip starting one. If the owner exits while others keep running, the MCP server is unavailable until AOT is started again.

### Troubleshooting

| Message                                       | Meaning                                                                                       |
| --------------------------------------------- | --------------------------------------------------------------------------------------------- |
| `AOT MCP not running (no server at ...)`      | AOT is not running. Start AOT, then reconnect the agent's MCP server.                         |
| `AOT closed the connection (did AOT exit?)`   | AOT exited or was restarted after the agent connected. Reconnect the agent's MCP server.      |
| `You are not running inside AOT, ...`         | The agent was not started in a window of the AOT session, so it cannot be identified.         |
| `Failed to identify your own window: ...`     | The agent's MCP server runs outside its window. For OpenCode, which also fails to connect at start in this case, run it standalone (see [OpenCode](#opencode)); for omp, turn off `mcp.shared` (see [omp](#omp)). |

Run AOT with `--debug` to log MCP server activity to the AOT log file.
