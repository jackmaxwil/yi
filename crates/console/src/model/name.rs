//! A row's first name prints in once; a restored row draws its stored name whole.

use std::time::{Duration, Instant};

use super::{ConsoleState, SessionRow};

impl ConsoleState {
    /// Starts a reveal for the row whose name just arrived, and only after the row was seen blank.
    pub fn tick_names(&mut self, now: Instant) {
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
    }

    /// The name a row draws now: a prefix while it prints in, whole after or if it never had to.
    pub fn name_shown(&self, row: &SessionRow, now: Instant) -> String {
        let elapsed = self
            .named_at
            .get(&row.id)
            .map(|at| now.saturating_duration_since(*at));
        crate::chrome::name_shown(&row.label(), elapsed)
    }

    /// How long until the print-in finishes, while any row is still printing; `None` once settled.
    pub fn name_wake(&self, now: Instant) -> Option<Duration> {
        self.named_at
            .values()
            .any(|at| now.saturating_duration_since(*at) < crate::chrome::NAME_REVEAL)
            .then_some(crate::chrome::NAME_FRAME)
    }
}
