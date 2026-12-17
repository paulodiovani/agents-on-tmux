use std::ffi::OsString;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Instant;
use thiserror::Error;

use crate::backends::tmux::control_mode::{self, EventProducer, TmuxEvent};
use crate::backends::{logger, shell};

/// Contract for executing tmux commands.
pub trait CommandExecutor {
    /// Builds the tmux command for the given arguments without running it.
    fn command(&self, args: &[&str]) -> Command;
    /// Executes a tmux command and returns stdout on success.
    fn execute(&self, args: &[&str]) -> Result<String, TmuxError>;
    /// Executes a tmux command with inherited stdio (for attach).
    fn execute_inherit_stdio(&self, args: &[&str]) -> Result<(), TmuxError>;
}

/// Contract for interacting with tmux sessions and windows.
#[cfg_attr(test, mockall::automock)]
pub trait Tmux {
    /// Ensures the tmux session exists, creating it if necessary.
    #[allow(clippy::needless_lifetimes)]
    fn create_session_if_not_exists<'a>(&self, tmux_env: Option<&'a str>) -> Result<(), TmuxError>;
    /// Attaches to the tmux session, inheriting stdio. Blocks until detached.
    fn attach_session(&self) -> Result<(), TmuxError>;
    /// Streams the session's events to `events` from a background thread,
    /// until the session ends.
    fn watch_events(&self, producer: EventProducer, events: mpsc::Sender<TmuxEvent>);
    /// Lists all windows in the session.
    fn list_windows(&self) -> Result<Vec<Window>, TmuxError>;
    /// Creates a new window and returns it. `name` (automatic when unset), `dir`,
    /// and `command` (program and arguments run instead of the default shell) keep
    /// tmux defaults when `None`; `detached` keeps the current window selected.
    #[allow(clippy::needless_lifetimes)]
    fn create_window<'a>(
        &self,
        name: Option<&'a str>,
        dir: Option<&'a str>,
        command: Option<&'a [String]>,
        detached: bool,
    ) -> Result<Window, TmuxError>;
    /// Kills the window with the given id (`@N`).
    fn kill_window(&self, id: &str) -> Result<(), TmuxError>;
    /// Selects (focuses) the window with the given id (`@N`).
    fn select_window(&self, id: &str) -> Result<(), TmuxError>;
    /// Switches to the last-active pane in the session.
    fn last_pane(&self) -> Result<(), TmuxError>;
    /// Splits the current window horizontally, creating a side pane of the
    /// given width in columns, and returns its pane id.
    fn split_window(&self, command: &str, width: u16) -> Result<String, TmuxError>;
    /// Resizes the given pane to an absolute width in columns.
    fn resize_pane(&self, pane_id: &str, width: u16) -> Result<(), TmuxError>;
    /// Lists the key bindings of the given key table (e.g. "prefix").
    fn list_keys(&self, table: &str) -> Result<Vec<KeyBinding>, TmuxError>;
    /// Returns the value of a single option: this driver's session by
    /// default, or the global scope when `global` is set.
    fn show_options(&self, name: &str, global: bool) -> Result<String, TmuxError>;
    /// Prompts the user to rename the window via the tmux command prompt.
    fn prompt_rename_window(&self, id: &str, name: &str) -> Result<(), TmuxError>;
    /// Returns the text of the window's active pane: the visible screen plus up
    /// to `history` lines of scrollback above it.
    fn capture_pane(&self, id: &str, history: u32) -> Result<String, TmuxError>;
    /// Returns the id (`@N`) of the window holding the given pane (`%N`).
    fn window_for_pane(&self, pane_id: &str) -> Result<String, TmuxError>;
    /// Types `text` literally into the window's active pane, then presses
    /// Enter when `enter` is set.
    fn send_keys(&self, id: &str, text: &str, enter: bool) -> Result<(), TmuxError>;
    /// Pastes `text` into the window's active pane, as a bracketed paste when the
    /// pane's application enables it, so newlines stay part of the text.
    fn paste_buffer(&self, id: &str, text: &str) -> Result<(), TmuxError>;
    /// Sets the window's name directly, without prompting the user.
    fn rename_window(&self, id: &str, name: &str) -> Result<(), TmuxError>;
    /// Sets a window option, such as the relation options, on the window with the given id.
    fn set_window_option(&self, id: &str, name: &str, value: &str) -> Result<(), TmuxError>;
}

const PASTE_BUFFER_PREFIX: &str = "aot-paste";
/// Commands whose failure is an expected answer rather than an error.
const PROBE_COMMANDS: [&str; 1] = ["has-session"];

static PASTE_BUFFER_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Window option holding the id of the window whose agent created this one.
pub const CREATED_BY_OPTION: &str = "@aot_created_by";
/// Window option holding the id of the last agent that prompted this one.
pub const PROMPTED_BY_OPTION: &str = "@aot_prompted_by";
pub const SESSION_NAME: &str = "agents-on-tmux";
pub const SOCKET_NAME: &str = "agents-on-tmux";

/// Errors that can occur during tmux operations.
#[derive(Debug, Error)]
pub enum TmuxError {
    #[error("Command failed: {message}{}{}",
        if stderr.is_empty() { String::new() } else { format!(": {stderr}") },
        code.map(|c| format!(" (exit {c})")).unwrap_or_default()
    )]
    CommandFailed {
        message: String,
        stderr: String,
        code: Option<i32>,
    },
    #[error("Cannot run aot inside its own tmux server (socket '{0}')")]
    InsideOwnServer(String),
    #[error("Not running inside a tmux session")]
    NotInsideTmux,
    #[error("Unexpected tmux output: {0:?}")]
    UnexpectedOutput(String),
    #[error("Window not found")]
    WindowNotFound,
}

/// A tmux key binding: the bound key and the command it runs.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyBinding {
    pub command: String,
    pub key: String,
}

/// Real tmux command executor that calls the tmux binary.
#[derive(Debug)]
pub struct ShellCommandExecutor {
    socket: Option<String>,
}

/// tmux driver that communicates with the tmux server.
pub struct TmuxDriver<E: CommandExecutor = ShellCommandExecutor> {
    executor: E,
    session: String,
    socket: Option<String>,
}

/// Represents a tmux window and its runtime state.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// Stable tmux window id as tmux prints it (e.g. `@9`).
    pub id: String,
    /// Position of the window in the session, which can change when windows move.
    pub index: u32,
    pub name: String,
    pub pane_pid: u32,
    pub running_command: String,
    pub current_dir: String,
    pub is_active: bool,
    pub activity_flag: bool,
    pub bell_flag: bool,
    pub silence_flag: bool,
    pub started_at: Option<Instant>,
    /// Id of the window whose agent created this one, when known.
    pub aot_created_by: Option<String>,
    /// Id of the last agent that prompted this one, when any.
    pub aot_prompted_by: Option<String>,
}

impl ShellCommandExecutor {
    /// Creates a new executor targeting the default tmux server.
    fn new() -> Self {
        Self { socket: None }
    }

    /// Creates a new executor targeting a specific tmux server via `-L <socket>`.
    fn new_with_socket(socket: &str) -> Self {
        Self {
            socket: Some(socket.to_string()),
        }
    }

    fn output(&self, args: &[&str]) -> Result<String, TmuxError> {
        let output = self
            .command(args)
            .output()
            .map_err(|e| TmuxError::CommandFailed {
                message: format!("Failed to execute tmux: {}", e),
                stderr: String::new(),
                code: None,
            })?;

        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            Err(TmuxError::CommandFailed {
                message: format!("tmux {} failed", args.join(" ")),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                code: output.status.code(),
            })
        }
    }

    fn status(&self, args: &[&str]) -> Result<(), TmuxError> {
        let status = self
            .command(args)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .map_err(|e| TmuxError::CommandFailed {
                message: format!("Failed to execute tmux: {}", e),
                stderr: String::new(),
                code: None,
            })?;

        if status.success() {
            Ok(())
        } else {
            Err(TmuxError::CommandFailed {
                message: format!("tmux {} failed", args.join(" ")),
                stderr: String::new(),
                code: status.code(),
            })
        }
    }
}

impl CommandExecutor for ShellCommandExecutor {
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new("tmux");
        if let Some(socket) = &self.socket {
            command.args(["-L", socket]);
        }
        command.args(args);
        command
    }

    fn execute(&self, args: &[&str]) -> Result<String, TmuxError> {
        let result = self.output(args);
        if let Err(error) = &result {
            log_failure(self.socket.as_deref(), args, error);
        }
        result
    }

    fn execute_inherit_stdio(&self, args: &[&str]) -> Result<(), TmuxError> {
        let result = self.status(args);
        if let Err(error) = &result {
            log_failure(self.socket.as_deref(), args, error);
        }
        result
    }
}

impl TmuxDriver<ShellCommandExecutor> {
    /// Creates a new TmuxDriver with the real command executor targeting a specific tmux server.
    pub fn new_with_socket(session: &str, socket: &str) -> Self {
        Self {
            executor: ShellCommandExecutor::new_with_socket(socket),
            session: session.to_string(),
            socket: Some(socket.to_string()),
        }
    }

    /// Creates a driver for the session of the tmux client aot runs in, on
    /// the default tmux server.
    pub fn for_current_session(tmux_env: Option<&str>) -> Result<Self, TmuxError> {
        Self::for_client_session(ShellCommandExecutor::new(), tmux_env)
    }
}

impl<E: CommandExecutor> TmuxDriver<E> {
    /// Creates a driver for the session of the tmux client aot runs in.
    fn for_client_session(executor: E, tmux_env: Option<&str>) -> Result<Self, TmuxError> {
        if tmux_env.is_none() {
            return Err(TmuxError::NotInsideTmux);
        }
        let session = executor
            .execute(&["display-message", "-p", "#S"])?
            .trim()
            .to_string();
        Ok(Self {
            executor,
            session,
            socket: None,
        })
    }

    /// Creates a new TmuxDriver with a custom command executor.
    #[cfg(test)]
    fn with_executor(executor: E) -> Self {
        Self {
            executor,
            session: SESSION_NAME.to_string(),
            socket: None,
        }
    }
}

impl<E: CommandExecutor> Tmux for TmuxDriver<E> {
    /// Also refuses to run when aot is already inside this driver's own server.
    fn create_session_if_not_exists(&self, tmux_env: Option<&str>) -> Result<(), TmuxError> {
        if let Some(driver_socket) = &self.socket {
            match detect_parent_socket(tmux_env) {
                Ok(parent_socket) => {
                    logger::debug!(
                        "tmux: parent socket: {}, driver socket: {}",
                        parent_socket,
                        driver_socket
                    );
                    if parent_socket == *driver_socket {
                        return Err(TmuxError::InsideOwnServer(parent_socket));
                    }
                }
                Err(error) => {
                    logger::debug!(
                        "tmux: could not detect parent socket (skipping own-server check): {error}"
                    );
                }
            }
        }

        if let Err(error) = self.executor.execute(&["has-session", "-t", &self.session]) {
            logger::debug!("tmux: has-session failed (will create): {error}");
            logger::debug!(
                "tmux: creating session '{}' on socket {:?}",
                self.session,
                self.socket
            );
            self.executor
                .execute(&["new-session", "-d", "-s", &self.session])?;
            self.executor
                .execute(&["set-option", "-t", &self.session, "status", "off"])?;
        }

        Ok(())
    }

    fn attach_session(&self) -> Result<(), TmuxError> {
        self.executor
            .execute_inherit_stdio(&["attach-session", "-t", &self.session])
    }

    fn watch_events(&self, producer: EventProducer, events: mpsc::Sender<TmuxEvent>) {
        let template = self
            .executor
            .command(&["-C", "attach-session", "-t", &self.session]);
        let program = template.get_program().to_owned();
        let args: Vec<OsString> = template.get_args().map(ToOwned::to_owned).collect();
        logger::info!("tmux: watching session {} ({producer:?})", self.session);
        std::thread::spawn(move || {
            control_mode::control_mode_thread(
                || {
                    let mut command = Command::new(&program);
                    command.args(&args);
                    command
                },
                producer,
                events,
            );
        });
    }

    fn list_windows(&self) -> Result<Vec<Window>, TmuxError> {
        let output = self.executor.execute(&[
            "list-windows",
            "-t",
            &session_target(&self.session),
            "-F",
            &window_format(),
        ])?;

        Ok(output.lines().filter_map(parse_window_line).collect())
    }

    fn create_window<'a>(
        &self,
        name: Option<&'a str>,
        dir: Option<&'a str>,
        command: Option<&'a [String]>,
        detached: bool,
    ) -> Result<Window, TmuxError> {
        let session = session_target(&self.session);
        let name = name.map(escape_formats);
        let mut args = vec!["new-window", "-t", &session, "-P", "-F", "#{window_id}"];

        if detached {
            args.push("-d");
        }
        if let Some(name) = &name {
            args.extend(["-n", name.as_str()]);
        }
        if let Some(dir) = dir {
            args.extend(["-c", dir]);
        }
        if let Some(command) = command {
            args.push("--");
            args.extend(command.iter().map(String::as_str));
        }

        let output = self.executor.execute(&args)?;
        let id = parse_window_id(&output).ok_or(TmuxError::UnexpectedOutput(output))?;

        self.list_windows()?
            .into_iter()
            .find(|w| w.id == id)
            .ok_or(TmuxError::WindowNotFound)
    }

    fn kill_window(&self, id: &str) -> Result<(), TmuxError> {
        self.executor.execute(&["kill-window", "-t", id])?;
        Ok(())
    }

    fn select_window(&self, id: &str) -> Result<(), TmuxError> {
        self.executor.execute(&["select-window", "-t", id])?;
        Ok(())
    }

    fn last_pane(&self) -> Result<(), TmuxError> {
        self.executor
            .execute(&["last-pane", "-t", &session_target(&self.session)])?;
        Ok(())
    }

    fn split_window(&self, command: &str, width: u16) -> Result<String, TmuxError> {
        let width = width.to_string();
        self.executor
            .execute(&[
                "split-window",
                "-h",
                "-b",
                "-l",
                &width,
                "-d",
                "-P",
                "-F",
                "#{pane_id}",
                "-t",
                &session_target(&self.session),
                command,
            ])
            .map(|s| s.trim().to_string())
    }

    fn resize_pane(&self, pane_id: &str, width: u16) -> Result<(), TmuxError> {
        let width = width.to_string();
        // Without -t, tmux resizes the active pane instead.
        self.executor
            .execute(&["resize-pane", "-t", pane_id, "-x", &width])?;
        Ok(())
    }

    fn list_keys(&self, table: &str) -> Result<Vec<KeyBinding>, TmuxError> {
        let output = self.executor.execute(&["list-keys", "-T", table])?;
        Ok(output.lines().filter_map(parse_key_line).collect())
    }

    fn show_options(&self, name: &str, global: bool) -> Result<String, TmuxError> {
        let args = if global {
            vec!["show-options", "-gv", name]
        } else {
            vec!["show-options", "-v", "-t", self.session.as_str(), name]
        };
        self.executor.execute(&args).map(|s| s.trim().to_string())
    }

    fn prompt_rename_window(&self, id: &str, name: &str) -> Result<(), TmuxError> {
        let template = format!("rename-window -t \"{id}\" \"%%\"");
        self.executor
            .execute(&["command-prompt", "-I", name, &template])
            .map(|_| ())
    }

    fn capture_pane(&self, id: &str, history: u32) -> Result<String, TmuxError> {
        let start = format!("-{history}");
        self.executor
            .execute(&["capture-pane", "-p", "-J", "-t", id, "-S", &start])
    }

    fn window_for_pane(&self, pane_id: &str) -> Result<String, TmuxError> {
        let output =
            self.executor
                .execute(&["display-message", "-p", "-t", pane_id, "#{window_id}"])?;
        parse_window_id(&output).ok_or(TmuxError::UnexpectedOutput(output))
    }

    fn send_keys(&self, id: &str, text: &str, enter: bool) -> Result<(), TmuxError> {
        if !text.is_empty() {
            self.executor
                .execute(&["send-keys", "-t", id, "-l", "--", text])?;
        }

        if enter {
            self.executor.execute(&["send-keys", "-t", id, "Enter"])?;
        }

        Ok(())
    }

    fn paste_buffer(&self, id: &str, text: &str) -> Result<(), TmuxError> {
        let buffer = format!(
            "{PASTE_BUFFER_PREFIX}-{}-{}",
            std::process::id(),
            PASTE_BUFFER_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        self.executor
            .execute(&["set-buffer", "-b", &buffer, "--", text])?;
        self.executor
            .execute(&["paste-buffer", "-b", &buffer, "-p", "-d", "-t", id])?;
        Ok(())
    }

    fn rename_window(&self, id: &str, name: &str) -> Result<(), TmuxError> {
        self.executor
            .execute(&["rename-window", "-t", id, "--", &escape_formats(name)])
            .map(|_| ())
    }

    fn set_window_option(&self, id: &str, name: &str, value: &str) -> Result<(), TmuxError> {
        self.executor
            .execute(&["set-option", "-w", "-t", id, name, value])
            .map(|_| ())
    }
}

/// Extracts the socket name (e.g. "default", "agents-on-tmux") of the tmux
/// server aot runs in, from a `TMUX` value shaped
/// `<socket-path>,<server-pid>,<session-id>`.
fn detect_parent_socket(tmux_env: Option<&str>) -> Result<String, TmuxError> {
    let tmux_env = tmux_env.ok_or(TmuxError::NotInsideTmux)?;
    let socket_path = tmux_env.split(',').next().ok_or(TmuxError::NotInsideTmux)?;
    let socket_name = socket_path.rsplit('/').next().unwrap_or("default");
    Ok(socket_name.to_string())
}

fn log_failure(socket: Option<&str>, args: &[&str], error: &TmuxError) {
    if !matches!(args.first(), Some(command) if PROBE_COMMANDS.contains(command)) {
        logger::error!("{}", failure_message(socket, args, error));
    }
}

/// Log line describing a failed tmux invocation, without the text it types or pastes.
fn failure_message(socket: Option<&str>, args: &[&str], error: &TmuxError) -> String {
    let mut argv: Vec<String> = Vec::new();
    if let Some(socket) = socket {
        argv.extend(["-L".to_string(), socket.to_string()]);
    }
    argv.extend(redacted_args(args));
    let reason = match error {
        TmuxError::CommandFailed {
            stderr,
            code: Some(code),
            ..
        } => format!("exit {code}: {}", stderr.trim()),
        error => error.to_string(),
    };
    format!("tmux: {} failed: {reason}", shell::join(&argv))
}

/// Arguments with the typed or pasted payload replaced by its size.
fn redacted_args(args: &[&str]) -> Vec<String> {
    let carries_text = matches!(args.first(), Some(&"set-buffer" | &"send-keys"));
    let payload_start = args
        .iter()
        .position(|arg| *arg == "--")
        .filter(|_| carries_text)
        .map_or(args.len(), |index| index + 1);
    let (plain, payload) = args.split_at(payload_start);
    plain
        .iter()
        .map(|arg| arg.to_string())
        .chain(payload.iter().map(|arg| format!("<{} bytes>", arg.len())))
        .collect()
}

/// Keeps a window name literal, so tmux does not expand formats in it.
fn escape_formats(name: &str) -> String {
    name.replace('#', "##")
}

/// Builds the tmux target of a whole session (`session:`).
fn session_target(session: &str) -> String {
    format!("{session}:")
}

/// Whether `text` is a window id as tmux prints it: `@` followed by digits.
pub fn is_window_id(text: &str) -> bool {
    text.strip_prefix('@')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// `list-windows` format: one tab-separated line per window, ending with the
/// relation options as `<option>=<value>`, empty when unset.
fn window_format() -> String {
    format!(
        "#{{window_id}}\t#{{window_index}}\t#{{window_name}}\t#{{pane_pid}}\t#{{pane_current_command}}\t#{{pane_current_path}}\t#{{window_active}}\t#{{window_activity_flag}}\t#{{window_bell_flag}}\t#{{window_silence_flag}}\t{CREATED_BY_OPTION}=#{{{CREATED_BY_OPTION}}}\t{PROMPTED_BY_OPTION}=#{{{PROMPTED_BY_OPTION}}}"
    )
}

/// Reads a relation field shaped `<option>=<id>`; an empty or malformed id means unset.
fn parse_relation(field: &str, option: &str, line: &str) -> Option<Option<String>> {
    let Some(value) = field
        .strip_prefix(option)
        .and_then(|rest| rest.strip_prefix('='))
    else {
        logger::debug!(
            "tmux: malformed {option} field '{}': {}",
            field,
            truncate(line, 80)
        );
        return None;
    };
    if value.is_empty() {
        return Some(None);
    }
    if !is_window_id(value) {
        logger::debug!(
            "tmux: malformed {option} id '{value}': {}",
            truncate(line, 80)
        );
    }
    Some(parse_window_id(value))
}

/// Reads a window id as tmux prints it (`@N`), keeping the `@`.
fn parse_window_id(output: &str) -> Option<String> {
    let id = output.trim();
    is_window_id(id).then(|| id.to_string())
}

fn parse_window_line(line: &str) -> Option<Window> {
    if line.is_empty() {
        return None;
    }
    let parts: Vec<&str> = line.split('\t').collect();
    let &[
        id,
        index,
        name,
        pane_pid,
        running_command,
        current_dir,
        is_active,
        activity_flag,
        bell_flag,
        silence_flag,
        aot_created_by,
        aot_prompted_by,
    ] = parts.as_slice()
    else {
        logger::debug!(
            "tmux: malformed window line (expected 12 fields, got {}): {}",
            parts.len(),
            truncate(line, 80)
        );
        return None;
    };

    let Some(id) = parse_window_id(id) else {
        logger::debug!("tmux: malformed window id '{}': {}", id, truncate(line, 80));
        return None;
    };
    let index = match index.parse::<u32>() {
        Ok(index) => index,
        Err(_) => {
            logger::debug!(
                "tmux: malformed window index '{}': {}",
                index,
                truncate(line, 80)
            );
            return None;
        }
    };
    let pane_pid = match pane_pid.parse::<u32>() {
        Ok(pid) => pid,
        Err(_) => {
            logger::debug!(
                "tmux: malformed pane pid '{}': {}",
                pane_pid,
                truncate(line, 80)
            );
            return None;
        }
    };

    let aot_created_by = parse_relation(aot_created_by, CREATED_BY_OPTION, line)?;
    let aot_prompted_by = parse_relation(aot_prompted_by, PROMPTED_BY_OPTION, line)?;

    Some(Window {
        id,
        index,
        name: name.to_string(),
        pane_pid,
        running_command: running_command.to_string(),
        current_dir: current_dir.to_string(),
        is_active: is_active == "1",
        activity_flag: activity_flag == "1",
        bell_flag: bell_flag == "1",
        silence_flag: silence_flag == "1",
        started_at: None,
        aot_created_by,
        aot_prompted_by,
    })
}

/// Parses one `list-keys` output line, shaped `bind-key [-r] -T <table>
/// <key> <command…>`. Fields split on any whitespace because list-keys pads
/// its columns; single quotes around escaped keys (e.g. '"') are stripped.
fn parse_key_line(line: &str) -> Option<KeyBinding> {
    if line.is_empty() {
        return None;
    }
    let fields: Vec<&str> = line.split_whitespace().collect();
    let (key, command) = match fields.as_slice() {
        ["bind-key", "-T", _, key, cmd @ ..] | ["bind-key", "-r", "-T", _, key, cmd @ ..] => {
            (*key, cmd.join(" "))
        }
        _ => {
            logger::debug!("tmux: malformed key binding line: {}", truncate(line, 80));
            return None;
        }
    };
    let key = key.trim_matches('\'');

    if key.is_empty() || command.is_empty() {
        logger::debug!(
            "tmux: empty key or command in binding: {}",
            truncate(line, 80)
        );
        return None;
    }
    Some(KeyBinding {
        command,
        key: key.to_string(),
    })
}

/// Shortens `s` to at most `max_chars` characters for log lines, marking the cut.
fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let kept: String = s.chars().take(max_chars).collect();
        format!("{kept}...")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::time::Duration;

    /// Mock command executor for testing.
    struct MockCommandExecutor {
        commands: RefCell<Vec<Vec<String>>>,
        pane_id: RefCell<String>,
        session_exists: RefCell<bool>,
        session_prefix: RefCell<Option<String>>,
        windows: RefCell<Vec<Window>>,
    }

    impl MockCommandExecutor {
        fn new() -> Self {
            Self {
                commands: RefCell::new(Vec::new()),
                pane_id: RefCell::new("%99".to_string()),
                session_exists: RefCell::new(false),
                session_prefix: RefCell::new(None),
                windows: RefCell::new(Vec::new()),
            }
        }

        fn with_session() -> Self {
            let mock = Self::new();
            *mock.session_exists.borrow_mut() = true;
            mock
        }
    }

    impl CommandExecutor for MockCommandExecutor {
        fn command(&self, args: &[&str]) -> Command {
            self.commands
                .borrow_mut()
                .push(args.iter().map(|s| s.to_string()).collect());
            let mut command = Command::new("sh");
            command.args(["-c", "printf '%s\\n' '%exit'"]);
            command
        }

        fn execute(&self, args: &[&str]) -> Result<String, TmuxError> {
            self.commands
                .borrow_mut()
                .push(args.iter().map(|s| s.to_string()).collect());

            match args.first() {
                Some(&"has-session") => {
                    if *self.session_exists.borrow() {
                        Ok(String::new())
                    } else {
                        Err(TmuxError::CommandFailed {
                            message: "session not found".to_string(),
                            stderr: String::new(),
                            code: Some(1),
                        })
                    }
                }
                Some(&"kill-window") => {
                    let id = args.windows(2).find(|w| w[0] == "-t").map_or("", |w| w[1]);
                    self.windows.borrow_mut().retain(|w| w.id != id);
                    Ok(String::new())
                }
                Some(&"list-windows") => {
                    let windows = self.windows.borrow();
                    let output: Vec<String> = windows
                        .iter()
                        .map(|w| {
                            format!(
                                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t@aot_created_by={}\t@aot_prompted_by={}",
                                w.id,
                                w.index,
                                w.name,
                                w.pane_pid,
                                w.running_command,
                                w.current_dir,
                                if w.is_active { "1" } else { "0" },
                                if w.activity_flag { "1" } else { "0" },
                                if w.bell_flag { "1" } else { "0" },
                                if w.silence_flag { "1" } else { "0" },
                                w.aot_created_by.as_deref().unwrap_or_default(),
                                w.aot_prompted_by.as_deref().unwrap_or_default()
                            )
                        })
                        .collect();
                    Ok(output.join("\n"))
                }
                Some(&"new-session") => {
                    *self.session_exists.borrow_mut() = true;
                    Ok(String::new())
                }
                Some(&"new-window") if args.contains(&"garbled") => Ok("oops\n".to_string()),
                Some(&"new-window") => {
                    let name = args
                        .windows(2)
                        .find(|w| w[0] == "-n")
                        .map(|w| w[1].to_string())
                        .unwrap_or_else(|| "unnamed".to_string());
                    let mut windows = self.windows.borrow_mut();
                    let index = windows.iter().map(|w| w.index).max().unwrap_or(0) + 1;
                    let id = format!("@{}", index + 10);
                    let window = Window {
                        id: id.clone(),
                        index,
                        name,
                        pane_pid: 12345,
                        running_command: "bash".to_string(),
                        current_dir: "/home/user".to_string(),
                        is_active: false,
                        activity_flag: false,
                        bell_flag: false,
                        silence_flag: false,
                        started_at: None,
                        aot_created_by: None,
                        aot_prompted_by: None,
                    };
                    windows.push(window.clone());
                    Ok(format!("{id}\n"))
                }
                Some(&"select-window") => Ok(String::new()),
                Some(&"last-pane") => Ok(String::new()),
                Some(&"send-keys") => Ok(String::new()),
                Some(&"set-buffer") => Ok(String::new()),
                Some(&"paste-buffer") => Ok(String::new()),
                Some(&"rename-window") => Ok(String::new()),
                Some(&"set-option") => Ok(String::new()),
                Some(&"resize-pane") => Ok(String::new()),
                Some(&"command-prompt") => Ok(String::new()),
                Some(&"capture-pane") => Ok("$ ls\nsrc\n".to_string()),
                Some(&"display-message") if args.contains(&"%7") => Ok("@4\n".to_string()),
                Some(&"display-message") if args.contains(&"#S") => Ok("work\n".to_string()),
                Some(&"display-message") => Ok(String::new()),
                Some(&"split-window") => Ok(self.pane_id.borrow().clone()),
                Some(&"list-keys") => Ok(concat!(
                    "bind-key -r -T prefix Up select-pane -U\n",
                    // Non-repeat rows pad the -r slot with blanks.
                    "bind-key    -T prefix C-b send-prefix\n",
                    "bind-key    -T prefix c new-window -c \"#{pane_current_path}\"\n",
                    "bind-key    -T prefix n next-window\n",
                    "bind-key    -T prefix p previous-window\n",
                    "bind-key    -T prefix l last-window\n",
                    "bind-key    -T prefix , command-prompt -I \"#W\" { rename-window \"%%\" }\n",
                )
                .to_string()),
                Some(&"show-options") => {
                    if !args.contains(&"prefix") {
                        return Err(TmuxError::CommandFailed {
                            message: format!("unknown option: {:?}", args),
                            stderr: String::new(),
                            code: Some(1),
                        });
                    }
                    if args.contains(&"-gv") {
                        Ok("C-b\n".to_string())
                    } else if let Some(prefix) = self.session_prefix.borrow().as_ref() {
                        Ok(format!("{prefix}\n"))
                    } else {
                        Err(TmuxError::CommandFailed {
                            message: format!("option not set: {:?}", args),
                            stderr: String::new(),
                            code: Some(1),
                        })
                    }
                }
                _ => Err(TmuxError::CommandFailed {
                    message: format!("unknown command: {:?}", args),
                    stderr: String::new(),
                    code: Some(1),
                }),
            }
        }

        fn execute_inherit_stdio(&self, args: &[&str]) -> Result<(), TmuxError> {
            self.commands
                .borrow_mut()
                .push(args.iter().map(|s| s.to_string()).collect());
            Ok(())
        }
    }

    #[test]
    fn test_failure_message_shows_exit_code_and_stderr() {
        let error = TmuxError::CommandFailed {
            message: "tmux kill-window failed".to_string(),
            stderr: "can't find window: 9\n".to_string(),
            code: Some(1),
        };
        assert_eq!(
            failure_message(
                Some("agents-on-tmux"),
                &["kill-window", "-t", "s:9"],
                &error
            ),
            "tmux: -L agents-on-tmux kill-window -t s:9 failed: exit 1: can't find window: 9"
        );
    }

    #[test]
    fn test_failure_message_without_exit_code() {
        let error = TmuxError::CommandFailed {
            message: "Failed to execute tmux: not found".to_string(),
            stderr: String::new(),
            code: None,
        };
        assert_eq!(
            failure_message(None, &["ls"], &error),
            "tmux: ls failed: Command failed: Failed to execute tmux: not found"
        );
    }

    #[test]
    fn test_failure_message_hides_pasted_text() {
        let error = TmuxError::NotInsideTmux;
        let message = failure_message(None, &["set-buffer", "-b", "b", "--", "secret"], &error);
        assert!(message.contains("'<6 bytes>'"));
        assert!(!message.contains("secret"));
    }

    #[test]
    fn test_log_failure_skips_probe_commands() {
        let path = crate::backends::logger::tests::temp_log_path();
        let _guard = crate::backends::logger::tests::init_for_test(&path);
        let error = TmuxError::NotInsideTmux;

        log_failure(None, &["has-session", "-t", "s"], &error);
        log_failure(None, &["kill-window", "-t", "s:1"], &error);

        let log = std::fs::read_to_string(&path).unwrap();
        assert!(!log.contains("has-session"));
        assert!(log.contains("ERROR tmux: kill-window -t s:1 failed"));
    }

    #[test]
    fn test_redacted_args_hides_typed_and_pasted_text() {
        assert_eq!(
            redacted_args(&["send-keys", "-t", "s:1", "-l", "--", "secret prompt"]),
            ["send-keys", "-t", "s:1", "-l", "--", "<13 bytes>"]
        );
        assert_eq!(
            redacted_args(&["set-buffer", "-b", "buf", "--", "abc"]),
            ["set-buffer", "-b", "buf", "--", "<3 bytes>"]
        );
    }

    #[test]
    fn test_redacted_args_keeps_other_commands() {
        assert_eq!(
            redacted_args(&["send-keys", "-t", "s:1", "Enter"]),
            ["send-keys", "-t", "s:1", "Enter"]
        );
        assert_eq!(
            redacted_args(&["new-window", "--", "claude", "--resume"]),
            ["new-window", "--", "claude", "--resume"]
        );
    }

    #[test]
    fn test_session_name() {
        assert_eq!(SESSION_NAME, "agents-on-tmux");
    }

    #[test]
    fn test_socket_name() {
        assert_eq!(SOCKET_NAME, "agents-on-tmux");
    }

    #[test]
    fn test_shell_executor_command_targets_socket() {
        let command = ShellCommandExecutor::new_with_socket("sock").command(&["ls"]);
        assert_eq!(command.get_program(), "tmux");
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["-L", "sock", "ls"]);
    }

    #[test]
    fn test_shell_executor_command_on_default_server() {
        let command = ShellCommandExecutor::new().command(&["ls"]);
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["ls"]);
    }

    #[test]
    fn test_for_client_session_reads_session_name() {
        let driver = TmuxDriver::for_client_session(
            MockCommandExecutor::new(),
            Some("/tmp/tmux-1000/default,1,0"),
        )
        .unwrap();
        assert_eq!(driver.session, "work");
        assert_eq!(driver.socket, None);
        assert_eq!(
            driver.executor.commands.borrow().as_slice(),
            [["display-message", "-p", "#S"]]
        );
    }

    #[test]
    fn test_for_client_session_outside_tmux() {
        let result = TmuxDriver::for_client_session(MockCommandExecutor::new(), None);
        assert!(matches!(result, Err(TmuxError::NotInsideTmux)));
    }

    #[test]
    fn test_watch_events_streams_control_mode_events() {
        let driver = TmuxDriver::with_executor(MockCommandExecutor::new());
        let (tx, rx) = mpsc::channel();

        driver.watch_events(EventProducer::Nested, tx);

        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            TmuxEvent::Exit
        );
        assert_eq!(
            driver.executor.commands.borrow().as_slice(),
            [["-C", "attach-session", "-t", SESSION_NAME]]
        );
    }

    #[test]
    fn test_create_session_if_not_exists_creates_new() {
        let executor = MockCommandExecutor::new();
        let driver = TmuxDriver::with_executor(executor);
        let result = driver.create_session_if_not_exists(Some("/tmp/tmux-1000/default,1234,0"));
        assert!(result.is_ok());
    }

    #[test]
    fn test_create_session_existing_skips_set_option() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        driver
            .create_session_if_not_exists(Some("/tmp/tmux-1000/default,1234,0"))
            .unwrap();

        let commands = driver.executor.commands.borrow();
        assert!(
            !commands
                .iter()
                .any(|cmd| cmd.first().map(|s| s.as_str()) == Some("set-option"))
        );
    }

    #[test]
    fn test_create_session_if_not_exists_existing() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        let result = driver.create_session_if_not_exists(Some("/tmp/tmux-1000/default,1234,0"));
        assert!(result.is_ok());
    }

    #[test]
    fn test_parse_window_line_valid() {
        let line = "@7\t1\tagent-1\t12345\tbash\t/home/user/project\t0\t0\t0\t0\t@aot_created_by=\t@aot_prompted_by=";
        let window = parse_window_line(line).unwrap();
        assert_eq!(window.id, "@7");
        assert_eq!(window.index, 1);
        assert_eq!(window.name, "agent-1");
        assert!(!window.activity_flag);
        assert!(!window.bell_flag);
        assert!(!window.silence_flag);
        assert_eq!(window.running_command, "bash");
        assert!(window.started_at.is_none());
        assert!(!window.is_active);
        assert_eq!(window.current_dir, "/home/user/project");
        assert_eq!(window.pane_pid, 12345);
    }

    #[test]
    fn test_parse_window_line_with_activity() {
        let line = "@2\t2\tagent-2\t23456\tzsh\t/home/user\t0\t1\t0\t0\t@aot_created_by=\t@aot_prompted_by=";
        let window = parse_window_line(line).unwrap();
        assert_eq!(window.id, "@2");
        assert_eq!(window.name, "agent-2");
        assert!(window.activity_flag);
        assert!(!window.bell_flag);
        assert!(!window.silence_flag);
        assert_eq!(window.running_command, "zsh");
        assert!(!window.is_active);
        assert_eq!(window.current_dir, "/home/user");
        assert_eq!(window.pane_pid, 23456);
    }

    #[test]
    fn test_parse_window_line_with_bell() {
        let line = "@2\t2\tagent-2\t23456\tzsh\t/home/user\t0\t0\t1\t0\t@aot_created_by=\t@aot_prompted_by=";
        let window = parse_window_line(line).unwrap();
        assert!(!window.activity_flag);
        assert!(window.bell_flag);
        assert!(!window.silence_flag);
    }

    #[test]
    fn test_parse_window_line_with_silence() {
        let line = "@2\t2\tagent-2\t23456\tzsh\t/home/user\t0\t0\t0\t1\t@aot_created_by=\t@aot_prompted_by=";
        let window = parse_window_line(line).unwrap();
        assert!(!window.activity_flag);
        assert!(!window.bell_flag);
        assert!(window.silence_flag);
    }

    #[test]
    fn test_window_format_reads_notification_flags() {
        assert!(
            window_format()
                .contains("#{window_activity_flag}\t#{window_bell_flag}\t#{window_silence_flag}")
        );
    }

    #[test]
    fn test_parse_window_line_active() {
        let line =
            "@3\t3\tagent-3\t34567\tbash\t/tmp\t1\t0\t0\t0\t@aot_created_by=\t@aot_prompted_by=";
        let window = parse_window_line(line).unwrap();
        assert_eq!(window.id, "@3");
        assert!(window.is_active);
        assert_eq!(window.current_dir, "/tmp");
        assert_eq!(window.pane_pid, 34567);
    }

    #[test]
    fn test_parse_window_line_invalid_format() {
        assert!(parse_window_line("invalid").is_none());
        assert!(parse_window_line("1\tname").is_none());
        assert!(parse_window_line("1\tname\t0").is_none());
        assert!(parse_window_line("1\tname\t0\tbash").is_none());
        assert!(parse_window_line("1\tname\t0\tbash\t0").is_none());
        assert!(
            parse_window_line(
                "@1\t1\tname\tnotanumber\tbash\t/path\t0\t0\t0\t0\t@aot_created_by=\t@aot_prompted_by="
            )
            .is_none()
        );
        assert!(
            parse_window_line(
                "@1\tnotanumber\tname\t12345\tbash\t/path\t0\t0\t0\t0\t@aot_created_by=\t@aot_prompted_by="
            )
            .is_none()
        );
        assert!(
            parse_window_line(
                "1\t1\tname\t12345\tbash\t/path\t0\t0\t0\t0\t@aot_created_by=\t@aot_prompted_by="
            )
            .is_none()
        );
        assert!(
            parse_window_line(
                "@\t1\tname\t12345\tbash\t/path\t0\t0\t0\t0\t@aot_created_by=\t@aot_prompted_by="
            )
            .is_none()
        );
        assert!(
            parse_window_line(
                "@1x\t1\tname\t12345\tbash\t/path\t0\t0\t0\t0\t@aot_created_by=\t@aot_prompted_by="
            )
            .is_none()
        );
    }

    #[test]
    fn test_parse_window_line_reads_relations() {
        let line =
            "@7\t1\tagent\t1\tclaude\t/\t0\t0\t0\t0\t@aot_created_by=@3\t@aot_prompted_by=@40";
        let window = parse_window_line(line).unwrap();
        assert_eq!(window.aot_created_by.as_deref(), Some("@3"));
        assert_eq!(window.aot_prompted_by.as_deref(), Some("@40"));
    }

    #[test]
    fn test_parse_window_line_unset_relations() {
        let line = "@7\t1\tagent\t1\tclaude\t/\t0\t0\t0\t0\t@aot_created_by=\t@aot_prompted_by=";
        let window = parse_window_line(line).unwrap();
        assert_eq!(window.aot_created_by, None);
        assert_eq!(window.aot_prompted_by, None);
    }

    #[test]
    fn test_parse_window_line_ignores_malformed_relation_ids() {
        let line = "@7\t1\tagent\t1\tclaude\t/\t0\t0\t0\t0\t@aot_created_by=3\t@aot_prompted_by=@x";
        let window = parse_window_line(line).unwrap();
        assert_eq!(window.aot_created_by, None);
        assert_eq!(window.aot_prompted_by, None);
    }

    #[test]
    fn test_parse_window_line_needs_relation_fields() {
        assert!(
            parse_window_line("@7\t1\tagent\t1\tclaude\t/\t0\t0\t0\t0\t@aot_created_by=\t")
                .is_none()
        );
        assert!(
            parse_window_line("@7\t1\tagent\t1\tclaude\t/\t0\t0\t0\t0\t@3\t@aot_prompted_by=")
                .is_none()
        );
    }

    #[test]
    fn test_list_windows_reads_relation_options() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        driver.list_windows().unwrap();

        let commands = driver.executor.commands.borrow();
        assert!(commands[0][4].ends_with(
            "\t@aot_created_by=#{@aot_created_by}\t@aot_prompted_by=#{@aot_prompted_by}"
        ));
    }

    #[test]
    fn test_set_window_option_command_args() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);

        driver
            .set_window_option("@4", "@aot_created_by", "@2")
            .unwrap();

        assert_eq!(
            driver.executor.commands.borrow().last().unwrap().as_slice(),
            ["set-option", "-w", "-t", "@4", "@aot_created_by", "@2"]
        );
    }

    #[test]
    fn test_list_windows_empty() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        let windows = driver.list_windows().unwrap();
        assert!(windows.is_empty());
    }

    #[test]
    fn test_list_windows_with_windows() {
        let executor = MockCommandExecutor::with_session();
        executor.windows.borrow_mut().push(Window {
            id: "@5".to_string(),
            index: 1,
            name: "test-window".to_string(),
            pane_pid: 12345,
            running_command: "bash".to_string(),
            current_dir: "/home/user".to_string(),
            is_active: false,
            activity_flag: false,
            bell_flag: false,
            silence_flag: false,
            started_at: None,
            aot_created_by: None,
            aot_prompted_by: None,
        });
        let driver = TmuxDriver::with_executor(executor);
        let windows = driver.list_windows().unwrap();
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].id, "@5");
        assert_eq!(windows[0].index, 1);
        assert_eq!(windows[0].name, "test-window");
    }

    #[test]
    fn test_create_window() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        let window = driver
            .create_window(Some("test-window"), None, None, false)
            .unwrap();
        assert_eq!(window.name, "test-window");
        assert!(window.started_at.is_none());
        assert!(!window.activity_flag);
        assert!(!window.bell_flag);
        assert!(!window.silence_flag);

        let commands = driver.executor.commands.borrow();
        let new_window = commands.iter().find(|cmd| cmd[0] == "new-window").unwrap();
        assert_eq!(
            new_window.as_slice(),
            [
                "new-window",
                "-t",
                "agents-on-tmux:",
                "-P",
                "-F",
                "#{window_id}",
                "-n",
                "test-window"
            ]
        );
    }

    #[test]
    fn test_create_window_with_all_options() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        let command = [
            "claude".to_string(),
            "--model".to_string(),
            "o3".to_string(),
        ];
        let window = driver
            .create_window(None, Some("/tmp/project"), Some(&command), true)
            .unwrap();
        assert_eq!(window.id, "@11");
        assert_eq!(window.index, 1);

        let commands = driver.executor.commands.borrow();
        let new_window = commands.iter().find(|cmd| cmd[0] == "new-window").unwrap();
        assert_eq!(
            new_window.as_slice(),
            [
                "new-window",
                "-t",
                "agents-on-tmux:",
                "-P",
                "-F",
                "#{window_id}",
                "-d",
                "-c",
                "/tmp/project",
                "--",
                "claude",
                "--model",
                "o3",
            ]
        );
    }

    #[test]
    fn test_create_window_finds_the_window_by_printed_id() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        driver
            .create_window(Some("same"), None, None, false)
            .unwrap();
        let second = driver
            .create_window(Some("same"), None, None, false)
            .unwrap();
        assert_eq!(second.id, "@12");
    }

    #[test]
    fn test_create_window_unparsable_output() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        assert!(matches!(
            driver.create_window(Some("garbled"), None, None, false),
            Err(TmuxError::UnexpectedOutput(output)) if output == "oops\n"
        ));
    }

    #[test]
    fn test_kill_window() {
        let executor = MockCommandExecutor::with_session();
        executor.windows.borrow_mut().push(Window {
            id: "@1".to_string(),
            index: 0,
            name: "to-kill".to_string(),
            pane_pid: 12345,
            running_command: "bash".to_string(),
            current_dir: "/home/user".to_string(),
            is_active: false,
            activity_flag: false,
            bell_flag: false,
            silence_flag: false,
            started_at: None,
            aot_created_by: None,
            aot_prompted_by: None,
        });
        let driver = TmuxDriver::with_executor(executor);
        assert!(driver.kill_window("@1").is_ok());
        let windows = driver.list_windows().unwrap();
        assert!(windows.is_empty());
        assert_eq!(
            driver.executor.commands.borrow()[0],
            ["kill-window", "-t", "@1"]
        );
    }

    #[test]
    fn test_select_window() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        assert!(driver.select_window("@1").is_ok());
        assert_eq!(
            driver.executor.commands.borrow()[0],
            ["select-window", "-t", "@1"]
        );
    }

    #[test]
    fn test_attach_session() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        assert!(driver.attach_session().is_ok());
    }

    #[test]
    fn test_window_struct_fields() {
        let window = Window {
            id: "@42".to_string(),
            index: 4,
            name: "test".to_string(),
            pane_pid: 12345,
            running_command: "echo hello".to_string(),
            current_dir: "/home/user/project".to_string(),
            is_active: true,
            activity_flag: true,
            bell_flag: true,
            silence_flag: true,
            started_at: Some(Instant::now() - Duration::from_secs(60)),
            aot_created_by: None,
            aot_prompted_by: None,
        };
        assert_eq!(window.id, "@42");
        assert_eq!(window.index, 4);
        assert_eq!(window.name, "test");
        assert_eq!(window.running_command, "echo hello");
        assert!(window.started_at.is_some());
        assert!(window.activity_flag);
        assert!(window.bell_flag);
        assert!(window.silence_flag);
        assert!(window.is_active);
        assert_eq!(window.current_dir, "/home/user/project");
        assert_eq!(window.pane_pid, 12345);
    }

    #[test]
    fn test_split_window() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        let pane_id = driver.split_window("aot --tui", 35).unwrap();
        assert_eq!(pane_id, "%99");
    }

    #[test]
    fn test_split_window_command_args() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        let _ = driver.split_window("aot --tui", 35);

        let commands = driver.executor.commands.borrow();
        let split_cmd = commands
            .iter()
            .find(|cmd| cmd.first().map(|s| s.as_str()) == Some("split-window"))
            .unwrap();

        assert!(split_cmd.contains(&"-h".to_string()));
        assert!(split_cmd.contains(&"-b".to_string()));
        assert!(split_cmd.contains(&"-l".to_string()));
        assert!(split_cmd.contains(&"35".to_string()));
        assert!(split_cmd.contains(&"-t".to_string()));
        assert!(split_cmd.contains(&format!("{}:", SESSION_NAME)));
        assert!(split_cmd.contains(&"aot --tui".to_string()));
    }

    #[test]
    fn test_split_window_custom_width() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        let _ = driver.split_window("aot --tui", 50);

        let commands = driver.executor.commands.borrow();
        let split_cmd = commands
            .iter()
            .find(|cmd| cmd.first().map(|s| s.as_str()) == Some("split-window"))
            .unwrap();

        assert!(split_cmd.contains(&"50".to_string()));
    }

    #[test]
    fn test_resize_pane_command_args() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        driver.resize_pane("%5", 35).unwrap();

        let commands = driver.executor.commands.borrow();
        let resize_cmd = commands
            .iter()
            .find(|cmd| cmd.first().map(|s| s.as_str()) == Some("resize-pane"))
            .unwrap();

        // Explicit -t: without it tmux resolves the default target to the
        // active pane, not necessarily the calling one.
        assert!(resize_cmd.contains(&"-t".to_string()));
        assert!(resize_cmd.contains(&"%5".to_string()));
        assert!(resize_cmd.contains(&"-x".to_string()));
        assert!(resize_cmd.contains(&"35".to_string()));
    }

    #[test]
    fn test_inside_own_server_error_message() {
        let error = TmuxError::InsideOwnServer("agents-on-tmux".to_string());
        let message = error.to_string();
        assert_eq!(
            message,
            "Cannot run aot inside its own tmux server (socket 'agents-on-tmux')"
        );
    }

    #[test]
    fn test_command_failed_error_includes_stderr_and_code() {
        let error = TmuxError::CommandFailed {
            message: "tmux list-windows failed".to_string(),
            stderr: "no server running on /tmp/tmux-1000/default".to_string(),
            code: Some(1),
        };
        let message = error.to_string();
        assert!(message.contains("tmux list-windows failed"));
        assert!(message.contains("no server running on /tmp/tmux-1000/default"));
        assert!(message.contains("(exit 1)"));
    }

    #[test]
    fn test_command_failed_error_without_stderr_or_code() {
        let error = TmuxError::CommandFailed {
            message: "tmux command failed".to_string(),
            stderr: String::new(),
            code: None,
        };
        let message = error.to_string();
        assert_eq!(message, "Command failed: tmux command failed");
    }

    #[test]
    fn test_detect_parent_socket_custom() {
        assert_eq!(
            detect_parent_socket(Some("/tmp/tmux-1000/agents-on-tmux,1234,0")).unwrap(),
            "agents-on-tmux"
        );
    }

    #[test]
    fn test_detect_parent_socket_default() {
        assert_eq!(
            detect_parent_socket(Some("/tmp/tmux-1000/default,1234,0")).unwrap(),
            "default"
        );
    }

    #[test]
    fn test_parse_key_line_valid() {
        let binding = parse_key_line("bind-key -T prefix c new-window").unwrap();
        assert_eq!(binding.key, "c");
        assert_eq!(binding.command, "new-window");
    }

    #[test]
    fn test_parse_key_line_tolerates_column_padding() {
        // list-keys aligns columns; non-repeat rows pad the -r slot.
        let binding = parse_key_line("bind-key    -T prefix   C-b send-prefix").unwrap();
        assert_eq!(binding.key, "C-b");
        assert_eq!(binding.command, "send-prefix");
    }

    #[test]
    fn test_parse_key_line_repeat_binding() {
        let binding = parse_key_line("bind-key -r -T prefix Up select-pane -U").unwrap();
        assert_eq!(binding.key, "Up");
        assert_eq!(binding.command, "select-pane -U");
    }

    #[test]
    fn test_parse_key_line_strips_quotes_around_key() {
        let binding = parse_key_line("bind-key -T prefix '\"' split-window").unwrap();
        assert_eq!(binding.key, "\"");
        assert_eq!(binding.command, "split-window");
    }

    #[test]
    fn test_parse_key_line_keeps_command_spaces() {
        let binding = parse_key_line("bind-key -T prefix c new-window -c /tmp").unwrap();
        assert_eq!(binding.command, "new-window -c /tmp");
    }

    #[test]
    fn test_parse_key_line_invalid() {
        assert!(parse_key_line("no-bind-here").is_none());
        assert!(parse_key_line("bind-key").is_none());
        assert!(parse_key_line("bind-key -T").is_none());
        assert!(parse_key_line("bind-key -T prefix").is_none());
        assert!(parse_key_line("bind-key -T prefix c").is_none());
        assert!(parse_key_line("bind-key -X prefix c new-window").is_none());
    }

    #[test]
    fn test_list_keys_parses_bindings() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        let keys = driver.list_keys("prefix").unwrap();
        assert_eq!(keys.len(), 7);

        let find = |command: &str| {
            keys.iter()
                .find(|b| b.command == command)
                .unwrap_or_else(|| panic!("no binding for {command}"))
        };
        assert_eq!(find("send-prefix").key, "C-b");
        assert_eq!(find("new-window -c \"#{pane_current_path}\"").key, "c");
        assert_eq!(find("next-window").key, "n");
        assert_eq!(find("last-window").key, "l");
        assert_eq!(
            find("command-prompt -I \"#W\" { rename-window \"%%\" }").key,
            ","
        );
    }

    #[test]
    fn test_list_keys_command_args() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        let _ = driver.list_keys("prefix");

        let commands = driver.executor.commands.borrow();
        let list_keys_cmd = commands
            .iter()
            .find(|cmd| cmd.first().map(|s| s.as_str()) == Some("list-keys"))
            .unwrap();
        assert_eq!(
            list_keys_cmd.as_slice(),
            [
                "list-keys".to_string(),
                "-T".to_string(),
                "prefix".to_string()
            ]
        );
    }

    #[test]
    fn test_show_options_global_prefix() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        assert_eq!(driver.show_options("prefix", true).unwrap(), "C-b");
    }

    #[test]
    fn test_show_options_session_prefix_override() {
        let executor = MockCommandExecutor::with_session();
        *executor.session_prefix.borrow_mut() = Some("C-a".to_string());
        let driver = TmuxDriver::with_executor(executor);
        assert_eq!(driver.show_options("prefix", false).unwrap(), "C-a");
    }

    #[test]
    fn test_show_options_session_prefix_unset_fails() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        assert!(driver.show_options("prefix", false).is_err());
    }

    #[test]
    fn test_show_options_command_args() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        let _ = driver.show_options("prefix", false);
        let _ = driver.show_options("prefix", true);

        let commands = driver.executor.commands.borrow();
        let mut show_options_cmds = commands
            .iter()
            .filter(|cmd| cmd.first().map(|s| s.as_str()) == Some("show-options"));
        assert_eq!(
            show_options_cmds.next().unwrap().as_slice(),
            [
                "show-options".to_string(),
                "-v".to_string(),
                "-t".to_string(),
                SESSION_NAME.to_string(),
                "prefix".to_string(),
            ]
        );
        assert_eq!(
            show_options_cmds.next().unwrap().as_slice(),
            [
                "show-options".to_string(),
                "-gv".to_string(),
                "prefix".to_string(),
            ]
        );
    }

    #[test]
    fn test_show_options_trims_output() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        let value = driver.show_options("prefix", true).unwrap();
        assert!(!value.contains('\n'));
    }

    #[test]
    fn test_prompt_rename_window_command_args() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        driver.prompt_rename_window("@1", "my-window").unwrap();

        let commands = driver.executor.commands.borrow();
        let prompt_cmd = commands
            .iter()
            .find(|cmd| cmd.first().map(|s| s.as_str()) == Some("command-prompt"))
            .unwrap();
        assert_eq!(
            prompt_cmd.as_slice(),
            [
                "command-prompt".to_string(),
                "-I".to_string(),
                "my-window".to_string(),
                "rename-window -t \"@1\" \"%%\"".to_string(),
            ]
        );
    }

    #[test]
    fn test_capture_pane_command_args() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);

        let output = driver.capture_pane("@3", 120).unwrap();

        assert_eq!(output, "$ ls\nsrc\n");
        let commands = driver.executor.commands.borrow();
        assert_eq!(
            commands.last().unwrap().as_slice(),
            ["capture-pane", "-p", "-J", "-t", "@3", "-S", "-120"]
        );
    }

    #[test]
    fn test_window_for_pane_command_args() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);

        assert_eq!(driver.window_for_pane("%7").unwrap(), "@4");
        let commands = driver.executor.commands.borrow();
        assert_eq!(
            commands.last().unwrap().as_slice(),
            ["display-message", "-p", "-t", "%7", "#{window_id}"]
        );
    }

    #[test]
    fn test_window_for_pane_unparsable_output() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);

        assert!(matches!(
            driver.window_for_pane("%1"),
            Err(TmuxError::UnexpectedOutput(output)) if output.is_empty()
        ));
    }

    fn send_keys_commands(text: &str, enter: bool) -> Vec<Vec<String>> {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);
        driver.send_keys("@2", text, enter).unwrap();
        driver.executor.commands.borrow().clone()
    }

    #[test]
    fn test_send_keys_types_literally_then_presses_enter() {
        assert_eq!(
            send_keys_commands("-n ls", true),
            [
                vec!["send-keys", "-t", "@2", "-l", "--", "-n ls"],
                vec!["send-keys", "-t", "@2", "Enter"],
            ]
        );
    }

    #[test]
    fn test_send_keys_without_enter() {
        assert_eq!(
            send_keys_commands("ls", false),
            [vec!["send-keys", "-t", "@2", "-l", "--", "ls"]]
        );
    }

    #[test]
    fn test_send_keys_enter_only() {
        assert_eq!(
            send_keys_commands("", true),
            [vec!["send-keys", "-t", "@2", "Enter"]]
        );
    }

    #[test]
    fn test_paste_buffer_uses_a_unique_bracketed_paste_buffer() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);

        driver.paste_buffer("@2", "-first\nsecond").unwrap();
        driver.paste_buffer("@2", "again").unwrap();

        let commands = driver.executor.commands.borrow();
        let buffer = commands[0][2].clone();
        assert!(buffer.starts_with("aot-paste-"));
        assert_eq!(
            commands[0],
            ["set-buffer", "-b", buffer.as_str(), "--", "-first\nsecond"]
        );
        assert_eq!(
            commands[1],
            [
                "paste-buffer",
                "-b",
                buffer.as_str(),
                "-p",
                "-d",
                "-t",
                "@2"
            ]
        );
        assert_ne!(commands[2][2], buffer);
    }

    #[test]
    fn test_rename_window_escapes_formats() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);

        driver.rename_window("@3", "#{pane_id} #(date)").unwrap();

        let commands = driver.executor.commands.borrow();
        assert_eq!(
            commands.last().unwrap().as_slice(),
            ["rename-window", "-t", "@3", "--", "##{pane_id} ##(date)"]
        );
    }

    #[test]
    fn test_create_window_escapes_formats_in_name() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);

        driver
            .create_window(Some("#(date)"), None, None, false)
            .unwrap();

        let commands = driver.executor.commands.borrow();
        let new_window = commands.iter().find(|cmd| cmd[0] == "new-window").unwrap();
        assert!(new_window.windows(2).any(|pair| pair == ["-n", "##(date)"]));
    }

    #[test]
    fn test_rename_window_command_args() {
        let executor = MockCommandExecutor::with_session();
        let driver = TmuxDriver::with_executor(executor);

        driver.rename_window("@3", "-review").unwrap();

        let commands = driver.executor.commands.borrow();
        assert_eq!(
            commands.last().unwrap().as_slice(),
            ["rename-window", "-t", "@3", "--", "-review"]
        );
    }

    #[test]
    fn test_key_binding_struct_fields() {
        let binding = KeyBinding {
            command: "next-window".to_string(),
            key: "n".to_string(),
        };
        assert_eq!(binding.key, "n");
        assert_eq!(binding.command, "next-window");
    }

    #[test]
    fn test_truncate_keeps_short_text() {
        assert_eq!(truncate("héllo", 5), "héllo");
    }

    #[test]
    fn test_truncate_cuts_between_multibyte_characters() {
        assert_eq!(truncate("ééééé", 3), "ééé...");
    }

    #[test]
    fn test_parse_window_line_malformed_multibyte_does_not_panic() {
        let line = format!("{}é\textra", "a".repeat(79));
        assert!(parse_window_line(&line).is_none());
    }
}
