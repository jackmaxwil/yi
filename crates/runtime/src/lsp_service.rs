use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_lsp::model::{
    Ask, DocumentVersion, End, Event, GRACE, Generation, Language, LanguageRef, Out, RequestId,
    Server, Spot, State, TrustProfile,
};
use yi_lsp::protocol::{self, Incoming, ReadError};
use yi_lsp::registry::LANGUAGES;
use yi_lsp::server::{exited, kill, reap, start, stop, which};

use admission::{Admission, AdmissionMode, local_permits};
pub use cancellation::LspCancellation;
use files::{FileStamp, inside, kind, read_text, rel_of};
use multi::Multi;
pub use operation::{Operation, resolve_provider, tool_enabled, trust_profile};

mod admission;
mod cancellation;
mod edits;
mod files;
mod multi;
mod operation;

const EVENTS: usize = 1024;
const QUERY_CANCELLED: &str = "LSP query cancelled by client";
const REGISTRATION: Duration = Duration::from_millis(100);
const DEFAULT_MAX_SERVERS: usize = 8;

struct PullState {
    result_id: Option<String>,
    items: Vec<Value>,
}

pub struct LspService {
    multi: Option<Multi>,
    admission: Admission,
    cancel: Arc<AtomicU64>,
    root: Option<PathBuf>,
    languages: Vec<yi_lsp::model::LanguageRef>,
    configuration_error: Option<String>,
    distribution_home: Option<PathBuf>,
    trust: TrustProfile,
    serial: Generation,
    events: SyncSender<Event<()>>,
    inbox: Receiver<Event<()>>,
    server: Option<Server>,
    stamps: BTreeMap<String, FileStamp>,
    diagnostics: BTreeMap<String, Vec<Value>>,
    diagnostic_versions: BTreeMap<String, DocumentVersion>,
    pulled: BTreeMap<String, PullState>,
    waiting_diagnostic: Option<String>,
    diagnostic_started: Option<Instant>,
    waiting_idle: Option<(Ask, Instant)>,
    response: Option<Result<Value, String>>,
}

impl Default for LspService {
    fn default() -> Self {
        Self::new()
    }
}

impl LspService {
    pub fn new() -> Self {
        let (events, inbox) = sync_channel(EVENTS);
        let owner = admission::next_owner();
        Self {
            multi: None,
            admission: Admission {
                mode: AdmissionMode::Local(local_permits()),
                owner,
                max_servers: DEFAULT_MAX_SERVERS,
                held: false,
            },
            cancel: Arc::new(AtomicU64::new(0)),
            root: None,
            languages: LANGUAGES.iter().map(LanguageRef::Builtin).collect(),
            configuration_error: None,
            distribution_home: None,
            trust: TrustProfile::Restricted,
            serial: Generation(0),
            events,
            inbox,
            server: None,
            stamps: BTreeMap::new(),
            diagnostics: BTreeMap::new(),
            diagnostic_versions: BTreeMap::new(),
            pulled: BTreeMap::new(),
            waiting_diagnostic: None,
            diagnostic_started: None,
            waiting_idle: None,
            response: None,
        }
    }

    pub fn with_languages(languages: &'static [Language]) -> Self {
        Self::with_language_refs(languages.iter().map(LanguageRef::Builtin).collect())
    }

    pub fn with_language_refs(languages: Vec<LanguageRef>) -> Self {
        let mut service = Self::new();
        service.languages = languages;
        service
    }

    pub fn set_languages_result(&mut self, languages: Result<Vec<LanguageRef>, String>) {
        match languages {
            Ok(languages) => {
                self.languages = languages;
                self.configuration_error = None;
            }
            Err(why) => self.configuration_error = Some(why),
        }
    }

    pub fn set_trust(&mut self, trust: TrustProfile) {
        self.trust = trust;
        self.propagate_policy();
    }

    pub fn cancellation(&self) -> LspCancellation {
        if self.multi.is_some() {
            return self.group_cancellation();
        }
        LspCancellation::new(Arc::clone(&self.cancel), self.events.clone())
    }

    pub fn process_id(&self) -> Option<u32> {
        if self.multi.is_some() {
            return self.group_process_id();
        }
        self.server.as_ref().map(|server| server.child.id())
    }

    pub fn status(&self) -> Value {
        if self.multi.is_some() {
            return self.group_status();
        }
        self.server.as_ref().map_or(Value::Null, |server| {
            json!({
                "capabilities": server.stats.can,
                "answered": server.stats.answered,
                "slowestMs": server.stats.slowest.as_millis(),
                "late": server.stats.late,
            })
        })
    }

    pub fn provenance(&self, path: &str) -> String {
        if self.multi.is_some() {
            return self.group_provenance();
        }
        let server = self.server.as_ref().map(|server| {
            let revision = server.docs.get(path).map_or(0, |doc| doc.version.0);
            format!(
                "server={} generation={} revision={}",
                server.lang.server(),
                server.generation.0,
                revision
            )
        });
        let root = self.root.as_ref().map_or_else(
            || "root=unbound".to_owned(),
            |root| format!("root={}", root.display()),
        );
        format!(
            "{} {}",
            server.unwrap_or_else(|| "server=none".into()),
            root
        )
    }

    fn bind_root(&mut self, root: &Path) -> Result<(), String> {
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        if self.root.as_deref() != Some(root.as_path()) {
            self.stop_all();
            self.root = Some(root);
        }
        Ok(())
    }

    fn stop_all(&mut self) {
        if let Some(server) = self.server.take() {
            stop(vec![server], &self.inbox);
        }
        self.stamps.clear();
        self.diagnostics.clear();
        self.diagnostic_versions.clear();
        self.pulled.clear();
        self.response = None;
        self.waiting_diagnostic = None;
        self.diagnostic_started = None;
        self.waiting_idle = None;
        self.multi = None;
        self.release_admission();
    }

    pub fn execute(
        &mut self,
        operation: Operation,
        spot: &Spot,
        root: &Path,
    ) -> Result<Value, String> {
        self.execute_named(operation, spot, root, None)
    }

    pub fn execute_named(
        &mut self,
        operation: Operation,
        spot: &Spot,
        root: &Path,
        new_name: Option<&str>,
    ) -> Result<Value, String> {
        if operation == Operation::Rename && new_name.is_none_or(str::is_empty) {
            return Err("newName is required for rename".to_owned());
        }
        let epoch = self.cancel.load(Ordering::SeqCst);
        if let Some(why) = self.configuration_error.clone() {
            return Err(why);
        }
        if operation == Operation::Servers {
            return Ok(self.status());
        }
        if self.multi.is_some() {
            return self.group_execute(operation, spot, root, new_name);
        }
        self.bind_root(root)?;
        self.response = None;
        self.waiting_diagnostic = None;
        self.diagnostic_started = None;
        self.waiting_idle = None;
        let Some(root) = self.root.clone() else {
            return Err("language servers start once the session's working folder is known".into());
        };
        let Some(_name) = self.server_for(&spot.path, &root)? else {
            return Err(format!("no language server for {}", kind(&spot.path)));
        };
        let Some((abs, changed)) = self.open(&spot.path, &root)? else {
            return Err(format!("{} is not UTF-8 text under 2 MiB", spot.path));
        };
        let requested = match operation {
            Operation::Diagnostics => Ask::PullDiagnostics(spot.path.clone()),
            _ => operation.ask(spot, new_name),
        };
        let inbox = std::mem::replace(&mut self.inbox, sync_channel(EVENTS).1);
        let result = self
            .settle_registrations(&inbox, &requested, epoch)
            .and_then(|()| {
                let pull = self
                    .server
                    .as_ref()
                    .is_some_and(|server| server.supports(&requested));
                match (operation, pull) {
                    (Operation::Diagnostics, true) => self
                        .ask(requested, &abs)
                        .and_then(|()| self.serve(&inbox, epoch)),
                    (Operation::Diagnostics, false) => {
                        if let Some(cached) = self.cached_diagnostics(&spot.path, changed) {
                            return Ok(Value::Array(cached));
                        }
                        self.waiting_diagnostic = Some(spot.path.clone());
                        self.diagnostic_started = Some(Instant::now());
                        self.serve(&inbox, epoch)
                    }
                    _ => self
                        .ask(requested, &abs)
                        .and_then(|()| self.serve(&inbox, epoch)),
                }
            });
        self.inbox = inbox;
        if result.as_ref().is_err_and(|error| error == QUERY_CANCELLED) {
            self.cancel_requests();
            self.stop_all();
        }
        match operation {
            Operation::CodeActions => self.propose_code_actions(result, &root),
            Operation::Rename => self.propose_rename(result, &root),
            _ => result,
        }
    }

    fn cached_diagnostics(&self, path: &str, changed: bool) -> Option<Vec<Value>> {
        let cached = self.diagnostics.get(path)?;
        let published = self.diagnostic_versions.get(path);
        let current = self
            .server
            .as_ref()
            .and_then(|server| server.docs.get(path))
            .map(|doc| doc.version);
        match (published, current) {
            (Some(published), Some(current)) if published == &current => Some(cached.clone()),
            _ if !changed => Some(cached.clone()),
            _ => None,
        }
    }

    fn settle_registrations(
        &mut self,
        inbox: &Receiver<Event<()>>,
        requested: &Ask,
        epoch: u64,
    ) -> Result<(), String> {
        let required = self.server.as_ref().is_some_and(|server| {
            !server.registrations_settled && (!server.ready() || !server.supports(requested))
        });
        if !required {
            return Ok(());
        }
        let deadline = Instant::now() + REGISTRATION;
        let mut registered = false;
        loop {
            if let Some(response) = self.response.take() {
                return response.map(drop);
            }
            if self.cancel.load(Ordering::SeqCst) != epoch {
                return Err(QUERY_CANCELLED.to_owned());
            }
            let ready = self
                .server
                .as_ref()
                .is_some_and(|server| server.ready() && server.supports(requested));
            if ready {
                if let Some(server) = self.server.as_mut() {
                    server.registrations_settled = true;
                }
                return Ok(());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                if let Some(server) = self.server.as_mut() {
                    server.registrations_settled = true;
                }
                return Ok(());
            }
            let wait = if registered {
                Duration::ZERO
            } else {
                remaining
            };
            match inbox.recv_timeout(wait) {
                Ok(Event::Cmd(())) => {}
                Ok(Event::Done) => return Err("language server stopped".into()),
                Ok(Event::Message(serial, message)) => {
                    registered |= message.get("method").and_then(Value::as_str)
                        == Some("client/registerCapability");
                    self.message(serial, message)?;
                }
                Ok(Event::Ended(serial, end)) => self.ended(serial, end)?,
                Err(RecvTimeoutError::Timeout) => {
                    if registered {
                        if let Some(server) = self.server.as_mut() {
                            server.registrations_settled = true;
                        }
                        return Ok(());
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("language server stopped".into());
                }
            }
        }
    }

    fn cancel_requests(&mut self) {
        let Some(server) = self.server.as_mut() else {
            return;
        };
        let ids: Vec<RequestId> = server.pending.keys().copied().collect();
        for id in ids {
            let _sent = server.send(&protocol::notification(
                "$/cancelRequest",
                json!({"id": id.0}),
            ));
            server.pending.remove(&id);
        }
    }

    fn serve(&mut self, inbox: &Receiver<Event<()>>, epoch: u64) -> Result<Value, String> {
        loop {
            if let Some(response) = self.response.take() {
                return response;
            }
            if self.cancel.load(Ordering::SeqCst) != epoch {
                return Err(QUERY_CANCELLED.to_owned());
            }
            let wait = self
                .next_deadline()
                .map_or(GRACE, |at| at.saturating_duration_since(Instant::now()));
            match inbox.recv_timeout(wait) {
                Ok(Event::Cmd(())) => {}
                Ok(Event::Done) => return Err("language server stopped".into()),
                Ok(Event::Message(serial, message)) => self.message(serial, message)?,
                Ok(Event::Ended(serial, end)) => self.ended(serial, end)?,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err("language server stopped".into()),
            }
            self.expire()?;
        }
    }

    fn server_for(&mut self, path: &str, root: &Path) -> Result<Option<LanguageRef>, String> {
        let ext = Path::new(path).extension().and_then(|e| e.to_str());
        let Some(lang) = self
            .languages
            .iter()
            .find(|lang| ext.is_some_and(|ext| lang.has_extension(ext)))
            .cloned()
        else {
            return Ok(None);
        };
        if let Some(server) = self
            .server
            .as_ref()
            .filter(|server| server.lang.server() == lang.server())
        {
            return match &server.state {
                State::Failed(why) => Err(why.clone()),
                State::Starting | State::Ready => Ok(Some(lang.clone())),
            };
        }
        self.stop_all();
        self.launch(lang.clone(), root)
    }

    fn launch(&mut self, lang: LanguageRef, root: &Path) -> Result<Option<LanguageRef>, String> {
        let Some(program) = which(lang.program()).or_else(|| {
            self.distribution_home
                .as_ref()
                .and_then(|home| crate::lsp_distribution::managed_program(home, &lang))
        }) else {
            return Err(format!("{} was not found on PATH", lang.program()));
        };
        self.admit(root)?;
        self.serial = self.serial.next();
        let retained = lang.clone();
        match start(
            lang,
            &program,
            root,
            self.serial,
            &self.events,
            "Yi",
            self.trust,
        ) {
            Ok(server) => {
                self.server = Some(server);
                Ok(Some(retained))
            }
            Err(why) => {
                self.release_admission();
                Err(format!("could not start {}: {why}", program.display()))
            }
        }
    }

    fn open(&mut self, path: &str, root: &Path) -> Result<Option<(PathBuf, bool)>, String> {
        let Some(abs) = inside(root, path) else {
            return Err(format!("{path} is not a file in the working folder"));
        };
        let stamp = FileStamp::read(&abs).map_err(|error| error.to_string())?;
        if self
            .stamps
            .get(path)
            .is_some_and(|held| held.matches(&stamp))
            && self
                .server
                .as_ref()
                .is_some_and(|server| server.docs.contains_key(path))
        {
            return Ok(Some((abs, false)));
        }
        let text = read_text(&abs)?;
        let Some(server) = self.server.as_mut() else {
            return Ok(None);
        };
        let uri = protocol::uri_of(&abs);
        let changed = server.sync_document(path, uri, text)?;
        let stamp = FileStamp::read(&abs).map_err(|error| error.to_string())?;
        self.stamps.insert(path.to_owned(), stamp);
        Ok(Some((abs, changed)))
    }

    fn ask(&mut self, ask: Ask, abs: &Path) -> Result<(), String> {
        let Some(server) = self.server.as_mut() else {
            return Err("language server stopped".into());
        };
        if server.ready() && !server.supports(&ask) {
            return Err(format!(
                "{} does not support {}",
                server.lang.server(),
                ask.method()
            ));
        }
        let uri = protocol::uri_of(abs);
        let text = server
            .docs
            .get(ask.path().unwrap_or_default())
            .map(|doc| doc.text.as_str());
        let at = |spot: &Spot| {
            let line = spot.line.saturating_sub(1);
            let words = text
                .and_then(|text| text.lines().nth(line))
                .unwrap_or_default();
            json!({"line": line, "character": protocol::utf16_of(words, spot.col.saturating_sub(1))})
        };
        let doc = json!({"uri": uri});
        let params = match &ask {
            Ask::Initialize => return Ok(()),
            Ask::Hover(spot) | Ask::Definition(spot) => {
                json!({"textDocument": doc, "position": at(spot)})
            }
            Ask::References(spot) => {
                json!({"textDocument": doc, "position": at(spot), "context": {"includeDeclaration": true}})
            }
            Ask::Hints(_) => {
                let lines = text.map_or(0, |text| text.lines().count());
                json!({"textDocument": doc, "range": {"start": {"line": 0, "character": 0}, "end": {"line": lines, "character": 0}}})
            }
            Ask::PullDiagnostics(path) => {
                let previous = self
                    .pulled
                    .get(path)
                    .and_then(|state| state.result_id.as_deref());
                let mut params = json!({"textDocument": doc});
                if let Some(previous) = previous
                    && let Some(fields) = params.as_object_mut()
                {
                    fields.insert("previousResultId".to_owned(), json!(previous));
                }
                params
            }
            Ask::Rename { spot, new_name } => {
                json!({"textDocument": doc, "position": at(spot), "newName": new_name})
            }
            Ask::Fixes(spot) => {
                json!({"textDocument": doc, "range": {"start": at(spot), "end": at(spot)}, "context": {"diagnostics": self.diagnostics.get(&spot.path).into_iter().flatten().collect::<Vec<_>>()}})
            }
        };
        server.call(ask, params)?;
        Ok(())
    }

    fn message(&mut self, serial: Generation, message: Value) -> Result<(), String> {
        if self
            .server
            .as_ref()
            .is_none_or(|server| server.generation != serial)
        {
            return Ok(());
        }
        match protocol::classify(message) {
            Incoming::Answer { id, result, code } => self.answer(id, result, code),
            Incoming::Ask { id, method, params } => {
                let Some(root) = self.root.clone() else {
                    return Ok(());
                };
                let registered = match method.as_str() {
                    "client/registerCapability" => Some(
                        self.server
                            .as_mut()
                            .ok_or("language server stopped".to_owned())
                            .and_then(|server| server.register(&params)),
                    ),
                    "client/unregisterCapability" => Some(
                        self.server
                            .as_mut()
                            .ok_or("language server stopped".to_owned())
                            .and_then(|server| server.unregister(&params)),
                    ),
                    _ => None,
                };
                let answer = match registered {
                    Some(Ok(())) => protocol::answer(id, Value::Null),
                    Some(Err(why)) => protocol::error(id, -32602, &why),
                    None => protocol::server_answer(id, &method, &params, &root),
                };
                let sent = self.server.as_mut().map(|server| server.send(&answer));
                match sent {
                    Some(Err(why)) => self.fail("server", why),
                    Some(Ok(())) | None => Ok(()),
                }
            }
            Incoming::Note { method, params } if method == "textDocument/publishDiagnostics" => {
                self.diagnosed(&params)
            }
            Incoming::Note { method, params } if method == "experimental/serverStatus" => {
                self.became_idle(&params)
            }
            Incoming::Note { .. } | Incoming::Other => Ok(()),
        }
    }

    fn answer(
        &mut self,
        id: RequestId,
        result: Result<Value, String>,
        code: Option<i64>,
    ) -> Result<(), String> {
        let Some(server) = self.server.as_mut() else {
            return Ok(());
        };
        let Some(pending) = server.pending.remove(&id) else {
            return Ok(());
        };
        if matches!(pending.ask, Ask::Initialize) {
            return self.started(&result);
        }
        server.stats.answered = server.stats.answered.saturating_add(1);
        server.stats.slowest = server.stats.slowest.max(pending.sent.elapsed());
        if code == Some(-32601) {
            server.unsupported.insert(pending.ask.method().to_owned());
            if let Ask::PullDiagnostics(path) = &pending.ask {
                let cached = self.diagnostics.get(path).cloned();
                let ready = !server.lang.quiescent() || server.idle;
                if ready && let Some(cached) = cached {
                    self.response = Some(Ok(Value::Array(cached)));
                    return Ok(());
                }
                self.waiting_diagnostic = Some(path.clone());
                self.diagnostic_started = Some(Instant::now());
                return Ok(());
            }
        }
        if server.lang.quiescent() && !server.idle {
            self.waiting_idle = Some((pending.ask, Instant::now()));
            return Ok(());
        }
        self.response = Some(match pending.ask {
            Ask::PullDiagnostics(path) => self.pull_answer(&path, result),
            ask => result.map(|value| match ask {
                Ask::Hover(_)
                | Ask::Definition(_)
                | Ask::References(_)
                | Ask::Hints(_)
                | Ask::Fixes(_)
                | Ask::Rename { .. } => value,
                Ask::Initialize | Ask::PullDiagnostics(_) => Value::Null,
            }),
        });
        Ok(())
    }

    fn pull_answer(&mut self, path: &str, result: Result<Value, String>) -> Result<Value, String> {
        let value = result?;
        let kind = value
            .get("kind")
            .and_then(Value::as_str)
            .ok_or("a diagnostic report has no kind")?;
        let result_id = value
            .get("resultId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        match kind {
            "full" => {
                let items = value
                    .get("items")
                    .and_then(Value::as_array)
                    .cloned()
                    .ok_or("a full diagnostic report has no items")?;
                self.pulled.insert(
                    path.to_owned(),
                    PullState {
                        result_id,
                        items: items.clone(),
                    },
                );
                self.pull_related(&value)?;
                Ok(Value::Array(items))
            }
            "unchanged" => {
                let state = self.pulled.get_mut(path).ok_or(
                    "the server reported unchanged diagnostics without a retained full report",
                )?;
                if result_id.is_some() {
                    state.result_id = result_id;
                }
                Ok(Value::Array(state.items.clone()))
            }
            other => Err(format!("unsupported diagnostic report kind {other}")),
        }
    }

    fn pull_related(&mut self, value: &Value) -> Result<(), String> {
        let Some(root) = self.root.clone() else {
            return Ok(());
        };
        let Some(related) = value.get("relatedDocuments").and_then(Value::as_object) else {
            return Ok(());
        };
        for (uri, report) in related {
            let Some(path) = protocol::path_of(uri).and_then(|abs| rel_of(&root, &abs)) else {
                continue;
            };
            let kind = report
                .get("kind")
                .and_then(Value::as_str)
                .ok_or("a related diagnostic report has no kind")?;
            let result_id = report
                .get("resultId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            match kind {
                "full" => {
                    let items = report
                        .get("items")
                        .and_then(Value::as_array)
                        .cloned()
                        .ok_or("a related full diagnostic report has no items")?;
                    self.pulled.insert(path, PullState { result_id, items });
                }
                "unchanged" => {
                    let state = self.pulled.get_mut(&path).ok_or(
                        "a related unchanged diagnostic report has no retained full report",
                    )?;
                    if result_id.is_some() {
                        state.result_id = result_id;
                    }
                }
                other => {
                    return Err(format!(
                        "unsupported related diagnostic report kind {other}"
                    ));
                }
            }
        }
        Ok(())
    }

    fn started(&mut self, result: &Result<Value, String>) -> Result<(), String> {
        match result {
            Ok(result) => {
                let Some(server) = self.server.as_mut() else {
                    return Ok(());
                };
                server.capabilities = result.get("capabilities").cloned().unwrap_or(Value::Null);
                server.stats.can = yi_lsp::model::can_do(result);
                server.sync = yi_lsp::model::sync_kind(result);
                server.state = State::Ready;
                let mut sent = server.send(&protocol::notification("initialized", json!({})));
                for out in std::mem::take(&mut server.held) {
                    if let Out::Call(ask, _) = &out
                        && !server.supports(ask)
                    {
                        self.response = Some(Err(format!(
                            "{} does not support {}",
                            server.lang.server(),
                            ask.method()
                        )));
                        continue;
                    }
                    sent = sent.and_then(|()| match out {
                        Out::Note(method, params) => {
                            server.send(&protocol::notification(method, params))
                        }
                        Out::Call(ask, params) => server.call(ask, params),
                    });
                }
                sent?;
                Ok(())
            }
            Err(why) => self.fail("server", format!("initialize failed: {why}")),
        }
    }

    fn diagnosed(&mut self, params: &Value) -> Result<(), String> {
        let Some(uri) = params.get("uri").and_then(Value::as_str) else {
            return Ok(());
        };
        let Some(abs) = protocol::path_of(uri) else {
            return Ok(());
        };
        let list = params
            .get("diagnostics")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let path = self
            .root
            .as_ref()
            .and_then(|root| rel_of(root, &abs))
            .unwrap_or_default();
        self.diagnostics.insert(path.clone(), list.clone());
        if let Some(version) = params.get("version").and_then(Value::as_i64) {
            self.diagnostic_versions
                .insert(path.clone(), DocumentVersion(version));
        } else {
            self.diagnostic_versions.remove(&path);
        }
        let ready = self
            .server
            .as_ref()
            .is_none_or(|server| !server.lang.quiescent() || server.idle);
        if ready && self.waiting_diagnostic.as_deref() == Some(path.as_str()) {
            self.waiting_diagnostic = None;
            self.diagnostic_started = None;
            self.response = Some(Ok(Value::Array(list)));
        }
        Ok(())
    }

    fn became_idle(&mut self, params: &Value) -> Result<(), String> {
        if params.get("quiescent").and_then(Value::as_bool) != Some(true) {
            return Ok(());
        }
        let Some(root) = self.root.clone() else {
            return Ok(());
        };
        let Some(server) = self.server.as_mut() else {
            return Ok(());
        };
        if !server.lang.quiescent() || std::mem::replace(&mut server.idle, true) {
            return Ok(());
        }
        let language = server.lang.id();
        let mut told = Vec::new();
        for (path, doc) in &mut server.docs {
            let Some(abs) = inside(&root, path) else {
                continue;
            };
            let uri = protocol::uri_of(&abs);
            doc.version = doc.version.next();
            let item = json!({"uri": uri, "languageId": language, "version": doc.version.0, "text": doc.text});
            told.push((
                json!({"textDocument": {"uri": uri}}),
                json!({"textDocument": item}),
            ));
        }
        let mut sent = Ok(());
        for (close, open) in told {
            sent = sent
                .and_then(|()| server.note("textDocument/didClose", close))
                .and_then(|()| server.note("textDocument/didOpen", open));
        }
        sent?;
        let waiting = self.waiting_idle.take().map(|(ask, _)| ask);
        if let Some(ask) = waiting {
            let abs = ask
                .path()
                .and_then(|path| inside(&root, path))
                .ok_or("the queried file left the working folder")?;
            self.ask(ask, &abs)?;
        }
        Ok(())
    }

    fn fail(&mut self, _name: &str, why: String) -> Result<(), String> {
        if let Some(server) = self.server.as_mut() {
            kill(&mut server.child);
            server.pending.clear();
            server.held.clear();
            server.state = State::Failed(why.clone());
        }
        self.waiting_idle = None;
        self.waiting_diagnostic = None;
        self.diagnostic_started = None;
        self.response = Some(Err(why));
        Ok(())
    }

    fn ended(&mut self, serial: Generation, end: End) -> Result<(), String> {
        if self
            .server
            .as_ref()
            .is_none_or(|server| server.generation != serial)
        {
            return Ok(());
        }
        let Some(server) = self.server.as_mut() else {
            return Ok(());
        };
        let waited = server.pending.len();
        let status = match &end {
            End::Read(ReadError::Eof) | End::Write(_) => reap(&mut server.child, GRACE),
            End::Read(_) => None,
        };
        let mut why = match (end, status) {
            (End::Read(ReadError::Eof) | End::Write(_), Some(status)) => exited(status),
            (End::Read(ReadError::Eof), None) => "closed its output".to_owned(),
            (End::Write(error), _) => format!("could not be written to: {error}"),
            (End::Read(error), _) => error.to_string(),
        };
        let said = status.and_then(|_| server.said.recv_timeout(GRACE).ok());
        if let Some(said) = said.filter(|said| !said.is_empty()) {
            why.push_str(&format!(": {said}"));
        }
        if waited > 0 {
            why.push_str(&format!(
                " while {waited} request{} waited",
                if waited == 1 { "" } else { "s" }
            ));
        }
        self.fail("server", why)
    }

    fn next_deadline(&self) -> Option<Instant> {
        let request = self.server.as_ref().and_then(|server| {
            server
                .pending
                .values()
                .filter_map(|pending| pending.due())
                .min()
        });
        let limit = if self
            .server
            .as_ref()
            .is_some_and(|server| server.lang.quiescent() && !server.idle)
        {
            yi_lsp::model::START
        } else {
            yi_lsp::model::TIMEOUT
        };
        let diagnostic = self
            .diagnostic_started
            .and_then(|started| started.checked_add(limit));
        let idle = self
            .waiting_idle
            .as_ref()
            .and_then(|(_, started)| started.checked_add(yi_lsp::model::START));
        [request, diagnostic, idle].into_iter().flatten().min()
    }

    fn expire(&mut self) -> Result<(), String> {
        let now = Instant::now();
        if self
            .waiting_idle
            .as_ref()
            .is_some_and(|(_, started)| started.elapsed() >= yi_lsp::model::START)
        {
            self.waiting_idle = None;
            self.response = Some(Err(
                "the language server did not become idle within 30 s".into()
            ));
            return Ok(());
        }
        let limit = if self
            .server
            .as_ref()
            .is_some_and(|server| server.lang.quiescent() && !server.idle)
        {
            yi_lsp::model::START
        } else {
            yi_lsp::model::TIMEOUT
        };
        if self
            .diagnostic_started
            .is_some_and(|started| started.elapsed() >= limit)
        {
            self.diagnostic_started = None;
            self.waiting_diagnostic = None;
            self.response = Some(Err(format!("no diagnostics within {} s", limit.as_secs())));
            return Ok(());
        }
        let Some(server) = self.server.as_mut() else {
            return Ok(());
        };
        let late: Vec<(RequestId, Ask)> = server
            .pending
            .iter()
            .filter(|(_, pending)| pending.due().is_some_and(|at| at <= now))
            .map(|(id, pending)| (*id, pending.ask.clone()))
            .collect();
        if late.is_empty() {
            return Ok(());
        }
        if late.iter().any(|(_, ask)| matches!(ask, Ask::Initialize)) {
            return self.fail("server", "it did not answer initialize within 30 s".into());
        }
        for (id, _) in &late {
            server.pending.remove(id);
            server.stats.late = server.stats.late.saturating_add(1);
            server.send(&protocol::notification(
                "$/cancelRequest",
                json!({"id": id.0}),
            ))?;
        }
        self.response = Some(Err("no answer within 10 s".into()));
        Ok(())
    }
}

impl Drop for LspService {
    fn drop(&mut self) {
        self.stop_all();
    }
}
