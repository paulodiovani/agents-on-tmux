use std::sync::Arc;

use serde_json::Value;

use super::read_window::ReadWindow;
use super::tool::{CallContext, TargetKind, Tool, ToolOutput};
use crate::backends::tmux::Tmux;

/// Reads the recent output of an agent window; an alias of `read_window` named for agents.
pub struct ReadAgent {
    read_window: Box<dyn Tool>,
}

impl ReadAgent {
    /// Creates the tool over the nested AOT tmux session.
    pub fn new(tmux: Arc<dyn Tmux + Send + Sync>) -> Self {
        Self {
            read_window: Box::new(ReadWindow::targeting(tmux, TargetKind::Agent)),
        }
    }
}

impl Tool for ReadAgent {
    fn name(&self) -> &'static str {
        "read_agent"
    }

    fn read_only(&self) -> bool {
        true
    }

    fn description(&self) -> &'static str {
        "Read the latest output of an agent as plain text. Takes the agent id or index and an optional number of lines (default 50, max 2000)."
    }

    fn input_schema(&self) -> Value {
        self.read_window.input_schema()
    }

    fn call(&self, arguments: &Value, context: &CallContext) -> ToolOutput {
        self.read_window.call(arguments, context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::tmux::MockTmux;
    use crate::frontends::mcp::tools::tool::tests::window;
    use mockall::predicate::eq;
    use serde_json::json;

    #[test]
    fn test_reads_agent_window_like_read_window() {
        let mut tmux = MockTmux::new();
        tmux.expect_list_windows()
            .return_once(|| Ok(vec![window(4, "claude", "claude", "/")]));
        tmux.expect_capture_pane()
            .with(eq("@14"), eq(10))
            .times(1)
            .return_once(|_, _| Ok("> done\n\n".into()));
        let tool = ReadAgent::new(Arc::new(tmux));

        let output = tool.call(&json!({ "index": 4, "lines": 10 }), &CallContext::default());

        assert_eq!(output, ToolOutput::text("> done"));
    }

    #[test]
    fn test_unknown_id_names_agents() {
        let mut tmux = MockTmux::new();
        tmux.expect_list_windows().return_once(|| Ok(vec![]));
        let tool = ReadAgent::new(Arc::new(tmux));

        let output = tool.call(&json!({ "id": "@4" }), &CallContext::default());

        assert_eq!(output.text, "No agent with id @4");
    }

    #[test]
    fn test_metadata_names_agents() {
        let tool = ReadAgent::new(Arc::new(MockTmux::new()));
        let read_window = ReadWindow::new(Arc::new(MockTmux::new()));
        assert_eq!(tool.name(), "read_agent");
        assert!(tool.read_only());
        assert!(tool.description().contains("agent id or index"));
        let schema = tool.input_schema();
        assert_eq!(
            schema["properties"]["id"]["description"],
            "Agent id, e.g. @9; give id, index or both"
        );
        assert_eq!(
            schema["properties"]["lines"],
            read_window.input_schema()["properties"]["lines"]
        );
    }
}
