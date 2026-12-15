use std::sync::Arc;

use serde_json::{Value, json};

use super::tool::{CallContext, TargetKind, Tool, ToolOutput, kill_target, target_schema};
use crate::backends::tmux::Tmux;

/// Ends a window that the calling agent opened.
pub struct KillWindow {
    tmux: Arc<dyn Tmux + Send + Sync>,
    kind: TargetKind,
}

impl KillWindow {
    /// Creates the tool over the nested AOT tmux session.
    pub fn new(tmux: Arc<dyn Tmux + Send + Sync>) -> Self {
        Self::targeting(tmux, TargetKind::Window)
    }

    /// Creates the tool for the given kind of window.
    pub fn targeting(tmux: Arc<dyn Tmux + Send + Sync>, kind: TargetKind) -> Self {
        Self { tmux, kind }
    }
}

impl Tool for KillWindow {
    fn name(&self) -> &'static str {
        "kill_window"
    }

    fn description(&self) -> &'static str {
        "End a window you opened. Takes the window id or index."
    }

    fn input_schema(&self) -> Value {
        target_schema(self.kind, json!({}), &[])
    }

    fn destructive(&self) -> bool {
        true
    }

    fn idempotent(&self) -> bool {
        true
    }

    fn call(&self, arguments: &Value, context: &CallContext) -> ToolOutput {
        let window = match kill_target(self.tmux.as_ref(), arguments, context, self.kind) {
            Ok(window) => window,
            Err(error) => return error,
        };
        let noun = match self.kind {
            TargetKind::Window => "window",
            TargetKind::Agent => "agent",
        };
        match self.tmux.kill_window(&window.id) {
            Ok(()) => ToolOutput::text(format!("Ended {noun} {}", window.id)),
            Err(error) => ToolOutput::error(format!("Failed to end {noun} {}: {error}", window.id)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::tmux::{MockTmux, TmuxError, Window};
    use crate::frontends::mcp::tools::tool::tests::window;
    use mockall::predicate::eq;

    fn context() -> CallContext {
        CallContext {
            pane: Some("%3".into()),
        }
    }

    /// The caller is agent @12, which opened shell @14.
    fn tmux_with_child() -> MockTmux {
        let mut child = window(4, "child shell", "zsh", "/");
        child.aot_created_by = Some("@12".into());
        let windows: Vec<Window> = vec![
            window(2, "me", "claude", "/"),
            child,
            window(5, "user", "zsh", "/"),
        ];
        let mut tmux = MockTmux::new();
        tmux.expect_window_for_pane()
            .returning(|_| Ok("@12".into()));
        tmux.expect_list_windows()
            .returning(move || Ok(windows.clone()));
        tmux
    }

    fn tool(tmux: MockTmux) -> KillWindow {
        KillWindow::new(Arc::new(tmux))
    }

    #[test]
    fn test_kills_a_window_the_caller_opened() {
        let mut tmux = tmux_with_child();
        tmux.expect_kill_window()
            .with(eq("@14"))
            .times(1)
            .returning(|_| Ok(()));

        let output = tool(tmux).call(&json!({ "index": 4 }), &context());
        assert!(!output.is_error, "{}", output.text);
        assert_eq!(output.text, "Ended window @14");
    }

    #[test]
    fn test_refused_target_is_never_killed() {
        let mut tmux = tmux_with_child();
        tmux.expect_kill_window().never();

        let output = tool(tmux).call(&json!({ "id": "@15" }), &context());
        assert!(output.is_error);
        assert_eq!(
            output.text,
            "You can end only windows you opened; @15 was not created by you"
        );
    }

    #[test]
    fn test_tmux_failure_is_tool_error() {
        let mut tmux = tmux_with_child();
        tmux.expect_kill_window()
            .returning(|_| Err(TmuxError::WindowNotFound));

        let output = tool(tmux).call(&json!({ "id": "@14" }), &context());
        assert!(output.is_error);
        assert_eq!(output.text, "Failed to end window @14: Window not found");
    }

    #[test]
    fn test_metadata() {
        let tool = tool(MockTmux::new());
        let schema = tool.input_schema();
        assert_eq!(tool.name(), "kill_window");
        assert!(!tool.read_only());
        assert_eq!(
            tool.description(),
            "End a window you opened. Takes the window id or index."
        );
        assert_eq!(
            schema["properties"]["id"]["description"],
            "Window id, e.g. @9; give id, index or both"
        );
        assert_eq!(
            schema["anyOf"],
            json!([{ "required": ["id"] }, { "required": ["index"] }])
        );
    }
}
