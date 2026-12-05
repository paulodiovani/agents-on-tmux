# 0001. Rust module conventions

## Status

Accepted

## Context

A small codebase stays easy to navigate when every module is laid out the
same way and modules talk through explicit contracts.

## Decision

- `mod.rs` contains only (re)export statements, no logic.
- Custom errors live in the module that uses them; there is no `errors.rs`.
- All public structs implement a trait; modules communicate through trait
  contracts.
- Items are private by default; only what other modules use is exposed.
- Module item order, top to bottom: traits, constants, enums, structs. Within
  each category, private before public.
- `match` replaces `if`/`else if` chains with more than two branches (e.g.
  `Ordering` arms or match guards).
- Non-test code never uses `unwrap`, `expect`, `panic!`, indexing or string
  slicing; clippy lints enforce it.

## Consequences

- Every module has a predictable shape and a mockable contract.
- Errors are handled where they occur instead of crashing the TUI or the
  MCP server.
