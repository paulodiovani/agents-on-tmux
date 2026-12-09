# 0004. Run the nested session on its own tmux server

## Status

Accepted

## Context

AOT nests an `agents-on-tmux` session inside the user's tmux. Running both on
the same server froze the server (#20) and broke session detection (#31).

## Decision

The nested session runs on a separate tmux server, selected with the `-L`
socket option, the same approach `overmind` uses.

- `SESSION_NAME` and `SOCKET_NAME` are both `"agents-on-tmux"`.
- `ShellCommandExecutor` holds `socket: Option<String>` and prepends
  `-L <socket>` to every tmux command when set.
- `TmuxDriver::for_current_session(tmux_env)` drives the session AOT was
  started from, on the default server.
- `TmuxDriver::new_with_socket(session, socket)` drives a session on a given
  server; it is used for the nested session.
- `detect_parent_socket()` reads the socket name from the `TMUX` variable.
- `create_session_if_not_exists()` returns `TmuxError::InsideOwnServer` when
  AOT already runs on its own socket, preventing nested execution.

## Consequences

- The user's server and the nested one are isolated: a hang in one does not
  freeze the other.
- Every tmux command must go through an executor that knows its socket.
- Window ids and options belong to the nested server and reset when it
  restarts.
