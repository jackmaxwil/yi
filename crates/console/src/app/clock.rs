//! What time alone changes: a split that slides open, and a notice held back a moment.
use std::time::Instant;

use super::{App, SPLIT_ANIM, SPLIT_FROM};
use crate::model::{SessionRow, SessionStatus};
use crate::notify::escape;

impl App {
    pub(super) fn tick_animations(&mut self, now: Instant) {
        self.dirty |= self.state.tick_names(now);
        let mut index = 0;
        while index < self.animations.len() {
            let Some(anim) = self.animations.get(index) else {
                break;
            };
            let t =
                now.saturating_duration_since(anim.start).as_secs_f32() / SPLIT_ANIM.as_secs_f32();
            let inverse = 1.0 - t.clamp(0.0, 1.0);
            let ratio = SPLIT_FROM + (anim.to - SPLIT_FROM) * (1.0 - inverse * inverse * inverse);
            let (tab, path) = (anim.tab, anim.path.clone());
            if let Some(tab) = self.state.tabs.get_mut(tab) {
                tab.layout.set_ratio_at(&path, ratio);
            }
            self.dirty = true;
            if t >= 1.0 {
                self.animations.remove(index);
            } else {
                index = index.saturating_add(1);
            }
        }
    }

    /// Delay then re-validate: a note fires only when the session still
    /// holds the armed status and is not the pane the user is looking at.
    pub(super) fn tick_notes(&mut self, now: Instant) {
        if self.notes.is_empty() {
            return;
        }
        let focused = self.state.focused_session();
        for note in self.notes.due(now) {
            if focused.as_ref() == Some(&note.session) {
                continue;
            }
            let still = self
                .state
                .sessions
                .get(&note.session)
                .is_some_and(|row| row.status == note.status);
            if !still {
                continue;
            }
            let SessionStatus::Blocked = note.status else {
                continue;
            };
            let short = self.state.sessions.get(&note.session).map_or_else(
                || note.session.0.chars().take(12).collect(),
                SessionRow::label,
            );
            let body = "needs your approval";
            self.note(&format!("{short} {body}"));
            if let Some(seq) = escape(self.osc_flavor, &format!("yi: {short}"), body) {
                self.osc_out.push(seq);
            }
        }
    }
}
