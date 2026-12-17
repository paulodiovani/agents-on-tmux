use std::path::Path;

use serde_json::{Map, Value, json};

use crate::backends::tmux::{CREATED_BY_OPTION, Tmux, Window, is_window_id};
use crate::backends::{agents, logger, shell};

/// An MCP tool exposed to agents through the AOT MCP server.
pub trait Tool: Send + Sync {
    /// Unique tool name used by clients in `tools/call`.
    fn name(&self) -> &'static str;
    /// Description written for the controlling LLM.
    fn description(&self) -> &'static str;
    /// JSON Schema of the tool arguments.
    fn input_schema(&self) -> Value;
    /// Whether the tool never changes anything, advertised to clients as a read-only hint.
    fn read_only(&self) -> bool {
        false
    }
    /// Whether the tool may delete or overwrite something, advertised to clients as a destructive hint.
    fn destructive(&self) -> bool {
        false
    }
    /// Whether a repeated call with the same arguments has no further effect, advertised to clients as an idempotent hint.
    fn idempotent(&self) -> bool {
        false
    }
    /// Whether the tool reaches things outside the AOT session, advertised to clients as an open-world hint.
    fn open_world(&self) -> bool {
        false
    }
    /// Runs the tool for the given arguments on behalf of the calling connection.
    fn call(&self, arguments: &Value, context: &CallContext) -> ToolOutput;
}

/// Identity of the agent connection issuing a request.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CallContext {
    /// tmux pane id (`%N`) of the agent that spawned the shim, when known.
    pub pane: Option<String>,
}

/// Result of a tool call, rendered into an MCP `CallToolResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutput {
    /// Text content returned to the LLM.
    pub text: String,
    /// Optional machine-readable result, sent as `structuredContent`.
    pub structured: Option<Value>,
    /// Marks a tool execution error the LLM can recover from.
    pub is_error: bool,
}

impl ToolOutput {
    /// Successful result carrying `value` both as structured content and as JSON text.
    pub fn json(value: Value) -> Self {
        Self {
            text: value.to_string(),
            structured: Some(value),
            is_error: false,
        }
    }

    /// Successful plain-text result.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            structured: None,
            is_error: false,
        }
    }

    /// Tool execution error with a message the LLM can act on.
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            text: message.into(),
            structured: None,
            is_error: true,
        }
    }
}

/// Kind of window a tool targets, which names it in argument descriptions and errors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TargetKind {
    Window,
    Agent,
}

impl TargetKind {
    fn noun(self) -> &'static str {
        match self {
            TargetKind::Window => "window",
            TargetKind::Agent => "agent",
        }
    }

    fn title(self) -> &'static str {
        match self {
            TargetKind::Window => "Window",
            TargetKind::Agent => "Agent",
        }
    }

    fn list_tool(self) -> &'static str {
        match self {
            TargetKind::Window => "list_windows",
            TargetKind::Agent => "list_agents",
        }
    }
}

/// JSON Schema of a tool that targets one window or agent: the `id` and `index`
/// target arguments, at least one of them required, plus the tool's own `properties`.
pub fn target_schema(kind: TargetKind, properties: Value, required: &[&str]) -> Value {
    let title = kind.title();
    let mut all = Map::new();
    all.insert(
        "id".into(),
        json!({
            "type": "string",
            "pattern": "^@[0-9]+$",
            "description": format!("{title} id, e.g. @9; give id, index or both"),
        }),
    );
    all.insert(
        "index".into(),
        json!({
            "type": "integer",
            "minimum": 0,
            "description": format!("{title} index; give id, index or both"),
        }),
    );
    if let Value::Object(properties) = properties {
        all.extend(properties);
    }
    let mut schema = Map::new();
    schema.insert("type".into(), json!("object"));
    schema.insert("properties".into(), Value::Object(all));
    if !required.is_empty() {
        schema.insert("required".into(), json!(required));
    }
    schema.insert(
        "anyOf".into(),
        json!([{ "required": ["id"] }, { "required": ["index"] }]),
    );
    schema.insert("additionalProperties".into(), json!(false));
    Value::Object(schema)
}

/// Reads the optional `id` target argument, a window id such as `"@9"`.
fn id_argument(arguments: &Value, kind: TargetKind) -> Result<Option<String>, ToolOutput> {
    match arguments.get("id") {
        None => Ok(None),
        Some(Value::String(id)) if is_window_id(id) => Ok(Some(id.clone())),
        Some(_) => Err(ToolOutput::error(format!(
            "{} ids start with @, e.g. @33",
            kind.title()
        ))),
    }
}

/// Reads the optional `index` target argument, a JSON integer.
fn index_argument(arguments: &Value, kind: TargetKind) -> Result<Option<u32>, ToolOutput> {
    let Some(value) = arguments.get("index") else {
        return Ok(None);
    };
    value
        .as_u64()
        .and_then(|index| u32::try_from(index).ok())
        .map(Some)
        .ok_or_else(|| ToolOutput::error(format!("{} index is an integer, e.g. 3", kind.title())))
}

/// Resolves the window a tool targets from its `id` and `index` arguments,
/// looked up right before the tool acts on it. When both are given they must
/// name the same window.
pub fn target_window(
    tmux: &dyn Tmux,
    arguments: &Value,
    kind: TargetKind,
) -> Result<Window, ToolOutput> {
    let id = id_argument(arguments, kind)?;
    let index = index_argument(arguments, kind)?;
    let noun = kind.noun();
    let id = match (id, index) {
        (None, None) => return Err(ToolOutput::error(format!("Give the {noun} id or index"))),
        (None, Some(index)) => {
            return list_windows(tmux)?
                .into_iter()
                .find(|window| window.index == index)
                .ok_or_else(|| ToolOutput::error(format!("No {noun} with index {index}")));
        }
        (Some(id), _) => id,
    };

    let windows = list_windows(tmux)?;
    let at_index = |index: u32| windows.iter().find(|window| window.index == index);

    let window = windows
        .iter()
        .find(|window| window.id == id)
        .ok_or_else(|| ToolOutput::error(format!("No {noun} with id {id}")))?;
    match index {
        Some(index) if index != window.index => {
            let list = kind.list_tool();
            Err(ToolOutput::error(match at_index(index) {
                Some(other) => format!(
                    "Index {index} is {noun} {}, not {id}; call {list} to check the target",
                    other.id
                ),
                None => format!(
                    "No {noun} with index {index}; {id} has index {}, call {list} to check the target",
                    window.index
                ),
            }))
        }
        _ => Ok(window.clone()),
    }
}

fn list_windows(tmux: &dyn Tmux) -> Result<Vec<Window>, ToolOutput> {
    tmux.list_windows()
        .map_err(|error| ToolOutput::error(format!("Failed to list windows: {error}")))
}

/// Reads a required, non-blank string argument.
pub fn text_argument(arguments: &Value, name: &str) -> Result<String, ToolOutput> {
    match arguments.get(name) {
        None => Err(ToolOutput::error(format!(
            "Missing required argument: {name}"
        ))),
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(text.clone()),
        Some(value) => Err(ToolOutput::error(format!(
            "Invalid {name} {value}: pass a non-empty string"
        ))),
    }
}

/// Reads the optional `name` argument: a non-blank single line, trimmed.
pub fn name_argument(arguments: &Value) -> Result<Option<String>, ToolOutput> {
    if arguments.get("name").is_none() {
        return Ok(None);
    }
    let name = text_argument(arguments, "name")?;
    let name = name.trim();
    if name.contains(['\n', '\r']) {
        return Err(ToolOutput::error("Invalid name: it must be a single line"));
    }
    Ok(Some(name.to_string()))
}

/// Reads the optional `command` argument: a program followed by its arguments.
pub fn command_argument(arguments: &Value) -> Result<Option<Vec<String>>, ToolOutput> {
    let Some(value) = arguments.get("command") else {
        return Ok(None);
    };
    let invalid = || {
        ToolOutput::error(format!(
            "Invalid command {value}: pass an array with the program followed by its arguments, e.g. [\"ls\", \"-la\"]"
        ))
    };
    let parts = value
        .as_array()
        .filter(|parts| !parts.is_empty())
        .ok_or_else(invalid)?
        .iter()
        .map(|part| part.as_str().map(str::to_string).ok_or_else(invalid))
        .collect::<Result<Vec<String>, ToolOutput>>()?;
    if parts.first().is_some_and(|program| program.is_empty()) {
        return Err(invalid());
    }
    Ok(Some(parts))
}

/// Resolves the optional `dir` argument to an existing directory: relative paths
/// are taken from `default_dir`, and a missing argument means `default_dir`.
pub fn dir_argument(arguments: &Value, default_dir: &Path) -> Result<String, ToolOutput> {
    let dir = match arguments.get("dir") {
        None => default_dir.to_path_buf(),
        Some(Value::String(dir)) => default_dir.join(dir),
        Some(value) => {
            return Err(ToolOutput::error(format!(
                "Invalid dir {value}: pass a directory path"
            )));
        }
    };
    if !dir.is_dir() {
        return Err(ToolOutput::error(format!(
            "Directory not found: {}",
            dir.display()
        )));
    }
    Ok(dir.to_string_lossy().into_owned())
}

/// Finds the window of the agent issuing the call, from its tmux pane.
pub fn caller_window(tmux: &dyn Tmux, context: &CallContext) -> Result<Window, ToolOutput> {
    let pane = context.pane.as_deref().ok_or_else(|| {
        ToolOutput::error("You are not running inside AOT, so your own window is unknown")
    })?;
    let not_found = || ToolOutput::error("Your own window could not be found");
    let id = tmux.window_for_pane(pane).map_err(|error| {
        logger::error!("mcp: finding the window of pane {pane} failed: {error}");
        not_found()
    })?;
    list_windows(tmux)?
        .into_iter()
        .find(|window| window.id == id)
        .ok_or_else(not_found)
}

/// Records the calling agent's window as the parent of `window`, when the
/// caller's window is known.
pub fn record_parent(tmux: &dyn Tmux, context: &CallContext, window: &Window) {
    let Some(pane) = context.pane.as_deref() else {
        return;
    };
    let recorded = tmux
        .window_for_pane(pane)
        .and_then(|parent| tmux.set_window_option(&window.id, CREATED_BY_OPTION, &parent));
    if let Err(error) = recorded {
        logger::error!("mcp: recording the parent of {} failed: {error}", window.id);
    }
}

/// Resolves and validates the target of a send tool: the window must exist,
/// be an agent window exactly when `kind` is `Agent`, and not be the caller's own.
pub fn send_target(
    tmux: &dyn Tmux,
    arguments: &Value,
    context: &CallContext,
    kind: TargetKind,
) -> Result<Window, ToolOutput> {
    let window = target_window(tmux, arguments, kind)?;
    let id = &window.id;
    match (kind, agents::is_agent(&window.running_command)) {
        (TargetKind::Agent, None) => {
            return Err(ToolOutput::error(format!(
                "Window {id} is not an agent; only agents accept prompts"
            )));
        }
        (TargetKind::Window, Some(found)) => {
            return Err(ToolOutput::error(format!(
                "Window {id} is an agent ({}); commands only run in non-agent windows",
                found.name()
            )));
        }
        (TargetKind::Window, None) if !shell::is_shell(&window.running_command) => {
            return Err(ToolOutput::error(format!(
                "Window {id} runs {}; commands only run in windows running a shell",
                window.running_command
            )));
        }

        _ => {}
    }
    let own_id = context
        .pane
        .as_deref()
        .and_then(|pane| tmux.window_for_pane(pane).ok());
    if own_id.as_deref() == Some(id.as_str()) {
        return Err(ToolOutput::error(format!(
            "{} {id} is yourself; choose another target",
            kind.title()
        )));
    }
    Ok(window)
}

/// Resolves the target of a kill tool: a window of the given kind created by the
/// calling agent. An agent never ends itself.
pub fn kill_target(
    tmux: &dyn Tmux,
    arguments: &Value,
    context: &CallContext,
    kind: TargetKind,
) -> Result<Window, ToolOutput> {
    let caller = caller_window(tmux, context)?;
    let window = target_window(tmux, arguments, kind)?;
    let id = &window.id;
    match (kind, agents::is_agent(&window.running_command)) {
        (TargetKind::Agent, None) => {
            return Err(ToolOutput::error(format!("Window {id} is not an agent")));
        }
        (TargetKind::Window, Some(found)) => {
            return Err(ToolOutput::error(format!(
                "Window {id} is an agent ({})",
                found.name()
            )));
        }
        _ => {}
    }
    let created = match kind {
        TargetKind::Window => "windows you opened",
        TargetKind::Agent => "agents you started",
    };
    if *id == caller.id {
        return Err(ToolOutput::error(format!(
            "{} {id} is yourself; you can end only {created}",
            kind.title()
        )));
    }
    if window.aot_created_by.as_deref() != Some(caller.id.as_str()) {
        return Err(ToolOutput::error(format!(
            "You can end only {created}; {id} was not created by you"
        )));
    }
    Ok(window)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::backends::tmux::{MockTmux, TmuxError};
    use serde_json::json;

    /// Builds an inactive window at `index` running `command` in `cwd`; its id is
    /// `@` followed by `index + 10`, so ids and indexes never coincide.
    pub fn window(index: u32, name: &str, command: &str, cwd: &str) -> Window {
        Window {
            id: format!("@{}", index + 10),
            index,
            name: name.into(),
            pane_pid: 1000 + index,
            running_command: command.into(),
            current_dir: cwd.into(),
            is_active: false,
            activity_flag: false,
            bell_flag: false,
            silence_flag: false,
            started_at: None,
            aot_created_by: None,
            aot_prompted_by: None,
        }
    }

    #[test]
    fn test_json_output_mirrors_value_as_text() {
        let output = ToolOutput::json(json!({ "a": 1 }));
        assert_eq!(output.text, r#"{"a":1}"#);
        assert_eq!(output.structured, Some(json!({ "a": 1 })));
        assert!(!output.is_error);
    }

    #[test]
    fn test_error_output() {
        let output = ToolOutput::error("boom");
        assert_eq!(output.text, "boom");
        assert_eq!(output.structured, None);
        assert!(output.is_error);
    }

    #[test]
    fn test_text_output() {
        let output = ToolOutput::text("hello");
        assert_eq!(output.text, "hello");
        assert_eq!(output.structured, None);
        assert!(!output.is_error);
    }

    fn windows_tmux(windows: Vec<Window>) -> MockTmux {
        let mut tmux = MockTmux::new();
        tmux.expect_list_windows()
            .returning(move || Ok(windows.clone()));
        tmux
    }

    fn target(arguments: Value, kind: TargetKind) -> Result<Window, ToolOutput> {
        let tmux = windows_tmux(vec![window(1, "a", "zsh", "/"), window(3, "b", "zsh", "/")]);
        target_window(&tmux, &arguments, kind)
    }

    #[test]
    fn test_target_window_by_id_or_index() {
        assert_eq!(
            target(json!({ "id": "@13" }), TargetKind::Window)
                .unwrap()
                .name,
            "b"
        );
        assert_eq!(
            target(json!({ "index": 3 }), TargetKind::Window)
                .unwrap()
                .name,
            "b"
        );
        assert_eq!(
            target(json!({ "id": "@13", "index": 3 }), TargetKind::Window)
                .unwrap()
                .name,
            "b"
        );
    }

    #[test]
    fn test_target_window_by_id_after_renumber() {
        let mut moved = window(3, "b", "zsh", "/");
        moved.index = 2;
        let tmux = windows_tmux(vec![window(1, "a", "zsh", "/"), moved]);

        let found = target_window(&tmux, &json!({ "id": "@13" }), TargetKind::Agent).unwrap();
        assert_eq!((found.name.as_str(), found.index), ("b", 2));
    }

    #[test]
    fn test_target_window_needs_id_or_index() {
        assert_eq!(
            target(json!({}), TargetKind::Agent).unwrap_err().text,
            "Give the agent id or index"
        );
        assert_eq!(
            target(json!({}), TargetKind::Window).unwrap_err().text,
            "Give the window id or index"
        );
    }

    #[test]
    fn test_target_window_refuses_ids_without_at() {
        for id in [
            json!(33),
            json!("33"),
            json!("@"),
            json!("@3x"),
            json!(null),
        ] {
            let error = target(json!({ "id": id }), TargetKind::Window).unwrap_err();
            assert!(error.is_error);
            assert_eq!(error.text, "Window ids start with @, e.g. @33");
        }
        assert_eq!(
            target(json!({ "id": 33 }), TargetKind::Agent)
                .unwrap_err()
                .text,
            "Agent ids start with @, e.g. @33"
        );
    }

    #[test]
    fn test_target_window_refuses_non_integer_indexes() {
        for index in [
            json!("3"),
            json!("@3"),
            json!(-1),
            json!(1.5),
            json!(null),
            json!(u64::MAX),
        ] {
            let error = target(json!({ "index": index }), TargetKind::Window).unwrap_err();
            assert!(error.is_error);
            assert_eq!(error.text, "Window index is an integer, e.g. 3");
        }
        assert_eq!(
            target(json!({ "index": "3" }), TargetKind::Agent)
                .unwrap_err()
                .text,
            "Agent index is an integer, e.g. 3"
        );
    }

    #[test]
    fn test_target_window_unknown_id_never_falls_back_to_index() {
        assert_eq!(
            target(json!({ "id": "@9" }), TargetKind::Agent)
                .unwrap_err()
                .text,
            "No agent with id @9"
        );
        assert_eq!(
            target(json!({ "id": "@3", "index": 3 }), TargetKind::Window)
                .unwrap_err()
                .text,
            "No window with id @3"
        );
    }

    #[test]
    fn test_target_window_unknown_index() {
        assert_eq!(
            target(json!({ "index": 9 }), TargetKind::Window)
                .unwrap_err()
                .text,
            "No window with index 9"
        );
    }

    #[test]
    fn test_target_window_refuses_id_and_index_of_different_windows() {
        assert_eq!(
            target(json!({ "id": "@13", "index": 1 }), TargetKind::Agent)
                .unwrap_err()
                .text,
            "Index 1 is agent @11, not @13; call list_agents to check the target"
        );
        assert_eq!(
            target(json!({ "id": "@13", "index": 5 }), TargetKind::Window)
                .unwrap_err()
                .text,
            "No window with index 5; @13 has index 3, call list_windows to check the target"
        );
    }

    #[test]
    fn test_target_window_tmux_failure() {
        let mut tmux = MockTmux::new();
        tmux.expect_list_windows()
            .return_once(|| Err(TmuxError::WindowNotFound));

        let error = target_window(&tmux, &json!({ "index": 1 }), TargetKind::Window).unwrap_err();
        assert_eq!(error.text, "Failed to list windows: Window not found");
    }

    #[test]
    fn test_target_schema_takes_id_or_index() {
        let schema = target_schema(
            TargetKind::Agent,
            json!({ "prompt": { "type": "string" } }),
            &["prompt"],
        );
        assert_eq!(schema["properties"]["id"]["pattern"], "^@[0-9]+$");
        assert_eq!(
            schema["properties"]["id"]["description"],
            "Agent id, e.g. @9; give id, index or both"
        );
        assert_eq!(schema["properties"]["index"]["type"], "integer");
        assert_eq!(
            schema["properties"]["index"]["description"],
            "Agent index; give id, index or both"
        );
        assert_eq!(schema["properties"]["prompt"]["type"], "string");
        assert_eq!(schema["required"], json!(["prompt"]));
        assert_eq!(
            schema["anyOf"],
            json!([{ "required": ["id"] }, { "required": ["index"] }])
        );
        assert_eq!(schema["additionalProperties"], false);
    }

    #[test]
    fn test_target_schema_without_required_arguments() {
        let schema = target_schema(TargetKind::Window, json!({}), &[]);
        assert!(schema.get("required").is_none());
        assert_eq!(
            schema["properties"]["id"]["description"],
            "Window id, e.g. @9; give id, index or both"
        );
    }

    #[test]
    fn test_dir_argument_defaults_to_default_dir() {
        let default_dir = std::env::temp_dir();
        assert_eq!(
            dir_argument(&json!({}), &default_dir),
            Ok(default_dir.to_string_lossy().into_owned())
        );
    }

    #[test]
    fn test_dir_argument_resolves_relative_and_absolute_paths() {
        let base = std::env::temp_dir();
        let absolute = base.to_string_lossy().into_owned();
        assert_eq!(
            dir_argument(&json!({ "dir": absolute }), Path::new("/nonexistent")),
            Ok(absolute.clone())
        );
        assert_eq!(
            dir_argument(&json!({ "dir": "." }), &base),
            Ok(base.join(".").to_string_lossy().into_owned())
        );
    }

    #[test]
    fn test_dir_argument_rejects_missing_directory() {
        let error =
            dir_argument(&json!({ "dir": "no-such-dir-aot" }), &std::env::temp_dir()).unwrap_err();
        assert!(error.is_error);
        assert!(error.text.starts_with("Directory not found:"));
    }

    #[test]
    fn test_dir_argument_rejects_non_string() {
        let error = dir_argument(&json!({ "dir": 1 }), Path::new("/")).unwrap_err();
        assert!(error.text.starts_with("Invalid dir"));
    }

    fn caller_context() -> CallContext {
        CallContext {
            pane: Some("%3".into()),
        }
    }

    #[test]
    fn test_caller_window_resolves_pane_to_window() {
        let mut tmux = MockTmux::new();
        tmux.expect_window_for_pane()
            .with(mockall::predicate::eq("%3"))
            .return_once(|_| Ok("@12".into()));
        tmux.expect_list_windows()
            .return_once(|| Ok(vec![window(2, "me", "claude", "/")]));

        assert_eq!(caller_window(&tmux, &caller_context()).unwrap().index, 2);
    }

    #[test]
    fn test_caller_window_without_pane() {
        let error = caller_window(&MockTmux::new(), &CallContext::default()).unwrap_err();
        assert!(error.is_error);
        assert!(error.text.starts_with("You are not running inside AOT"));
    }

    #[test]
    fn test_caller_window_pane_lookup_failure() {
        let mut tmux = MockTmux::new();
        tmux.expect_window_for_pane()
            .return_once(|_| Err(TmuxError::UnexpectedOutput("\n".into())));

        let error = caller_window(&tmux, &caller_context()).unwrap_err();
        assert!(error.is_error);
        assert_eq!(error.text, "Your own window could not be found");
    }

    #[test]
    fn test_caller_window_gone() {
        let mut tmux = windows_tmux(vec![window(1, "a", "zsh", "/")]);
        tmux.expect_window_for_pane()
            .return_once(|_| Ok("@99".into()));

        let error = caller_window(&tmux, &caller_context()).unwrap_err();
        assert_eq!(error.text, "Your own window could not be found");
    }

    fn send_tmux(windows: Vec<Window>, own_id: Option<&str>) -> MockTmux {
        let mut tmux = windows_tmux(windows);
        let own_id = own_id.map(str::to_string);
        tmux.expect_window_for_pane()
            .returning(move |_| own_id.clone().ok_or(TmuxError::WindowNotFound));
        tmux
    }

    fn shell_and_agent() -> Vec<Window> {
        vec![
            window(1, "shell", "zsh", "/"),
            window(2, "claude", "claude", "/"),
            window(3, "editor", "vim", "/"),
        ]
    }

    #[test]
    fn test_send_target_accepts_matching_kind() {
        let tmux = send_tmux(shell_and_agent(), Some("@15"));
        let context = caller_context();
        assert_eq!(
            send_target(&tmux, &json!({ "index": 1 }), &context, TargetKind::Window)
                .unwrap()
                .id,
            "@11"
        );
        assert_eq!(
            send_target(&tmux, &json!({ "id": "@12" }), &context, TargetKind::Agent)
                .unwrap()
                .index,
            2
        );
    }

    #[test]
    fn test_send_target_rejects_wrong_kind() {
        let tmux = send_tmux(shell_and_agent(), None);
        let context = CallContext::default();

        let error =
            send_target(&tmux, &json!({ "index": 1 }), &context, TargetKind::Agent).unwrap_err();
        assert_eq!(
            error.text,
            "Window @11 is not an agent; only agents accept prompts"
        );

        let error =
            send_target(&tmux, &json!({ "index": 2 }), &context, TargetKind::Window).unwrap_err();
        assert_eq!(
            error.text,
            "Window @12 is an agent (Claude); commands only run in non-agent windows"
        );

        let error =
            send_target(&tmux, &json!({ "index": 3 }), &context, TargetKind::Window).unwrap_err();
        assert_eq!(
            error.text,
            "Window @13 runs vim; commands only run in windows running a shell"
        );
    }

    #[test]
    fn test_send_target_rejects_own_window() {
        let tmux = send_tmux(shell_and_agent(), Some("@12"));
        let error = send_target(
            &tmux,
            &json!({ "index": 2 }),
            &caller_context(),
            TargetKind::Agent,
        )
        .unwrap_err();
        assert_eq!(error.text, "Agent @12 is yourself; choose another target");
    }

    #[test]
    fn test_send_target_allows_unknown_caller() {
        let tmux = send_tmux(shell_and_agent(), None);
        assert!(
            send_target(
                &tmux,
                &json!({ "index": 2 }),
                &caller_context(),
                TargetKind::Agent
            )
            .is_ok()
        );
    }

    #[test]
    fn test_send_target_propagates_target_errors() {
        let tmux = send_tmux(shell_and_agent(), None);
        let context = CallContext::default();
        assert_eq!(
            send_target(&tmux, &json!({}), &context, TargetKind::Window)
                .unwrap_err()
                .text,
            "Give the window id or index"
        );
        assert_eq!(
            send_target(&tmux, &json!({ "index": 9 }), &context, TargetKind::Window)
                .unwrap_err()
                .text,
            "No window with index 9"
        );
    }

    #[test]
    fn test_text_argument() {
        assert_eq!(
            text_argument(&json!({ "a": "x y" }), "a"),
            Ok("x y".to_string())
        );
        assert_eq!(
            text_argument(&json!({}), "a").unwrap_err().text,
            "Missing required argument: a"
        );
        for value in [json!(""), json!("  "), json!(1)] {
            let error = text_argument(&json!({ "a": value }), "a").unwrap_err();
            assert!(error.text.starts_with("Invalid a"), "{}", error.text);
        }
    }

    #[test]
    fn test_name_argument() {
        assert_eq!(name_argument(&json!({})), Ok(None));
        assert_eq!(
            name_argument(&json!({ "name": "  tests " })),
            Ok(Some("tests".to_string()))
        );
        assert_eq!(
            name_argument(&json!({ "name": "a\nb" })).unwrap_err().text,
            "Invalid name: it must be a single line"
        );
        assert!(
            name_argument(&json!({ "name": " " }))
                .unwrap_err()
                .text
                .starts_with("Invalid name")
        );
    }

    #[test]
    fn test_command_argument() {
        assert_eq!(command_argument(&json!({})), Ok(None));
        assert_eq!(
            command_argument(&json!({ "command": ["cargo", "watch", "-x", "test"] })),
            Ok(Some(vec![
                "cargo".to_string(),
                "watch".to_string(),
                "-x".to_string(),
                "test".to_string()
            ]))
        );
        for command in [
            json!("ls -la"),
            json!([]),
            json!(["ls", 1]),
            json!([""]),
            json!(null),
        ] {
            let error = command_argument(&json!({ "command": command })).unwrap_err();
            assert!(error.text.starts_with("Invalid command"), "{}", error.text);
        }
    }

    fn created_by(mut window: Window, parent: &str) -> Window {
        window.aot_created_by = Some(parent.into());
        window
    }

    /// The caller is agent @12; it started @14 and opened @15.
    fn family() -> Vec<Window> {
        vec![
            window(1, "user shell", "zsh", "/"),
            window(2, "me", "claude", "/"),
            window(3, "other", "codex", "/"),
            created_by(window(4, "child", "claude", "/"), "@12"),
            created_by(window(5, "child shell", "zsh", "/"), "@12"),
            created_by(window(6, "nephew", "claude", "/"), "@13"),
            created_by(window(7, "orphan", "claude", "/"), "@99"),
        ]
    }

    fn kill(arguments: Value, kind: TargetKind) -> Result<Window, ToolOutput> {
        let tmux = send_tmux(family(), Some("@12"));
        kill_target(&tmux, &arguments, &caller_context(), kind)
    }

    #[test]
    fn test_kill_target_accepts_own_children() {
        assert_eq!(
            kill(json!({ "id": "@14" }), TargetKind::Agent)
                .unwrap()
                .name,
            "child"
        );
        assert_eq!(
            kill(json!({ "index": 5 }), TargetKind::Window)
                .unwrap()
                .name,
            "child shell"
        );
    }

    #[test]
    fn test_kill_target_refuses_itself() {
        assert_eq!(
            kill(json!({ "id": "@12" }), TargetKind::Agent)
                .unwrap_err()
                .text,
            "Agent @12 is yourself; you can end only agents you started"
        );
    }

    #[test]
    fn test_kill_target_refuses_windows_created_by_others() {
        assert_eq!(
            kill(json!({ "index": 1 }), TargetKind::Window)
                .unwrap_err()
                .text,
            "You can end only windows you opened; @11 was not created by you"
        );
        for id in ["@13", "@16", "@17"] {
            assert_eq!(
                kill(json!({ "id": id }), TargetKind::Agent)
                    .unwrap_err()
                    .text,
                format!("You can end only agents you started; {id} was not created by you")
            );
        }
    }

    #[test]
    fn test_kill_target_refuses_the_wrong_kind() {
        assert_eq!(
            kill(json!({ "id": "@15" }), TargetKind::Agent)
                .unwrap_err()
                .text,
            "Window @15 is not an agent"
        );
        assert_eq!(
            kill(json!({ "id": "@14" }), TargetKind::Window)
                .unwrap_err()
                .text,
            "Window @14 is an agent (Claude)"
        );
    }

    #[test]
    fn test_kill_target_resolves_the_target_like_other_tools() {
        assert_eq!(
            kill(json!({ "id": "@14", "index": 5 }), TargetKind::Agent)
                .unwrap_err()
                .text,
            "Index 5 is agent @15, not @14; call list_agents to check the target"
        );
    }

    #[test]
    fn test_kill_target_needs_a_known_caller() {
        let tmux = windows_tmux(family());
        let error = kill_target(
            &tmux,
            &json!({ "id": "@14" }),
            &CallContext::default(),
            TargetKind::Agent,
        )
        .unwrap_err();
        assert!(error.text.starts_with("You are not running inside AOT"));
    }
}
