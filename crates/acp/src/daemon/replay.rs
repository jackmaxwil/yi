//! A resume's replay is the asking client's own: fanned out, one program's catch-up replayed the
//! transcript into every view attached to the session.

use super::Supervisor;
use super::mail::SUPERVISOR;

impl Supervisor {
    /// [`Supervisor::handle_worker_line`]'s fan-out; a notification ahead of its entry parks there.
    pub(super) fn relay_notification(
        &mut self,
        root: String,
        session_id: String,
        to: Option<String>,
        line: String,
    ) {
        if let Some(to) = to {
            return self.replay_to(&to, &line);
        }
        let Some(entry) = self.sessions.get(&session_id) else {
            if let Ok(frame) = serde_json::from_str(&line) {
                self.handle_worker_line(root, frame, line);
            }
            return;
        };
        for &client in &entry.attached {
            self.send_client(client, line.clone());
        }
    }

    /// Invariant: a frame the worker tagged goes to the client whose resume asked for it, the tag
    /// rewritten to the id that client sent; a tag no open request holds goes to nobody.
    fn replay_to(&self, to: &str, line: &str) {
        let rewritten = to.strip_prefix("sup_").and_then(|n| n.parse::<u64>().ok());
        let asked = rewritten.and_then(|n| self.requests.get(&n));
        let Some(request) = asked.filter(|request| request.client != SUPERVISOR) else {
            return;
        };
        let Ok(original) = serde_json::to_string(&request.original) else {
            return;
        };
        // Invariant: the worker writes `_meta` ahead of `update`, so the first match is the tag.
        let tag = format!("\"replayTo\":\"{to}\"");
        let line = line.replacen(&tag, &format!("\"replayTo\":{original}"), 1);
        self.send_client(request.client, line);
    }
}
