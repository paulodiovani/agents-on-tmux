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

const TOOL_NAMES: [&str; 13] = [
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
];

/// Names of every MCP tool AOT can serve, to validate tool access settings.
pub fn tool_names() -> &'static [&'static str] {
    &TOOL_NAMES
}

/// The MCP tools AOT serves, in the order `tools/list` reports them: every tool except
/// those named in `disabled`, and only read-only tools when `read_only` is set.
/// `default_dir` is where new windows open when the caller gives no directory.
pub fn all_tools(
    tmux: Arc<dyn Tmux + Send + Sync>,
    default_dir: PathBuf,
    disabled: &[String],
    read_only: bool,
) -> Vec<Box<dyn Tool>> {
    let tools: Vec<Box<dyn Tool>> = vec![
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
    ];
    tools
        .into_iter()
        .filter(|tool| !disabled.iter().any(|name| name == tool.name()))
        .filter(|tool| !read_only || tool.read_only())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::tmux::MockTmux;

    fn tools(disabled: &[&str], read_only: bool) -> Vec<Box<dyn Tool>> {
        let disabled: Vec<String> = disabled.iter().map(|name| name.to_string()).collect();
        all_tools(
            Arc::new(MockTmux::new()),
            PathBuf::from("/"),
            &disabled,
            read_only,
        )
    }

    fn names(tools: &[Box<dyn Tool>]) -> Vec<&str> {
        tools.iter().map(|tool| tool.name()).collect()
    }

    #[test]
    fn test_all_tools_names_in_order() {
        let tools = tools(&[], false);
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
        let tools = tools(&[], false);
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

    #[test]
    fn test_tool_names_match_all_tools() {
        assert_eq!(names(&tools(&[], false)), tool_names());
    }

    #[test]
    fn test_disabled_tools_are_left_out() {
        let tools = tools(&["send_command", "kill_agent"], false);
        let names = names(&tools);
        assert!(!names.contains(&"send_command"));
        assert!(!names.contains(&"kill_agent"));
        assert_eq!(names.len(), tool_names().len() - 2);
    }

    #[test]
    fn test_read_only_keeps_list_and_read_tools() {
        assert_eq!(
            names(&tools(&[], true)),
            ["list_windows", "list_agents", "read_window", "read_agent"]
        );
    }

    #[test]
    fn test_read_only_and_disabled_combine() {
        assert_eq!(
            names(&tools(&["read_agent"], true)),
            ["list_windows", "list_agents", "read_window"]
        );
    }
}
