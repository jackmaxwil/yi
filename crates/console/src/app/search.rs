//! The Search panes over the wire: what each asks and when, and what its keys and presses do to
//! the panes and the chat beside it.

use std::path::Path;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{Event as CtEvent, KeyEvent};
use ratatui::layout::Direction;
use serde_json::Value;
use yi_tui::input::handle_terminal_event;
use yi_types::draft::{DRAFT_METHOD, DraftAsk, DraftParams, DraftResult};
use yi_types::edits::{EDITS_METHOD, EditsParams, EditsResult};
use yi_types::search::{BUSY, RESTARTING, SEARCH_ADD, SEARCH_METHOD, refusal};

use super::editor::Show;
use super::{App, Outbound, RequestKind};
use crate::layout::PaneId;
use crate::model::{PaneContent, SessionId};
use crate::search_view::{Ask, SearchPane, Spot};

/// How long a daemon that is swapping workers is left before it is asked again.
const AGAIN: Duration = Duration::from_secs(2);

/// The body of `reply`, or why there is none; no reply is a daemon that did not answer in time.
fn read(reply: Option<&Value>) -> Result<Value, String> {
    let reply = reply.ok_or("Yi did not answer in time.")?;
    match reply.get("error") {
        Some(error) => Err(refusal(error)),
        None => Ok(reply.get("result").cloned().unwrap_or_default()),
    }
}

fn unread(error: serde_json::Error) -> String {
    format!("Yi's answer could not be read: {error}")
}

impl App {
    pub(super) fn searches(&mut self) -> impl Iterator<Item = &mut SearchPane> {
        let open = self.state.panes.values_mut();
        open.filter_map(|pane| match &mut pane.content {
            PaneContent::Search(pane) => Some(pane.as_mut()),
            _ => None,
        })
    }

    fn search_of(&mut self, pane: PaneId) -> Option<&mut SearchPane> {
        match &mut self.state.panes.get_mut(&pane)?.content {
            PaneContent::Search(pane) => Some(pane),
            _ => None,
        }
    }

    fn focused_search(&mut self) -> Option<&mut SearchPane> {
        let pane = self.state.focused_pane_id()?;
        self.search_of(pane)
    }

    pub(super) fn on_search(&self) -> bool {
        (self.state.focused_pane())
            .is_some_and(|pane| matches!(pane.content, PaneContent::Search(_)))
    }

    /// The session the focused pane is about, or the one whose folder holds its file: a review
    /// from here is of it, and a file opened from here is asked about through it.
    pub(super) fn session_here(&self) -> Option<SessionId> {
        match &self.state.focused_pane()?.content {
            PaneContent::SessionDiff { session, .. } | PaneContent::Child { session, .. } => {
                Some(session.clone())
            }
            PaneContent::Search(pane) => Some(pane.session.clone()),
            PaneContent::Tests(pane) => Some(pane.session.clone()),
            PaneContent::Debugger(pane) => Some(pane.session.clone()),
            PaneContent::Editor(tabs) => {
                (tabs.draft.session.clone()).or_else(|| self.draft_session(&tabs.path, &[], None))
            }
            _ => self.state.focused_session(),
        }
    }

    /// The session whose folder a search from the focused pane covers.
    fn searched_session(&self) -> Option<SessionId> {
        let beside = || {
            let panes = self.state.tab()?.layout.pane_ids();
            let mut panes = panes.iter().filter_map(|id| self.state.panes.get(id));
            panes.find_map(|pane| pane.session().cloned())
        };
        self.session_here().or_else(beside)
    }

    /// The tab's search pane takes the keys, one opening beside the focused pane if there is none.
    pub(super) fn open_search(&mut self) {
        let panes = self.state.tab().map(|tab| tab.layout.pane_ids());
        let open = panes
            .into_iter()
            .flatten()
            .find(|id| self.search_of(*id).is_some());
        if let Some(pane) = open {
            self.focus_pane(pane);
            if let Some(search) = self.search_of(pane) {
                search.go(crate::search_view::Stop::Find, Instant::now());
            }
            return self.state.focus_panes();
        }
        let Some(session) = self.searched_session() else {
            return self.note("start a chat in a folder to search it");
        };
        let root = self.folder_of(&session).unwrap_or_default();
        let id = (self.searches().map(|pane| pane.id).max()).map_or(1, |id| id.saturating_add(1));
        let home = self.state.focused_pane_id();
        self.split_share(Direction::Horizontal, 0.5);
        let opened = self.state.focused_pane_id().filter(|id| Some(*id) != home);
        if let Some(pane) = opened.and_then(|id| self.state.panes.get_mut(&id)) {
            let search = SearchPane::new(id, session, root.display().to_string());
            pane.content = PaneContent::Search(Box::new(search));
            self.state.focus_panes();
        }
    }

    pub(super) fn search_paste(&mut self, text: &str) -> bool {
        let Some(search) = self.focused_search() else {
            return false;
        };
        search.paste(text, Instant::now());
        self.dirty = true;
        true
    }

    pub(super) fn found_key(&mut self, outbound: &Outbound, key: KeyEvent) {
        let Some(search) = self.focused_search() else {
            return;
        };
        let asked = search.key(key, Instant::now());
        self.dirty = true;
        match asked {
            Some(Ask::Open) => self.open_found(),
            Some(Ask::AddToChat) => self.add_found(),
            Some(ask @ (Ask::Replace | Ask::Undo)) => self.send_change(outbound, ask),
            None => {}
        }
    }

    pub(super) fn search_press(&mut self, pane: PaneId, spot: Spot) {
        self.focus_pane(pane);
        self.state.focus_panes();
        if let Some(search) = self.search_of(pane) {
            match spot {
                Spot::Stop(stop) => search.go(stop, Instant::now()),
                Spot::Row(row) => search.pick(row),
                Spot::Tick(row) => {
                    search.pick(row);
                    search.toggle(row);
                }
            }
        }
        self.dirty = true;
    }

    pub(super) fn search_wheel(&mut self, pane: PaneId, delta: isize) -> bool {
        let Some(search) = self.search_of(pane) else {
            return false;
        };
        search.walk(delta.unsigned_abs(), delta > 0);
        self.dirty = true;
        true
    }

    fn send_change(&mut self, outbound: &Outbound, ask: Ask) {
        if !self.connected() {
            return self.note("not connected, so nothing was changed");
        }
        let Some(search) = self.focused_search() else {
            return;
        };
        let (id, session) = (search.id, search.session.0.clone());
        let change: Option<EditsParams> = match ask {
            Ask::Undo => search.finder.undo(&session),
            _ => search.finder.replace(&session),
        };
        if let Some(change) = change {
            let params = serde_json::to_value(change).unwrap_or_default();
            self.send_request(outbound, RequestKind::Edits(id), EDITS_METHOD, params);
        }
    }

    fn open_found(&mut self) {
        if let Some(why) = self.files_off() {
            return self.note(&why);
        }
        let Some(search) = self.focused_search() else {
            return;
        };
        let Some((file, hit)) = search.picked() else {
            return;
        };
        let (path, line) = (Path::new(&search.root).join(&file.path), hit.line);
        let root = search.root.clone();
        if let Err(why) = self.show_file(
            &path.display().to_string(),
            root,
            Some(line),
            Show::default(),
        ) {
            self.note(&why);
        }
    }

    /// Writes the chosen lines into the session's chat, each as the address and text a prompt
    /// carries for lines attached in the other apps.
    fn add_found(&mut self) {
        let Some(search) = self.focused_search() else {
            return;
        };
        let session = search.session.clone();
        let chosen = search.finder.picked().count();
        let lines: Vec<String> = (search.finder.picked().take(SEARCH_ADD))
            .map(|(file, hit)| format!("{}#L{} {}\n", file.path, hit.line, hit.text))
            .collect();
        let count = lines.len();
        if count == 0 {
            return self.note("no line is chosen");
        }
        let said = match chosen > count {
            true => format!(
                "added the first {count} of {chosen} chosen lines (SEARCH_ADD {SEARCH_ADD}); drop some to add the others"
            ),
            false => format!("added {count} to the chat"),
        };
        let Some(chat) = self.state.chats_mut(&session).into_iter().next() else {
            return self.note("open the chat of this folder to add lines to it");
        };
        let gap = match chat.app.composer_text() {
            text if text.is_empty() || text.ends_with(char::is_whitespace) => "",
            _ => "\n",
        };
        let words = CtEvent::Paste([gap, &lines.concat()].concat());
        handle_terminal_event(&mut chat.app, &chat.commands.0, words);
        self.flash = Some((said, self.clock.now()));
        self.dirty = true;
    }

    /// Sends what each pane is due: its next page, and the file of the line it has picked.
    pub(super) fn pump_searches(&mut self, outbound: &Outbound, now: Instant) {
        if !self.connected() {
            return;
        }
        let mut due = Vec::new();
        for pane in self.searches() {
            let session = pane.session.0.clone();
            if pane.rested(now)
                && let Some((ask, params)) = pane.finder.ask(&session)
            {
                let params = serde_json::to_value(params).unwrap_or_default();
                due.push((RequestKind::Search(pane.id, ask), SEARCH_METHOD, params));
            }
            if let Some(path) = pane.look() {
                let kind = RequestKind::SearchFile(pane.id, path.clone());
                let ask = DraftAsk::Peek;
                let params = DraftParams {
                    session_id: session,
                    path,
                    ask,
                };
                let params = serde_json::to_value(params).unwrap_or_default();
                due.push((kind, DRAFT_METHOD, params));
            }
        }
        for (kind, method, params) in due {
            self.send_request(outbound, kind, method, params);
        }
    }

    /// Reads an answer to one of a pane's asks, `None` when none came; false for any other kind.
    pub(super) fn search_answered(&mut self, kind: &RequestKind, reply: Option<&Value>) -> bool {
        let (RequestKind::Search(id, _) | RequestKind::Edits(id) | RequestKind::SearchFile(id, _)) =
            kind
        else {
            return false;
        };
        self.dirty = true;
        let Some(pane) = self.searches().find(|pane| pane.id == *id) else {
            return true;
        };
        let busy = reply.and_then(|reply| reply.pointer("/error/code")?.as_i64()) == Some(BUSY);
        let body = read(reply);
        match kind {
            RequestKind::Search(..) if busy => {
                pane.finder.unanswered();
                pane.rest(Instant::now() + AGAIN);
            }
            RequestKind::Edits(_) if busy => pane.finder.changed(Err(RESTARTING.to_owned())),
            RequestKind::Search(_, ask) => {
                let page = body.and_then(|body| serde_json::from_value(body).map_err(unread));
                pane.finder.answered(*ask, page);
            }
            RequestKind::Edits(_) => {
                let made: Result<EditsResult, String> =
                    body.and_then(|body| serde_json::from_value(body).map_err(unread));
                let undo = made.as_ref().map(|made| made.undo.clone()).ok();
                pane.finder.changed(made);
                let session = pane.session.clone();
                self.drafts_mine(&session, &undo.unwrap_or_default());
            }
            RequestKind::SearchFile(_, path) => {
                let open = body.map(serde_json::from_value::<DraftResult>);
                if let Ok(Ok(open)) = open {
                    let text = open.text.unwrap_or_default();
                    pane.seen(path, &open.hash, &text);
                }
            }
            _ => {}
        }
        true
    }
}
