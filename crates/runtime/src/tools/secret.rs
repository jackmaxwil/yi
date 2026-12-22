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

    pub(super) fn mask_outcome(&self, mut outcome: ToolOutcome) -> ToolOutcome {
        let Some(broker) = self.secret.as_ref() else {
            return outcome;
        };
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

    pub(super) fn handle_secret_bash(
        &self,
        args: &mut Map<String, Value>,
        command: &str,
        cwd: &Path,
    ) -> Option<(ToolOutcome, Option<Value>)> {
        if crate::secret::has_placeholder(command) {
            let result = match self.secret.as_ref() {
                Some(broker) => broker.spawn_command(command, cwd),
                None => Err(crate::secret::SecretError::Refused(
                    "no secret broker".to_owned(),
                )),
            };
            return Some(match result {
                Ok(output) => (
                    ToolOutcome {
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
                    None,
                ),
                Err(error) => (
                    ToolOutcome {
                        result: error_tool_result(&error.to_string()),
                        is_error: true,
                    },
                    None,
                ),
            });
        }
        if let Some(broker) = self.secret.as_ref() {
            match broker.rewrite_command(command) {
                Ok(rewritten) => {
                    if rewritten != command {
                        args.insert("command".to_owned(), Value::String(rewritten));
                    }
                }
                Err(error) => {
                    return Some((
                        ToolOutcome {
                            result: error_tool_result(&error.to_string()),
                            is_error: true,
                        },
                        None,
                    ));
                }
            }
        }
        None
    }
}
