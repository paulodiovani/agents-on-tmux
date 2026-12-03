# 0008. Agent-visible MCP text and tmux field names

## Status

Accepted

## Context

Agents read tool descriptions, server instructions and errors on every call.
Long or negative text costs context and steers agents the wrong way, and
implementation details tempt agents to work around AOT.

## Decision

- Agent-visible text (descriptions, instructions, errors) never mentions
  tmux or other implementation details.
- Descriptions are short, state only what things are and do, and are
  phrased positively (never what something is not).
- Descriptions don't point to other tools.
- Tool arguments and results use tmux names (`name`, `current_dir`,
  `active`).

## Consequences

- Wording changes need checking with several agents, since they read the
  same text differently.
- An exception to a rule needs explicit approval and is noted where it is
  used.
