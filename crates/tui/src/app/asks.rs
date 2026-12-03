use serde_json::Value;
use yi_types::subagent::ChildFlag;

use super::App;
use crate::cell::{Cell, TaskStatus};

#[derive(Debug, Clone)]
pub(crate) struct ReplyTarget {
    pub(crate) child_id: String,
    pub(crate) question: String,
    pub(crate) title: String,
}

impl App {
    pub(crate) fn reply_target(&self) -> Option<ReplyTarget> {
        let id = self.focused.as_ref()?;
        let state = self.tasks.get(id)?;
        let (TaskStatus::Running, Some(ChildFlag::NeedsYou { note })) =
            (state.cell.status, &state.cell.flag)
        else {
            return None;
        };
        let (question, _) = note.strip_prefix("asks ")?.split_once(':')?;
        Some(ReplyTarget {
            child_id: id.clone(),
            question: question.to_owned(),
            title: format!(" reply to {}: {note} ", state.cell.description),
        })
    }

    /// Invariant: a draft answers the question open when it started, whatever opens later.
    pub(crate) fn bind_reply(&mut self) {
        if self.composer.is_empty() {
            self.reply_bound = self.reply_target();
        }
    }

    pub(crate) fn reply_title(&self) -> Option<String> {
        self.reply_bound.as_ref().map(|bound| bound.title.clone())
    }
}

/// A shown custom message is a callout sourced by its type or its mail envelope.
pub(crate) fn custom_cell(
    custom_type: &str,
    content: &yi_types::message::UserContent,
    details: Option<&Value>,
) -> Cell {
    let wake = details.filter(|_| custom_type == "heartbeat_prompt");
    if let Some(card) = crate::waitcard::watched(wake) {
        return card;
    }
    let text = crate::transcript::user_text(content);
    let source = yi_types::notice::source(custom_type, details);
    Cell::Advisory { source, text }
}
