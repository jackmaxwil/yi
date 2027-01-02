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
        let edited = details.is_some_and(|value| value["edited"] == true);
        app.apply_projection(outcome, edited);
        return;
    }
    // Incident: saved sessions hold these marked shown, and one repeats the whole held answer.
    let display = display && !matches!(custom_type, "todo_intercept" | "ledger_prompt");
    let beat = custom_type == "heartbeat_prompt";
    if beat && crate::transcript::user_text(content).contains("<watcher") {
        app.answer.reconcile();
    } else if beat || (display && app.answer.over()) {
        app.settle_wake();
    }
    if !display || (app.answer.reconciling() && !yi_types::notice::is_news(custom_type)) {
        return;
    }
    let cell = crate::app::custom_cell(custom_type, content, details);
    app.commit_cell(&cell);
}

impl App {
    /// Incident: the runtime appends an accepted draft as its own message, so the prose it repeats
    /// printed the reply twice; that prose leaves scrollback when the copy starts.
    pub(crate) fn take_back(&mut self, cells: &[usize]) {
        if self.history.blank_prose(cells) {
            self.refresh_answer_commit();
            self.pending_repaint = true;
        }
    }

    /// Ends a turn a job or watcher woke: what it said beside the answer leaves the screen.
    pub(crate) fn settle_wake(&mut self) {
        let aside = self.answer.settle();
        self.take_back(&aside);
    }
}

/// As [`host_message`], for a stored user message: a typed prompt or a worker's end opens an
/// answer of its own, and a notice or a deadline word belongs to the turn it lands in.
pub(crate) fn replay_user(app: &mut App, attribution: &Attribution, text: String, typed: bool) {
    match attribution {
        _ if typed => app.open_user_turn(),
        Attribution::Host(HostSource::Job) => return app.answer.reconcile(),
        Attribution::Host(HostSource::Notice | HostSource::Deadline) => {}
        _ => {
            app.settle_wake();
            app.answer.seal();
        }
    }
    let cell = crate::port::user_cell(&app.history, text, typed, attribution);
    app.commit_cell(&cell);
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
            if !matches!(
                attribution,
                Attribution::Host(HostSource::Notice | HostSource::Deadline)
            ) {
                app.settle_wake();
            }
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
