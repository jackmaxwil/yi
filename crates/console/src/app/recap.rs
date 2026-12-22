use serde_json::{Value, json};
use yi_tui::{Reply, UiEvent};

use super::{App, RequestKind};
use crate::client::Outbound;
use crate::model::SessionId;

impl App {
    pub(super) fn ask_recap(&mut self, outbound: &Outbound, session: &SessionId) {
        if !self.connected() {
            return;
        }
        self.send_request(
            outbound,
            RequestKind::Recap(session.clone()),
            "_yi/recap",
            json!({"sessionId": session.0}),
        );
    }

    pub(super) fn absorb_recap(&mut self, session: &SessionId, reply: &Value) {
        if let Ok(Some(text)) = super::rewrite::side_outcome(reply, true) {
            self.fan_out(session, || {
                UiEvent::Reply(Reply::Advisory("recap", text.clone()))
            });
        }
    }
}
