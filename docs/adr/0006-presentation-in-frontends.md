# 0006. Presentation belongs to frontends; ANSI colors only

## Status

Accepted

## Context

The backend serves both the TUI and the MCP server, and users run AOT under
many terminal themes.

## Decision

- Backends never carry icons, colors, or other display data; frontends map
  backend data to its presentation.
- Colors are named ANSI slots (0-15) or `Color::Reset` only, never
  `Color::Rgb` or `Color::Indexed`.

## Consequences

- The UI follows the user's terminal theme without color settings.
- Agent icons live in the TUI (`frontends/tui/icons`), not in
  `backends/agents.rs`.
