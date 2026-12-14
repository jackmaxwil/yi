use agent_client_protocol_schema::v2 as acp;
use serde_json::{Value, json};
use yi_tui::{AskChoice, AskRequest, UiEvent};

use super::App;
use super::port::option_for;
use crate::client::Outbound;
use crate::layout::PaneId;
use crate::model::{PaneContent, PendingAsk, SessionId};

impl App {
    /// The ask lands in one pane per session: the focused one if it shows the session,
    /// else the lowest; none yet, and it waits for a pane to open.
    pub(super) fn offer_ask(&mut self, request_id: String, params: acp::RequestPermissionRequest) {
        let session = SessionId(params.session_id.0.to_string());
        let focused = self.state.focused_pane_id();
        let mut targets: Vec<PaneId> = self
            .state
            .panes
            .iter()
            .filter(|(_, pane)| {
                pane.session() == Some(&session)
                    && matches!(pane.content, PaneContent::Session { chat: Some(_), .. })
            })
            .map(|(pane_id, _)| *pane_id)
            .collect();
        targets.sort();
        let target = targets
            .iter()
            .find(|pane_id| Some(**pane_id) == focused)
            .or_else(|| targets.first())
            .copied();
        let Some(pane_id) = target else {
            if self.state.orphan_asks.len() < 32 {
                self.state.orphan_asks.push((request_id, params));
            }
            return;
        };
        let title = self.ask_title(&params.title);
        let Some(PaneContent::Session {
            chat: Some(chat), ..
        }) = self
            .state
            .panes
            .get_mut(&pane_id)
            .map(|pane| &mut pane.content)
        else {
            return;
        };
        let grants = crate::app::port::grant_labels(&params.options);
        let (tx, rx) = std::sync::mpsc::channel();
        chat.ask = Some(PendingAsk {
            request_id,
            reply: rx,
            options: params.options,
        });
        let _ = chat.events.0.send(UiEvent::Ask(AskRequest {
            title,
            description: params
                .description
                .clone()
                .unwrap_or_else(|| "the agent asks for permission".to_owned()),
            grants,
            reply: tx,
            tool_call_id: None,
        }));
        self.dirty = true;
    }

    pub(super) fn deliver_orphan_asks(&mut self, session: &SessionId) {
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.state.orphan_asks)
            .into_iter()
            .partition(|(_, params)| *params.session_id.0 == *session.0);
        self.state.orphan_asks = rest;
        for (request_id, params) in mine {
            self.offer_ask(request_id, params);
        }
    }

    pub(super) fn answer_ask(
        &mut self,
        outbound: &Outbound,
        ask: PendingAsk,
        choice: Option<AskChoice>,
    ) {
        // A popup that closed without a verdict is a rejection, never a hung worker.
        let option = option_for(choice.unwrap_or(AskChoice::Reject), &ask.options);
        let outcome = json!({"outcome": "selected", "optionId": option});
        self.reply_ask(outbound, ask.request_id, outcome);
    }

    /// Incident: an ask lived only in its pane's chat, so a closed pane or a quit left the
    /// worker blocked on an answer nobody could give; the worker reads `cancelled` as a refusal.
    pub(super) fn cancel_ask(&mut self, outbound: &Outbound, request_id: String) {
        self.reply_ask(outbound, request_id, json!({"outcome": "cancelled"}));
    }

    pub fn cancel_asks(&mut self, outbound: &Outbound) {
        for request_id in self.state.take_asks() {
            self.cancel_ask(outbound, request_id);
        }
    }

    fn reply_ask(&mut self, outbound: &Outbound, request_id: String, outcome: Value) {
        let response = json!({"jsonrpc": "2.0", "id": request_id, "result": {"outcome": outcome}});
        if !outbound.send(&response) {
            self.note("send failed: permission answer not delivered");
        }
        self.dirty = true;
    }
}
