use serde_json::{Value, json};
use yi_tui::{Reply, UiEvent};
use yi_types::recap::AcpRecapResult;

use super::{App, RequestKind};
use crate::client::Outbound;
use crate::model::SessionId;

impl App {
    /// `ask` is a chat's own request, or `None` on return to a session that finished unseen.
    pub(super) fn ask_recap(
        &mut self,
        outbound: &Outbound,
        session: &SessionId,
        ask: Option<u64>,
        auto: bool,
    ) {
        if !self.connected() {
            return self.no_recap(session, ask, "not connected to the daemon");
        }
        self.send_request(
            outbound,
            RequestKind::Recap(session.clone(), ask),
            "_yi/recap",
            json!({"sessionId": session.0, "auto": auto}),
        );
    }

    pub(super) fn absorb_recap(&mut self, session: &SessionId, ask: Option<u64>, reply: &Value) {
        if let Some(why) = reply.pointer("/error/message").and_then(Value::as_str) {
            return self.no_recap(session, ask, why);
        }
        let result = reply.get("result").cloned().unwrap_or_default();
        match serde_json::from_value::<AcpRecapResult>(result) {
            Ok(result) => self.show_recap(session, ask, &result),
            Err(error) => self.no_recap(session, ask, &error.to_string()),
        }
    }

    pub(super) fn no_recap(&mut self, session: &SessionId, ask: Option<u64>, why: &str) {
        self.show_recap(session, ask, &AcpRecapResult::of(Err(why.to_owned())));
    }

    fn show_recap(&mut self, session: &SessionId, ask: Option<u64>, result: &AcpRecapResult) {
        self.fan_out(session, || {
            UiEvent::Reply(Reply::Recap {
                ask,
                result: result.clone(),
            })
        });
    }
}
