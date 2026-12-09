use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::send_prompt::{Delivery, MessageType, SUBMIT_DELAY, deliver, sender_agent};
use super::tool::{CallContext, Tool, ToolOutput, text_argument};
use crate::backends::agents;
use crate::backends::tmux::Tmux;

/// Replies to the last agent that gave the caller a prompt, signed with the caller's id.
pub struct ReplyPrompt {
    tmux: Arc<dyn Tmux + Send + Sync>,
    submit_delay: Duration,
}

impl ReplyPrompt {
    /// Creates the tool over the nested AOT tmux session.
    pub fn new(tmux: Arc<dyn Tmux + Send + Sync>) -> Self {
        Self {
            tmux,
            submit_delay: SUBMIT_DELAY,
        }
    }
}

impl Tool for ReplyPrompt {
    fn name(&self) -> &'static str {
        "reply_prompt"
    }

    fn description(&self) -> &'static str {
        "Reply to the last agent that gave you a prompt, signed with your id."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "prompt": {
                    "type": "string",
                    "description": "Reply to send",
                },
            },
            "required": ["prompt"],
            "additionalProperties": false,
        })
    }

    fn call(&self, arguments: &Value, context: &CallContext) -> ToolOutput {
        match reply(self.tmux.as_ref(), arguments, context, self.submit_delay) {
            Ok(delivery) => ToolOutput::text(format!("Sent reply to agent {}", delivery.target)),
            Err(error) => error,
        }
    }
}

/// Delivers the `prompt` argument to the last agent that prompted the caller.
fn reply(
    tmux: &dyn Tmux,
    arguments: &Value,
    context: &CallContext,
    delay: Duration,
) -> Result<Delivery, ToolOutput> {
    let prompt = text_argument(arguments, "prompt")?;
    let sender = sender_agent(tmux, context)?;
    let target_id = sender
        .aot_prompted_by
        .clone()
        .ok_or_else(|| ToolOutput::error("Nothing to reply to: no agent has given you a prompt"))?;
    let closed = || {
        ToolOutput::error(format!(
            "Agent {target_id}, which gave you the last prompt, has closed"
        ))
    };
    let target = tmux
        .list_windows()
        .map_err(|error| ToolOutput::error(format!("Failed to list windows: {error}")))?
        .into_iter()
        .find(|window| window.id == target_id)
        .filter(|window| agents::is_agent(&window.running_command).is_some())
        .ok_or_else(closed)?;
    deliver(tmux, &sender, &target, &prompt, MessageType::Reply, delay)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::tmux::{MockTmux, TmuxError, Window};
    use crate::frontends::mcp::tools::tool::tests::window;
    use mockall::predicate::eq;
    use std::sync::Mutex;

    fn tool(tmux: MockTmux) -> ReplyPrompt {
        ReplyPrompt {
            tmux: Arc::new(tmux),
            submit_delay: Duration::ZERO,
        }
    }

    fn caller() -> CallContext {
        CallContext {
            pane: Some("%1".into()),
        }
    }

    /// The caller (`@12`) was last prompted by `prompted_by`, among an asker agent (`@15`) and a shell (`@17`).
    fn tmux_prompted_by(prompted_by: Option<&str>) -> MockTmux {
        let mut me = window(2, "me", "claude", "/");
        me.aot_prompted_by = prompted_by.map(str::to_string);
        let windows: Vec<Window> = vec![
            me,
            window(5, "asker", "codex", "/"),
            window(7, "shell", "zsh", "/"),
        ];
        let mut tmux = MockTmux::new();
        tmux.expect_list_windows()
            .returning(move || Ok(windows.clone()));
        tmux.expect_window_for_pane()
            .returning(|_| Ok("@12".into()));
        tmux
    }

    #[test]
    fn test_replies_to_the_last_sender() {
        let mut tmux = tmux_prompted_by(Some("@15"));
        tmux.expect_paste_buffer()
            .withf(|id, text| {
                id == "@15"
                    && text
                        == "<aot-message from=\"@12\" name=\"me\" type=\"reply\" reply-with=\"reply_prompt\">\nhello\n</aot-message>"
            })
            .times(1)
            .return_once(|_, _| Ok(()));
        tmux.expect_send_keys()
            .with(eq("@15"), eq(""), eq(true))
            .times(1)
            .return_once(|_, _, _| Ok(()));
        tmux.expect_set_window_option()
            .with(eq("@15"), eq("@aot_prompted_by"), eq("@12"))
            .times(1)
            .return_once(|_, _, _| Ok(()));

        let output = tool(tmux).call(&json!({ "prompt": "hello" }), &caller());

        assert_eq!(output, ToolOutput::text("Sent reply to agent @15"));
    }

    #[test]
    fn test_reply_to_a_reply() {
        let mut me = window(2, "me", "claude", "/");
        me.aot_prompted_by = Some("@15".into());
        let windows = Arc::new(Mutex::new(vec![me, window(5, "asker", "codex", "/")]));
        let pasted = Arc::new(Mutex::new(Vec::new()));
        let mut tmux = MockTmux::new();
        let listed = windows.clone();
        tmux.expect_list_windows()
            .returning(move || Ok(listed.lock().unwrap().clone()));
        tmux.expect_window_for_pane()
            .returning(|pane| Ok(pane.replace('%', "@")));
        let log = pasted.clone();
        tmux.expect_paste_buffer().returning(move |id, _| {
            log.lock().unwrap().push(id.to_string());
            Ok(())
        });
        tmux.expect_send_keys().returning(|_, _, _| Ok(()));
        let recorded = windows.clone();
        tmux.expect_set_window_option()
            .returning(move |id, _, sender| {
                for window in recorded.lock().unwrap().iter_mut() {
                    if window.id == id {
                        window.aot_prompted_by = Some(sender.to_string());
                    }
                }
                Ok(())
            });
        let tool = tool(tmux);
        let from = |pane: &str| CallContext {
            pane: Some(pane.into()),
        };

        let first = tool.call(&json!({ "prompt": "done" }), &from("%12"));
        let second = tool.call(&json!({ "prompt": "thanks" }), &from("%15"));

        assert_eq!(first, ToolOutput::text("Sent reply to agent @15"));
        assert_eq!(second, ToolOutput::text("Sent reply to agent @12"));
        assert_eq!(*pasted.lock().unwrap(), ["@15", "@12"]);
    }

    #[test]
    fn test_nothing_to_reply_to() {
        let output = tool(tmux_prompted_by(None)).call(&json!({ "prompt": "hi" }), &caller());
        assert!(output.is_error);
        assert_eq!(
            output.text,
            "Nothing to reply to: no agent has given you a prompt"
        );
    }

    #[test]
    fn test_sender_has_closed() {
        let output =
            tool(tmux_prompted_by(Some("@19"))).call(&json!({ "prompt": "hi" }), &caller());
        assert_eq!(
            output.text,
            "Agent @19, which gave you the last prompt, has closed"
        );

        let output =
            tool(tmux_prompted_by(Some("@17"))).call(&json!({ "prompt": "hi" }), &caller());
        assert_eq!(
            output.text,
            "Agent @17, which gave you the last prompt, has closed"
        );
    }

    #[test]
    fn test_requires_an_agent_caller() {
        let mut tmux = MockTmux::new();
        tmux.expect_window_for_pane()
            .returning(|_| Ok("@17".into()));
        tmux.expect_list_windows()
            .returning(|| Ok(vec![window(7, "shell", "zsh", "/")]));

        let output = tool(tmux).call(&json!({ "prompt": "hi" }), &caller());

        assert!(output.text.starts_with("Only agents can send prompts"));
    }

    #[test]
    fn test_list_failure_is_tool_error() {
        let mut tmux = MockTmux::new();
        tmux.expect_window_for_pane()
            .returning(|_| Ok("@12".into()));
        let mut me = window(2, "me", "claude", "/");
        me.aot_prompted_by = Some("@15".into());
        let mut calls = 0;
        tmux.expect_list_windows().returning(move || {
            calls += 1;
            if calls == 1 {
                Ok(vec![me.clone()])
            } else {
                Err(TmuxError::WindowNotFound)
            }
        });

        let output = tool(tmux).call(&json!({ "prompt": "hi" }), &caller());

        assert_eq!(output.text, "Failed to list windows: Window not found");
    }

    #[test]
    fn test_reports_errors() {
        let output = tool(MockTmux::new()).call(&json!({}), &caller());
        assert!(output.is_error);
        assert!(output.text.starts_with("Missing required argument: prompt"));
    }

    #[test]
    fn test_new_uses_default_submit_delay() {
        let tool = ReplyPrompt::new(Arc::new(MockTmux::new()));
        assert_eq!(tool.submit_delay, SUBMIT_DELAY);
    }

    #[test]
    fn test_metadata() {
        let tool = tool(MockTmux::new());
        assert_eq!(tool.name(), "reply_prompt");
        assert!(!tool.read_only());
        assert!(
            tool.description()
                .contains("last agent that gave you a prompt")
        );
        assert_eq!(tool.input_schema()["required"], json!(["prompt"]));
        assert!(tool.input_schema()["properties"].get("index").is_none());
    }
}
