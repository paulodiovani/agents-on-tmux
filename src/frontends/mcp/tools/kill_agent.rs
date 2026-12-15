use std::sync::Arc;

use serde_json::Value;

use super::kill_window::KillWindow;
use super::tool::{CallContext, TargetKind, Tool, ToolOutput};
use crate::backends::tmux::Tmux;

/// Ends an agent that the calling agent started; `kill_window` named for agents.
pub struct KillAgent {
    kill_window: Box<dyn Tool>,
}

impl KillAgent {
    /// Creates the tool over the nested AOT tmux session.
    pub fn new(tmux: Arc<dyn Tmux + Send + Sync>) -> Self {
        Self {
            kill_window: Box::new(KillWindow::targeting(tmux, TargetKind::Agent)),
        }
    }
}

impl Tool for KillAgent {
    fn name(&self) -> &'static str {
        "kill_agent"
    }

    fn description(&self) -> &'static str {
        "End an agent you started. Takes the agent id or index."
    }

    fn input_schema(&self) -> Value {
        self.kill_window.input_schema()
    }

    fn destructive(&self) -> bool {
        true
    }

    fn idempotent(&self) -> bool {
        true
    }

    fn call(&self, arguments: &Value, context: &CallContext) -> ToolOutput {
        self.kill_window.call(arguments, context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::tmux::{MockTmux, Window};
    use crate::frontends::mcp::tools::tool::tests::window;
    use mockall::predicate::eq;
    use serde_json::json;

    fn context() -> CallContext {
        CallContext {
            pane: Some("%3".into()),
        }
    }

    /// The caller is agent @12, which started agent @14.
    fn tmux_with_child() -> MockTmux {
        let mut child = window(4, "child", "codex", "/");
        child.aot_created_by = Some("@12".into());
        let windows: Vec<Window> = vec![window(2, "me", "claude", "/"), child];
        let mut tmux = MockTmux::new();
        tmux.expect_window_for_pane()
            .returning(|_| Ok("@12".into()));
        tmux.expect_list_windows()
            .returning(move || Ok(windows.clone()));
        tmux
    }

    #[test]
    fn test_kills_an_agent_the_caller_started() {
        let mut tmux = tmux_with_child();
        tmux.expect_kill_window()
            .with(eq("@14"))
            .times(1)
            .returning(|_| Ok(()));

        let output = KillAgent::new(Arc::new(tmux)).call(&json!({ "id": "@14" }), &context());
        assert!(!output.is_error, "{}", output.text);
        assert_eq!(output.text, "Ended agent @14");
    }

    #[test]
    fn test_never_kills_the_caller() {
        let mut tmux = tmux_with_child();
        tmux.expect_kill_window().never();

        let output = KillAgent::new(Arc::new(tmux)).call(&json!({ "index": 2 }), &context());
        assert!(output.is_error);
        assert_eq!(
            output.text,
            "Agent @12 is yourself; you can end only agents you started"
        );
    }

    #[test]
    fn test_metadata() {
        let tool = KillAgent::new(Arc::new(MockTmux::new()));
        let schema = tool.input_schema();
        assert_eq!(tool.name(), "kill_agent");
        assert!(!tool.read_only());
        assert_eq!(
            tool.description(),
            "End an agent you started. Takes the agent id or index."
        );
        assert_eq!(
            schema["properties"]["index"]["description"],
            "Agent index; give id, index or both"
        );
    }
}
