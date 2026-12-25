//! A file's timeline over the host's `_yi/history`, and who wrote a line over its `_yi/why`.

use std::path::Path;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};
use yi_types::acp_method::AcpWhyResult;
use yi_types::draft::AcpDraftChanged;
use yi_types::history::{HISTORY_METHOD, HistoryAsk, HistoryParams, HistoryResult};
use yi_types::past::{Against, line_before, who_wrote};

use crate::client::Outbound;
use crate::layout::PaneId;
use crate::model::{Editor, PaneContent, SessionId};
use crate::past_view::PastPane;

use super::{App, RequestKind};

const OLDER: &str = "this Yi server is older and keeps no timeline to show; restart it";
/// JSON-RPC's "method not found", from a server that predates timelines.
const UNKNOWN: i64 = -32601;
/// The host's code for a worker being swapped, and how long an ask it turned away waits.
const BUSY: i64 = -32000;
const AGAIN: Duration = Duration::from_secs(2);

fn code(reply: &Value) -> Option<i64> {
    reply.pointer("/error/code").and_then(Value::as_i64)
}

fn refusal(reply: &Value) -> Option<String> {
    let error = reply.get("error")?;
    let older = code(reply) == Some(UNKNOWN);
    let said = error.get("message").and_then(Value::as_str);
    Some(
        if older {
            OLDER
        } else {
            said.unwrap_or("no answer")
        }
        .to_owned(),
    )
}

impl Editor {
    /// Its cursor's line, from 1, as the file on disk numbers it.
    fn line_on_disk(&self) -> Result<(usize, usize), String> {
        let at = self.text.cursor().0;
        if self.draft.clash().is_some() {
            return Err("the file changed on disk; settle that first".to_owned());
        }
        let line = line_before(self.draft.was(), &self.text.lines().join("\n"), at);
        let line =
            line.ok_or_else(|| format!("line {}: yours, not saved yet", at.saturating_add(1)))?;
        Ok((at.saturating_add(1), line.saturating_add(1)))
    }
}

impl App {
    /// The focused editor's timeline opens over its text, or closes; a file list's or a review's
    /// file opens with its timeline showing.
    pub(super) fn toggle_timeline(&mut self) {
        self.dirty = true;
        if let Some(files) = self.state.files.as_ref().filter(|files| files.focused) {
            let node = files.current().filter(|node| node.is_file());
            let path = node
                .and_then(|node| node.path().to_str())
                .map(str::to_owned);
            let root = files.root().to_owned();
            return match path {
                Some(path) => self.open_timeline(&path, root),
                None => self.note("pick a file to see its timeline"),
            };
        }
        if let Some(session) = self.on_review() {
            return match self.reviewed(&session) {
                Some(path) => {
                    let dir = self.session_dir();
                    let path = Path::new(&dir).join(path).display().to_string();
                    self.open_timeline(&path, dir)
                }
                None => self.note("pick a file to see its timeline"),
            };
        }
        let Some(editor) = self.editor_mut() else {
            return self.note("open a file to see its timeline");
        };
        editor.past = match editor.past {
            Some(_) => None,
            None => {
                let seek = editor.wrote_row.take();
                Some(Box::new(PastPane::new(&editor.path, seek)))
            }
        };
    }

    /// `path` in an editor with its timeline over it; one that is gone opens empty.
    pub(super) fn open_timeline(&mut self, path: &str, workdir: String) {
        let gone = Path::new(path).symlink_metadata().is_err();
        if let Err(error) = self.show_file(
            path,
            workdir,
            None,
            super::editor::Show {
                gone,
                ..Default::default()
            },
        ) {
            return self.note(&error);
        }
        if let Some(files) = &mut self.state.files {
            files.focused = false;
        }
        if let Some(editor) = self.editor_mut()
            && editor.past.is_none()
        {
            editor.past = Some(Box::new(PastPane::new(path, None)));
        }
        self.dirty = true;
    }

    /// Asks who wrote the line the cursor is on.
    pub(super) fn ask_who_wrote(&mut self, outbound: &Outbound) {
        let Some(editor) = self.editor_mut() else {
            return self.note("open a file to ask who wrote a line");
        };
        let asked = editor.line_on_disk();
        let (id, path) = (editor.draft.id, editor.path.clone());
        let session = editor.draft.session.clone();
        let stopped = editor.draft.stopped.clone();
        let (shown, line) = match (asked, stopped) {
            (_, Some(why)) | (Err(why), None) => return self.note(&why),
            (Ok(asked), None) => asked,
        };
        let Some(session) = session else {
            return self.note("waiting for Yi");
        };
        let params = json!({"sessionId": session.0, "path": path, "lines": [line]});
        let kind = RequestKind::WhoWrote(id, shown);
        self.send_request(outbound, kind, "_yi/why", params);
    }

    pub(super) fn told_who_wrote(&mut self, id: u64, line: usize, reply: &Value) {
        let told = match reply.get("result") {
            Some(result) => serde_json::from_value::<AcpWhyResult>(result.clone())
                .map_err(|error| error.to_string()),
            None => Err(refusal(reply).unwrap_or_default()),
        };
        let told = told.map(|told| told.answers.first().map(who_wrote));
        let (said, row) = match told {
            Ok(Some(told)) => told,
            Ok(None) => ("Yi has no answer for this line".to_owned(), None),
            Err(why) => (why, None),
        };
        self.dirty = true;
        let mut small = None;
        if let Some(editor) = self.draft_editor(id) {
            small = (editor.room.height < 9).then(|| format!("line {line}: {said}"));
            (editor.wrote, editor.wrote_row) = (Some((line, said)), row);
        }
        // A short pane draws no foot to say it in.
        if let Some(said) = small {
            self.note(&said);
        }
    }

    /// Sends what each open timeline has to ask.
    pub(super) fn pump_pasts(&mut self, outbound: &Outbound, now: Instant) {
        if !self.connected() {
            return;
        }
        let mut asks: Vec<(u64, SessionId, String, HistoryAsk)> = Vec::new();
        let mut moved = false;
        for editor in self.editors() {
            let Some(pane) = &mut editor.past else {
                continue;
            };
            if let Some(why) = &editor.draft.stopped {
                if pane.past.instead() != Some(why.as_str()) {
                    pane.past.refuse(why.clone());
                    moved = true;
                }
                continue;
            }
            if let Some(session) = editor.draft.session.clone()
                && pane.again.is_none_or(|again| again <= now)
                && let Some(ask) = pane.past.ask()
            {
                asks.push((editor.draft.id, session, editor.path.clone(), ask));
            }
        }
        self.dirty |= moved;
        for (id, session, path, ask) in asks {
            let session_id = session.0;
            let params = HistoryParams {
                session_id,
                path,
                ask,
            };
            let params = serde_json::to_value(params).unwrap_or_default();
            let kind = RequestKind::History(id);
            self.send_request(outbound, kind.clone(), HISTORY_METHOD, params);
            if !self.pending.values().any(|pending| pending.kind == kind) {
                self.lose_past(id);
            }
        }
    }

    pub(super) fn lose_past(&mut self, id: u64) {
        if let Some(pane) = self
            .draft_editor(id)
            .and_then(|editor| editor.past.as_mut())
        {
            pane.past.lost();
        }
    }

    pub(super) fn past_answered(&mut self, id: u64, reply: &Value) {
        let answer = match (refusal(reply), reply.get("result")) {
            (Some(why), _) => Err(why),
            (None, result) => {
                serde_json::from_value::<HistoryResult>(result.cloned().unwrap_or_default())
                    .map_err(|error| format!("{HISTORY_METHOD}: {error}"))
            }
        };
        self.dirty = true;
        let Some(editor) = self.draft_editor(id) else {
            return;
        };
        let Some(pane) = &mut editor.past else {
            return;
        };
        if code(reply) == Some(BUSY) {
            pane.past.lost();
            pane.again = Some(Instant::now() + AGAIN);
            return;
        }
        pane.redraw();
        let said = match pane.past.answered(answer) {
            Ok(None) => return,
            Ok(Some(text)) => editor.put_back(&text, Instant::now()),
            Err(why) => why,
        };
        self.note(&said);
    }

    /// The host says a file moved: a timeline of it is read again.
    pub(super) fn past_moved(&mut self, session: &SessionId, notice: &AcpDraftChanged) {
        for editor in self.editors() {
            let here = editor.draft.session.as_ref() == Some(session)
                && editor.draft.place.as_ref() == Some(&notice.path);
            if let Some(pane) = editor.past.as_mut().filter(|_| here)
                && pane.disk.replace(notice.disk.clone()).as_ref() != Some(&notice.disk)
            {
                pane.past.moved();
                pane.redraw();
            }
        }
    }

    /// A turn of `session` ended, or a commit in its folder: neither need move a file on disk.
    pub(super) fn past_reread(&mut self, session: &SessionId) {
        for editor in self.editors() {
            if editor.draft.session.as_ref() == Some(session)
                && let Some(pane) = &mut editor.past
            {
                pane.past.moved();
                pane.redraw();
            }
        }
    }

    pub(super) fn past_pick(&mut self, pane: PaneId, row: usize) {
        self.focus_pane(pane);
        if let Some(PaneContent::Editor(tabs)) = self
            .state
            .panes
            .get_mut(&pane)
            .map(|pane| &mut pane.content)
            && let Some(open) = &mut tabs.past
        {
            open.past.pick(row);
            open.picked();
        }
        self.dirty = true;
    }

    /// Whether an open timeline took the key.
    pub(super) fn past_key(&mut self, key: KeyEvent) -> bool {
        let Some(editor) = self.editor_mut() else {
            return false;
        };
        let Some(pane) = &mut editor.past else {
            return false;
        };
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        match key.code {
            KeyCode::Up | KeyCode::Down => {
                let was = pane.past.picked();
                pane.past.step(key.code == KeyCode::Down);
                if pane.past.picked() != was {
                    pane.picked();
                }
            }
            KeyCode::PageUp => pane.top = pane.top.saturating_sub(pane.page),
            KeyCode::PageDown => pane.top = pane.top.saturating_add(pane.page),
            KeyCode::Char('c') => {
                let other = match pane.past.against() {
                    Against::Before => Against::Now,
                    Against::Now => Against::Before,
                };
                pane.past.compare(other);
                pane.picked();
            }
            KeyCode::Enter => pane.past.restore(),
            KeyCode::Char('b') => pane.past.restore_before(),
            KeyCode::Esc => editor.past = None,
            _ => {}
        }
        self.dirty = true;
        true
    }
}
