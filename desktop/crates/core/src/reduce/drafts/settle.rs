//! Clashes over the wire: `_yi/settle` for a file whose text moved apart, and `_yi/bring` for the
//! branch a thread's checkout began from.

use std::collections::BTreeMap;

use serde_json::Value;
use yi_types::settle::{
    BRING_METHOD, BringAsk, BringParams, BringResult, SETTLE_METHOD, SettleParams, SettleResult,
    Side, question,
};
use yi_types::settle_screen::{Clashes, Whose};

use super::{Draft, DraftId, UNKNOWN, When};
use crate::ids::{Millis, ThreadId};
use crate::reduce::state::{Link, Wire};
use crate::wire::frame::Refusal;
use crate::wire::request::Request;

/// What a person does with a file's clashes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettleAct {
    /// They show in place of the text.
    Open,
    Close,
    /// The next or the one before; a number is that clash.
    Step(isize),
    Go(usize),
    Pick(Side),
    /// Every answer is dropped, once the person said so twice.
    StartOver,
    /// The three texts of the clash shown go into the thread's composer, for the person to send.
    Ask,
}

/// Where bringing the branch a checkout began from into it stands.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Bring {
    pub stands: Option<BringResult>,
    /// The person asked, so what stands in the way is said.
    pub asked: bool,
    /// What the last ask came to.
    pub said: Option<String>,
    due: Option<BringAsk>,
    out: bool,
}

impl Bring {
    pub fn active(&self) -> bool {
        self.stands.as_ref().is_some_and(|stands| stands.active)
    }

    /// Whether an ask of the person's waits or is out.
    pub fn busy(&self) -> bool {
        self.asked && (self.out || self.due.is_some())
    }
}

pub type Brings = BTreeMap<ThreadId, Bring>;

/// Why the server could not, in a person's words; `older` when it does not know the call.
fn why(refusal: &Refusal, older: String) -> String {
    match refusal {
        Refusal::Server { code: UNKNOWN, .. } => older,
        Refusal::Server { message, .. } => message.clone(),
        Refusal::Lost | Refusal::Unsent | Refusal::TimedOut => "The connection was lost.".into(),
    }
}

impl Draft {
    /// The clashes shown in place of the text.
    pub fn settling(&self) -> Option<&Clashes> {
        self.settling.as_ref()
    }

    /// The branch whose merge this file is a part of.
    pub fn merging(&self) -> Option<&str> {
        self.buffer.merging()
    }

    /// The words for Yi, when that is what is asked.
    pub(super) fn settle(&mut self, act: SettleAct, path: &str) -> Option<String> {
        if act == SettleAct::Open && self.settling.is_none() {
            self.settling = Some(Clashes::new());
        }
        if act == SettleAct::Close {
            self.settling = None;
        }
        self.when = When::Now;
        let clashes = self.settling.as_mut()?;
        match act {
            SettleAct::Open => clashes.look(),
            SettleAct::Close => {}
            SettleAct::Step(by) => clashes.screen.iter_mut().for_each(|s| s.step(by)),
            SettleAct::Go(to) => clashes.screen.iter_mut().for_each(|s| s.go(to)),
            SettleAct::Pick(side) => _ = clashes.pick(Some(side)),
            SettleAct::StartOver => clashes.start_over(),
            SettleAct::Ask => {
                let screen = clashes.screen.as_ref()?;
                let asked = question(path, &screen.whose().name(), &[screen.shown()?]);
                self.said = Some("The three texts are in the chat. Send them to ask Yi.".into());
                return Some(asked);
            }
        }
        None
    }

    /// A save asked for among the clashes is made once the server holds every answer.
    pub(super) fn save_settled(&mut self) {
        let saves = self.settling.as_mut().is_some_and(Clashes::saves);
        if saves && self.clash().is_none() {
            self.buffer.save();
        }
    }
}

impl Wire {
    /// Asks what each file's clashes and each checkout have to ask, one at a time each.
    pub(super) fn send_settles(&mut self, now: Millis, out: &mut Vec<Request>) {
        if !matches!(self.link, Link::Up { .. }) {
            return;
        }
        let mut asks = Vec::new();
        for (id, draft) in &mut self.drafts.files {
            let holds = !draft.writable() || draft.safe();
            let ask = draft.settling.as_mut().and_then(|c| c.next(holds));
            let params = ask.map(|ask| SettleParams {
                session_id: id.thread.as_str().to_owned(),
                path: id.path.clone(),
                ask,
            });
            asks.extend(params.map(|params| (SETTLE_METHOD, serde_json::to_value(params))));
        }
        for (thread, bring) in &mut self.brings {
            let Some(ask) = bring.due.take_if(|_| !bring.out) else {
                continue;
            };
            bring.out = true;
            let session_id = thread.as_str().to_owned();
            let params = BringParams { session_id, ask };
            asks.push((BRING_METHOD, serde_json::to_value(params)));
        }
        for (method, params) in asks {
            self.call(method, params.unwrap_or_default(), now, out);
        }
    }

    pub(crate) fn settled(
        &mut self,
        id: &DraftId,
        answer: Result<Value, &Refusal>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let host = self.host.as_deref().unwrap_or("this computer").to_owned();
        let Some(draft) = self.drafts.files.get_mut(id) else {
            return;
        };
        let Some(clashes) = &mut draft.settling else {
            return;
        };
        if let Err(Refusal::Lost | Refusal::Unsent | Refusal::TimedOut) = answer {
            return clashes.lost();
        }
        let answer = answer
            .map_err(|refusal| {
                why(refusal, format!("Yi on {host} is older than this app and cannot settle changes one at a time: keep yours or take the file’s"))
            })
            .and_then(|result| {
                serde_json::from_value::<SettleResult>(result)
                    .map_err(|why| format!("the server's answer did not read: {why}"))
            });
        let whose = match draft.by_yi {
            true => Whose::Yi,
            false => Whose::File,
        };
        match clashes.answered(answer, whose) {
            Ok(said) => draft.said = said.map(str::to_owned),
            Err(said) => (draft.settling, draft.said) = (None, Some(said)),
        }
        // The server's text moved with the answer.
        draft.buffer.look();
        draft.when = When::Now;
        self.look_bring(&id.thread);
        self.send_drafts(at, out);
    }

    /// Asks how a merge that is begun stands now: another app, or a file of it, may have moved it.
    pub(super) fn look_bring(&mut self, thread: &ThreadId) {
        if let Some(bring) = self.brings.get_mut(thread).filter(|bring| bring.active()) {
            bring.due.get_or_insert(BringAsk::Look);
        }
    }

    /// Only a look is made for no person.
    pub(super) fn bring(&mut self, thread: ThreadId, ask: BringAsk) {
        let bring = self.brings.entry(thread).or_default();
        if ask != BringAsk::Look {
            (bring.asked, bring.said, bring.due) = (true, None, Some(ask));
        } else {
            bring.due.get_or_insert(ask);
        }
    }

    pub(crate) fn brought(
        &mut self,
        thread: &ThreadId,
        answer: Result<Value, &Refusal>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let host = self.host.as_deref().unwrap_or("this computer").to_owned();
        let bring = self.brings.entry(thread.clone()).or_default();
        bring.out = false;
        let older =
            format!("Yi on {host} is older than this app: update it there to bring main in");
        let read = answer
            .map_err(|refusal| why(refusal, older))
            .and_then(|result| {
                serde_json::from_value::<BringResult>(result)
                    .map_err(|why| format!("the server's answer did not read: {why}"))
            });
        match read {
            Ok(stands) => {
                let refused = stands.refused.clone().filter(|_| bring.asked);
                if let Some(said) = stands.said.clone().or(refused) {
                    bring.said = Some(said);
                }
                // A merge that is over is no longer what stands.
                let over = !stands.active && stands.said.is_some();
                if over {
                    bring.due.get_or_insert(BringAsk::Look);
                }
                bring.stands = (!over).then_some(stands);
                bring.asked &= !over;
            }
            Err(why) if bring.asked => bring.said = Some(why),
            Err(_) => {}
        }
        bring.asked &= bring.due.is_some();
        self.send_drafts(at, out);
    }
}
