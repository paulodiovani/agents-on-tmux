use std::path::PathBuf;
use std::sync::Arc;

use super::kill_agent::KillAgent;
use super::kill_window::KillWindow;
use super::list_agents::ListAgents;
use super::list_windows::ListWindows;
use super::new_agent::NewAgent;
use super::new_window::NewWindow;
use super::read_agent::ReadAgent;
use super::read_window::ReadWindow;
use super::rename_agent::RenameAgent;
use super::rename_window::RenameWindow;
use super::reply_prompt::ReplyPrompt;
use super::send_command::SendCommand;
use super::send_prompt::SendPrompt;
use super::tool::Tool;
use crate::backends::tmux::Tmux;

/// Every MCP tool AOT serves, in the order `tools/list` reports them.
/// `default_dir` is where new windows open when the caller gives no directory.
pub fn all_tools(tmux: Arc<dyn Tmux + Send + Sync>, default_dir: PathBuf) -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(ListWindows::new(Arc::clone(&tmux))),
        Box::new(ListAgents::new(Arc::clone(&tmux))),
        Box::new(ReadWindow::new(Arc::clone(&tmux))),
        Box::new(ReadAgent::new(Arc::clone(&tmux))),
        Box::new(NewWindow::new(Arc::clone(&tmux), default_dir.clone())),
        Box::new(NewAgent::new(Arc::clone(&tmux), default_dir)),
        Box::new(RenameWindow::new(Arc::clone(&tmux))),
        Box::new(RenameAgent::new(Arc::clone(&tmux))),
        Box::new(SendCommand::new(Arc::clone(&tmux))),
        Box::new(SendPrompt::new(Arc::clone(&tmux))),
        Box::new(ReplyPrompt::new(Arc::clone(&tmux))),
        Box::new(KillWindow::new(Arc::clone(&tmux))),
        Box::new(KillAgent::new(tmux)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::tmux::MockTmux;

    #[test]
    fn test_all_tools_names_in_order() {
        let tools = all_tools(Arc::new(MockTmux::new()), PathBuf::from("/"));
        let names: Vec<&str> = tools.iter().map(|tool| tool.name()).collect();
        assert_eq!(
            names,
            [
                "list_windows",
                "list_agents",
                "read_window",
                "read_agent",
                "new_window",
                "new_agent",
                "rename_window",
                "rename_agent",
                "send_command",
                "send_prompt",
                "reply_prompt",
                "kill_window",
                "kill_agent",
            ]
        );
    }

    #[test]
    fn test_all_tools_hints() {
        let tools = all_tools(Arc::new(MockTmux::new()), PathBuf::from("/"));
        let hints: Vec<(&str, [bool; 4])> = tools
            .iter()
            .map(|tool| {
                (
                    tool.name(),
                    [
                        tool.read_only(),
                        tool.destructive(),
                        tool.idempotent(),
                        tool.open_world(),
                    ],
                )
            })
            .collect();
        assert_eq!(
            hints,
            [
                ("list_windows", [true, false, false, false]),
                ("list_agents", [true, false, false, false]),
                ("read_window", [true, false, false, false]),
                ("read_agent", [true, false, false, false]),
                ("new_window", [false, false, false, false]),
                ("new_agent", [false, false, false, false]),
                ("rename_window", [false, false, true, false]),
                ("rename_agent", [false, false, true, false]),
                ("send_command", [false, true, false, true]),
                ("send_prompt", [false, false, false, false]),
                ("reply_prompt", [false, false, false, false]),
                ("kill_window", [false, true, true, false]),
                ("kill_agent", [false, true, true, false]),
            ]
        );
    }
}
