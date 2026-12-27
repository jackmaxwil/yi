//! The `initialize` exchange: the console names its version and the `_yi/*` revisions it speaks,
//! and a daemon that shares none of them is refused by name before anything else is asked of it.

use serde_json::{Value, json};
use yi_types::acp::{AcpHello, Behind, REVISIONS};

use super::{App, RequestKind};
use crate::client::Outbound;
use crate::layout::PaneId;
use crate::model::SessionId;

impl App {
    pub(super) fn hello(&self) -> Value {
        let hello = AcpHello {
            version: Some(self.version.clone()),
            revisions: REVISIONS.to_vec(),
        };
        json!({"protocolVersion": 2, "clientInfo": {"name": "yi-console"}, "_meta": {"yi": hello}})
    }

    /// The daemon's own `_meta.yi` decides first: one that shares no revision is refused and the
    /// link stops redialing, since a redial meets the same daemon.
    pub(super) fn initialized(&mut self, outbound: &Outbound, result: &Value) {
        let theirs: AcpHello =
            serde_json::from_value(result["_meta"]["yi"].clone()).unwrap_or_default();
        let ours = AcpHello {
            version: Some(self.version.clone()),
            revisions: REVISIONS.to_vec(),
        };
        let fix = |behind| match behind {
            Behind::Client => "run `yi update` here".to_owned(),
            Behind::Daemon => format!("run `{}`", self.update_daemon),
        };
        if let Some(refused) = ours.refusal(&theirs, fix) {
            self.note(&format!("refused: {refused}"));
            outbound.stop_restarting();
            return;
        }
        if std::mem::take(&mut self.autostart) {
            self.autostart_session(outbound);
        }
        self.resend_prompts(outbound);
        let root = self.state.root.clone();
        self.send_request(
            outbound,
            RequestKind::ListWorker,
            "session/list",
            json!({"cwd": root}),
        );
        self.send_request(outbound, RequestKind::ListDaemon, "session/list", json!({}));
        // Invariant: one resume per session, not per pane. A replay update fans out
        // to every bound pane, so a second resume renders the transcript twice.
        let mut seen: Vec<SessionId> = Vec::new();
        let visible: Vec<(PaneId, SessionId)> = self
            .state
            .panes
            .iter()
            .filter_map(|(pane_id, pane)| {
                pane.session().cloned().map(|session| (*pane_id, session))
            })
            .filter(|(_, session)| {
                !seen.contains(session) && {
                    seen.push(session.clone());
                    true
                }
            })
            .collect();
        for (pane_id, session) in visible {
            self.resume_into(outbound, pane_id, &session);
        }
        self.look_drafts();
    }
}
