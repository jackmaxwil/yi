//! One language server and the thread that owns it: every question it was sent and not yet
//! answered, the texts it holds, and its end.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_lsp::model::{Doc, DocumentVersion, End, Event, Generation, RequestId, Server, State};
use yi_lsp::protocol::{self, Incoming, ReadError};
use yi_lsp::server::{close, exited, kill, reap};

use super::admission::Permit;
use super::files::{GONE, Stamps, View};
use super::problems::Problems;
use super::{Moved, Refusal, Tell};

/// Files one server holds open; one more closes the file asked about longest ago.
const OPEN: usize = 32;
/// How long after `initialized` a server may still register what it can do.
const REGISTRATION: Duration = Duration::from_millis(500);
/// The text or the project moved while the server thought: asked again, the answer is due.
const MOVED: [i64; 2] = [-32801, -32802];
/// How long problems published before the project's files changed wait for newer ones.
const RECHECK: Duration = Duration::from_secs(1);

pub(super) enum Cmd {
    Ask(Box<Job>),
    /// Files of the project that changed outside the open ones, as the protocol numbers it.
    Changed(Vec<(PathBuf, u8)>),
    /// A person saved this file.
    Saved(PathBuf),
    /// A question may have been cancelled.
    Look,
    Stop,
}

/// The text a question is about, as its asker reads it.
#[derive(Clone)]
pub(super) struct Subject {
    pub(super) path: String,
    pub(super) abs: PathBuf,
    pub(super) text: Arc<str>,
    pub(super) stamps: Stamps,
}

#[derive(Clone)]
pub(super) enum What {
    Method(&'static str, Value),
    /// The fixes of a place, asked with the problems there.
    Fixes(Value),
    /// Pulled where the server offers it, else what it published about this text.
    Problems,
}

pub(super) struct Job {
    pub(super) what: What,
    pub(super) subject: Option<Subject>,
    pub(super) view: View,
    pub(super) cancelled: Arc<AtomicBool>,
    pub(super) asked: Instant,
    pub(super) patience: Duration,
    /// Only a server that has read the whole project answers it.
    pub(super) whole: bool,
    pub(super) reply: SyncSender<Result<Told, Refusal>>,
}

impl Job {
    /// Incident: a letter typed and taken back left a C file "still checking", for the question
    /// about the letter waited on and put its text back into the server at every turn.
    fn outdated(&self) -> bool {
        self.subject.as_ref().is_some_and(|asked| {
            self.view.stamps(&asked.abs) != asked.stamps
                && (self.view.text(&asked.abs)).is_ok_and(|now| *now != *asked.text)
        })
    }
}

/// The open files' versions and texts as a question was sent: what its answer's places are in.
pub(super) type Held = BTreeMap<String, (i64, Arc<str>)>;

pub(super) struct Told {
    pub(super) value: Value,
    pub(super) held: Held,
}

struct Waiting {
    job: Box<Job>,
    sent: Option<RequestId>,
    held: Held,
    /// Its answer was empty from a server still reading the project, so it is asked once more.
    early: bool,
}

/// What the rest of the service reads of a server without asking its thread.
#[derive(Default)]
pub(super) struct Shown {
    pub(super) over: bool,
    pub(super) failed: Option<(Instant, String)>,
    pub(super) ready: bool,
    pub(super) busy: usize,
    pub(super) used: Option<Instant>,
    pub(super) status: Value,
}

struct Open {
    stamps: Stamps,
    used: Instant,
}

pub(super) struct Actor {
    pub(super) server: Server,
    pub(super) root: PathBuf,
    pub(super) shown: Arc<Mutex<Shown>>,
    pub(super) tell: Tell,
    pub(super) idle: Duration,
    began: Instant,
    /// How long it may be silent before it says that it is there, and when it is given up.
    start: Duration,
    given_up: Instant,
    pub(super) permit: Permit,
    open: BTreeMap<String, Open>,
    waiting: Vec<Waiting>,
    problems: Problems,
    ready_at: Option<Instant>,
}

/// A start that reports its progress is given as long again from each report, ten times that in
/// all: 5 minutes.
fn given(began: Instant, start: Duration, now: Instant) -> Instant {
    (now + start).min(began + start * 10)
}

impl Actor {
    pub(super) fn new(
        server: Server,
        root: PathBuf,
        tell: Tell,
        (idle, start): (Duration, Duration),
        permit: Permit,
    ) -> (Self, Arc<Mutex<Shown>>) {
        let shown = Arc::new(Mutex::new(Shown {
            used: Some(Instant::now()),
            ..Shown::default()
        }));
        let actor = Self {
            server,
            root,
            shown: Arc::clone(&shown),
            tell,
            idle,
            began: Instant::now(),
            start,
            given_up: Instant::now() + start,
            permit,
            open: BTreeMap::new(),
            waiting: Vec::new(),
            problems: Problems::default(),
            ready_at: None,
        };
        (actor, shown)
    }

    pub(super) fn run(mut self, inbox: &Receiver<Event<Cmd>>) {
        let mut used = Instant::now();
        let why = loop {
            let now = Instant::now();
            if !self.server.ready() && now >= self.given_up {
                break Some(self.unstarted());
            }
            if self.waiting.is_empty() && now.duration_since(used) >= self.idle {
                break None;
            }
            let next = self.due().unwrap_or(used + self.idle);
            match inbox.recv_timeout(next.saturating_duration_since(now)) {
                Ok(Event::Cmd(Cmd::Ask(job))) => {
                    used = Instant::now();
                    self.waiting.push(Waiting {
                        job,
                        sent: None,
                        held: Held::new(),
                        early: false,
                    });
                }
                Ok(Event::Cmd(Cmd::Changed(files))) => self.changed(&files),
                Ok(Event::Cmd(Cmd::Saved(file))) => self.saved(&file),
                Ok(Event::Cmd(Cmd::Look)) => {}
                Ok(Event::Cmd(Cmd::Stop) | Event::Done) | Err(RecvTimeoutError::Disconnected) => {
                    break None;
                }
                Ok(Event::Message(serial, message)) if serial == self.server.generation => {
                    if let Err(why) = self.message(message) {
                        break Some(why);
                    }
                }
                Ok(Event::Ended(serial, end)) if serial == self.server.generation => {
                    break Some(self.ended(end));
                }
                Ok(Event::Message(..) | Event::Ended(..)) | Err(RecvTimeoutError::Timeout) => {}
            }
            if let Err(why) = self.settle() {
                break Some(why);
            }
            self.show();
        };
        self.end(why, inbox);
    }

    fn show(&self) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        shown.busy = self.waiting.len();
        shown.ready = self.server.ready() && !self.reading();
        shown.used = shown
            .used
            .max(self.open.values().map(|open| open.used).max());
        let stats = &self.server.stats;
        shown.status = json!({
            "capabilities": stats.can,
            "answered": stats.answered,
            "slowestMs": u64::try_from(stats.slowest.as_millis()).unwrap_or(u64::MAX),
            "late": stats.late,
        });
    }

    /// The server is up and still reading the project.
    fn reading(&self) -> bool {
        self.server.lang.quiescent() && !self.server.idle
    }

    fn due(&self) -> Option<Instant> {
        let jobs = self.waiting.iter().filter_map(|waiting| {
            let last = waiting.job.asked.checked_add(waiting.job.patience);
            let checks = matches!(waiting.job.what, What::Problems)
                .then(|| self.problems.settles(RECHECK))
                .flatten();
            [last, checks].into_iter().flatten().min()
        });
        let settled = self
            .ready_at
            .filter(|at| at.elapsed() < REGISTRATION && !self.waiting.is_empty())
            .and_then(|at| at.checked_add(REGISTRATION));
        let begins = (!self.server.ready()).then_some(self.given_up);
        jobs.chain(settled).chain(begins).min()
    }

    /// Sends what can be sent and answers what is over, cancelled or late.
    fn settle(&mut self) -> Result<(), String> {
        let mut kept: Vec<Waiting> = Vec::new();
        for mut waiting in std::mem::take(&mut self.waiting) {
            let over = if waiting.job.cancelled.load(Ordering::SeqCst) {
                Some(Err(Refusal::Cancelled))
            } else if waiting.sent.is_none()
                && !kept.iter().any(|kept| self.after(&waiting.job, &kept.job))
            {
                self.dispatch(&mut waiting)?
            } else {
                None
            };
            let late = waiting.job.asked.elapsed() >= waiting.job.patience;
            let over = over.or_else(|| late.then(|| Err(self.late(&waiting))));
            match over {
                Some(answer) => {
                    if let Some(id) = waiting.sent {
                        self.server.note("$/cancelRequest", json!({"id": id.0}))?;
                    }
                    answer_to(waiting, answer);
                }
                None => kept.push(waiting),
            }
        }
        self.waiting = kept;
        Ok(())
    }

    /// Whether `job` has its turn after `first`, as an app reads an open file with unsaved words and
    /// the agent does not. Incident: each put its own in until 256 messages waited to be written.
    fn after(&self, job: &Job, first: &Job) -> bool {
        let (new, old) = (&job.view, &first.view);
        let both = [job, first].map(|job| matches!(job.what, What::Problems)) == [true; 2];
        if !both || new.drafts.is_some() == old.drafts.is_some() {
            return false;
        }
        let asked = [job, first].map(|job| job.subject.as_ref());
        let asked = asked.into_iter().flatten().map(|asked| asked.abs.clone());
        let mut read = asked.chain(self.open.keys().map(|path| self.root.join(path)));
        read.any(|abs| new.stamps(&abs) != old.stamps(&abs))
    }

    fn late(&mut self, waiting: &Waiting) -> Refusal {
        let name = self.server.lang.server().to_owned();
        // The first answer waits for everything the project is built on.
        if !self.server.ready() || self.reading() || self.server.stats.answered == 0 {
            return Refusal::Starting(format!("{name} is starting"));
        }
        if matches!(waiting.job.what, What::Problems) {
            return Refusal::Starting(format!("{name} is still checking this file"));
        }
        self.server.stats.late = self.server.stats.late.saturating_add(1);
        let limit = waiting.job.patience.as_secs().max(1);
        Refusal::Failed(format!("{name} gave no answer within {limit} s"))
    }

    fn dispatch(&mut self, waiting: &mut Waiting) -> Result<Option<Answered>, String> {
        if !self.server.ready() || (self.reading() && (waiting.job.whole || waiting.early)) {
            return Ok(None);
        }
        if matches!(waiting.job.what, What::Problems) && waiting.job.outdated() {
            return Ok(Some(Err(Refusal::Stale)));
        }
        self.sync(&waiting.job)?;
        let docs = self.server.docs.iter();
        waiting.held = docs
            .map(|(path, doc)| (path.clone(), (doc.version.0, Arc::clone(&doc.text))))
            .collect();
        let language = waiting.job.subject.as_ref().map_or_else(
            || self.server.lang.id().to_owned(),
            |subject| self.server.lang.id_for(&subject.path).to_owned(),
        );
        let settled = self.ready_at.is_none_or(|at| at.elapsed() >= REGISTRATION);
        let (method, params) = match &waiting.job.what {
            What::Method(method, params) => (*method, params.clone()),
            What::Fixes(params) => {
                let path = waiting
                    .job
                    .subject
                    .as_ref()
                    .map(|subject| subject.path.as_str());
                let mut params = params.clone();
                let near = self
                    .problems
                    .near(path.unwrap_or_default(), params.get("range"));
                params["context"] = json!({"diagnostics": near});
                ("textDocument/codeAction", params)
            }
            What::Problems => {
                let Some(subject) = &waiting.job.subject else {
                    return Ok(Some(Ok(self.problems.all())));
                };
                if !self.server.can(yi_lsp::model::PULL, &language) {
                    let version = self.server.docs.get(&subject.path).map(|doc| doc.version);
                    let held = self.problems.published(&subject.path, version, RECHECK);
                    return Ok(held.filter(|_| settled).map(|list| Ok(Value::Array(list))));
                }
                let uri = protocol::uri_of(&subject.abs);
                (yi_lsp::model::PULL, self.problems.ask(&subject.path, &uri))
            }
        };
        if !self.server.can(method, &language) {
            // It has no more to say of an item than what it sent already.
            if method.ends_with("/resolve") {
                return Ok(settled.then(|| Ok(params)));
            }
            let why = format!("{} does not support {method}", self.server.lang.server());
            return Ok(settled.then(|| Err(Refusal::Unanswered(why))));
        }
        waiting.sent = Some(self.server.request(method, params)?);
        Ok(None)
    }

    /// Incident: this server read a file with unsaved words that it had never opened from the disk,
    /// so a rename changed what stood at those places in the unsaved text.
    fn sync(&mut self, job: &Job) -> Result<(), String> {
        let asked = job.subject.as_ref().map(|subject| subject.path.as_str());
        let home = job.view.drafts.as_ref();
        let unsaved = home.map(|home| crate::draft::unsaved_under(home, &self.root));
        let unsaved = (unsaved.into_iter().flatten())
            .filter(|path| super::files::serves(&self.server.lang, Path::new(path)));
        let others: BTreeSet<String> = (self.open.keys().cloned())
            .chain(unsaved)
            .filter(|path| Some(path.as_str()) != asked)
            .collect();
        for path in others {
            let abs = self.root.join(&path);
            let stamps = job.view.stamps(&abs);
            let open = self.open.get(&path);
            if open.is_some_and(|open| open.stamps == stamps) {
                continue;
            }
            let used = open.map_or_else(Instant::now, |open| open.used);
            match stamps[0].and_then(|_| job.view.text(&abs).ok()) {
                Some(text) => {
                    self.text(&path, &abs, &text)?;
                    self.open.insert(path, Open { stamps, used });
                }
                None => self.shut(&path)?,
            }
        }
        let Some(subject) = &job.subject else {
            return Ok(());
        };
        self.text(&subject.path, &subject.abs, &subject.text)?;
        let open = Open {
            stamps: subject.stamps,
            used: Instant::now(),
        };
        self.open.insert(subject.path.clone(), open);
        while self.open.len() > OPEN {
            // One with unsaved words stays: closed, the server would read it from the disk.
            let saved = (self.open.iter())
                .filter(|(path, open)| open.stamps[1].is_none() && **path != subject.path);
            let oldest = saved.min_by_key(|(_, open)| open.used);
            let Some(path) = oldest.map(|(path, _)| path.clone()) else {
                break;
            };
            self.shut(&path)?;
        }
        Ok(())
    }

    fn text(&mut self, path: &str, abs: &Path, text: &str) -> Result<(), String> {
        let uri = protocol::uri_of(abs);
        let version = match self.server.docs.get(path) {
            Some(doc) if *doc.text == *text => return Ok(()),
            Some(doc) => {
                let version = doc.version.next();
                let changes = protocol::document_changes(&doc.text, text, self.server.sync);
                let changed = json!({"textDocument": {"uri": uri, "version": version.0}, "contentChanges": changes});
                self.server.note("textDocument/didChange", changed)?;
                version
            }
            None => {
                let version = DocumentVersion(1);
                let language = self.server.lang.id_for(path);
                let item =
                    json!({"uri": uri, "languageId": language, "version": version.0, "text": text});
                self.server
                    .note("textDocument/didOpen", json!({"textDocument": item}))?;
                version
            }
        };
        let text = text.into();
        let doc = Doc { version, text };
        self.problems.edited(path, &doc);
        self.server.docs.insert(path.to_owned(), doc);
        match version.0 > 1 {
            true => self.on_disk(path, abs),
            false => Ok(()),
        }
    }

    /// A check that runs on a save reads the disk, so it is told only of a text that is there.
    fn on_disk(&mut self, path: &str, abs: &Path) -> Result<(), String> {
        let disk = crate::draft::file_text(abs, yi_lsp::server::regular(abs));
        let stands = |doc: &Doc| disk.is_ok_and(|disk| *disk == *doc.text);
        if !self.server.docs.get(path).is_some_and(stands) {
            return Ok(());
        }
        let saved = json!({"textDocument": {"uri": protocol::uri_of(abs)}});
        self.server.note("textDocument/didSave", saved)
    }

    /// Incident: a server that had heard every word as it was typed was never told of the save,
    /// so what it checks on a save did not run.
    fn saved(&mut self, file: &Path) {
        if let Some(path) = super::files::rel_of(&self.root, file) {
            let _full = self.on_disk(&path, file);
        }
    }

    fn shut(&mut self, path: &str) -> Result<(), String> {
        self.open.remove(path);
        self.problems.closed(path);
        if self.server.docs.remove(path).is_none() {
            return Ok(());
        }
        let uri = protocol::uri_of(&self.root.join(path));
        self.server.note(
            "textDocument/didClose",
            json!({"textDocument": {"uri": uri}}),
        )
    }

    /// Something was written: `files` moved, or none that the look at the project reads.
    fn changed(&mut self, files: &[(PathBuf, u8)]) {
        if !self.server.ready() {
            return;
        }
        self.problems.unsettle();
        if !files.is_empty() {
            let changes: Vec<Value> = files
                .iter()
                .map(|(file, kind)| json!({"uri": protocol::uri_of(file), "type": kind}))
                .collect();
            // A server whose input is full is ended by its next question.
            let _full = self.server.note(
                "workspace/didChangeWatchedFiles",
                json!({"changes": changes}),
            );
        }
        // Incident: clangd looked at no open file again after a header it includes had moved. It
        // looks at all of them, whichever file is called saved.
        let stands = files.iter().find(|(_, kind)| *kind != GONE);
        let saved = stands.or(files.first()).map(|(file, _)| file.clone());
        let saved = saved.or_else(|| Some(self.root.join(self.open.keys().next()?)));
        if let Some(file) = saved.filter(|_| self.server.lang.saves()) {
            let saved = json!({"textDocument": {"uri": protocol::uri_of(&file)}});
            let _full = self.server.note("textDocument/didSave", saved);
        }
        if !files.is_empty() {
            (self.tell)(&Moved::ready(&self.root));
        }
    }

    fn message(&mut self, message: Value) -> Result<(), String> {
        match protocol::classify(message) {
            Incoming::Answer { id, result, code } => self.answered(id, result, code),
            Incoming::Ask { id, method, params } => {
                let answer = match method.as_str() {
                    "client/registerCapability" => match self.server.register(&params) {
                        Ok(()) => protocol::answer(id, Value::Null),
                        Err(why) => protocol::error(id, -32602, &why),
                    },
                    "client/unregisterCapability" => match self.server.unregister(&params) {
                        Ok(()) => protocol::answer(id, Value::Null),
                        Err(why) => protocol::error(id, -32602, &why),
                    },
                    "workspace/diagnostic/refresh" => {
                        self.problems.forget();
                        (self.tell)(&Moved::ready(&self.root));
                        protocol::answer(id, Value::Null)
                    }
                    _ => protocol::server_answer(id, &method, &params, &self.root),
                };
                self.server.send(&answer)
            }
            Incoming::Note { method, params } => {
                match method.as_str() {
                    "textDocument/publishDiagnostics" => {
                        if let Some(path) = self.problems.told(&self.root, &params) {
                            (self.tell)(&Moved::file(&self.root, path));
                        }
                    }
                    "experimental/serverStatus" => self.status(&params),
                    "$/progress" => self.given_up = given(self.began, self.start, Instant::now()),
                    _ => {}
                }
                Ok(())
            }
            Incoming::Other => Ok(()),
        }
    }

    fn status(&mut self, params: &Value) {
        let Some(quiet) = params.get("quiescent").and_then(Value::as_bool) else {
            return;
        };
        if quiet != std::mem::replace(&mut self.server.idle, quiet) && quiet {
            self.problems.forget();
            (self.tell)(&Moved::ready(&self.root));
        }
    }

    fn answered(
        &mut self,
        id: RequestId,
        result: Result<Value, String>,
        code: Option<i64>,
    ) -> Result<(), String> {
        if !self.server.ready() {
            return match id == yi_lsp::model::FIRST {
                true => self.started(result),
                false => Ok(()),
            };
        }
        let Some(at) = (self.waiting.iter()).position(|waiting| waiting.sent == Some(id)) else {
            return Ok(());
        };
        let mut waiting = self.waiting.remove(at);
        waiting.sent = None;
        let method = match &waiting.job.what {
            What::Method(method, _) => *method,
            What::Fixes(_) => "textDocument/codeAction",
            What::Problems => yi_lsp::model::PULL,
        };
        // Methods a server lacks after all, and a pull it wants asked again, stay waiting.
        if code == Some(-32601) {
            self.server.unsupported.insert(method.to_owned());
            self.waiting.push(waiting);
            return Ok(());
        }
        if code.is_some_and(|code| MOVED.contains(&code)) {
            waiting.early = self.reading();
            self.waiting.push(waiting);
            return Ok(());
        }
        let empty = |value: &Value| value.is_null() || value.as_array().is_some_and(Vec::is_empty);
        if self.reading() && !waiting.early && result.as_ref().is_ok_and(empty) {
            waiting.early = true;
            self.waiting.push(waiting);
            return Ok(());
        }
        let stats = &mut self.server.stats;
        stats.answered = stats.answered.saturating_add(1);
        stats.slowest = stats.slowest.max(waiting.job.asked.elapsed());
        let answer = match (&waiting.job.what, &waiting.job.subject) {
            (What::Problems, Some(subject)) => {
                let pulled = result
                    .and_then(|value| self.problems.pulled(&self.root, &subject.path, &value));
                pulled.map(|()| Value::Array(self.problems.of(&subject.path)))
            }
            _ => result,
        };
        answer_to(waiting, answer.map_err(Refusal::Unanswered));
        Ok(())
    }

    fn started(&mut self, result: Result<Value, String>) -> Result<(), String> {
        let result = result.map_err(|why| format!("initialize failed: {why}"))?;
        self.server.capabilities = result.get("capabilities").cloned().unwrap_or(Value::Null);
        self.server.stats.can = yi_lsp::model::can_do(&result);
        self.server.sync = yi_lsp::model::sync_kind(&result);
        self.server.state = State::Ready;
        self.ready_at = Some(Instant::now());
        self.server
            .send(&protocol::notification("initialized", json!({})))?;
        if !self.reading() {
            (self.tell)(&Moved::ready(&self.root));
        }
        Ok(())
    }

    /// Ends a server that never said it is there; how long it was given, and its last words.
    fn unstarted(&mut self) -> String {
        kill(&mut self.server.child);
        let limit = self.began.elapsed().as_secs().max(1);
        self.with_last_words(format!("did not start within {limit} s"))
    }

    fn with_last_words(&self, mut why: String) -> String {
        let said = self.server.said.recv_timeout(yi_lsp::model::GRACE).ok();
        if let Some(said) = said.filter(|said| !said.is_empty()) {
            why.push_str(&format!(": {said}"));
        }
        why
    }

    fn ended(&mut self, end: End) -> String {
        let grace = yi_lsp::model::GRACE;
        let status = match &end {
            End::Read(ReadError::Eof) | End::Write(_) => reap(&mut self.server.child, grace),
            End::Read(_) => None,
        };
        let why = match (end, status) {
            (End::Read(ReadError::Eof) | End::Write(_), Some(status)) => exited(status),
            (End::Read(ReadError::Eof), None) => "closed its output".to_owned(),
            (End::Write(error), _) => format!("could not be written to: {error}"),
            (End::Read(error), _) => error.to_string(),
        };
        match status {
            Some(_) => self.with_last_words(why),
            None => why,
        }
    }

    fn end(mut self, why: Option<String>, inbox: &Receiver<Event<Cmd>>) {
        let name = self.server.lang.server().to_owned();
        let failed = why.map(|why| format!("{name} {why}"));
        let said = failed.clone().unwrap_or(format!("{name} was stopped"));
        {
            let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
            shown.over = true;
            shown.failed = failed.clone().map(|why| (Instant::now(), why));
        }
        for waiting in std::mem::take(&mut self.waiting) {
            answer_to(waiting, Err(Refusal::Failed(said.clone())));
        }
        // Incident: its problems stayed on screen as if current when nothing was being asked.
        if failed.is_some() {
            (self.tell)(&Moved::ready(&self.root));
        }
        let checks = checks(&mut self.server.child);
        match failed {
            Some(_) => kill(&mut self.server.child),
            None => close(self.server, inbox),
        }
        checks.iter().for_each(yi_tools::Program::end);
        drop(self.permit);
        for event in inbox.try_iter() {
            if let Event::Cmd(Cmd::Ask(job)) = event {
                let _gone = job.reply.send(Err(Refusal::Failed(said.clone())));
            }
        }
    }
}

/// What a server that still runs has started: rust-analyzer gives each check a group of its own,
/// which the end of the server's group leaves running.
fn checks(server: &mut std::process::Child) -> Vec<yi_tools::Program> {
    // One that is over is reaped with its helpers here, and has given its number back.
    let over = reap(server, Duration::ZERO).is_some() || !matches!(server.try_wait(), Ok(None));
    let below = if over {
        Vec::new()
    } else {
        yi_tools::descendants(server.id()).unwrap_or_default()
    };
    (below.into_iter())
        .filter_map(yi_tools::Program::of)
        .collect()
}

type Answered = Result<Value, Refusal>;

fn answer_to(Waiting { job, held, .. }: Waiting, answer: Answered) {
    // The asker may have gone; its question is over either way.
    let _gone = job.reply.send(answer.map(|value| Told { value, held }));
}

pub(super) fn channel() -> (SyncSender<Event<Cmd>>, Receiver<Event<Cmd>>) {
    sync_channel(super::EVENTS)
}

pub(super) fn generation(next: &std::sync::atomic::AtomicU64) -> Generation {
    Generation(next.fetch_add(1, Ordering::SeqCst).saturating_add(1))
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, given};

    /// Dies with a server that reports for ever kept starting for ever.
    #[test]
    fn a_start_that_reports_has_an_end_at_five_minutes() {
        let (began, start) = (Instant::now(), yi_lsp::model::START);
        let after = |secs| began + Duration::from_secs(secs);
        assert_eq!(given(began, start, after(20)), after(50));
        assert_eq!(given(began, start, after(290)), after(300));
    }
}
