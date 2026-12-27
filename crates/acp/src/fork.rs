//! `_yi/fork`: a new session branched from one of this session's messages, attached beside it.
use serde_json::{Value, json};
use yi_runtime::session_store::{CreateOptions, ForkPosition, ForkScope, lock_session};
use yi_runtime::title;
use yi_types::acp::{AcpForkParams, AcpForkPosition};
use yi_types::entry::Entry;
use yi_types::message::{AgentMessage, UserContent};

use crate::{AcpState, INVALID_PARAMS};

/// The prompt as Rewind hands it back, so Re-ask and Rewind put the same text in the composer.
fn typed(message: &AgentMessage) -> String {
    match message {
        AgentMessage::User {
            content: UserContent::Text(text),
            ..
        } => text.clone(),
        AgentMessage::User {
            content: UserContent::Blocks(blocks),
            ..
        } => yi_types::message::join_text(blocks, " "),
        _ => String::new(),
    }
}

const FORK_OF: &str = "Fork of ";

fn fork_name(named: &str) -> Option<String> {
    let named = named.strip_prefix(FORK_OF).unwrap_or(named).trim();
    let room = title::TITLE_CAP.saturating_sub(FORK_OF.len());
    let short: String = named.lines().next()?.chars().take(room).collect();
    title::clean(&short).and(title::clean(&format!("{FORK_OF}{short}")))
}

impl AcpState {
    /// `before` leaves the entry out and hands back what the person typed in it, to ask again;
    /// `at` keeps it, so a side question starts from that answer. The source session is untouched.
    pub(crate) fn fork(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let (handle, session_id) = self.session(params)?;
        let asked: AcpForkParams = serde_json::from_value(params.clone())
            .map_err(|error| (INVALID_PARAMS, error.to_string()))?;
        let position = match asked.position {
            AcpForkPosition::Before => ForkPosition::Before,
            AcpForkPosition::At => ForkPosition::At,
            AcpForkPosition::Other(other) => {
                return Err((
                    INVALID_PARAMS,
                    format!("position is before or at, not {other}"),
                ));
            }
        };
        let prefill = match (&position, handle.session.store()) {
            (ForkPosition::Before, Some(store)) => {
                match lock_session(&store).entry(&asked.entry_id) {
                    Some(Entry::Message { message, .. }) => Some(typed(&message)),
                    _ => None,
                }
            }
            _ => None,
        };
        let name = handle.session.store().and_then(|source| {
            let source = lock_session(&source);
            let named = source.name().or_else(|| {
                let typed = source.entries().map(|entry| match entry {
                    Entry::Message { message, .. } => typed(message),
                    _ => String::new(),
                });
                typed.into_iter().find(|said| !said.trim().is_empty())
            })?;
            fork_name(&named)
        });
        let scope = ForkScope::Branch {
            entry_id: Some(asked.entry_id),
            position: Some(position),
        };
        let options = CreateOptions::default();
        let store = yi_runtime::wall::fork_narrowed(&mut self.repo, &session_id, &scope, options)
            .map_err(|error| (INVALID_PARAMS, error.to_string()))?;
        if name.is_some() {
            let mut store = lock_session(&store);
            store
                .set_name(name)
                .map_err(|error| (INVALID_PARAMS, error.to_string()))?;
        }
        let forked = self.attach_later(&store);
        let mut meta = self.session_meta(&forked);
        meta.yi.prefill = prefill;
        Ok(json!(
            self.session_result(&forked).meta(crate::meta_map(&meta))
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::fork_name;

    #[test]
    fn a_fork_keeps_a_name_that_has_no_spaces_and_makes_none_up() {
        let long = "https://example.com/über/größe/ein-sehr-langer-pfad-ohne-leerzeichen";
        let cut = "Fork of https://example.com/über/größe/ein-sehr-";
        assert_eq!(fork_name(long).as_deref(), Some(cut));
        let again = fork_name("Fork of Größe 🙂\nzweite Zeile");
        assert_eq!(again.as_deref(), Some("Fork of Größe 🙂"));
        assert_eq!(fork_name("\u{200b}"), None);
        assert_eq!(fork_name(" "), None);
    }
}
