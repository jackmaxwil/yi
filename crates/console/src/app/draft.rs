//! The editors' drafts over the wire: which session each file is asked through, when the asks go
//! out, what the answers and notices reach, and leaving with text the host has yet to keep.

use std::cmp::Reverse;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;
use yi_types::draft::{AcpDraftChanged, DRAFT_METHOD, DraftAsk, DraftParams, DraftResult};
use yi_types::edits::FileEdits;
use yi_types::testing::Bench;

use super::kind::DraftKind;
use super::{App, Outbound, RequestKind};
use crate::draft::RETRY;
use crate::keys::Action;
use crate::model::{Editor, PaneContent, SessionId};
use crate::render::short_path;

const HOME_POLL: Duration = Duration::from_secs(1);
/// How long leaving waits for the host to keep the last text, then how long a second press counts.
const LEAVE_WAIT: Duration = Duration::from_secs(2);
const LEAVE_ANYWAY: Duration = Duration::from_secs(5);
/// Sessions asked about one file before the refusal is shown: each ask loads its session.
const TRIES: usize = 3;

pub(crate) mod settle;

#[derive(Default)]
pub(crate) struct Drafts {
    last_id: u64,
    /// Closed files the host has yet to keep the last text of.
    closing: Vec<Editor>,
    leaving: Option<Leaving>,
    next_home: Option<Instant>,
}

#[derive(Clone, Copy)]
struct Leaving {
    action: Action,
    until: Instant,
    /// The person was told the text is not kept; the next press leaves anyway.
    warned: bool,
}

impl App {
    pub(super) fn editors(&mut self) -> impl Iterator<Item = &mut Editor> {
        let open = self.state.panes.values_mut();
        open.filter_map(|pane| match &mut pane.content {
            PaneContent::Editor(tabs) => Some(tabs.files_mut()),
            _ => None,
        })
        .flatten()
        .chain(self.drafts.closing.iter_mut())
    }

    pub(super) fn draft_editor(&mut self, id: u64) -> Option<&mut Editor> {
        self.editors().find(|editor| editor.draft.id == id)
    }

    /// The folder the host reads a session's files under: its lane where one is known.
    pub(super) fn folder_of(&self, id: &SessionId) -> Option<PathBuf> {
        let lane = self.state.chat(id).map(|chat| chat.app.cwd().to_owned());
        let root = || self.state.sessions.get(id).map(|row| row.root.clone());
        let folder = lane.filter(|cwd| !cwd.is_empty()).or_else(root)?;
        Some(Path::new(&folder).canonicalize().unwrap_or(folder.into()))
    }

    /// The session a file's asks go to: `from`, the one it was opened from, else on screen, then of
    /// a folder none of the `tried` has, then of the deepest, as a lane may be in its repository.
    pub(super) fn draft_session(
        &self,
        path: &str,
        tried: &[SessionId],
        from: Option<&SessionId>,
    ) -> Option<SessionId> {
        let file = Path::new(path);
        let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
        let shown = self.state.panes.values().filter_map(|pane| pane.session());
        let focused = self.state.focused_session();
        let shown: Vec<_> = focused.iter().chain(shown).collect();
        let known = from.into_iter().chain(shown.iter().copied());
        let known = known.chain(&self.state.order);
        let seen: Vec<_> = tried.iter().filter_map(|id| self.folder_of(id)).collect();
        known
            .filter(|id| !tried.contains(id))
            .filter_map(|id| Some((id, self.folder_of(id)?)))
            .filter(|(_, folder)| file.starts_with(folder))
            .min_by_key(|(id, folder)| {
                let deep = folder.components().count();
                Reverse((
                    from == Some(*id),
                    shown.contains(id),
                    !seen.contains(folder),
                    deep,
                ))
            })
            .map(|(id, _)| id.clone())
    }

    /// Finds `editor` a session to ask through, or says why it is only shown.
    pub(super) fn home_draft(&mut self, editor: &mut Editor, from: Option<SessionId>) {
        if editor.draft.id == 0 {
            self.drafts.last_id = self.drafts.last_id.saturating_add(1);
            editor.draft.id = self.drafts.last_id;
        }
        if let Some(host) = self.joined() {
            let why = format!("it is on this machine and this console is joined to {host}");
            editor.draft.stopped = Some(why);
            return;
        }
        let session = self.draft_session(&editor.path, &editor.draft.tried, from.as_ref());
        match &session {
            Some(_) => {
                editor.draft.stopped = None;
                editor.hurry(Instant::now());
            }
            None if editor.draft.tried.is_empty() => {
                let folder = Path::new(&editor.path).parent().unwrap_or(Path::new("/"));
                let why = format!("start a chat in {} to edit it", folder.display());
                editor.draft.stopped = Some(why);
            }
            None => {}
        }
        editor.draft.session = session;
    }

    /// Homes again each editor `wanted` names, lifted out of its tab by id while `self` is read.
    fn rehome(&mut self, from: Option<&SessionId>, wanted: impl Fn(&Editor) -> bool) {
        let ids: Vec<u64> = self
            .editors()
            .filter(|editor| wanted(editor))
            .map(|editor| editor.draft.id)
            .collect();
        for id in ids {
            let Some(editor) = self.draft_editor(id) else {
                continue;
            };
            let mut taken = std::mem::replace(editor, Editor::new("", "", String::new()));
            taken.draft.tried.clear();
            self.home_draft(&mut taken, from.cloned());
            if let Some(slot) = self.draft_editor(0) {
                *slot = taken;
            }
        }
    }

    /// The open file `id` was opened from `from` too, and is asked about through it from now on:
    /// words of the person's stay with the session that keeps them.
    pub(super) fn move_draft(&mut self, id: u64, from: &SessionId) {
        let Some(file) = self.draft_editor(id) else {
            return;
        };
        if file.draft.session.as_ref() == Some(from) || file.owed() || file.draft.dirty {
            return;
        }
        let path = file.path.clone();
        if self.draft_session(&path, &[], Some(from)).as_ref() != Some(from) {
            return;
        }
        // An error the session before still owes would send the file back to it.
        let asked = RequestKind::Draft(DraftKind::Text(id));
        self.pending.retain(|_, pending| pending.kind != asked);
        self.lose_draft(id);
        self.rehome(Some(from), |editor| editor.draft.id == id);
        if let Some(file) = self.draft_editor(id) {
            file.draft.look(Instant::now());
            file.code.look();
        }
    }

    /// After a reconnect every file is asked about again, a refused one from the start.
    pub(super) fn look_drafts(&mut self) {
        self.rehome(None, |editor| editor.draft.stopped.is_some());
        let now = Instant::now();
        self.editors().for_each(|editor| {
            editor.draft.look(now);
            editor.code.look();
        });
    }

    pub(super) fn look_session(&mut self, session: &SessionId) {
        self.rehome(None, |editor| {
            editor.draft.stopped.is_some() && editor.draft.session.as_ref() == Some(session)
        });
        let now = Instant::now();
        self.editors()
            .filter(|editor| editor.draft.session.as_ref() == Some(session))
            .for_each(|editor| {
                editor.draft.look(now);
                editor.code.look();
            });
    }

    pub(super) fn lose_drafts(&mut self) {
        self.searches().for_each(|pane| pane.finder.lost());
        self.tests.benches.values_mut().for_each(Bench::lost);
        let now = Instant::now();
        for editor in self.editors() {
            editor.draft.lost(now);
            if let Some(help) = &mut editor.code.help {
                help.dropped();
            }
            if let Some(pane) = &mut editor.past {
                pane.past.lost();
            }
        }
        let diffs = self.state.diffs.values_mut();
        diffs.for_each(|diff| diff.bring.lost());
    }

    pub(super) fn lose_draft(&mut self, id: u64) {
        if let Some(editor) = self.draft_editor(id) {
            editor.draft.lost(Instant::now());
        }
    }

    pub(super) fn draft_answered(&mut self, id: u64, reply: &Value) {
        let error = reply.pointer("/error/message").and_then(Value::as_str);
        let result = match (error, reply.get("result")) {
            (Some(why), _) => Err(why.to_owned()),
            (None, Some(result)) => serde_json::from_value::<DraftResult>(result.clone())
                .map_err(|error| format!("{DRAFT_METHOD}: {error}")),
            (None, None) => Err(format!("{DRAFT_METHOD}: an empty answer")),
        };
        self.dirty = true;
        let Some(editor) = self.draft_editor(id) else {
            return;
        };
        // A project that restarts ends its worker with the ask still out: it is made again.
        if error.is_some_and(yi_types::acp_update::left_open) {
            return editor.draft.lost(Instant::now() + RETRY);
        }
        let said = editor.answered(result, Instant::now());
        let refused = editor.draft.stopped.is_some();
        if !refused && !editor.refused() {
            editor.draft.tried.clear();
        }
        if refused && editor.draft.tried.len().saturating_add(1) < TRIES {
            let (path, session) = (editor.path.clone(), editor.draft.session.clone());
            editor.draft.tried.extend(session);
            let tried = editor.draft.tried.clone();
            if let Some(next) = self.draft_session(&path, &tried, None)
                && let Some(editor) = self.draft_editor(id)
            {
                (editor.draft.session, editor.draft.stopped) = (Some(next), None);
                editor.hurry(Instant::now());
            }
        } else if !refused && editor.refused() {
            // The session may be gone; the retry goes through another that holds the file.
            let (path, session) = (editor.path.clone(), editor.draft.session.clone());
            editor.draft.tried.extend(session);
            let tried = editor.draft.tried.clone();
            let next = self.draft_session(&path, &tried, None);
            if let Some(editor) = self.draft_editor(id) {
                match next.filter(|_| tried.len() < TRIES) {
                    Some(next) => editor.draft.session = Some(next),
                    None => editor.draft.tried.clear(),
                }
            }
        }
        if let Some(said) = said {
            self.note(&said);
        }
    }

    pub(super) fn draft_changed(&mut self, session: &SessionId, notice: &AcpDraftChanged) {
        let now = Instant::now();
        let place = Some(&notice.path);
        self.editors()
            .filter(|editor| editor.draft.session.as_ref() == Some(session))
            .filter(|editor| editor.draft.place.as_ref() == place)
            .for_each(|editor| editor.draft.told(notice, now));
        self.past_moved(session, notice);
    }

    /// The person changed files another way here: in one that is open it is an edit of theirs.
    pub(super) fn drafts_mine(&mut self, session: &SessionId, undo: &[FileEdits]) {
        let now = Instant::now();
        for editor in self.editors() {
            let ours = editor.draft.session.as_ref() == Some(session);
            let named = |file: &&FileEdits| editor.draft.place.as_ref() == Some(&file.path);
            if let Some(file) = undo.iter().filter(|_| ours).find(named) {
                editor.draft.mine(file, now);
            }
        }
    }

    /// The session's agent wrote `path`: a clash over it is the agent's, and it is read now.
    pub(super) fn yi_wrote(&mut self, path: &str) {
        let now = Instant::now();
        for editor in self.editors().filter(|editor| editor.path == path) {
            editor.draft.by_yi = true;
            editor.draft.look(now);
        }
    }

    pub(super) fn pump_drafts(&mut self, outbound: &Outbound, now: Instant) {
        if self.drafts.next_home.is_none_or(|at| at <= now) {
            self.drafts.next_home = Some(now + HOME_POLL);
            self.rehome(None, |editor| {
                editor.draft.stopped.is_some()
                    && editor.draft.session.is_none()
                    && editor.draft.tried.is_empty()
            });
        }
        self.send_drafts(outbound, now);
        self.pump_pasts(outbound, now);
        let mut moved = false;
        for editor in self.editors() {
            let aside = editor.draft.aside(now);
            moved |= aside != editor.draft.said;
            editor.draft.said = aside;
        }
        self.dirty |= moved;
        self.leave_once_kept(outbound, now);
    }

    pub(super) fn send_drafts(&mut self, outbound: &Outbound, now: Instant) {
        if !self.connected() {
            return;
        }
        let due = |editor: &mut Editor| {
            let session = editor.draft.session.clone()?;
            let ask = editor.next_ask(now)?;
            Some((editor.draft.id, session, editor.path.clone(), ask))
        };
        let asks: Vec<(u64, SessionId, String, DraftAsk)> =
            self.editors().filter_map(due).collect();
        for (id, session, path, ask) in asks {
            let session_id = session.0;
            let params = DraftParams {
                session_id,
                path,
                ask,
            };
            let params = serde_json::to_value(params).unwrap_or_default();
            let kind = RequestKind::Draft(DraftKind::Text(id));
            self.send_request(outbound, kind.clone(), DRAFT_METHOD, params);
            if !self.pending.values().any(|pending| pending.kind == kind) {
                self.lose_draft(id);
            }
        }
        self.send_settles(outbound);
        self.drafts.closing.retain_mut(Editor::owed);
    }

    /// A closed file goes on being sent until the host holds its last text.
    pub(super) fn set_aside(&mut self, content: PaneContent) {
        if let PaneContent::Editor(tabs) = content {
            for editor in tabs.into_files() {
                self.set_file_aside(editor);
            }
        }
    }

    pub(super) fn set_file_aside(&mut self, mut editor: Editor) {
        let name = short_path(&editor.path).to_owned();
        let owed = editor.owed();
        let said = match owed && (editor.refused() || !self.connected()) {
            true => format!("{name}: its last text is not kept yet; open it again to see it"),
            false => format!("{name}: your unsaved text is kept; open the file again to go on"),
        };
        if editor.draft.dirty {
            self.note(&said);
        }
        if owed {
            editor.hurry(Instant::now());
            self.drafts.closing.push(editor);
        }
    }

    /// A file closed before its last text was kept opens as it was left.
    pub(super) fn reopened(&mut self, path: &str) -> Option<Editor> {
        let closing = &mut self.drafts.closing;
        let at = closing.iter().position(|editor| editor.path == path)?;
        Some(closing.remove(at))
    }

    pub fn owes_drafts(&mut self) -> bool {
        self.editors().any(Editor::owed)
    }

    /// Whether a pane holds what ends with this process: a live shell, or a browser's page.
    pub fn holds_restart(&self) -> bool {
        self.state.panes.values().any(|pane| match &pane.content {
            PaneContent::Terminal(pty) => pty.watching().is_none() && !pty.exited(),
            PaneContent::Browser(_) => true,
            _ => false,
        })
    }

    pub fn flush_drafts(&mut self, outbound: &Outbound) {
        let now = Instant::now();
        for editor in self.editors() {
            if editor.owed() {
                editor.hurry(now);
            }
        }
        self.send_drafts(outbound, now);
    }

    /// The files whose unsaved text the host keeps, for the line printed once the screen is gone.
    pub fn kept_line(&mut self) -> Option<String> {
        let kept = |editor: &mut Editor| {
            let kept = !editor.owed() && editor.draft.dirty;
            kept.then(|| short_path(&editor.path).to_owned())
        };
        let names: Vec<String> = self.editors().filter_map(kept).collect();
        let names = names.join(", ");
        (!names.is_empty())
            .then(|| format!("{names}: unsaved text is kept; open the file again to go on"))
    }

    /// Leaves once the host holds every typed text; when it cannot, a second press leaves anyway.
    pub(super) fn leave(&mut self, outbound: &Outbound, action: Action) {
        let warned = self.drafts.leaving.is_some_and(|leaving| leaving.warned);
        if warned || !self.owes_drafts() {
            self.drafts.leaving = None;
            return match action {
                Action::StopDaemon => self.stop_daemon_and_quit(outbound),
                _ => self.state.quit = true,
            };
        }
        self.flush_drafts(outbound);
        let until = Instant::now() + LEAVE_WAIT;
        self.drafts.leaving.get_or_insert(Leaving {
            action,
            until,
            warned: false,
        });
    }

    fn leave_once_kept(&mut self, outbound: &Outbound, now: Instant) {
        let Some(leaving) = self.drafts.leaving else {
            return;
        };
        if leaving.warned {
            self.drafts.leaving = (now < leaving.until).then_some(leaving);
        } else if !self.owes_drafts() {
            self.leave(outbound, leaving.action);
        } else if now >= leaving.until || !self.connected() {
            self.drafts.leaving = Some(Leaving {
                until: now + LEAVE_ANYWAY,
                warned: true,
                ..leaving
            });
            self.note("your last text is not kept: Yi has not answered · quit again to lose it");
        }
    }
}
