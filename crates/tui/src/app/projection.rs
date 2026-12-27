use serde_json::Value;
use yi_types::message::{Attribution, HostSource, UserContent};

use super::App;

pub(crate) fn custom_message(
    app: &mut App,
    custom_type: &str,
    content: &UserContent,
    display: bool,
    details: Option<&Value>,
) {
    if custom_type == "answer_projection" {
        let outcome = details
            .and_then(|value| value["outcome"].as_str())
            .unwrap_or("");
        app.apply_projection(outcome);
        return;
    }
    if !display {
        return;
    }
    if custom_type == "heartbeat_prompt"
        && crate::transcript::user_text(content).contains("<watcher")
    {
        app.answer.reconcile();
        if app.answer.reconciling() {
            return;
        }
    }
    let cell = crate::app::custom_cell(custom_type, content, details);
    app.commit_cell(&cell);
}

impl App {
    /// Incident: the runtime appends an accepted draft as its own message, so the prose it repeats
    /// printed the reply twice; that prose leaves scrollback when the copy starts.
    pub(crate) fn take_back(&mut self, cells: &[usize]) {
        if self.history.blank_prose(cells) {
            self.pending_repaint = true;
        }
    }
}

pub(crate) fn host_message(app: &mut App, attribution: &Attribution, text: &str) {
    match attribution {
        Attribution::Host(HostSource::Job) => {
            app.answer.reconcile();
            if !app.answer.reconciling() {
                let cell =
                    crate::port::user_cell(&app.history, text.to_owned(), false, attribution);
                app.commit_cell(&cell);
            }
        }
        Attribution::Unproven | Attribution::Host(_) => {
            let carded = text.starts_with("[subagent ")
                && (app.tasks.keys().chain(&app.retired_tasks))
                    .any(|id| text.contains(&format!("({id})")));
            if !carded {
                let cell =
                    crate::port::user_cell(&app.history, text.to_owned(), false, attribution);
                app.commit_cell(&cell);
            }
        }
        Attribution::User | Attribution::Task => {}
    }
}
