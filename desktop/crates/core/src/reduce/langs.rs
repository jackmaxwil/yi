//! Language help in the files on screen: Yi's own [`Help`] for each, which says what to ask the
//! server, and the rows its answers make in the [`LSP`] table, which the panes read.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
pub use yi_types::acp_method::LspItem as Item;
use yi_types::acp_method::{
    AcpLspChanged, AcpLspParams, AcpLspResult, LSP_METHOD, LspItem, LspSpan,
};
use yi_types::edits::EDITS_METHOD;
use yi_types::lang::UNDER_TIMELINE;
pub use yi_types::lang::{Ask, Found, Help, LEAVES_OUT, MAY_IT_RUN, OLDER, Offer, rows, word};

use crate::address::thing::lines;
use crate::command::table::{Run, Target};
use crate::command::tools::lsp;
use crate::feed::{FeedEvent, FeedStatus, LSP};
use crate::ids::{CommandId, Millis, RowId, ThreadId};
use crate::model::Model;
use crate::reduce::drafts::{DraftAct, DraftId, DraftMsg};
use crate::reduce::state::{Asked, Link, Wire};
use crate::row::{Dot, Row, Rows, Tone, Value as Cell};
use crate::wire::frame::Refusal;
use crate::wire::request::Request;

/// Files whose help is kept; past it the ones looked at longest ago go.
const KEPT: usize = 16;
/// JSON-RPC's "method not found", from a server that predates language help.
const UNKNOWN: i64 = -32601;
/// How a question about the folder is told from one about a file.
const FOLDER: &str = "servers";

/// What a person does with the help on a file.
#[derive(Debug, Clone, PartialEq)]
pub enum LangAct {
    /// The file shows with this text.
    Look(String),
    /// The editor's text and caret are now these.
    Typed(String, usize),
    /// Asks by hand about a byte of the text.
    Ask(Ask, usize),
    /// A new name is typed for the one at this byte.
    Renames(usize),
    /// Chooses the next completion, or the one before.
    Choose { back: bool },
    /// Takes the completion on a row, or the chosen one: [`Wire::lang_put`] is the text then.
    Take(Option<usize>),
    /// Takes the fix on a row of the ones found.
    Pick(usize),
    /// Keeps or leaves out a row of the change to several files: a line, or a whole file.
    Tick(usize),
    /// Makes that change, or puts back what was made.
    Make { back: bool },
    /// Closes what is open at the caret, and what was found.
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LangMsg {
    /// The files that show are this thread's, under this folder.
    Root(ThreadId, String),
    Act(DraftId, LangAct),
    /// The time is now this: what is due is sent. A window's poll sends it, as
    /// [`Wire::langs_due`] asks.
    Now(Millis),
}

#[derive(Debug, Clone, PartialEq)]
struct File {
    help: Help,
    /// A text of help's own making, and its caret, until the editor takes it.
    put: Option<(String, usize)>,
    /// Asked from a pane that reads rows: what is found becomes those of this place.
    row: Option<(CommandId, u32, u32)>,
    /// The fixes found, by the line they were asked for.
    fixes: BTreeMap<u32, Vec<LspItem>>,
    looked: u64,
}

/// Every file with language help, and the folder the shown ones are under.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Langs {
    /// Tells this app's questions from another's on the same thread, so it stops only its own.
    pub app: String,
    /// When a window last polled: what a person does in a file happens about then.
    pub now: Millis,
    files: BTreeMap<DraftId, File>,
    root: Option<(ThreadId, String)>,
    /// The file each question out is about, by its ticket.
    asked: BTreeMap<String, DraftId>,
    /// Files whose rows are behind.
    stale: BTreeSet<DraftId>,
    servers: Vec<LspItem>,
    /// The list of servers is behind.
    moved: bool,
    /// The folder's servers are asked for with the next send.
    list: bool,
    looks: u64,
}

impl Langs {
    pub fn get(&self, id: &DraftId) -> Option<&Help> {
        self.files.get(id).map(|file| &file.help)
    }

    /// Whether a server helps with the file an address names.
    pub fn helps(&self, path: &str) -> bool {
        let help = self.id_of(path).and_then(|id| self.get(&id));
        help.is_some_and(Help::ready)
    }

    /// What a question by hand found, once.
    pub fn found(&mut self, id: &DraftId) -> Option<Found> {
        self.files.get_mut(id)?.help.found()
    }

    /// The thread and folder the files on screen are under.
    pub fn root(&self) -> Option<(&ThreadId, &str)> {
        let (thread, folder) = self.root.as_ref()?;
        Some((thread, folder))
    }

    /// The path the server names a file by: from the shown folder, whole when it is elsewhere.
    fn named(&self, id: &DraftId) -> String {
        let root = self
            .root
            .as_ref()
            .filter(|(thread, _)| *thread == id.thread);
        let rest = root.and_then(|(_, root)| id.path.strip_prefix(root.as_str()));
        let rest = rest.and_then(|rest| rest.strip_prefix('/'));
        rest.unwrap_or(&id.path).to_owned()
    }

    /// The file of the shown folder a row or an address names.
    pub fn id_of(&self, path: &str) -> Option<DraftId> {
        let (thread, root) = self.root.as_ref()?;
        let path = match path.starts_with('/') {
            true => path.to_owned(),
            false => format!("{root}/{path}"),
        };
        let thread = thread.clone();
        Some(DraftId { thread, path })
    }

    fn open(&mut self, id: &DraftId) -> &mut File {
        self.looks = self.looks.saturating_add(1);
        while self.files.len() >= KEPT && !self.files.contains_key(id) {
            let oldest = self.files.iter().min_by_key(|(_, file)| file.looked);
            let Some(oldest) = oldest.map(|(id, _)| id.clone()) else {
                break;
            };
            self.files.remove(&oldest);
            self.stale.insert(oldest);
        }
        let (path, who) = (self.named(id), format!("{}.{}", self.app, self.looks));
        let fresh = || File {
            help: Help::new(&path, &who),
            put: None,
            row: None,
            fixes: BTreeMap::new(),
            looked: 0,
        };
        let file = self.files.entry(id.clone()).or_insert_with(fresh);
        file.looked = self.looks;
        self.stale.insert(id.clone());
        file
    }
}

impl Wire {
    /// The text help made of the file and the caret in it, for the editor to take once: none when
    /// the draft was typed into since, by another app too, which it would take back.
    pub fn lang_put(&mut self, id: &DraftId) -> Option<(String, usize)> {
        let stands = self.lang_puts(id);
        let put = self.langs.files.get_mut(id)?.put.take();
        put.filter(|_| stands)
    }

    /// Whether [`Wire::lang_put`] has one.
    pub fn lang_puts(&self, id: &DraftId) -> bool {
        let put = self.langs.files.get(id).and_then(|file| file.put.as_ref());
        let draft = self.drafts.get(id);
        put.zip(draft)
            .is_some_and(|((text, _), draft)| *text == draft.text)
    }

    /// Why language help changes nothing in the file `id` now: its clashes, or a timeline over it.
    pub fn lang_shut(&self, id: &DraftId) -> Option<String> {
        let over = self.pasts.get(id).map(|_| UNDER_TIMELINE.to_owned());
        over.or_else(|| self.drafts.get(id)?.shut())
    }

    pub(crate) fn lang(&mut self, msg: LangMsg, out: &mut Vec<Request>) {
        let (id, act) = match msg {
            LangMsg::Act(id, act) => (id, act),
            LangMsg::Now(now) => {
                self.langs.now = now;
                return self.send_langs(now, out);
            }
            LangMsg::Root(thread, folder) => {
                let root = Some((thread, folder));
                if self.langs.root != root {
                    let gone = std::mem::take(&mut self.langs.files);
                    self.langs.stale.extend(gone.into_keys());
                    (self.langs.root, self.langs.list) = (root, true);
                    self.langs.servers.clear();
                    self.langs.moved = true;
                }
                return;
            }
        };
        let (now, shut) = (self.langs.now.max(self.seen).0, self.lang_shut(&id));
        if !matches!(act, LangAct::Look(_) | LangAct::Typed(..)) {
            self.lang_fresh(&id, now);
        }
        let file = self.langs.open(&id);
        file.help.shut(shut);
        if !matches!(self.link, Link::Up { .. }) {
            file.help.dropped();
        }
        if let LangAct::Look(text) | LangAct::Typed(text, _) = &act
            && file.help.text() != text
        {
            file.fixes.clear();
        }
        let help = &mut file.help;
        match act {
            LangAct::Look(text) => {
                help.look(&text, now);
                help.ask(Ask::Hints, 0, now);
            }
            LangAct::Typed(text, caret) => help.typed(&text, caret, now),
            LangAct::Ask(ask, at) => {
                file.row = None;
                help.apart(false);
                help.ask(ask, at, now);
            }
            LangAct::Renames(at) => _ = help.renames(at),
            LangAct::Choose { back } => help.choose(back, now),
            LangAct::Take(row) => {
                if let Some(row) = row {
                    help.choose_row(row, now);
                }
                if let Some(made) = help.accept(now) {
                    self.lang_edit(&id, made);
                }
            }
            LangAct::Pick(row) => {
                let found = help.found();
                let item = found.and_then(|found| found.items.into_iter().nth(row));
                if let Some(item) = item {
                    self.lang_item(&id, &item, now);
                }
            }
            LangAct::Tick(row) => help.tick(row),
            LangAct::Make { back } => {
                let change = help
                    .make(id.thread.as_str(), back)
                    .map(serde_json::to_value);
                if let Some(Ok(params)) = change {
                    // Words not sent yet make the host refuse it rather than lose them.
                    self.hurry(&id);
                    self.send_drafts(Millis(now), out);
                    let sent = self.call(EDITS_METHOD, params, Millis(now), out);
                    if let Some(sent) = self.pending.get_mut(&sent) {
                        sent.asked = Asked::Change(id);
                    }
                }
            }
            LangAct::Close => _ = help.close(),
        }
    }

    /// Carries out a command a pane aims at a place, a fix or a server.
    pub(crate) fn lang_run(&mut self, run: &Run, at: Millis, out: &mut Vec<Request>) {
        let Target::Thing(aim) = &run.target else {
            if run.command == lsp::RESTART {
                self.lang_folder("restart", None, at, out);
            }
            return;
        };
        if run.command == lsp::RESTART {
            let named = aim.id().strip_prefix("server:");
            return self.lang_folder("restart", named, at, out);
        }
        if run.command == lsp::APPLY_FIX {
            return self.lang_fix(aim.id(), at, out);
        }
        let ask = match run.command {
            lsp::HOVER => Ask::Point,
            lsp::DEFINITION => Ask::Definition,
            lsp::REFERENCES => Ask::References,
            lsp::FIXES => Ask::Fixes,
            _ => return,
        };
        let Some(id) = self.langs.id_of(aim.id()) else {
            return;
        };
        let part = aim.part_text().unwrap_or_default();
        let (line, _) = lines(part).unwrap_or((1, 1));
        let place = part.split([' ', '-']).next();
        let col = place.and_then(|place| place.split_once(":C")?.1.parse().ok());
        let col = col.unwrap_or(1);
        self.lang_fresh(&id, at.0);
        // A file no pane showed has no text to place the question in.
        let Some(file) = self.langs.files.get_mut(&id) else {
            return;
        };
        // Resting on a name on the way to an answer waited for must not lose it.
        match ask {
            Ask::Point => {}
            Ask::Fixes if file.help.waiting() => return,
            _ => {
                file.row = Some((run.command, line, col));
                file.help.apart(true);
            }
        }
        let byte = file.help.byte(line, col);
        file.help.ask(ask, byte, at.0);
        self.send_langs(at, out);
    }

    /// Tells help the words the draft `id` has now. Incident: a pane tells it of those it shows, a
    /// frame late and none off screen, and a format went over what another app had typed.
    fn lang_fresh(&mut self, id: &DraftId, now: u64) {
        let draft = self.drafts.get(id).filter(|draft| draft.ready());
        if let Some((file, draft)) = self.langs.files.get_mut(id).zip(draft)
            && draft.text != file.help.text()
        {
            file.help.look(&draft.text, now);
            file.fixes.clear();
        }
    }

    /// Makes the fix the row `id` names.
    fn lang_fix(&mut self, id: &str, at: Millis, out: &mut Vec<Request>) {
        let mut parts = id.strip_prefix("fix:").unwrap_or(id).rsplitn(3, ':');
        let mut number = || parts.next()?.parse::<u32>().ok();
        let (nth, line) = (number().unwrap_or_default(), number().unwrap_or_default());
        let Some(id) = parts.next().and_then(|path| self.langs.id_of(path)) else {
            return;
        };
        self.lang_fresh(&id, at.0);
        let Some(file) = self.langs.files.get_mut(&id) else {
            return;
        };
        file.row = None;
        let nth = usize::try_from(nth).unwrap_or(usize::MAX);
        let Some(item) = file.fixes.get(&line).and_then(|all| all.get(nth)).cloned() else {
            return;
        };
        self.lang_item(&id, &item, at.0);
        self.send_langs(at, out);
    }

    /// Makes the fix `item`, asks for its edits first, or shows the files it reaches.
    fn lang_item(&mut self, id: &DraftId, item: &LspItem, now: u64) {
        let shut = self.lang_shut(id);
        let Some(file) = self.langs.files.get_mut(id) else {
            return;
        };
        file.help.shut(shut);
        if let Some(put) = file.help.fix(item, now) {
            self.lang_edit(id, put);
        }
    }

    /// What came of the change to several files that the file `id` asked for.
    pub(crate) fn lang_made(
        &mut self,
        id: &DraftId,
        answer: Result<Value, &Refusal>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let answer = match answer {
            Ok(result) => Some(Ok(result)),
            Err(Refusal::Server { code, message }) => {
                Some(Err(serde_json::json!({"code": code, "message": message})))
            }
            Err(_) => None,
        };
        if let Some(file) = self.langs.files.get_mut(id) {
            let undo = file.help.change_done(answer);
            self.drafts.mine(&id.thread, &undo);
            self.send_drafts(at, out);
        }
    }

    /// Takes a text help made of the file `id` into its draft, where it is undone as typing is.
    fn lang_edit(&mut self, id: &DraftId, (text, caret): (String, usize)) {
        let Some(file) = self.langs.files.get_mut(id) else {
            return;
        };
        // A completion is in help's own text already.
        if file.help.text() != text {
            file.help.look(&text, self.langs.now.max(self.seen).0);
        }
        file.fixes.clear();
        file.put = Some((text.clone(), caret));
        self.langs.stale.insert(id.clone());
        self.draft(
            DraftMsg::Act(id.clone(), DraftAct::Type(text)),
            &mut Vec::new(),
        );
        self.drafts.owned(id);
    }

    /// A question about the shown folder's servers.
    fn lang_folder(&mut self, does: &str, of: Option<&str>, at: Millis, out: &mut Vec<Request>) {
        if !matches!(self.link, Link::Up { .. }) {
            for file in self.langs.files.values_mut() {
                file.help.dropped();
                file.help.ask(Ask::Restart, 0, at.0);
            }
            return;
        }
        let Some((thread, _)) = &self.langs.root else {
            return;
        };
        let params = AcpLspParams {
            session_id: thread.as_str().to_owned(),
            operation: does.to_owned(),
            query: of.map(str::to_owned),
            ticket: Some(FOLDER.to_owned()),
            ..AcpLspParams::default()
        };
        if let Ok(params) = serde_json::to_value(params) {
            self.call(LSP_METHOD, params, at, out);
        }
    }

    /// How long until [`LangMsg::Now`] would send something: zero when it is due, none when
    /// nothing is or the server is not there.
    pub fn langs_due(&self, now: Millis) -> Option<Millis> {
        if !matches!(self.link, Link::Up { .. }) {
            return None;
        }
        let list = self.langs.list.then_some(0);
        let due = self.langs.files.values();
        let due = due.filter_map(|file| file.help.due(now.0));
        due.chain(list).min().map(Millis)
    }

    pub(crate) fn send_langs(&mut self, now: Millis, out: &mut Vec<Request>) {
        if !matches!(self.link, Link::Up { .. }) {
            return;
        }
        if std::mem::take(&mut self.langs.list) {
            self.lang_folder(FOLDER, None, now, out);
        }
        let mut sent = Vec::new();
        let files = self.langs.files.keys();
        let shut: Vec<_> = files.map(|id| self.lang_shut(id)).collect();
        for ((id, file), shut) in self.langs.files.iter_mut().zip(shut) {
            // What was refused for a cover is no longer said once the cover is gone.
            file.help.shut(shut);
            if file.help.due(now.0) != Some(0) {
                continue;
            }
            for (method, params) in file.help.next(id.thread.as_str(), now.0) {
                let ticket = params.ticket.clone().unwrap_or_default();
                sent.push((id.clone(), ticket, method, params));
            }
        }
        // Invariant: an answer is about the text on screen, so the words not yet sent go first.
        for (id, ..) in &sent {
            self.hurry(id);
        }
        if !sent.is_empty() {
            self.send_drafts(now, out);
        }
        for (id, ticket, method, params) in sent {
            match method {
                LSP_METHOD => _ = self.langs.asked.insert(ticket, id),
                _ => _ = self.langs.asked.remove(&ticket),
            }
            if let Ok(params) = serde_json::to_value(params) {
                self.call(method, params, now, out);
            }
        }
    }

    pub(crate) fn lang_said(
        &mut self,
        ticket: &str,
        answer: Result<Value, &Refusal>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        if ticket == FOLDER {
            let read = answer.ok().and_then(|it| serde_json::from_value(it).ok());
            if let Some(AcpLspResult {
                items, operation, ..
            }) = read
            {
                self.langs.list |= operation != FOLDER;
                self.langs.servers = items;
                self.langs.moved = true;
            }
            return self.send_langs(at, out);
        }
        let Some(id) = self.langs.asked.remove(ticket) else {
            return;
        };
        self.lang_fresh(&id, at.0);
        let shut = self.lang_shut(&id);
        let Some(file) = self.langs.files.get_mut(&id) else {
            return;
        };
        file.help.shut(shut);
        let help = &mut file.help;
        let stood = |help: &Help| (help.server().map(str::to_owned), help.ready());
        let before = stood(help);
        match answer.map(serde_json::from_value::<AcpLspResult>) {
            Ok(Ok(result)) => _ = help.answered(ticket, result, at.0),
            Ok(Err(why)) => help.refused(ticket, Some(why.to_string()), false, at.0),
            Err(Refusal::Server { code: UNKNOWN, .. }) => {
                help.refused(ticket, Some(OLDER.to_owned()), true, at.0);
            }
            Err(Refusal::Server { message, .. }) => {
                help.refused(ticket, Some(message.clone()), false, at.0);
            }
            Err(_) => help.refused(ticket, None, false, at.0),
        }
        self.langs.list |= before != stood(help);
        if let Some(put) = help.late(at.0) {
            self.lang_edit(&id, put);
        }
        // A fix that was picked and a formatted file are made at once: undo takes them back.
        let put = self.langs.files.get_mut(&id).and_then(|file| {
            let edits = file.help.own_edits()?;
            file.help.with(&edits, file.help.caret())
        });
        if let Some(put) = put {
            self.lang_edit(&id, put);
        }
        self.langs.stale.insert(id);
        self.send_langs(at, out);
    }

    /// The host's word that a server has something new to say.
    pub(crate) fn lang_told(
        &mut self,
        thread: &ThreadId,
        notice: &AcpLspChanged,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        self.langs.list |= notice.path.is_none();
        for (id, file) in &mut self.langs.files {
            if id.thread == *thread {
                file.help.told(notice.path.as_deref(), at.0);
            }
        }
        self.send_langs(at, out);
    }

    /// The connection is gone, and with it what a person waited for.
    pub(crate) fn drop_langs(&mut self) {
        for (id, file) in &mut self.langs.files {
            file.help.dropped();
            self.langs.stale.insert(id.clone());
        }
    }

    /// A connection or a worker started over.
    pub(crate) fn look_langs(
        &mut self,
        thread: Option<&ThreadId>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        for (id, file) in &mut self.langs.files {
            if thread.is_none_or(|thread| *thread == id.thread) {
                file.help.again(at.0);
            }
        }
        self.langs.list = true;
        self.send_langs(at, out);
    }
}

/// The rows of every file whose help moved, in the [`LSP`] table.
pub(crate) fn project(model: &mut Model) {
    let langs = &mut model.wire.langs;
    let stale = std::mem::take(&mut langs.stale);
    if stale.is_empty() && !std::mem::take(&mut langs.moved) {
        return;
    }
    let mut rows = Vec::new();
    let mut gone: Vec<String> = Vec::new();
    for id in &stale {
        let path = langs.named(id);
        gone.extend(["problem", "hint", "hover", "fix"].map(|kind| format!("{kind}:{path}:")));
        let Some(file) = langs.files.get_mut(id) else {
            continue;
        };
        // What the file itself asked for stays for its editor.
        if let Some((asked, line, col)) = file.row.filter(|_| !file.help.waiting()) {
            file.row = None;
            let found = file.help.found();
            let items = found.as_ref().map_or(&[][..], |found| &found.items);
            match asked {
                lsp::DEFINITION => gone.push(format!("def:{path}:")),
                lsp::REFERENCES => {
                    gone.push("ref:".to_owned());
                    let cut = found.as_ref().and_then(|found| found.total).map(|all| {
                        let kept = items.len();
                        format!("[…] {kept} of {all} references shown (limit {kept})")
                    });
                    let note = file.help.note().filter(|_| items.is_empty());
                    let said = cut.or_else(|| note.map(str::to_owned));
                    rows.extend(said.map(|said| {
                        Row::new(format!("ref:{path}:{line}:{col}:said")).text("said", said)
                    }));
                }
                _ => _ = file.fixes.insert(line, items.to_vec()),
            }
            rows.extend(answered(asked, items, &path, (line, col)));
        }
        rows.extend(standing(&file.help, &path));
        let fixes = file
            .fixes
            .iter()
            .flat_map(|(line, all)| all.iter().enumerate().map(move |it| (line, it)));
        rows.extend(fixes.map(|(line, (nth, item))| {
            Row::new(format!("fix:{path}:{line}:{nth}")).text("title", item.text.clone())
        }));
    }
    let folder = langs.root.as_ref().map(|(_, root)| root.clone());
    let folder = folder.unwrap_or_default();
    let project = folder.rsplit('/').next().unwrap_or_default().to_owned();
    gone.push("server:".to_owned());
    rows.extend(langs.servers.iter().map(|item| server(item, &project)));
    // A server that is not there has no process to list; the file that wants it says why.
    let lost = langs.files.values().filter(|file| !file.help.ready());
    let lost: Vec<_> = lost
        .filter_map(|file| file.help.note().map(str::to_owned))
        .collect();
    let table = model.tables.get(LSP);
    let old = table
        .into_iter()
        .flat_map(|table| (0..table.len()).filter_map(|at| table.get(at)));
    let kept: BTreeSet<&RowId> = rows.iter().map(|row| &row.id).collect();
    let old = old.filter(|row| {
        gone.iter()
            .any(|gone| row.id.as_str().starts_with(gone.as_str()))
    });
    let old: Vec<RowId> = old
        .map(|row| row.id.clone())
        .filter(|id| !kept.contains(id))
        .collect();
    for id in old {
        model.tables.apply(LSP, FeedEvent::Remove(id));
    }
    let none = rows.is_empty();
    for row in rows {
        model.tables.apply(LSP, FeedEvent::Upsert(row));
    }
    let status = match lost.first() {
        Some(why) if none => FeedStatus::Error(why.clone()),
        _ => FeedStatus::Live,
    };
    model.tables.apply(LSP, FeedEvent::Status(status));
}

/// The colour a problem of this severity has.
pub fn tone(severity: Option<&str>) -> Tone {
    match severity {
        Some("warning") => Tone::Warn,
        Some("info" | "hint") => Tone::Dim,
        _ => Tone::Bad,
    }
}

fn at_cells(row: Row, path: &str, at: LspSpan) -> Row {
    // One line is marked: a longer one to the end of its first.
    let end = match at.line == at.end_line {
        true => at.end_col,
        false => u32::MAX,
    };
    row.text("path", path)
        .text("line", at.line.to_string())
        .text("col", at.col.to_string())
        .text("end_col", end.to_string())
}

/// What stands on a file: its problems, its hints and the card under the pointer.
fn standing(help: &Help, path: &str) -> Vec<Row> {
    let mut on_line: BTreeMap<u32, usize> = BTreeMap::new();
    let mut rows = Vec::new();
    for (at, item) in help.problems() {
        let ((line, col), (end_line, end_col)) = (help.place(at.start), help.place(at.end));
        let nth = on_line.entry(line).or_default();
        let id = format!("problem:{path}:{line}:{nth}");
        *nth = nth.saturating_add(1);
        let tone = tone(item.kind.as_deref());
        let words = match item.kind.as_deref() {
            Some("warning") => "Warn",
            Some("info") => "Info",
            Some("hint") => "Hint",
            _ => "Error",
        };
        let actions = ["Quick fix", "Ask agent", "Attach", "Ignore here"];
        let span = LspSpan {
            line,
            col,
            end_line,
            end_col,
        };
        let row = Row::new(id)
            .cell("severity", Cell::Badge(words.to_owned(), tone))
            .text("message", item.text.clone())
            .text("where", format!("{path}:{line}"))
            .text(
                "from",
                item.detail.as_deref().or(help.server()).unwrap_or_default(),
            )
            .cell("actions", Cell::Tags(actions.map(str::to_owned).to_vec()));
        rows.push(at_cells(row, path, span));
    }
    rows.extend(help.hints().iter().map(|(at, words)| {
        let (line, col) = help.place(*at);
        Row::new(format!("hint:{path}:{line}:{col}")).text("text", words.clone())
    }));
    rows.extend(help.card().map(|(at, said)| {
        let (line, col) = help.place(at);
        Row::new(format!("hover:{path}:{line}:{col}")).text("text", said)
    }));
    rows
}

/// What a question from a pane found, as the rows the pane waits for.
fn answered(asked: CommandId, items: &[LspItem], path: &str, (line, col): (u32, u32)) -> Vec<Row> {
    let items = items.iter().enumerate();
    let row = |(nth, item): (usize, &LspItem)| match asked {
        lsp::DEFINITION => {
            let row = Row::new(format!("def:{path}:{line}:{col}"));
            (nth == 0).then_some(at_cells(row, &item.path, item.at?))
        }
        lsp::REFERENCES => {
            let row = Row::new(format!("ref:{path}:{line}:{col}:{nth}"));
            let row = at_cells(row, &item.path, item.at?);
            Some(row.text("text", item.text.clone()).text("kind", "read"))
        }
        _ => None,
    };
    items.filter_map(row).collect()
}

/// A server as the list shows it.
fn server(item: &LspItem, project: &str) -> Row {
    let (dot, actions): (Dot, &[&str]) = match item.kind.as_deref() {
        Some("ready") => (Dot::Run, &["Restart", "Logs", "Settings", "Attach"]),
        Some("starting") => (Dot::Work, &["Restart", "Settings", "Attach"]),
        _ => (Dot::Fail, &["Restart", "Settings", "Attach"]),
    };
    Row::new(format!("server:{}", item.text))
        .cell("state", Cell::Dot(dot))
        .text("server", item.text.clone())
        .text("language", item.detail.clone().unwrap_or_default())
        .text("project", project)
        .text("memory", "–")
        .text("status", item.docs.clone().unwrap_or_default())
        .cell("can_do", Cell::Tags(item.can.clone()))
        .cell(
            "actions",
            Cell::Tags(actions.iter().map(|a| (*a).to_owned()).collect()),
        )
}

#[cfg(test)]
mod tests;
