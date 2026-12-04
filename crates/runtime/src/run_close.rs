//! How a run ended, folded from its events by the one rule `yi ask`'s `final` line and an ACP
//! turn's record both close with.

use yi_types::ask_close::{FinalKind, FinalLine};
use yi_types::event::{AgentEvent, RunEnd};
use yi_types::message::{AgentMessage, StopReason};
use yi_types::telemetry::ErrorClass;

/// What a run's events said: its assistant texts, last stop and error, and how it ended.
#[derive(Debug, Default)]
pub struct RunClose {
    /// Each assistant message's text since the run started, oldest first.
    pub said: Vec<String>,
    pub last_stop: Option<(StopReason, bool)>,
    last_error: Option<String>,
    pub said_anything: bool,
    answered: bool,
    run_end: Option<RunEnd>,
}

impl RunClose {
    pub fn observe(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::MessageEnd {
                message:
                    AgentMessage::Assistant {
                        stop_reason,
                        content,
                        error_message,
                        ..
                    },
            } => {
                self.last_error = (*stop_reason == StopReason::Error).then(|| {
                    (error_message.clone()).unwrap_or_else(|| "provider error".to_owned())
                });
                let text = yi_types::message::has_text(content);
                self.said_anything |= text;
                self.last_stop = Some((stop_reason.clone(), text));
                self.said.push(yi_types::message::join_text(content, ""));
            }
            AgentEvent::AgentStart => self.said.clear(),
            AgentEvent::AgentEnd { messages, reason } => {
                self.answered = if messages.is_empty() {
                    self.said_anything
                } else {
                    messages.iter().any(|message| {
                        matches!(message, AgentMessage::Assistant { content, .. } if yi_types::message::has_text(content))
                    })
                };
                self.run_end.clone_from(reason);
            }
            _ => {}
        }
    }

    pub fn how(&self) -> RunEnd {
        self.run_end.clone().unwrap_or_else(|| {
            (self.last_stop.as_ref()).map_or(RunEnd::Stop, |(stop, _)| RunEnd::of(stop))
        })
    }

    /// An answer counts only on a run that closed, never one cut, failed or guarded.
    pub fn final_answer(&self) -> bool {
        let cut = matches!(
            self.how(),
            RunEnd::Error | RunEnd::Aborted | RunEnd::Length | RunEnd::Guard
        );
        self.answered && !cut
    }

    pub fn final_line(&self, deadline: bool) -> FinalLine {
        let error = match self.how() {
            RunEnd::Error => {
                Some((self.last_error.clone()).unwrap_or_else(|| "provider error".to_owned()))
            }
            _ => None,
        };
        final_event(deadline, self.final_answer(), error.as_deref())
    }
}

/// A clean stop whose answer broke its schema is a harness error, as `--schema` exits.
pub fn schema_failed(line: FinalLine) -> FinalLine {
    if !matches!(line.kind, FinalKind::Stop | FinalKind::NoAnswer) {
        return line;
    }
    let class = ErrorClass::Harness("schema".to_owned());
    error_final(&class, "answer does not match --schema")
}

/// A root stopped at its launch token limit ends `lease_spent`, whatever its aborted run reads as.
pub fn leased(line: FinalLine, spent: Option<yi_types::plan::doc::TokenBudget>) -> FinalLine {
    let Some(cap) = spent else {
        return line;
    };
    FinalLine {
        message: Some(format!(
            "it spent its {} token limit (--tokens): no tool call or model request past it runs; reopen it with --tokens N (yi-sdk: tokens=N) to give it more",
            cap.0
        )),
        ..FinalLine::new(FinalKind::LeaseSpent)
    }
}

pub fn error_final(class: &ErrorClass, message: &str) -> FinalLine {
    FinalLine {
        class: Some(class.to_string()),
        message: Some(message.to_owned()),
        ..FinalLine::new(FinalKind::Error)
    }
}

/// The reset instant is the first `YYYY-MM-DDTHH:MM:SSZ` in the provider's message.
pub fn reset_instant(text: &str) -> Option<&str> {
    const SHAPE: &[u8; 20] = b"dddd-dd-ddTdd:dd:ddZ";
    text.char_indices().find_map(|(at, _)| {
        let window = text.get(at..at.checked_add(SHAPE.len())?)?;
        let fits = window.bytes().zip(SHAPE).all(|(byte, want)| match want {
            b'd' => byte.is_ascii_digit(),
            want => byte == *want,
        });
        fits.then_some(window)
    })
}

/// Best effort: the first window the text names, whole words only (`15h` and `17d` name nothing).
pub fn quota_window(text: &str) -> Option<&'static str> {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let unit_next = |at: usize, units: [&str; 2]| {
        words
            .get(at.saturating_add(1))
            .is_some_and(|next| units.contains(next))
    };
    words.iter().enumerate().find_map(|(at, word)| match *word {
        "5h" => Some("5h"),
        "7d" | "week" | "weekly" => Some("7d"),
        "5" if unit_next(at, ["hour", "hours"]) => Some("5h"),
        "7" if unit_next(at, ["day", "days"]) => Some("7d"),
        _ => None,
    })
}

/// The last event of a json run: why it stopped, in one closed vocabulary a driver can branch on.
pub fn final_event(deadline: bool, answered: bool, error: Option<&str>) -> FinalLine {
    let class = error.map(ErrorClass::from_provider_text);
    let kind = match (&class, deadline, answered) {
        (Some(ErrorClass::ProviderQuota), ..) => FinalKind::Quota,
        (Some(ErrorClass::TransportTimeout), ..) => FinalKind::Timeout,
        (Some(_), ..) => FinalKind::Error,
        (None, true, _) => FinalKind::Deadline,
        (None, false, true) => FinalKind::Stop,
        (None, false, false) => FinalKind::NoAnswer,
    };
    let mut line = FinalLine::new(kind);
    if let (Some(class), Some(text)) = (class, error) {
        line.class = Some(class.to_string());
        line.message = Some(text.to_owned());
    }
    if line.kind == FinalKind::Quota
        && let Some(text) = error
    {
        line.window = Some(quota_window(text).map(str::to_owned));
        line.reset = Some(reset_instant(text).map(str::to_owned));
    }
    line
}
