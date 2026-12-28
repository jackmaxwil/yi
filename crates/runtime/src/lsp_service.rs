//! The language servers of this process, one a language a folder, shared by the model's tool and
//! every app. Asking never holds a lock while a server thinks: each has a thread of its own.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_lsp::model::{Event, Language, LanguageRef, TrustProfile};
use yi_lsp::registry::LANGUAGES;
use yi_types::acp_method::LspItem;

use actor::{Actor, Cmd, Held, Job, Shown, Subject, Told};

pub use admission::Admission;
pub use edits::proposed;
use files::{View, inside, kind};
pub use items::typed;
pub use launch::{Confined, install_hint};
pub use operation::{Operation, apps_enabled, resolve_provider, tool_enabled, trust_profile};
pub use query::Query;
pub use trust::Trust;
pub(crate) use writes::Writes;
use writes::{Part, Project, look_around, tell_changes};

mod actor;
mod admission;
mod edits;
mod files;
mod items;
mod launch;
mod operation;
mod preview;
mod problems;
mod query;
mod trust;
mod writes;

/// Messages of one server waiting to be read; its thread reads them as they come.
const EVENTS: usize = 32;
const DEFAULT_MAX_SERVERS: usize = 8;
const IDLE: Duration = Duration::from_secs(600);
/// A server that just failed says why again; past this the next question starts a new one.
const RETRY: Duration = Duration::from_secs(5);
/// How often a question about one file looks for project files that moved.
const LOOK: Duration = Duration::from_secs(5);
/// How often a question whose asker has a cancel of its own looks at it.
const HALT: Duration = Duration::from_millis(50);
/// How long a question waits for the text on the asker's screen to reach the draft.
const CATCH_UP: Duration = Duration::from_millis(400);

/// Why a question has no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Cancelled,
    /// The host's text is not the one the asker sees.
    Stale,
    Starting(String),
    Missing(String),
    Full(String),
    Failed(String),
    /// The server runs, and has no answer to this one question.
    Unanswered(String),
    Other(String),
}

impl Refusal {
    #[must_use]
    pub fn state(&self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::Stale => "stale",
            Self::Starting(_) => "starting",
            Self::Missing(_) => "missing",
            Self::Full(_) => "full",
            Self::Failed(_) => "failed",
            Self::Unanswered(_) => "unanswered",
            Self::Other(_) => "off",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Cancelled => "the language question was cancelled",
            Self::Stale => "the file changed since it was asked about",
            Self::Starting(why)
            | Self::Missing(why)
            | Self::Full(why)
            | Self::Failed(why)
            | Self::Unanswered(why)
            | Self::Other(why) => why,
        })
    }
}

/// A server has something new to say: about one file, or about the whole folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub root: PathBuf,
    pub path: Option<String>,
}

impl Moved {
    fn ready(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            path: None,
        }
    }

    fn file(root: &Path, path: String) -> Self {
        Self {
            root: root.to_path_buf(),
            path: Some(path),
        }
    }
}

type Tell = Arc<dyn Fn(&Moved) + Send + Sync>;

/// What a server answered, with the text it was about.
pub struct Answer {
    pub value: Value,
    pub server: String,
    pub provenance: String,
    pub text: Arc<str>,
    pub trust: Trust,
    pub confined: Confined,
    /// What its server does not hear of, in words.
    pub part: Option<String>,
    held: Held,
    view: View,
    language: LanguageRef,
    asked: Duration,
    told: Option<Arc<files::Seen>>,
}

impl Answer {
    fn written(&self, abs: &Path) -> bool {
        files::written_since(abs, self.asked, self.told.as_deref())
    }

    /// `abs` as its asker reads it now, or a refusal where the server answered about other words:
    /// the places it named would change or show the wrong ones.
    fn text_of(&self, root: &Path, abs: &Path) -> Result<String, Refusal> {
        let now = self.view.text(abs).map_err(Refusal::Other)?;
        let path = files::rel_of(root, abs).unwrap_or_default();
        match self.held.get(&path) {
            Some((_, held)) if **held == *now => Ok(now),
            // Its server read it at some time since; the next question tells it what was written.
            None if !self.view.unsaved(abs) => match self.written(abs) {
                true => Err(Refusal::Stale),
                false => Ok(now),
            },
            None if path.is_empty() || !files::serves(&self.language, abs) => {
                let (file, server) = (abs.display(), &self.server);
                Err(Refusal::Unanswered(format!(
                    "{file} has unsaved changes {server} does not read. Save it, then ask again."
                )))
            }
            _ => Err(Refusal::Stale),
        }
    }
}

struct Handle {
    to: SyncSender<Event<Cmd>>,
    shown: Arc<Mutex<Shown>>,
    thread: Option<JoinHandle<()>>,
    trust: TrustProfile,
    generation: u64,
    pid: u32,
    confined: Confined,
    barred: Arc<[PathBuf]>,
    project: Arc<Mutex<Project>>,
    /// The files the agent's edits name, while what it wrote is about to be looked for.
    soon: Arc<Mutex<Option<Vec<PathBuf>>>>,
    part: Part,
}

impl Handle {
    fn shown(&self) -> MutexGuard<'_, Shown> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stop(&mut self) {
        let _gone = self.to.send(Event::Cmd(Cmd::Stop));
        if let Some(thread) = self.thread.take() {
            let _panicked = thread.join();
        }
    }
}

#[derive(Default)]
struct Slot {
    handle: Option<Handle>,
    failed: Option<(Instant, String)>,
}

type Known = (PathBuf, Option<yi_types::config::LspConfig>, Weak<Shared>);
static SERVICES: Mutex<Vec<Known>> = Mutex::new(Vec::new());

/// A folder, its server, and what the asker may not read there: a server that answers a walled
/// session is its own, since no answer in words says which file it came from.
type Key = (PathBuf, String, Vec<PathBuf>);
type Slots = BTreeMap<Key, Arc<Mutex<Slot>>>;

struct Shared {
    languages: Result<Vec<LanguageRef>, String>,
    trust: Option<TrustProfile>,
    multi: bool,
    home: Option<PathBuf>,
    idle: Duration,
    start: Duration,
    /// Files of one project that are looked at for changes.
    watched: usize,
    admission: Admission,
    slots: Mutex<Slots>,
    serial: AtomicU64,
    kept: Mutex<items::Kept>,
    tell: Arc<Mutex<Option<Tell>>>,
}

/// Servers whose last session went, each still being asked to end.
static ENDING: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Invariant: a session may be dropped where nothing may wait, so its servers end by themselves
/// and [`finish`] waits for them.
impl Drop for Shared {
    fn drop(&mut self) {
        let mut ending = locked(&ENDING);
        ending.retain(|thread| !thread.is_finished());
        for slot in std::mem::take(&mut *locked(&self.slots)).into_values() {
            let mut slot = locked(&slot);
            if let Some(handle) = &mut slot.handle {
                let _gone = handle.to.send(Event::Cmd(Cmd::Stop));
                ending.extend(handle.thread.take());
            }
        }
    }
}

/// Ends every language server of this process, before it exits.
pub fn finish() {
    let known: Vec<Arc<Shared>> = (locked(&SERVICES).drain(..))
        .filter_map(|(_, _, service)| service.upgrade())
        .collect();
    for shared in known {
        LspService { shared }.stop();
    }
    for thread in std::mem::take(&mut *locked(&ENDING)) {
        let _panicked = thread.join();
    }
}

/// Every one is asked to stop before any is waited for, so they take the time of the slowest.
fn stop_all(slots: impl Iterator<Item = Arc<Mutex<Slot>>>) {
    let mut handles: Vec<Handle> = slots
        .filter_map(|slot| locked(&slot).handle.take())
        .collect();
    for handle in &handles {
        let _gone = handle.to.send(Event::Cmd(Cmd::Stop));
    }
    handles.iter_mut().for_each(Handle::stop);
}

fn ready_words(status: &Value, confined: Confined) -> String {
    let count = |key: &str| status.get(key).and_then(Value::as_u64).unwrap_or_default();
    let answered = count("answered");
    let questions = if answered == 1 {
        "question"
    } else {
        "questions"
    };
    let mut words = format!("ready · answered {answered} {questions}");
    if answered > 0 {
        words.push_str(&format!(", slowest {} ms", count("slowestMs")));
    }
    let lacks = Some(confined.words()).filter(|words| !words.is_empty());
    words.extend(lacks.into_iter().flat_map(|lacks| [" · ", lacks]));
    words
}

fn locked<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
pub struct LspService {
    shared: Arc<Shared>,
}

impl LspService {
    fn build(set: impl FnOnce(&mut Shared)) -> Self {
        let mut shared = Shared {
            languages: Ok(LANGUAGES.iter().map(LanguageRef::Builtin).collect()),
            trust: None,
            multi: false,
            home: None,
            idle: IDLE,
            start: yi_lsp::model::START,
            watched: files::WATCHED,
            admission: Admission::local(DEFAULT_MAX_SERVERS),
            slots: Mutex::new(BTreeMap::new()),
            serial: AtomicU64::new(0),
            kept: Mutex::default(),
            tell: Arc::default(),
        };
        set(&mut shared);
        Self {
            shared: Arc::new(shared),
        }
    }

    /// The servers sessions with these settings share; the last session to go ends them.
    pub fn shared(config: Option<&yi_types::config::LspConfig>, home: &Path) -> Self {
        let mut known = locked(&SERVICES);
        known.retain(|(_, _, service)| service.strong_count() > 0);
        let same = known
            .iter()
            .find(|(at, set, _)| at == home && set.as_ref() == config);
        if let Some(shared) = same.and_then(|(_, _, service)| service.upgrade()) {
            return Self { shared };
        }
        let service = Self::configured(config, home);
        let held = Arc::downgrade(&service.shared);
        known.push((home.to_path_buf(), config.cloned(), held));
        service
    }

    pub fn configured(config: Option<&yi_types::config::LspConfig>, home: &Path) -> Self {
        let most = config
            .and_then(|config| config.max_servers)
            .unwrap_or(DEFAULT_MAX_SERVERS);
        Self::build(|shared| {
            shared.languages = yi_lsp::config::language_refs(config);
            shared.trust = config
                .and_then(|config| config.trust)
                .map(|_| trust_profile(config));
            shared.multi = config.and_then(|config| config.multi_server) == Some(true);
            shared.home = Some(home.to_path_buf());
            shared.admission = Admission::of(home, most);
        })
    }

    pub fn with_languages(languages: &'static [Language]) -> Self {
        Self::with_language_refs(languages.iter().map(LanguageRef::Builtin).collect())
    }

    pub fn with_language_refs(languages: Vec<LanguageRef>) -> Self {
        // A test's scripted server is this repository's own, so it runs as a trusted one does.
        Self::build(|shared| {
            shared.languages = Ok(languages);
            shared.trust = Some(TrustProfile::Convenient);
        })
    }

    /// A service of its own with these settings and what `set` changes in them.
    fn like(&self, set: impl FnOnce(&mut Shared)) -> Self {
        let old = &self.shared;
        Self::build(|shared| {
            shared.languages.clone_from(&old.languages);
            shared.home.clone_from(&old.home);
            shared.admission = old.admission.clone();
            (shared.trust, shared.multi) = (old.trust, old.multi);
            (shared.idle, shared.start) = (old.idle, old.start);
            shared.watched = old.watched;
            set(shared);
        })
    }

    #[doc(hidden)]
    pub fn limited(self, admission: Admission, idle: Duration, multi: bool) -> Self {
        self.like(|shared| (shared.admission, shared.idle, shared.multi) = (admission, idle, multi))
    }

    /// How long a server may take to answer that it is there.
    #[doc(hidden)]
    pub fn starting(self, start: Duration) -> Self {
        self.like(|shared| shared.start = start)
    }

    /// How many files of one project are looked at for changes.
    #[doc(hidden)]
    pub fn watching(self, files: usize) -> Self {
        self.like(|shared| shared.watched = files)
    }

    /// The home drafts, trust answers and server caches are under.
    #[doc(hidden)]
    pub fn at_home(self, home: &Path) -> Self {
        self.like(|shared| shared.home = Some(home.to_path_buf()))
    }

    /// Who hears that a server has something new to say.
    pub fn listen(&self, tell: impl Fn(&Moved) + Send + Sync + 'static) {
        *locked(&self.shared.tell) = Some(Arc::new(tell));
    }

    /// Wakes every server so a question whose flag was set is ended now.
    pub fn look(&self) {
        for slot in locked(&self.shared.slots).values() {
            // A slot that is starting a server holds its lock; its question reads the flag itself.
            if let Ok(slot) = slot.try_lock()
                && let Some(handle) = &slot.handle
            {
                let _busy_or_gone = handle.to.try_send(Event::Cmd(Cmd::Look));
            }
        }
    }

    pub fn stop(&self) {
        let slots = std::mem::take(&mut *locked(&self.shared.slots));
        stop_all(slots.into_values());
    }

    pub fn trust_of(&self, root: &Path) -> Trust {
        trust::of(self.shared.trust, self.shared.home.as_deref(), root)
    }

    /// What this machine cannot keep a server of this folder from, known before one is started.
    pub fn lacks(&self, root: &Path) -> Option<&'static str> {
        let boxed = self.trust_of(root) != Trust::Trusted;
        boxed.then(|| launch::confines(self.shared.home.as_deref()).lacks())?
    }

    /// Keeps the person's answer for this folder and ends the servers that ran under another.
    pub fn answer_trust(&self, root: &Path, trusted: bool) -> Result<Trust, String> {
        let home = self.shared.home.as_deref();
        trust::answer(home.ok_or("this session has no home")?, root, trusted)?;
        self.restart(root, None);
        Ok(self.trust_of(root))
    }

    /// Ends the folder's server of this name, or all of them; the next question starts it anew.
    pub fn restart(&self, root: &Path, name: Option<&str>) {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let mut old = Vec::new();
        locked(&self.shared.slots).retain(|(at, server, _), slot| {
            let ends = *at == root && name.is_none_or(|name| name == server);
            old.extend(ends.then(|| Arc::clone(slot)));
            !ends
        });
        stop_all(old.into_iter());
        self.tell(&Moved::ready(&root));
    }

    fn tell(&self, moved: &Moved) {
        let tell = locked(&self.shared.tell).clone();
        if let Some(tell) = tell {
            tell(moved);
        }
    }

    /// The folder's servers, as a screen lists them.
    pub fn listed(&self, root: &Path) -> Vec<LspItem> {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let language = |server: &str| {
            let known = self.shared.languages.iter().flatten();
            let mut known = known.filter(|language| language.server() == server);
            Some(known.next()?.language().to_owned())
        };
        let slots = locked(&self.shared.slots);
        let slots = slots.iter().filter(|((at, ..), _)| *at == root);
        let rows = slots.filter_map(|((_, server, _), slot)| {
            let slot = slot.try_lock().ok()?;
            let handle = slot.handle.as_ref()?;
            let shown = handle.shown();
            let (state, words) = match &shown.failed {
                Some((_, why)) => ("failed", why.clone()),
                None if !shown.ready => ("starting", "starting".to_owned()),
                None => ("ready", ready_words(&shown.status, handle.confined)),
            };
            let part = locked(&handle.part).clone();
            let words = [Some(words), part].into_iter().flatten();
            Some(LspItem {
                text: server.clone(),
                kind: Some(state.to_owned()),
                detail: language(server),
                docs: Some(words.collect::<Vec<_>>().join(" · ")),
                can: serde_json::from_value(shown.status["capabilities"].clone())
                    .unwrap_or_default(),
                ..LspItem::default()
            })
        });
        rows.collect()
    }

    fn languages_of(&self, path: &str) -> Result<Vec<LanguageRef>, Refusal> {
        let languages = self.shared.languages.as_ref();
        let languages = languages.map_err(|why| Refusal::Other(why.clone()))?;
        let extension = Path::new(path).extension().and_then(|ext| ext.to_str());
        let most = if self.shared.multi { usize::MAX } else { 1 };
        let serves: Vec<LanguageRef> = languages
            .iter()
            .filter(|language| extension.is_some_and(|ext| language.has_extension(ext)))
            .take(most)
            .cloned()
            .collect();
        match serves.is_empty() {
            true => Err(Refusal::Other(format!(
                "no language server for {}",
                kind(path)
            ))),
            false => Ok(serves),
        }
    }

    /// One answer from the file's server; blocks for up to the question's patience.
    pub fn ask(&self, query: &Query) -> Result<Answer, Refusal> {
        if query.operation == Operation::Symbols && query.path.is_empty() {
            let path = self.usual_file(query);
            let path = path
                .ok_or_else(|| Refusal::Other("no file here has a language server".to_owned()))?;
            return self.ask(&Query {
                path,
                ..query.clone()
            });
        }
        let languages = self.languages_of(&query.path)?;
        let language = languages.first().ok_or(Refusal::Cancelled)?;
        self.ask_one(query, language)
    }

    /// A file of the language the project has most of: a server finds the project by one.
    fn usual_file(&self, query: &Query) -> Option<String> {
        let root = &query.root;
        let view = self.view(root, &query.deny, false);
        let mut found: BTreeMap<String, (usize, String)> = BTreeMap::new();
        let mut left = self.shared.watched;
        yi_tools::search::walk(root, &[], &mut |abs| {
            let path = files::rel_of(root, abs).unwrap_or_default();
            let languages = self.languages_of(&path).unwrap_or_default();
            let server = languages.first().map(|one| one.server().to_owned());
            if let Some(server) = server
                && (found.contains_key(&server) || !view.hides(abs))
            {
                let seen = found.entry(server).or_insert((0, path));
                seen.0 = seen.0.saturating_add(1);
                left = left.saturating_sub(1);
            }
            left > 0
        });
        found
            .into_values()
            .max_by_key(|(count, _)| *count)
            .map(|(_, path)| path)
    }

    fn ask_one(&self, query: &Query, language: &LanguageRef) -> Result<Answer, Refusal> {
        let root = query.root.canonicalize();
        let root = root.map_err(|error| Refusal::Other(error.to_string()))?;
        let view = self.view(&root, &query.deny, query.drafts);
        let subject = self.subject(query, &root, &view)?;
        let method = query.method(&subject.text, language, &self.kept())?;
        let asked = Instant::now();
        // A server may end between being found and being asked; it is found once more.
        for _try in 0..2 {
            let (to, about) = self.server(&root, language, query)?;
            if query.operation == Operation::Format && about.profile == TrustProfile::Restricted {
                launch::formats(language, &root, &subject.abs)?;
            }
            let began = Duration::from_millis(yi_session::now_ms());
            look_around(
                &about.project,
                &to,
                &root,
                language,
                query.operation.whole(),
            );
            let told = about.project.try_lock().ok();
            let told = told.map(|project| Arc::clone(&project.seen));
            let (reply, answer) = sync_channel(1);
            let job = Job {
                what: method.clone(),
                subject: Some(subject.clone()),
                view: view.clone(),
                cancelled: Arc::clone(&query.cancelled),
                asked,
                patience: query.patience,
                whole: query.operation.whole(),
                reply,
            };
            let sent = to.send(Event::Cmd(Cmd::Ask(Box::new(job)))).is_ok();
            // The server's thread answers within its patience; past that it is gone with it.
            let wait = query.patience.saturating_add(Duration::from_secs(10));
            let until = asked.checked_add(wait).filter(|_| sent);
            match self.wait_for(&answer, query, until.unwrap_or(asked)) {
                // What it read is no answer once a store or wall was linked to where it read.
                Ok(Ok(_)) if *about.barred != *self.barred(&query.deny, about.profile) => {}
                Ok(Ok(Told { value, held })) => {
                    let part = locked(&about.part).clone();
                    let row = part.as_ref().map(|part| format!(" [… {part}]"));
                    let revision = held.get(&subject.path).map_or(0, |(version, _)| *version);
                    return Ok(Answer {
                        value,
                        provenance: format!(
                            "server={} generation={} revision={revision} places=zero-based root={}{}",
                            language.server(),
                            about.generation,
                            root.display(),
                            row.unwrap_or_default()
                        ),
                        part,
                        server: language.server().to_owned(),
                        text: subject.text,
                        trust: about.trust,
                        confined: about.confined,
                        held,
                        view,
                        language: language.clone(),
                        asked: began,
                        told,
                    });
                }
                Ok(Err(why)) => return Err(why),
                Err(RecvTimeoutError::Timeout) if sent => break,
                Err(_) => {}
            }
        }
        Err(Refusal::Failed(format!("{} stopped", language.server())))
    }

    fn wait_for(
        &self,
        answer: &Receiver<Result<Told, Refusal>>,
        query: &Query,
        until: Instant,
    ) -> Result<Result<Told, Refusal>, RecvTimeoutError> {
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let step = query.halt.as_ref().map_or(left, |_| left.min(HALT));
            match answer.recv_timeout(step) {
                Err(RecvTimeoutError::Timeout) if !left.is_zero() => {}
                answered => return answered,
            }
            if query.halt.as_ref().is_some_and(|halt| halt()) {
                query.cancelled.store(true, Ordering::SeqCst);
                self.look();
            }
        }
    }

    /// Tells every server that a person saved `file`; one that does not have it open pays no heed.
    pub fn saved(&self, file: &Path) {
        let slots: Vec<_> = locked(&self.shared.slots).values().cloned().collect();
        for slot in slots {
            if let Ok(slot) = slot.try_lock()
                && let Some(handle) = &slot.handle
            {
                let _full = handle
                    .to
                    .try_send(Event::Cmd(Cmd::Saved(file.to_path_buf())));
            }
        }
    }

    /// One change wrote many files under `root`: its servers hear which, and every app asks them
    /// anew, which brings them the new text of the files that are open.
    pub fn changed(&self, root: &Path) {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let slots = locked(&self.shared.slots).clone();
        for ((_, server, _), slot) in slots.iter().filter(|((at, ..), _)| *at == root) {
            // One that is starting reads the files as they are by then.
            let Ok(slot) = slot.try_lock() else { continue };
            let known = self.shared.languages.iter().flatten();
            let language = known.clone().find(|language| language.server() == server);
            let Some((handle, language)) = slot.handle.as_ref().zip(language) else {
                continue;
            };
            tell_changes(
                &mut locked(&handle.project),
                &handle.to,
                &root,
                language,
                Some(&[]),
            );
        }
        if !slots.is_empty() {
            self.tell(&Moved::ready(&root));
        }
    }

    pub(crate) fn view(&self, root: &Path, walls: &[PathBuf], drafts: bool) -> View {
        View::new(self.shared.home.as_deref(), root, walls, drafts)
    }

    /// The file as the asker reads it; `over` waits for the text on their screen to arrive.
    fn subject(&self, query: &Query, root: &Path, view: &View) -> Result<Subject, Refusal> {
        let path = &query.path;
        let abs = inside(root, path);
        let abs = abs
            .ok_or_else(|| Refusal::Other(format!("{path} is not a file in the working folder")))?;
        if view.hides(&abs) {
            return Err(Refusal::Other(format!(
                "{path} is hidden by the read policy"
            )));
        }
        let path = files::rel_of(root, &abs).unwrap_or_else(|| path.clone());
        let until = Instant::now() + CATCH_UP;
        loop {
            let stamps = view.stamps(&abs);
            let text = view.text(&abs).map_err(Refusal::Other)?;
            let seen = query.over.as_ref();
            if seen.is_none_or(|over| yi_types::draft::hash(text.as_bytes()) == *over) {
                return Ok(Subject {
                    path,
                    abs,
                    text: text.into(),
                    stamps,
                });
            }
            if query.cancelled.load(Ordering::SeqCst) {
                return Err(Refusal::Cancelled);
            }
            if Instant::now() >= until {
                return Err(Refusal::Stale);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn kept(&self) -> MutexGuard<'_, items::Kept> {
        locked(&self.shared.kept)
    }

    fn slot(&self, key: &Key) -> Arc<Mutex<Slot>> {
        let mut slots = locked(&self.shared.slots);
        Arc::clone(slots.entry(key.clone()).or_default())
    }

    /// The server of `language` in `root`, started when there is none.
    fn server(
        &self,
        root: &Path,
        language: &LanguageRef,
        query: &Query,
    ) -> Result<(SyncSender<Event<Cmd>>, About), Refusal> {
        let name = language.server().to_owned();
        let key = (root.to_path_buf(), name, query.deny.clone());
        loop {
            let slot = self.slot(&key);
            let mut held = locked(&slot);
            // Incident: a question that waited here through a restart started a server in a slot
            // nobody held any more, under the trust the restart had ended.
            let known = locked(&self.shared.slots).get(&key).cloned();
            if known.is_some_and(|known| Arc::ptr_eq(&known, &slot)) {
                return self.server_in(&mut held, &key, language, query);
            }
        }
    }

    fn server_in(
        &self,
        slot: &mut Slot,
        key: &Key,
        language: &LanguageRef,
        query: &Query,
    ) -> Result<(SyncSender<Event<Cmd>>, About), Refusal> {
        let trust = self.trust_of(&key.0);
        // A server that may run the project's code cannot be held off the files a wall names.
        let profile = match key.2.is_empty() {
            true => trust.profile(),
            false => TrustProfile::Restricted,
        };
        if query.cancelled.load(Ordering::SeqCst) {
            return Err(Refusal::Cancelled);
        }
        if let Some(handle) = &mut slot.handle {
            let (over, failed) = {
                let mut shown = handle.shown();
                shown.used = Some(Instant::now());
                (shown.over, shown.failed.clone())
            };
            let bars = || self.barred(&key.2, profile);
            if !over && handle.trust == profile && *handle.barred == *bars() {
                return Ok((handle.to.clone(), About::of(handle, trust)));
            }
            handle.stop();
            slot.handle = None;
            slot.failed = failed;
        }
        if let Some((at, why)) = &slot.failed
            && at.elapsed() < RETRY
        {
            return Err(Refusal::Failed(why.clone()));
        }
        let started = self.start(language, profile, key);
        let started = started.inspect_err(|why| {
            if let Refusal::Failed(why) = why {
                slot.failed = Some((Instant::now(), why.clone()));
            }
        })?;
        slot.failed = None;
        let found = (started.to.clone(), About::of(&started, trust));
        slot.handle = Some(started);
        Ok(found)
    }

    /// Where the stores and walls a server is held off really are now: its box is closed to them
    /// where they were when it started.
    fn barred(&self, walls: &[PathBuf], trust: TrustProfile) -> Arc<[PathBuf]> {
        let home = self.shared.home.as_deref();
        let home = home.filter(|_| trust == TrustProfile::Restricted);
        let stores = home.map(yi_permission::credential_stores);
        let all = stores.iter().flatten().chain(walls);
        all.map(|at| yi_permission::resolve_links(at)).collect()
    }

    fn start(
        &self,
        language: &LanguageRef,
        trust: TrustProfile,
        key: &Key,
    ) -> Result<Handle, Refusal> {
        let home = self.shared.home.as_deref();
        let (root, _, walls) = key;
        let barred = self.barred(walls, trust);
        let ready = launch::prepare(language, root, home, trust, walls)?;
        let permit = match self.shared.admission.admit(root) {
            Ok(permit) => permit,
            Err(why) if self.make_room(key) => self
                .shared
                .admission
                .admit(root)
                .map_err(|_| Refusal::Full(why))?,
            Err(why) => return Err(Refusal::Full(why)),
        };
        // Read before the server starts, so nothing it could have missed goes unannounced.
        let look = files::project(root, language, self.shared.watched);
        let part = Arc::new(Mutex::new(look.part));
        let (to, inbox) = actor::channel();
        let generation = actor::generation(&self.shared.serial);
        let serial = generation.0;
        let server = yi_lsp::server::start(
            language.clone(),
            ready.command,
            ready.options,
            root,
            generation,
            &to,
            "Yi",
        );
        let server = server.map_err(|why| {
            Refusal::Failed(format!("{} could not start: {why}", language.server()))
        })?;
        let pid = server.child.id();
        let heard = Arc::clone(&self.shared.tell);
        let tell: Tell = Arc::new(move |moved| {
            let heard = locked(&heard).clone();
            if let Some(tell) = heard {
                tell(moved);
            }
        });
        let limits = (self.shared.idle, self.shared.start);
        let (actor, shown) = Actor::new(server, root.clone(), tell, limits, permit);
        let thread = std::thread::spawn(move || actor.run(&inbox));
        Ok(Handle {
            to,
            shown,
            thread: Some(thread),
            trust,
            generation: serial,
            pid,
            confined: ready.confined,
            barred,
            project: Arc::new(Mutex::new(Project {
                looked: Instant::now(),
                seen: Arc::new(look.seen),
                most: self.shared.watched,
                part: Arc::clone(&part),
            })),
            soon: Arc::default(),
            part,
        })
    }

    /// Ends this process's server that has waited longest with nothing to do; false when all work.
    fn make_room(&self, but: &Key) -> bool {
        let slots: Vec<_> = (locked(&self.shared.slots).iter())
            .filter(|(key, _)| *key != but)
            .map(|(_, slot)| Arc::clone(slot))
            .collect();
        let mut idle: Vec<(Option<Instant>, Arc<Mutex<Slot>>)> = Vec::new();
        for slot in slots {
            let Ok(held) = slot.try_lock() else { continue };
            let Some(handle) = &held.handle else { continue };
            let (busy, used) = {
                let shown = handle.shown();
                (shown.busy, shown.used)
            };
            drop(held);
            idle.extend((busy == 0).then_some((used, slot)));
        }
        let oldest = idle.into_iter().min_by_key(|(used, _)| *used);
        let Some((_, slot)) = oldest else {
            return false;
        };
        let handle = slot.try_lock().ok().and_then(|mut slot| slot.handle.take());
        handle.is_some_and(|mut handle| {
            handle.stop();
            true
        })
    }

    /// Every server that runs, for `servers`.
    pub fn servers(&self) -> Value {
        let slots: Vec<_> = (locked(&self.shared.slots).iter())
            .map(|(key, slot)| (key.clone(), Arc::clone(slot)))
            .collect();
        let rows = slots.into_iter().filter_map(|((root, server, _), slot)| {
            let slot = slot.try_lock().ok()?;
            let handle = slot.handle.as_ref()?;
            let shown = handle.shown();
            Some(json!({
                "server": server,
                "root": root,
                "ready": shown.ready,
                "trusted": handle.trust == TrustProfile::Convenient,
                "confined": handle.confined.words(),
                "failed": shown.failed.as_ref().map(|(_, why)| why),
                "status": shown.status,
                "part": *locked(&handle.part),
            }))
        });
        rows.collect()
    }

    pub fn process_id(&self) -> Option<u32> {
        let slots = locked(&self.shared.slots);
        slots
            .values()
            .find_map(|slot| Some(slot.try_lock().ok()?.handle.as_ref()?.pid))
    }

    /// The answer as the model reads it: the protocol's own, edits checked and never applied.
    pub fn for_model(&self, query: &Query) -> Result<(Value, String), Refusal> {
        if query.operation == Operation::Servers {
            return Ok((self.servers(), "server=all".to_owned()));
        }
        let languages = self.languages_of(&query.path)?;
        let mut rows = Vec::new();
        for language in &languages {
            let answer = self.ask_one(query, language);
            let shaped = answer.and_then(|answer| {
                let value = edits::proposed(query, &answer)?;
                Ok((value, answer.provenance))
            });
            if languages.len() == 1 {
                return shaped;
            }
            rows.push(match shaped {
                Ok((value, provenance)) => {
                    json!({"server": language.server(), "provenance": provenance, "result": value})
                }
                Err(why) => json!({"server": language.server(), "error": why.to_string()}),
            });
        }
        let provenance = format!("servers={} root={}", rows.len(), query.root.display());
        Ok((Value::Array(rows), provenance))
    }
}

#[derive(Clone)]
struct About {
    generation: u64,
    trust: Trust,
    profile: TrustProfile,
    confined: Confined,
    barred: Arc<[PathBuf]>,
    project: Arc<Mutex<Project>>,
    part: Part,
}

impl About {
    fn of(handle: &Handle, trust: Trust) -> Self {
        Self {
            generation: handle.generation,
            trust,
            profile: handle.trust,
            confined: handle.confined,
            barred: Arc::clone(&handle.barred),
            project: Arc::clone(&handle.project),
            part: Arc::clone(&handle.part),
        }
    }
}
