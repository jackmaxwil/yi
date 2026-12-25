//! Clashes over the wire: `_yi/settle` for a file in an editor, and `_yi/bring` for the branch a
//! session works on, which the review shows.

use std::time::Instant;

use serde_json::Value;
use yi_types::settle::{
    BRING_METHOD, BringAsk, BringParams, BringResult, SETTLE_METHOD, SettleAsk, SettleParams,
};
use yi_types::settle_screen::{CHAT_FULL, STOP};

use super::{App, DraftKind, Outbound, RequestKind};
use crate::model::{Editor, SessionId};
use crate::settle::Asked;

fn unread(error: &serde_json::Error) -> String {
    format!("the answer did not read: {error}")
}

const NO_BRING: &str = "this Yi server is older and cannot bring main in; restart it";

fn read(reply: &Value) -> Result<Value, String> {
    if let Some(why) = reply.pointer("/error/message").and_then(Value::as_str) {
        return Err(why.to_owned());
    }
    Ok(reply.get("result").cloned().unwrap_or(Value::Null))
}

/// What the review knows of bringing main in.
#[derive(Default)]
pub struct Bring {
    pub stands: Option<BringResult>,
    due: Option<BringAsk>,
    out: Option<BringAsk>,
    /// `b` was pressed, so what stands in the way is said.
    pub asked: bool,
    /// `B` was pressed once; the second gives the merge up, and any other key forgets the first.
    pub(in crate::app) armed: bool,
}

impl Bring {
    /// An ask whose answer never comes may have been carried out, so how it stands is asked.
    pub(in crate::app) fn lost(&mut self) {
        if self.out.take().is_some() {
            self.due.get_or_insert(BringAsk::Look);
        }
    }
}

impl App {
    pub(in crate::app) fn send_settles(&mut self, outbound: &Outbound) {
        let due = |editor: &mut Editor| {
            let session = editor.draft.session.clone()?;
            let ask = editor.next_settle()?;
            Some((editor.draft.id, session, editor.path.clone(), ask))
        };
        let asks: Vec<(u64, SessionId, String, SettleAsk)> =
            self.editors().filter_map(due).collect();
        for (id, session, path, ask) in asks {
            let session_id = session.0;
            let params = SettleParams {
                session_id,
                path,
                ask,
            };
            let params = serde_json::to_value(params).unwrap_or_default();
            let kind = RequestKind::Draft(DraftKind::Clashes(id));
            self.send_request(outbound, kind.clone(), SETTLE_METHOD, params);
            if !self.pending.values().any(|pending| pending.kind == kind) {
                self.lose_draft(id);
            }
        }
    }

    pub(in crate::app) fn settle_answered(&mut self, id: u64, reply: &Value) {
        self.dirty = true;
        let result = read(reply).and_then(|v| serde_json::from_value(v).map_err(|e| unread(&e)));
        let Some(editor) = self.draft_editor(id) else {
            return;
        };
        if let Some(said) = editor.settle_answered(result, Instant::now()) {
            self.note(&said);
        }
        // A file of a merge counts its open clashes in the review.
        let session = self.draft_editor(id).and_then(|e| e.draft.session.clone());
        if let Some(session) = session.filter(|session| self.merging(session)) {
            self.diff_mut(&session)
                .bring
                .due
                .get_or_insert(BringAsk::Look);
        }
    }

    /// Words for Yi go into the chat's empty composer, for the person to send.
    pub(in crate::app) fn settle_asked(&mut self, asked: Option<Asked>) {
        let text = match asked {
            None => return,
            Some(Asked::Said(said)) => return self.note(&said),
            Some(Asked::Yi(text)) => text,
        };
        let session = self.editor_mut().and_then(|e| e.draft.session.clone());
        let chat = session.and_then(|session| self.state.chats_mut(&session).into_iter().next());
        let said = match chat.map(|chat| chat.app.set_draft_if_empty(&text)) {
            Some(true) => "the three texts are in the chat: send them to ask Yi",
            Some(false) => CHAT_FULL,
            None => "open the chat this file belongs to, then ask again",
        };
        self.note(said);
    }

    fn merging(&self, session: &SessionId) -> bool {
        let stands = |diff: &crate::model::SessionDiff| {
            diff.bring
                .stands
                .as_ref()
                .is_some_and(|stands| stands.active)
        };
        self.state.diffs.get(session).is_some_and(stands)
    }

    /// `b` in the review: the next step of bringing main in, each only when asked.
    pub(in crate::app) fn bring_key(&mut self, session: &SessionId, abandon: bool) {
        let bring = &mut self.diff_mut(session).bring;
        bring.asked = true;
        let armed = std::mem::take(&mut bring.armed);
        let active = bring.stands.as_ref().filter(|stands| stands.active);
        let open = active.and_then(|stands| stands.files.iter().find(|file| file.left > 0));
        if abandon && bring.out == Some(BringAsk::Finish) {
            // Nothing is dropped by it, so the first press is enough.
            bring.due = Some(BringAsk::Stop);
            return;
        }
        if abandon {
            match (active.is_some(), armed) {
                (true, true) => bring.due = Some(BringAsk::Abandon),
                (true, false) => {
                    bring.armed = true;
                    self.note(&format!("B again: {STOP}"));
                }
                (false, _) => {}
            }
            return;
        }
        if let Some(path) = open.map(|file| file.path.clone()) {
            return self.open_clashing(session, &path);
        }
        bring.due = Some(match (&bring.stands, active.is_some()) {
            (_, true) => BringAsk::Finish,
            (Some(stands), false) if stands.refused.is_none() => BringAsk::Start,
            _ => BringAsk::Look,
        });
    }

    /// A file of the merge, its clashes up. It may be gone from the folder, or no text there.
    fn open_clashing(&mut self, session: &SessionId, path: &str) {
        let Some(folder) = self.folder_of(session) else {
            return self.note("this session's folder is not known here");
        };
        let path = folder.join(path).to_string_lossy().into_owned();
        let folder = folder.to_string_lossy().into_owned();
        self.open_merging(&path, folder);
        let at = self.editors().find(|editor| editor.path == path);
        if let Some(editor) = at {
            editor.open_settling();
        }
    }

    pub(in crate::app) fn send_brings(&mut self, outbound: &Outbound) {
        if !self.connected() {
            return;
        }
        let due = self.state.diffs.iter_mut().filter_map(|(id, diff)| {
            let bring = &mut diff.bring;
            let free = bring.out.is_none();
            let ask = (bring.due).take_if(|ask| free || *ask == BringAsk::Stop)?;
            bring.out = Some(ask.clone());
            Some((id.clone(), ask))
        });
        let due: Vec<(SessionId, BringAsk)> = due.collect();
        for (session, ask) in due {
            let session_id = session.0.clone();
            let kind = RequestKind::Draft(DraftKind::Bring(session.clone(), ask.clone()));
            let params = BringParams { session_id, ask };
            let params = serde_json::to_value(params).unwrap_or_default();
            self.send_request(outbound, kind.clone(), BRING_METHOD, params);
            if !self.pending.values().any(|pending| pending.kind == kind) {
                self.lose_bring(&session);
            }
        }
    }

    pub(in crate::app) fn lose_bring(&mut self, session: &SessionId) {
        self.diff_mut(session).bring.lost();
    }

    /// The worker that was asked is gone and answers nothing.
    pub(in crate::app) fn swap_bring(&mut self, session: &SessionId) {
        self.pending.retain(|_, pending| {
            !matches!(&pending.kind, RequestKind::Draft(DraftKind::Bring(of, _)) if of == session)
        });
        if let Some(diff) = self.state.diffs.get_mut(session) {
            diff.bring.lost();
        }
    }

    pub(in crate::app) fn look_bring(&mut self, session: &SessionId) {
        let due = &mut self.diff_mut(session).bring.due;
        due.get_or_insert(BringAsk::Look);
    }

    pub(in crate::app) fn brought(&mut self, session: &SessionId, ask: &BringAsk, reply: &Value) {
        self.dirty = true;
        let result: Result<BringResult, String> =
            read(reply).and_then(|v| serde_json::from_value(v).map_err(|e| unread(&e)));
        let bring = &mut self.diff_mut(session).bring;
        // A stop goes out beside the finish it ends, and each is answered.
        bring.out.take_if(|out| out == ask);
        let looked = *ask == BringAsk::Look;
        let asked = bring.asked;
        match result {
            Ok(mut stands) => {
                let said = stands.said.clone();
                if looked && stands.active {
                    stands.said = bring.stands.take().and_then(|was| was.said);
                }
                if !stands.active && said.is_some() {
                    (bring.asked, bring.due) = (false, Some(BringAsk::Look));
                }
                bring.stands = Some(stands);
                if let Some(said) = said {
                    self.note(&said);
                    self.refresh_branch(session);
                }
            }
            Err(why) if asked => {
                bring.asked = false;
                let older = why.contains("unknown method");
                self.note(if older { NO_BRING } else { &why });
            }
            Err(_) => {}
        }
    }
}

/// The review's keys. A git too old to bring main in is not offered it: its own row says what `b`
/// does then.
pub(crate) fn review_keys(bring: Option<&Bring>) -> String {
    let old = bring.and_then(|bring| bring.stands.as_ref());
    let old = old.is_some_and(|stands| stands.old_git);
    let bring = if old { "" } else { "b bring main in · " };
    format!("s scope · ↑/↓ file · w why each hunk · {bring}l land under the session's title")
}

/// The review's rows about bringing main in.
pub(crate) fn bring_rows(bring: &Bring) -> Vec<String> {
    let Some(stands) = &bring.stands else {
        return Vec::new();
    };
    let from = &stands.from;
    if !stands.active {
        return match &stands.refused {
            Some(why) if stands.old_git => vec![format!("{why} b looks again.")],
            Some(why) if bring.asked => vec![why.clone()],
            Some(_) => Vec::new(),
            None if from.is_empty() => Vec::new(),
            None if stands.project => vec![format!(
                "{from} has moved on · b bring it into {}, in the project folder",
                stands.into
            )],
            None => vec![format!("{from} has moved on · b bring it into this chat")],
        };
    }
    let open = stands.files.iter().filter(|file| file.left > 0).count();
    let mut rows = vec![match (stands.files.len(), open) {
        _ if bring.out == Some(BringAsk::Finish) => {
            format!("{from} is coming in · B stop, answers kept")
        }
        (0, _) => format!("{from} comes in without a clash · b finish · B stop"),
        (_, 0) => format!("{from} is settled · b finish · B stop"),
        _ => {
            let clashing = yi_types::settle_screen::clashing(from, &stands.files);
            format!("{clashing} · b settle the next · B stop")
        }
    }];
    let shown = stands.files.iter().take(BRING_ROWS);
    rows.extend(shown.map(|file| match file.left {
        0 => format!("  ✓ {}", file.path),
        left => format!("  ● {} · {left} to settle", file.path),
    }));
    // A way back is a command to copy, which the one line of a note cuts.
    let back = stands.said.iter().filter(|said| said.contains('`'));
    rows.splice(1..1, back.cloned());
    if stands.files.len() > BRING_ROWS {
        rows.push(format!(
            "  […] {BRING_ROWS} of {} files listed · b goes through them all",
            stands.files.len()
        ));
    }
    rows
}

/// Files of a merge the review lists.
const BRING_ROWS: usize = 6;
