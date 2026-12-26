use std::future::Future;
use std::pin::Pin;

use serde_json::{Map, Value};
use yi_types::event::ToolResult;
use yi_types::model::ToolDef;

use crate::interrupt::InterruptSignal;

#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutcome {
    pub result: ToolResult,
    pub is_error: bool,
}

pub type ToolFuture<'a> = Pin<Box<dyn Future<Output = ToolOutcome> + Send + 'a>>;

/// A program's call: the outcome, and the data its text was rendered from, when the tool has one.
pub type ProgramFuture<'a> =
    Pin<Box<dyn Future<Output = (ToolOutcome, Option<Value>)> + Send + 'a>>;

pub trait AgentTool: Send + Sync {
    fn definition(&self) -> ToolDef;

    /// Equals `definition().name`; an override lets a lookup by name build no schema.
    fn name(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Owned(self.definition().name)
    }

    fn execution_mode(&self, _args: &Map<String, Value>) -> crate::config::ExecutionMode {
        crate::config::ExecutionMode::Parallel
    }

    fn validate(&self, _args: &Map<String, Value>) -> Result<(), String> {
        Ok(())
    }

    /// Whether this call failing ends the rest of its message; a sequential call does by default.
    #[must_use]
    fn gates_message(&self, args: &Map<String, Value>) -> bool {
        self.execution_mode(args) == crate::config::ExecutionMode::Sequential
    }

    /// Whether this call still runs once an earlier one ended its message: a plain look, never
    /// a call that ends the turn or waits, which would act on work that did not happen.
    #[must_use]
    fn runs_after_failure(&self, _args: &Map<String, Value>) -> bool {
        false
    }

    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        args: Map<String, Value>,
        signal: &'a InterruptSignal,
    ) -> ToolFuture<'a>;

    /// [`AgentTool::execute`] for a program, which reads the value and never the model's caps.
    fn execute_program<'a>(
        &'a self,
        tool_call_id: &'a str,
        args: Map<String, Value>,
        signal: &'a InterruptSignal,
    ) -> ProgramFuture<'a> {
        Box::pin(async move { (self.execute(tool_call_id, args, signal).await, None) })
    }
}

pub fn error_tool_result(message: &str) -> ToolResult {
    ToolResult {
        content: vec![yi_types::message::Content::Text {
            text: message.to_owned(),
            text_signature: None,
        }],
        details: Value::Object(Map::new()),
        usage: None,
        added_tool_names: None,
        terminate: None,
    }
}

/// The machine-readable half of a failure; the prose stays the model's view.
pub fn error_tool_result_kind(message: &str, kind: yi_types::event::ToolErrorKind) -> ToolResult {
    let mut result = error_tool_result(message);
    if let Value::Object(details) = &mut result.details {
        details.insert(
            "errorKind".to_owned(),
            Value::String(kind.as_str().to_owned()),
        );
    }
    result
}
