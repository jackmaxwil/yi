//! Language help over the wire and by the keys: what each file shown asks its server, where the
//! answers go, and what a person asks of the word at the cursor.

use std::time::Instant;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::Value;
use yi_types::acp_method::{AcpLspChanged, AcpLspResult, LspItem};
use yi_types::edits::EDITS_METHOD;
use yi_types::lang::{Ask, Help, OLDER, Sent, rows, word};

use super::editor::Show;
use super::{App, Outbound, RequestKind};
use crate::code::{Asked, What, byte};
use crate::keys::Code;
use crate::layout::PaneId;
use crate::model::{Editor, Mode, PaneContent, SessionId};
use crate::steps::place;

/// The JSON-RPC code of a method the host does not know.
const UNKNOWN: i64 = -32601;

impl Editor {
    /// Its help, told of the text and the cursor before anything is asked of it. Incident: a key
    /// and the Enter after it, read together, put a completion over the key.
    fn code_help(&mut self, now: u64) -> Option<&mut Help> {
        self.draft.session.as_ref()?;
        let path = self.draft.place.clone()?;
        let state = (self.rev, self.text.cursor());
        let (id, shut) = (self.draft.id, self.shut());
        if self.code.told != Some(state) {
            let text = self.words().to_owned();
            let caret = byte(&text, state.1);
            let code = &mut self.code;
            let help = code.help.get_or_insert_with(|| {
                Help::new(&path, &format!("console-{}-{id}", std::process::id()))
            });
            if code.told.is_none() {
                help.look(&text, now);
            }
            help.typed(&text, caret, now);
            (code.told, code.explained) = (Some(state), None);
            code.place();
        }
        let help = self.code.help.as_mut()?;
        help.shut(shut);
        Some(help)
    }

    /// What help has to ask now.
    fn code_due(&mut self, now: u64) -> Option<(SessionId, Vec<Sent>)> {
        let session = self.draft.session.clone()?;
        let again = std::mem::take(&mut self.code.again);
        let help = self.code_help(now)?;
        if again {
            help.again(now);
        }
        (help.due(now) == Some(0)).then(|| (session.clone(), help.next(&session.0, now)))
    }

    /// Puts a text help made in place of what is shown, as one step to undo.
    fn code_put(&mut self, (text, caret): (String, usize), now: Instant) {
        self.show(&text, true);
        let (row, col) = place(self.text.lines(), caret);
        self.jump(row, col);
        self.touched(0, now);
        self.hurry(now);
    }

    /// Makes `item`'s edits here or asks for them first; true when they wait to be looked at.
    fn code_fix(&mut self, item: &LspItem, ms: u64, now: Instant) -> bool {
        let Some(help) = self.code_help(ms) else {
            return false;
        };
        if let Some(put) = help.fix(item, ms) {
            help.look(&put.0, ms);
            self.code_put(put, now);
            return false;
        }
        help.change().is_some()
    }
}

impl App {
    fn code_ms(&self, now: Instant) -> u64 {
        let since = now.saturating_duration_since(self.code_from);
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    }

    /// Sends what the files on screen have to ask. Invariant: an answer is about the text on
    /// screen, so the words the host has yet to hold go first.
    pub(super) fn pump_code(&mut self, outbound: &Outbound, now: Instant) {
        if !self.connected() {
            return;
        }
        let ms = self.code_ms(now);
        let mut asks = Vec::new();
        for pane in self.state.panes.values_mut() {
            let PaneContent::Editor(tabs) = &mut pane.content else {
                continue;
            };
            if let Some((_, sent)) = tabs.code_due(ms) {
                // What is not asked after all says why.
                self.dirty = true;
                if tabs.owed() {
                    tabs.hurry(now);
                }
                asks.extend(sent.into_iter().map(|sent| (tabs.draft.id, sent)));
            }
        }
        if asks.is_empty() {
            return;
        }
        self.send_drafts(outbound, now);
        for (id, (method, params)) in asks {
            let ticket = params.ticket.clone().unwrap_or_default();
            let params = serde_json::to_value(params).unwrap_or_default();
            let kind = RequestKind::Code(id, ticket.clone());
            self.send_request(outbound, kind.clone(), method, params);
            if !self.pending.values().any(|pending| pending.kind == kind) {
                self.code_lost(id, &ticket, now);
            }
        }
    }

    pub(super) fn code_lost(&mut self, id: u64, ticket: &str, now: Instant) {
        let ms = self.code_ms(now);
        let help = self
            .draft_editor(id)
            .and_then(|editor| editor.code.help.as_mut());
        if let Some(help) = help {
            help.refused(ticket, None, false, ms);
        }
    }

    pub(super) fn code_told(&mut self, session: &SessionId, notice: &AcpLspChanged, now: Instant) {
        let ms = self.code_ms(now);
        let editors = self.editors();
        for editor in editors.filter(|editor| editor.draft.session.as_ref() == Some(session)) {
            if let Some(help) = &mut editor.code.help {
                help.told(notice.path.as_deref(), ms);
            }
        }
    }

    pub(super) fn code_answered(&mut self, id: u64, ticket: &str, reply: &Value, now: Instant) {
        let ms = self.code_ms(now);
        let Some(editor) = self.draft_editor(id) else {
            return;
        };
        let Some(help) = editor.code_help(ms) else {
            return;
        };
        let waited = help.waiting();
        let error = reply.pointer("/error/message").and_then(Value::as_str);
        if let Some(why) = error {
            let older = reply.pointer("/error/code").and_then(Value::as_i64) == Some(UNKNOWN);
            let why = if older { OLDER } else { why };
            help.refused(ticket, Some(why.to_owned()), older, ms);
        } else {
            let result = reply.get("result").cloned().unwrap_or_default();
            match serde_json::from_value::<AcpLspResult>(result) {
                Ok(result) => _ = help.answered(ticket, result, ms),
                Err(why) => help.refused(ticket, Some(why.to_string()), false, ms),
            }
        }
        let late = help.late(ms);
        let edits = help.own_edits();
        let put = edits.and_then(|edits| help.with(&edits, help.caret()));
        if let Some(put) = &put {
            help.look(&put.0, ms);
        }
        let answered = waited && !help.waiting();
        let found = help.finding().filter(|_| answered);
        let one = found.and_then(|found| match (&found.ask, found.items.as_slice()) {
            (Ask::Definition, [one]) => Some(one.clone()),
            _ => None,
        });
        let list = found.is_some() && one.is_none();
        let change = answered && help.change().is_some();
        for put in late.into_iter().chain(put) {
            editor.code_put(put, now);
        }
        editor.code.place();
        // Incident: a problem told of while nobody typed had no mark until the next key.
        editor.drawn = None;
        self.dirty = true;
        let here = self
            .editor_mut()
            .is_some_and(|editor| editor.draft.id == id);
        if let Some(one) = one.filter(|_| here) {
            self.code_close(id);
            self.code_go(id, &one);
        } else if (list || change) && here && matches!(self.state.mode, Mode::Normal) {
            let what = if change { What::Change } else { What::Found };
            self.code_box(id, what, String::new());
        }
    }

    fn code_box(&mut self, editor: u64, what: What, words: String) {
        self.state.mode = Mode::Code(Asked {
            editor,
            what,
            words,
            selected: 0,
            seen: false.into(),
        });
        self.dirty = true;
    }

    fn code_close(&mut self, id: u64) {
        let editor = self.draft_editor(id);
        if let Some(help) = editor.and_then(|editor| editor.code.help.as_mut()) {
            help.close();
        }
        self.dirty = true;
    }

    pub(super) fn front_file(&mut self) -> Option<u64> {
        // A tree that a key just opened is not in the drawn frame yet, where `keys_held` looks.
        let tree = self.state.files.as_ref().is_some_and(|files| files.focused);
        let keys = matches!(self.state.mode, Mode::Normal) && !tree && !self.keys_held();
        let editor = self.editor_mut().filter(|_| keys);
        editor.map(|editor| editor.draft.id)
    }

    /// Ends what was asked in a file that the keys left: its answer would take them back there.
    pub(super) fn code_left(&mut self, id: u64) {
        let editor = self.draft_editor(id);
        if let Some(help) = editor.and_then(|editor| editor.code.help.as_mut()) {
            help.let_go();
        }
    }

    /// Takes the person to `item`, the file in front with the keys.
    fn code_go(&mut self, id: u64, item: &LspItem) {
        let Some(at) = item.at else {
            return;
        };
        let Some(editor) = self.draft_editor(id) else {
            return;
        };
        let (session, workdir) = (editor.draft.session.clone(), editor.workdir.clone());
        // One the person has open keeps the path it was opened by.
        let place = Some(&item.path);
        let open = self
            .editors()
            .find(|editor| editor.draft.place.as_ref() == place && editor.draft.session == session);
        let open = open.map(|editor| editor.path.clone());
        let path = open.or_else(|| {
            let folder = self.folder_of(session.as_ref()?)?;
            Some(folder.join(&item.path).to_string_lossy().into_owned())
        });
        let Some(path) = path else {
            return;
        };
        let row = usize::try_from(at.line).unwrap_or(1);
        if let Err(error) = self.show_file(&path, workdir, Some(row), Show::default()) {
            return self.note(&error);
        }
        let col = usize::try_from(at.col).unwrap_or(1).saturating_sub(1);
        if let Some(editor) = self.editor_mut() {
            editor.jump(row.saturating_sub(1), col);
        }
    }

    /// Asks `what` of the word at the cursor of the file in front.
    pub(super) fn code_ask(&mut self, what: Code, now: Instant) {
        let ms = self.code_ms(now);
        self.dirty = true;
        let Some(editor) = self.editor_mut() else {
            return self.note("open a file first: code help is about the file you are in");
        };
        editor.code_help(ms);
        let picked = editor.text.selection_range();
        let changes = matches!(what, Code::Rename | Code::Fixes | Code::Format);
        let why = editor
            .draft
            .why_not()
            .filter(|_| changes)
            .map(str::to_owned);
        if let Some(why) = why {
            return self.note(&format!("this file is read-only here: {why}"));
        }
        let id = editor.draft.id;
        // What a server is started with is asked of one that does not answer too.
        let anyway = what == Code::Restart;
        let shut = editor.shut();
        if let Some(why) = shut.filter(|_| changes || (editor.covered() && !anyway)) {
            return self.note(&why);
        }
        let help = editor.code.help.as_mut();
        let Some(help) = help.filter(|help| help.ready() || anyway) else {
            let help = editor.code.help.as_ref();
            let why = help.and_then(Help::note).map(str::to_owned);
            let none = match editor.draft.older() {
                true => OLDER,
                false => "code help is not ready for this file yet",
            };
            let why = why.unwrap_or_else(|| none.to_owned());
            return self.note(&why);
        };
        let named = word(help.text(), help.caret());
        let (at, caret) = (named.start, help.caret());
        let ask = match what {
            Code::Complete => Ask::Complete(None),
            Code::Explain => Ask::Hover,
            Code::Definition => Ask::Definition,
            Code::References => Ask::References,
            Code::Fixes => Ask::Fixes,
            Code::Outline => Ask::Outline,
            Code::Restart => Ask::Restart,
            Code::Problems => {
                help.ask(Ask::Problems, 0, ms);
                // With none to list, the line under the text says why for as long as it is so.
                if help.finding().is_some() {
                    self.code_box(id, What::Found, String::new());
                }
                return;
            }
            Code::Format => {
                let picked = picked.filter(|(from, to)| from != to);
                let ends =
                    picked.map(|(from, to)| (byte(help.text(), from), byte(help.text(), to)));
                let start = ends.map_or(0, |(from, _)| from);
                return help.ask(Ask::Format(ends.map(|(_, to)| to)), start, ms);
            }
            Code::Rename => {
                let picked = help.renames(at);
                let why = help.note().unwrap_or_default().to_owned();
                return match picked {
                    Some(name) => self.code_box(id, What::Rename(at), name),
                    None => self.note(&why),
                };
            }
            Code::Symbols => {
                help.close();
                return self.code_box(id, What::Symbols, String::new());
            }
        };
        let at = match ask {
            Ask::Complete(_) | Ask::Fixes => caret,
            _ => at,
        };
        editor.code.explained = (what == Code::Explain).then_some(at);
        if let Some(help) = &mut editor.code.help {
            help.ask(ask, at, ms);
        }
    }

    /// Whether Tab is the text's: a list is open under it, and Tab puts a chosen row in.
    pub(super) fn code_takes_tab(&self) -> bool {
        let pane = self.state.focused_pane();
        pane.is_some_and(|pane| match &pane.content {
            PaneContent::Editor(tabs) => tabs.code.offer().is_some(),
            _ => false,
        })
    }

    /// The keys help takes before the text does. Invariant: Enter and Tab are the text's until a
    /// completion was chosen, and a clash's bar comes before both.
    pub(super) fn code_key(&mut self, key: &KeyEvent, now: Instant) -> bool {
        let ms = self.code_ms(now);
        if key.code == KeyCode::Char(' ') && key.modifiers == KeyModifiers::CONTROL {
            self.code_ask(Code::Complete, now);
            return true;
        }
        let Some(editor) = self.editor_mut() else {
            return false;
        };
        if editor.draft.clash().is_some() {
            return false;
        }
        editor.code_help(ms);
        let explained = editor.code.explained.take().is_some();
        let Some(help) = &mut editor.code.help else {
            return false;
        };
        if key.code == KeyCode::Esc {
            return help.close() | explained;
        }
        let Some(offer) = help.offer().filter(|_| key.modifiers.is_empty()) else {
            return false;
        };
        match key.code {
            KeyCode::Down => help.choose(false, ms),
            KeyCode::Up => help.choose(true, ms),
            KeyCode::Enter | KeyCode::Tab if offer.chosen.is_some() => self.code_take(None),
            _ => return false,
        }
        true
    }

    /// Puts the chosen completion in, or the one on `row`.
    pub(crate) fn code_take(&mut self, row: Option<usize>) {
        let now = Instant::now();
        let ms = self.code_ms(now);
        self.dirty = true;
        let Some(editor) = self.editor_mut() else {
            return;
        };
        let Some(help) = editor.code_help(ms) else {
            return;
        };
        if let Some(row) = row {
            help.choose_row(row, ms);
        }
        if let Some(put) = help.accept(ms) {
            editor.code_put(put, now);
        }
    }

    /// A right press puts the cursor under it, so the menu's rows are about that word.
    pub(super) fn code_point(&mut self, pane: PaneId, x: u16, y: u16) {
        if let Some((row, col)) = self.editor_cell(pane, x, y)
            && let Some(tabs) = self.tabs_of(pane)
            && tabs.text.selection_range().is_none()
        {
            tabs.jump(row, col);
        }
    }

    /// The words in the box changed: a symbol is looked for as its name is typed.
    pub(super) fn code_words(&mut self) {
        let ms = self.code_ms(Instant::now());
        self.dirty = true;
        let Mode::Code(asked) = &mut self.state.mode else {
            return;
        };
        asked.selected = 0;
        if asked.what != What::Symbols {
            return;
        }
        let (id, words) = (asked.editor, asked.words.clone());
        let editor = self.draft_editor(id);
        if let Some(help) = editor.and_then(|editor| editor.code.help.as_mut()) {
            help.ask(Ask::Symbols(words), 0, ms);
        }
    }

    /// Sends the change in the box, or with `back` what puts it back.
    fn code_make(&mut self, outbound: &Outbound, id: u64, back: bool) {
        let change = self.draft_editor(id).and_then(|editor| {
            let session = editor.draft.session.clone()?;
            editor.code.help.as_mut()?.make(&session.0, back)
        });
        if let Some(change) = change {
            let params = serde_json::to_value(change).unwrap_or_default();
            self.send_request(outbound, RequestKind::CodeChange(id), EDITS_METHOD, params);
        }
    }

    /// What came of [`App::code_make`], or nothing when the host never answered.
    pub(super) fn code_made(&mut self, id: u64, reply: Option<&Value>) {
        let answer = reply.map(|reply| match reply.get("error") {
            Some(error) => Err(error.clone()),
            None => Ok(reply.get("result").cloned().unwrap_or_default()),
        });
        self.dirty = true;
        let made = self.draft_editor(id).and_then(|editor| {
            let session = editor.draft.session.clone()?;
            Some((session, editor.code.help.as_mut()?.change_done(answer)))
        });
        if let Some((session, undo)) = made {
            self.drafts_mine(&session, &undo);
        }
    }

    /// The keys of a change to several files; false for one it has no use for.
    fn code_change_key(&mut self, outbound: &Outbound, key: &KeyEvent, asked: &Asked) -> bool {
        let id = asked.editor;
        match key.code {
            // Incident: an Enter still held from the list of fixes made the change it had only
            // just opened, since a terminal cannot tell a repeat from a press.
            KeyCode::Enter => {}
            // The box says why.
            KeyCode::Char('y') if !asked.seen.get() => {}
            KeyCode::Char('y') => self.code_make(outbound, id, false),
            KeyCode::Char('u') => self.code_make(outbound, id, true),
            KeyCode::Char(' ') => {
                let editor = self.draft_editor(id);
                if let Some(help) = editor.and_then(|editor| editor.code.help.as_mut()) {
                    help.tick(asked.selected);
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn code_box_key(&mut self, outbound: &Outbound, key: &KeyEvent) {
        self.dirty = true;
        let Mode::Code(asked) = &mut self.state.mode else {
            return;
        };
        let typed = asked.typed();
        if asked.what == What::Change {
            let asked = asked.clone();
            if self.code_change_key(outbound, key, &asked) {
                return;
            }
        }
        let Mode::Code(asked) = &mut self.state.mode else {
            return;
        };
        let plain = (key.modifiers - KeyModifiers::SHIFT).is_empty();
        match key.code {
            KeyCode::Esc => {
                let id = asked.editor;
                self.state.mode = Mode::Normal;
                self.code_close(id);
            }
            KeyCode::Up => asked.selected = asked.selected.saturating_sub(1),
            KeyCode::Down => {
                let (id, next) = (asked.editor, asked.selected.saturating_add(1));
                let help = self.code_help(id);
                let found = help.and_then(Help::finding).map(|found| found.items.len());
                let change = help
                    .and_then(Help::change)
                    .map(|change| rows(change).count());
                let last = change.or(found).unwrap_or(0).saturating_sub(1);
                if let Mode::Code(asked) = &mut self.state.mode {
                    asked.selected = next.min(last);
                }
            }
            KeyCode::Enter => self.code_pick(),
            KeyCode::Backspace if typed => {
                asked.words.pop();
                self.code_words();
            }
            KeyCode::Char('u') if typed && key.modifiers == KeyModifiers::CONTROL => {
                asked.words.clear();
                self.code_words();
            }
            KeyCode::Char(c) if typed && plain => {
                asked.words.push(c);
                self.code_words();
            }
            _ => {}
        }
    }

    /// Enter in the box: renames, goes to the row, or makes its fix.
    fn code_pick(&mut self) {
        let now = Instant::now();
        let ms = self.code_ms(now);
        let Mode::Code(asked) = &self.state.mode else {
            return;
        };
        let asked = asked.clone();
        let id = asked.editor;
        if let What::Rename(at) = asked.what {
            let name = asked.words.trim().to_owned();
            if name.is_empty() {
                return;
            }
            self.state.mode = Mode::Normal;
            let editor = self.draft_editor(id);
            if let Some(help) = editor.and_then(|editor| editor.code_help(ms)) {
                help.ask(Ask::Rename(name), at, ms);
            }
            return;
        }
        let found = self.code_help(id).and_then(Help::finding);
        let item = found.and_then(|found| {
            let item = found.items.get(asked.selected)?.clone();
            Some((found.ask == Ask::Fixes, item))
        });
        let Some((fixes, item)) = item else {
            return;
        };
        self.state.mode = Mode::Normal;
        self.code_close(id);
        if fixes {
            let editor = self.draft_editor(id);
            if editor.is_some_and(|editor| editor.code_fix(&item, ms, now)) {
                self.code_box(id, What::Change, String::new());
            }
        } else {
            self.code_go(id, &item);
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::Event;
    use serde_json::json;
    use yi_types::draft::DraftResult;

    use super::*;
    use crate::editor_view::Tabs;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn editor(app: &mut App) -> Result<&mut Editor, &'static str> {
        app.editor_mut().ok_or("no editor")
    }

    fn press(app: &mut App, code: KeyCode) {
        app.editor_key(KeyEvent::from(code));
    }

    /// An app on `text`, typed into since the host said it may be.
    fn open(text: &str) -> Result<App, Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        let now = Instant::now();
        let mut file = Editor::new("/repo/a.rs", text, "/repo".to_owned());
        file.draft.session = serde_json::from_value(json!("s"))?;
        file.hurry(now);
        file.next_ask(now).ok_or("the text is not asked for")?;
        let read = DraftResult {
            path: "a.rs".to_owned(),
            text: Some(text.to_owned()),
            ..DraftResult::default()
        };
        file.answered(Ok(read), now);
        let pane = app.state.focused_pane_mut().ok_or("no pane")?;
        pane.content = PaneContent::Editor(Box::new(Tabs::new(file)));
        answer(&mut app, "diagnostics", &json!([]))?;
        Ok(app)
    }

    /// Answers what is asked with nothing, and `operation` with `items`.
    fn answer(app: &mut App, operation: &str, items: &Value) -> TestResult {
        let file = editor(app)?;
        let (id, sent) = (file.draft.id, file.code_due(60_000).ok_or("nothing asked")?);
        let mut found = false;
        for (_, one) in sent.1 {
            let mine = one.operation == operation;
            found |= mine;
            let items = if mine { items.clone() } else { json!([]) };
            let said = json!({"result": {"operation": one.operation, "state": "ready",
                "hash": one.over, "items": items}});
            let ticket = one.ticket.unwrap_or_default();
            app.code_answered(id, &ticket, &said, Instant::now());
        }
        Ok(found.then_some(()).ok_or(operation.to_owned())?)
    }

    fn span(line: u32, from: u32, to: u32) -> Value {
        json!({"line": line, "col": from, "endLine": line, "endCol": to})
    }

    /// Dies with a letter lost because the Enter after it was read in the same batch, before help
    /// was told of it.
    #[test]
    fn a_key_read_together_with_the_one_after_it_is_kept() -> TestResult {
        let mut app = open("")?;
        press(&mut app, KeyCode::Char('é'));
        let put = json!([{"path": "a.rs", "at": span(1, 1, 2), "text": "étage",
            "edits": [{"path": "a.rs", "at": span(1, 1, 2), "put": "étage"}]}]);
        answer(&mut app, "completion", &put)?;
        press(&mut app, KeyCode::Down);
        for code in [KeyCode::Char('('), KeyCode::Enter, KeyCode::Char('x')] {
            press(&mut app, code);
        }
        assert_eq!(editor(&mut app)?.text.lines(), ["é(", "x"]);
        Ok(())
    }

    /// Dies with a problem that is not marked beside its line until the next key.
    #[test]
    fn a_problem_that_comes_while_nobody_types_is_marked() -> TestResult {
        let mut app = open("é one\ntwo")?;
        let wrong = |line: u32| json!({"path": "a.rs", "at": span(line, 1, 2), "text": "wröng", "kind": "error"});
        let mut screens = Vec::new();
        for problems in [json!([wrong(1)]), json!([wrong(1), wrong(2)])] {
            let session = serde_json::from_value(json!("s"))?;
            app.code_told(&session, &AcpLspChanged::default(), Instant::now());
            answer(&mut app, "diagnostics", &problems)?;
            let theme = app.theme;
            let screen = ratatui::backend::TestBackend::new(80, 24);
            let mut terminal = ratatui::Terminal::new(screen)?;
            terminal.draw(|frame| {
                let mut view = crate::render::compute_view(&mut app, frame.area(), &theme);
                crate::render::render(&mut app, frame, &mut view, &theme);
            })?;
            screens.push(terminal.backend().to_string());
        }
        let marked: Vec<_> = screens
            .iter()
            .map(|s| (s.contains("!1 é one"), s.contains("!2 two")))
            .collect();
        assert_eq!(marked, [(true, false), (true, true)], "{screens:#?}");
        Ok(())
    }

    /// Dies with a letter lost because the file's new shape came in the same batch as the key.
    #[test]
    fn a_key_read_together_with_an_answer_that_changes_the_file_is_kept() -> TestResult {
        let mut app = open("fn é() {\nx\n}")?;
        app.code_ask(Code::Format, Instant::now());
        let file = editor(&mut app)?;
        let (id, sent) = (file.draft.id, file.code_due(60_000).ok_or("nothing asked")?);
        let mut one = sent.1.into_iter().map(|(_, one)| one);
        let one = one.rfind(|one| one.operation == "format");
        let one = one.ok_or("not asked")?;
        press(&mut app, KeyCode::Char('Q'));
        let said = json!({"result": {"operation": "format", "state": "ready", "hash": one.over,
            "items": [{"path": "a.rs", "text": "", "edits": [
                {"path": "a.rs", "at": span(2, 1, 1), "put": "    "}]}]}});
        let ticket = one.ticket.unwrap_or_default();
        app.code_answered(id, &ticket, &said, Instant::now());
        assert_eq!(editor(&mut app)?.text.lines(), ["Qfn é() {", "x", "}"]);
        let note = editor(&mut app)?.code.help.as_ref().and_then(Help::note);
        assert!(
            note.is_some_and(|note| note.contains("changed")),
            "{note:?}"
        );
        Ok(())
    }

    /// Dies with the name above the one asked about changed, once another app added a line while
    /// the new name was typed in the box.
    #[test]
    fn a_rename_keeps_to_its_word_while_another_app_types() -> TestResult {
        for (theirs, line) in [("// é\none\ntwo", Some(3)), ("one\nother", None)] {
            let mut app = open("one\ntwo")?;
            editor(&mut app)?.jump(1, 0);
            app.code_ask(Code::Rename, Instant::now());
            editor(&mut app)?.show(theirs, false);
            let (outbound, _sent) = Outbound::capture();
            for code in [KeyCode::Char('é'), KeyCode::Enter] {
                app.code_box_key(&outbound, &KeyEvent::from(code));
            }
            let (_, sent) = editor(&mut app)?.code_due(60_000).ok_or("nothing due")?;
            let asks = sent.into_iter().map(|(_, one)| one);
            let asked: Vec<_> = asks.filter(|one| one.operation == "rename").collect();
            assert_eq!(asked.first().and_then(|one| one.line), line, "{asked:?}");
            let help = editor(&mut app)?.code.help.as_ref();
            let note = help.and_then(Help::note).unwrap_or_default();
            assert_eq!(note.contains("changed meanwhile"), line.is_none(), "{note}");
        }
        Ok(())
    }

    /// Dies with a change over several files made by a `y` typed before its list was drawn, or by
    /// the Enter that chose it being held.
    #[test]
    fn a_change_over_files_takes_y_only_once_it_was_on_screen() -> TestResult {
        let mut app = open("é")?;
        app.state.link = crate::model::Link::Connected;
        let there = json!({"path": "a.rs", "text": "Rename é", "files": [
            {"path": "b.rs", "hash": "h", "hits": [{"line": 1, "at": 0, "text": "é",
                "ranges": [{"at": 0, "cut": 1, "put": "e"}]}]}]});
        let id = editor(&mut app)?.draft.id;
        let now = Instant::now();
        assert!(editor(&mut app)?.code_fix(&serde_json::from_value(there)?, 10, now));
        app.code_box(id, What::Change, String::new());
        let (outbound, _sent) = Outbound::capture();
        let (enter, yes) = (KeyCode::Enter.into(), KeyCode::Char('y').into());
        app.code_box_key(&outbound, &enter);
        app.code_box_key(&outbound, &yes);
        assert_eq!(app.pending.len(), 0, "made unseen");
        let theme = app.theme;
        let drawn = |app: &mut App, wide, high| -> Result<String, Box<dyn std::error::Error>> {
            let screen = ratatui::backend::TestBackend::new(wide, high);
            let mut terminal = ratatui::Terminal::new(screen)?;
            terminal.draw(|frame| {
                let mut view = crate::render::compute_view(app, frame.area(), &theme);
                crate::render::render(app, frame, &mut view, &theme);
            })?;
            Ok(terminal.backend().to_string())
        };
        let shows = "b.rs";
        assert!(drawn(&mut app, 80, 24)?.contains(shows));
        // One that was on screen, and is no longer, is not answered.
        for (wide, high) in [(40, 8), (60, 8), (60, 4)] {
            let screen = drawn(&mut app, wide, high)?;
            assert!(!screen.contains(shows), "{screen}");
            assert!(
                screen.contains("too short to ask here: make it taller"),
                "{screen}"
            );
            assert!(!screen.contains("y changes"), "{screen}");
            app.code_box_key(&outbound, &yes);
            assert_eq!(app.pending.len(), 0, "made at {wide}x{high}");
        }
        let screen = drawn(&mut app, 80, 24)?;
        assert!(
            screen.contains(shows) && !screen.contains("too short"),
            "{screen}"
        );
        app.code_box_key(&outbound, &enter);
        assert_eq!(app.pending.len(), 0, "made by a held key");
        app.code_box_key(&outbound, &yes);
        assert_eq!(app.pending.len(), 1);
        Ok(())
    }

    /// Dies with "No problems" said of words no server has read yet, or with the problems asked for
    /// not coming once they are known.
    #[test]
    fn the_problems_of_words_just_typed_open_once_they_are_known() -> TestResult {
        let mut app = open("é")?;
        press(&mut app, KeyCode::Char('x'));
        app.code_ask(Code::Problems, Instant::now());
        assert_eq!(app.state.banner, None);
        let note = editor(&mut app)?.code.help.as_ref().and_then(Help::note);
        assert_eq!(note, Some("Still checking this file."));
        let wrong = json!([{"path": "a.rs", "at": span(1, 1, 2), "text": "no ü",
            "kind": "error"}]);
        answer(&mut app, "diagnostics", &wrong)?;
        assert!(matches!(app.state.mode, Mode::Code(_)), "the list opens");
        Ok(())
    }

    /// Dies with "No problems in this file." left in the bar over a problem that came after it.
    #[test]
    fn no_problems_is_said_under_the_text_alone_and_goes_with_the_next_answer() -> TestResult {
        let mut app = open("é")?;
        press(&mut app, KeyCode::Char('x'));
        app.code_ask(Code::Problems, Instant::now());
        answer(&mut app, "diagnostics", &json!([]))?;
        app.code_ask(Code::Problems, Instant::now());
        let note = |app: &mut App| -> Result<Option<String>, Box<dyn std::error::Error>> {
            let help = editor(app)?.code.help.as_ref();
            Ok(help.and_then(Help::note).map(str::to_owned))
        };
        let none = "No problems in this file.";
        assert_eq!(note(&mut app)?.as_deref(), Some(none));
        press(&mut app, KeyCode::Char('y'));
        // The new letter is told now, and checked a while after.
        editor(&mut app)?.code_due(0);
        let wrong = json!([{"path": "a.rs", "at": span(1, 1, 2), "text": "no ü",
            "kind": "error"}]);
        answer(&mut app, "diagnostics", &wrong)?;
        assert_eq!((note(&mut app)?, app.state.banner), (None, None));
        Ok(())
    }

    /// Dies with a format pressed without a connection made once it is back, or with no word on it.
    #[test]
    fn a_format_pressed_without_a_connection_is_not_made_later() -> TestResult {
        let mut app = open("é")?;
        let (outbound, _sent) = Outbound::capture();
        app.reduce_client(
            &outbound,
            crate::client::ClientEvent::Disconnected {
                reason: "gone".to_owned(),
            },
        );
        app.code_ask(Code::Format, Instant::now());
        let file = editor(&mut app)?;
        let note = file.code.help.as_ref().and_then(Help::note);
        assert_eq!(note, Some("Not connected, so nothing was changed."));
        app.look_drafts();
        let sent = editor(&mut app)?.code_due(60_000).ok_or("nothing due")?;
        let sent: Vec<_> = sent.1.into_iter().map(|(_, one)| one.operation).collect();
        assert_eq!(sent, ["diagnostics"]);
        Ok(())
    }

    /// Dies with an answer that moves the cursor or opens its list over one who left the file and
    /// came back before it, as `key alt-o` and `key alt-u` with a slow server did.
    #[test]
    fn an_answer_to_one_who_left_and_came_back_does_nothing() -> TestResult {
        let alt = |code| KeyEvent::new(code, KeyModifiers::ALT);
        let (tree, all) = (
            KeyCode::Char('e'),
            ratatui::layout::Rect::new(0, 0, 200, 50),
        );
        for (key, operation, away, back) in [
            ('o', "definition", KeyCode::Right, alt(KeyCode::Left)),
            ('u', "references", KeyCode::Right, alt(KeyCode::Left)),
            ('o', "definition", KeyCode::Char('/'), KeyCode::Esc.into()),
            ('u', "references", KeyCode::Char('/'), KeyCode::Esc.into()),
            ('o', "definition", tree, alt(tree)),
        ] {
            let mut app = open("one\nö = one")?;
            app.hits = Some(crate::render::Hits {
                area: all,
                ..crate::render::Hits::default()
            });
            let (outbound, _sent) = Outbound::capture();
            let keys = |app: &mut App, codes: &[KeyCode]| {
                for code in codes {
                    let key = KeyEvent::new(*code, KeyModifiers::ALT);
                    app.handle_event(&outbound, Event::Key(key));
                }
            };
            keys(&mut app, &[KeyCode::Char('v'), KeyCode::Left]);
            editor(&mut app)?.jump(1, 5);
            keys(&mut app, &[KeyCode::Char(key)]);
            let file = editor(&mut app)?;
            let (id, asked) = (file.draft.id, file.code_due(60_000).ok_or("nothing asked")?);
            keys(&mut app, &[away]);
            app.handle_event(&outbound, Event::Key(back));
            let place = json!([{"path": "a.rs", "at": span(1, 1, 4), "text": "one"}]);
            let mut answered = false;
            for (_, one) in asked.1 {
                let mine = one.operation == operation;
                answered |= mine;
                let items = if mine { place.clone() } else { json!([]) };
                let said = json!({"result": {"operation": one.operation, "state": "ready",
                    "hash": one.over, "items": items}});
                let ticket = one.ticket.unwrap_or_default();
                app.code_answered(id, &ticket, &said, Instant::now());
            }
            assert!(answered, "{operation} was not asked");
            assert_eq!(editor(&mut app)?.text.cursor(), (1, 5), "{operation}");
            assert!(matches!(app.state.mode, Mode::Normal), "{operation}");
        }
        Ok(())
    }

    /// Dies with a person on an older host told that help is "not ready", as if it would come.
    #[test]
    fn an_older_host_is_said_to_have_no_language_help() -> TestResult {
        let mut app = open("one")?;
        let mut file = Editor::new("/repo/b.rs", "é", "/repo".to_owned());
        let now = Instant::now();
        file.draft.session = serde_json::from_value(json!("s"))?;
        file.hurry(now);
        file.next_ask(now).ok_or("the text is not asked for")?;
        file.answered(Err("unknown method: _yi/draft".to_owned()), now);
        let pane = app.state.focused_pane_mut().ok_or("no pane")?;
        pane.content = PaneContent::Editor(Box::new(Tabs::new(file)));
        app.code_ask(Code::Explain, now);
        let said = app.state.banner.unwrap_or_default();
        assert!(said.contains("older and has no language help"), "{said}");
        Ok(())
    }

    /// Dies with the margin's marks over each other or over the number, or with the text beside a
    /// breakpoint drawn one column off once it is scrolled sideways.
    #[test]
    fn the_margin_holds_a_problem_a_breakpoint_and_an_unsaved_line_together() -> TestResult {
        for lines in [9_usize, 999, 1_200] {
            let text = vec!["let é = 1;"; lines].join("\n");
            let mut app = open(&text)?;
            let theme = app.theme;
            let file = editor(&mut app)?;
            file.jump(lines - 1, 0);
            press(&mut app, KeyCode::Char('x'));
            editor(&mut app)?.code.again = true;
            let row = u32::try_from(lines)?;
            let wrong =
                json!([{"path": "a.rs", "at": span(row, 2, 5), "text": "no", "kind": "error"}]);
            answer(&mut app, "diagnostics", &wrong)?;
            let file = editor(&mut app)?;
            let area = ratatui::layout::Rect::new(0, 0, 40, 1);
            file.sync_view();
            file.scroll_top = lines - 1;
            let row = |file: &mut Editor| {
                let drawn = crate::editor_view::body(file, area, &theme);
                drawn.first().map(ToString::to_string).unwrap_or_default()
            };
            assert_eq!(row(file), format!("!{lines}▎xlet é = 1;"));
            file.debug.breakpoints = vec![yi_types::debug::Breakpoint {
                line: u64::try_from(lines)?,
                ..Default::default()
            }];
            assert_eq!(row(file), format!("!{lines}●▎xlet é = 1;"));
            file.scroll_left = 5;
            assert_eq!(row(file), format!("!{lines}●▎é = 1;"));
            assert_eq!(file.gutter(), format!("!{lines}●▎").chars().count());
        }
        Ok(())
    }

    /// Dies with a rename asked about words no one sees: the file's timeline covers them, or its
    /// clashes do, and the line under the text does not say which.
    #[test]
    fn what_changes_a_covered_file_is_refused_in_words() -> TestResult {
        let mut app = open("one\ntwo")?;
        editor(&mut app)?.past = Some(Box::new(crate::past_view::PastPane::new("a.rs", None)));
        app.code_ask(Code::Format, Instant::now());
        let said = app.state.banner.take();
        assert_eq!(said.as_deref(), Some(yi_types::lang::UNDER_TIMELINE));
        let sent = editor(&mut app)?.code_due(60_000);
        let sent = sent.into_iter().flat_map(|(_, asks)| asks);
        assert!(!sent.into_iter().any(|(_, ask)| ask.operation == "format"));
        Ok(())
    }
}
