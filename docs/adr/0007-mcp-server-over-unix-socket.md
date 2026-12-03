# 0007. MCP server over a unix socket with a stdio shim

## Status

Accepted

## Context

Agents running inside AOT orchestrate windows and other agents through MCP.
Agents spawn MCP servers as stdio processes, but the tmux state lives in the
main AOT process, and AOT must know which window each call comes from.

## Decision

- The main process runs the MCP server on a unix socket in a background
  thread: `$XDG_RUNTIME_DIR/aot/mcp/mcp.sock`, or the data dir without one.
  The first AOT instance owns the socket.
- Agents spawn `aot mcp`, a stdio shim that sends the agent's `TMUX_PANE` in
  a handshake, then copies bytes both ways.
- The JSON-RPC/MCP protocol is hand-rolled (`protocol.rs`) and dual-era: the
  legacy `initialize` flow and the modern per-request `_meta`.
- Each tool is one file under `tools/` implementing the `Tool` trait and is
  registered in `registry.rs`; shared argument and target helpers live in
  `tool.rs`.

## Consequences

- Every tool call knows its caller window, which is the base for signing
  prompts and for ownership rules.
- No MCP crate: the protocol code is ours to keep up to date
  ([0002](0002-prefer-std-over-crates.md)).
