use serde_json::{Value, json};
use yi_tui::{Reply, UiEvent};
use yi_types::recap::AcpRecapResult;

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
        let result = reply.get("result").cloned().unwrap_or_default();
        let recap = serde_json::from_value::<AcpRecapResult>(result).ok();
        if let Some(text) = recap.and_then(AcpRecapResult::note) {
            self.fan_out(session, || {
                UiEvent::Reply(Reply::Advisory("recap", text.clone()))
            });
        }
    }
}
