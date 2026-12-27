use super::{Arc, Map, ToolAdapter, Value};

use std::path::Path;
use yi_loop::{ToolOutcome, tool::error_tool_result};
use yi_types::event::ToolResult;
use yi_types::message::Content;
impl ToolAdapter {
    pub fn with_secret_broker(mut self, broker: Option<Arc<crate::secret::SecretBroker>>) -> Self {
        self.secret = broker;
        self
    }

    /// Off the loop, like every call of the broker here: it answers one at a time, and one that
    /// fills a command may wait for the person to answer the keychain.
    pub(super) async fn mask_outcome(&self, outcome: ToolOutcome) -> ToolOutcome {
        let Some(broker) = self.secret.clone() else {
            return outcome;
        };
        let masked = tokio::task::spawn_blocking(move || masked(&broker, outcome));
        masked.await.unwrap_or_else(|error| ToolOutcome {
            result: error_tool_result(&error.to_string()),
            is_error: true,
        })
    }

    pub(super) async fn handle_secret_bash(
        &self,
        args: &mut Map<String, Value>,
        command: &str,
        cwd: &Path,
    ) -> Option<(ToolOutcome, Option<Value>)> {
        let placeholder = crate::secret::has_placeholder(command);
        if self.secret.is_none() && !placeholder {
            return None;
        }
        let (broker, asked, cwd) = (self.secret.clone(), command.to_owned(), cwd.to_owned());
        let answer = tokio::task::spawn_blocking(move || {
            let broker = broker.ok_or_else(|| "no secret broker".to_owned())?;
            let answer = match placeholder {
                true => broker.spawn_command(&asked, &cwd).map(Err),
                false => broker.rewrite_command(&asked).map(Ok),
            };
            answer.map_err(|error| error.to_string())
        });
        let answer = answer.await.unwrap_or_else(|error| Err(error.to_string()));
        let outcome = match answer {
            Ok(Ok(rewritten)) => {
                if rewritten != command {
                    args.insert("command".to_owned(), Value::String(rewritten));
                }
                return None;
            }
            Ok(Err(output)) => ToolOutcome {
                result: ToolResult {
                    content: vec![Content::Text {
                        text: format!("{}{}", output.stdout, output.stderr),
                        text_signature: None,
                    }],
                    details: serde_json::json!({"exit_code": output.status}),
                    usage: None,
                    added_tool_names: None,
                    terminate: None,
                },
                is_error: output.status != 0,
            },
            Err(why) => ToolOutcome {
                result: error_tool_result(&why),
                is_error: true,
            },
        };
        Some((outcome, None))
    }
}

fn masked(broker: &crate::secret::SecretBroker, mut outcome: ToolOutcome) -> ToolOutcome {
    for content in &mut outcome.result.content {
        if let Content::Text { text, .. } = content {
            match broker.mask(text) {
                Ok(masked) => *text = masked,
                Err(error) => {
                    return ToolOutcome {
                        result: error_tool_result(&error.to_string()),
                        is_error: true,
                    };
                }
            }
        }
    }
    outcome
}
