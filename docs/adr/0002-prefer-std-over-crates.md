# 0002. Prefer std over new crates

## Status

Accepted

## Context

AOT is a single binary users install and run all day; every crate grows the
binary and the dependency audit surface.

## Decision

- Prefer std over new crates; a new crate needs a clear gain over std.
- The logger (`backends/logger.rs`) is std-only: a global file logger with
  lazy `debug!`/`info!`/`error!` macros. It never writes to stdout or
  stderr, which belong to the TUI and the MCP stdio shim. Lines carry the pid
  and a role tag (`main`, `tui`, `mcp`, `shim`).

## Consequences

- Some code a crate would provide is written and tested here (logging, the
  MCP protocol, shell quoting).
- Release binaries stay small.
