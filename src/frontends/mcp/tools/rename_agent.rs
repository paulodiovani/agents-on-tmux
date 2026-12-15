use std::sync::Arc;

use serde_json::Value;

use super::rename_window::RenameWindow;
use super::tool::{CallContext, TargetKind, Tool, ToolOutput};
use crate::backends::tmux::Tmux;

/// Renames an agent managed by AOT; an alias of `rename_window` named for agents.
pub struct RenameAgent {
    rename_window: Box<dyn Tool>,
}

impl RenameAgent {
    /// Creates the tool over the nested AOT tmux session.
    pub fn new(tmux: Arc<dyn Tmux + Send + Sync>) -> Self {
        Self {
            rename_window: Box::new(RenameWindow::targeting(tmux, TargetKind::Agent)),
        }
    }
}

impl Tool for RenameAgent {
    fn name(&self) -> &'static str {
        "rename_agent"
    }

    fn description(&self) -> &'static str {
        "Rename an agent, including yourself. Takes the agent id or index and the new name, a single line. Returns {\"id\", \"index\", \"name\"}."
    }

    fn input_schema(&self) -> Value {
        self.rename_window.input_schema()
    }

    fn idempotent(&self) -> bool {
        true
    }

    fn call(&self, arguments: &Value, context: &CallContext) -> ToolOutput {
        self.rename_window.call(arguments, context)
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
    fn test_renames_like_rename_window() {
        let mut tmux = MockTmux::new();
        tmux.expect_list_windows()
            .return_once(|| Ok(vec![window(2, "claude", "claude", "/")]));
        tmux.expect_rename_window()
            .with(eq("@12"), eq("reviewer"))
            .times(1)
            .return_once(|_, _| Ok(()));
        let tool = RenameAgent::new(Arc::new(tmux));

        let output = tool.call(
            &json!({ "index": 2, "name": "reviewer" }),
            &CallContext::default(),
        );

        assert_eq!(
            output.structured,
            Some(json!({ "id": "@12", "index": 2, "name": "reviewer" }))
        );
    }

    #[test]
    fn test_metadata_names_agents() {
        let tool = RenameAgent::new(Arc::new(MockTmux::new()));
        assert_eq!(tool.name(), "rename_agent");
        assert!(!tool.read_only());
        assert!(tool.description().contains("agent id or index"));
        assert_eq!(tool.input_schema()["required"], json!(["name"]));
        assert_eq!(
            tool.input_schema()["properties"]["index"]["description"],
            "Agent index; give id, index or both"
        );
    }
}
