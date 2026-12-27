//! A session's first name printing into its sidebar row.

use std::time::{Duration, Instant};

use crate::model::{ConsoleState, SessionRow};

/// A name prints in over this long, whole, whatever its length: a cap on the sentence, not the word.
const NAME_REVEAL: Duration = Duration::from_millis(300);

/// The scheduler's step while a name prints: the console's ordinary animation tick.
const NAME_FRAME: Duration = Duration::from_millis(16);

/// A name that just arrived, cut to what it has printed by `elapsed`; `None` is a name already there.
fn printed(name: &str, elapsed: Option<Duration>) -> String {
    let Some(elapsed) = elapsed else {
        return name.to_owned();
    };
    let length = name.chars().count();
    if length == 0 {
        return String::new();
    }
    let length = u128::try_from(length).unwrap_or(u128::MAX);
    let step = (NAME_REVEAL.as_millis() / length).max(1);
    // The first character lands with the name, so the row never blanks a frame between the two.
    let shown = (1 + elapsed.as_millis() / step).min(length);
    name.chars()
        .take(usize::try_from(shown).unwrap_or(usize::MAX))
        .collect()
}

impl ConsoleState {
    /// Starts a reveal for a name arriving on a row seen blank; true while any name still prints.
    pub fn tick_names(&mut self, now: Instant) -> bool {
        let Self {
            sessions,
            unnamed,
            named_at,
            ..
        } = self;
        for (id, row) in sessions {
            if row.name.as_deref().is_some_and(|name| !name.is_empty()) {
                if unnamed.remove(id) {
                    named_at.entry(id.clone()).or_insert(now);
                }
            } else {
                unnamed.insert(id.clone());
            }
        }
        self.name_wake(now).is_some()
    }

    /// The name a row draws now: a prefix while it prints in, whole after or if it never had to.
    pub fn name_shown(&self, row: &SessionRow, now: Instant) -> String {
        let elapsed = self
            .named_at
            .get(&row.id)
            .map(|at| now.saturating_duration_since(*at));
        printed(&row.label(), elapsed)
    }

    /// How long until the print-in finishes, while any row is still printing; `None` once settled.
    pub fn name_wake(&self, now: Instant) -> Option<Duration> {
        self.named_at
            .values()
            .any(|at| now.saturating_duration_since(*at) < NAME_REVEAL)
            .then_some(NAME_FRAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{SessionId, SessionStatus};

    fn row(id: &str, name: Option<&str>) -> SessionRow {
        SessionRow {
            id: SessionId(id.to_owned()),
            root: "/repo".to_owned(),
            status: SessionStatus::Idle,
            attached: true,
            name: name.map(str::to_owned),
            created_ms: 0,
            last_ms: 0,
            pinned: None,
        }
    }

    /// Dies with a resumed session reprinting the title it came back with, or a first name that
    /// never prints: only a row this console saw blank prints its name in.
    #[test]
    fn only_a_row_seen_blank_prints_its_name_in() {
        let mut state = ConsoleState::new("/repo".to_owned());
        let start = Instant::now();
        let restored = row("s-old", Some("restored title"));
        state.upsert_row(restored.clone());
        state.upsert_row(row("s-new", None));
        state.tick_names(start);
        assert_eq!(state.name_shown(&restored, start), "restored title");
        assert!(
            state.name_wake(start).is_none(),
            "a stored name prints nothing"
        );

        let named = row("s-new", Some("name this chat"));
        state.upsert_row(named.clone());
        let seen = start + Duration::from_secs(1);
        state.tick_names(seen);
        assert_eq!(state.name_shown(&named, seen), "n");
        assert_eq!(
            state.name_shown(&named, seen + NAME_REVEAL),
            "name this chat"
        );
        assert!(state.name_wake(seen).is_some());
        assert!(state.name_wake(seen + NAME_REVEAL).is_none());
    }

    /// Dies with a long title still printing at the cap, or a short one cut early: 300 ms is the
    /// whole sentence, so a title and its neighbour land together whatever their length.
    #[test]
    fn a_name_prints_in_whole_within_the_cap_at_any_length() {
        let long = "word ".repeat(10);
        for name in [
            "Hi".to_owned(),
            "name this chat".to_owned(),
            long.trim_end().to_owned(),
        ] {
            assert_eq!(
                printed(&name, Some(Duration::ZERO)),
                name.chars().take(1).collect::<String>(),
                "{name:?}"
            );
            assert_eq!(printed(&name, Some(NAME_REVEAL)), name);
            let half = printed(&name, Some(NAME_REVEAL / 2));
            assert!(!half.is_empty(), "{name:?} printed nothing at half");
            assert!(name.starts_with(&half), "{name:?} at half: {half:?}");
            if name.chars().count() > 4 {
                assert!(
                    half.chars().count() < name.chars().count(),
                    "{name:?} finished at half"
                );
            }
        }
        assert_eq!(printed("name this chat", None), "name this chat");
        assert_eq!(printed("", Some(Duration::ZERO)), "");
    }
}
