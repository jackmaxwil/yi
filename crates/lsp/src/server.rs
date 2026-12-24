//! One language server's process: started in its own group, its pipes each on a thread,
//! the questions it owes, and how it is stopped.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::model::{
    Ask, Doc, DocumentVersion, End, Event, GRACE, Generation, LanguageRef, MORE_BINS, Out, Pending,
    QUEUE, Registration, RequestId, Server, Shown, State, Stats, TrustProfile,
};
use crate::protocol::{self, ReadError};

/// The most of one stderr line kept, in characters, and read, in bytes.
const SAID: usize = 240;
const LINE: u64 = 64 << 10;
const INHERIT: &[&str] = &["HOME", "PATH", "TMPDIR", "LANG", "LC_ALL", "LC_CTYPE"];

impl Server {
    pub fn ready(&self) -> bool {
        matches!(self.state, State::Ready)
    }

    pub fn send(&mut self, message: &Value) -> Result<(), String> {
        match self.to.try_send(protocol::frame(message)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                Err(format!("more than {QUEUE} messages waited to be written"))
            }
            Err(TrySendError::Disconnected(_)) => Err("its input closed".to_owned()),
        }
    }

    pub fn hold(&mut self, out: Out) -> Result<(), String> {
        if self.held.len() >= QUEUE {
            return Err(format!("more than {QUEUE} messages waited for it to start"));
        }
        self.held.push(out);
        Ok(())
    }

    pub fn note(&mut self, method: &'static str, params: Value) -> Result<(), String> {
        if !self.ready() {
            return self.hold(Out::Note(method, params));
        }
        self.send(&protocol::notification(method, params))
    }

    /// Sends a question, cancelling any older one it supersedes.
    pub fn call(&mut self, ask: Ask, params: Value) -> Result<(), String> {
        self.held
            .retain(|out| !matches!(out, Out::Call(old, _) if ask.supersedes(old)));
        if !self.ready() && !matches!(ask, Ask::Initialize) {
            return self.hold(Out::Call(ask, params));
        }
        let moot: Vec<RequestId> = self
            .pending
            .iter()
            .filter(|(_, p)| ask.supersedes(&p.ask))
            .map(|(id, _)| *id)
            .collect();
        for id in moot {
            self.pending.remove(&id);
            self.send(&protocol::notification(
                "$/cancelRequest",
                json!({"id": id.0}),
            ))?;
        }
        let id = self.next;
        self.next = self.next.next();
        self.send(&protocol::request(id, ask.method(), params))?;
        self.pending.insert(
            id,
            Pending {
                ask,
                sent: Instant::now(),
            },
        );
        Ok(())
    }

    pub fn sync_document(&mut self, path: &str, uri: String, text: String) -> Result<bool, String> {
        let changed = self.docs.get(path).is_none_or(|doc| doc.text != text);
        if !changed {
            return Ok(false);
        }
        if self.docs.contains_key(path) {
            let (previous, version) = {
                let doc = self
                    .docs
                    .get_mut(path)
                    .ok_or("document disappeared during synchronization")?;
                (doc.text.clone(), doc.version.next())
            };
            let changes = protocol::document_changes(&previous, &text, self.sync);
            let params = json!({
                "textDocument": {"uri": uri, "version": version.0},
                "contentChanges": changes,
            });
            self.note("textDocument/didChange", params)?;
            if let Some(doc) = self.docs.get_mut(path) {
                doc.text = text;
                doc.version = version;
            }
            return Ok(true);
        }
        let item = json!({"textDocument": {"uri": uri, "languageId": self.lang.id(), "version": 1, "text": text}});
        self.docs.insert(
            path.to_owned(),
            Doc {
                version: DocumentVersion(1),
                text,
            },
        );
        if let Err(why) = self.note("textDocument/didOpen", item) {
            self.docs.remove(path);
            return Err(why);
        }
        Ok(true)
    }

    pub fn supports(&self, ask: &Ask) -> bool {
        if matches!(ask, Ask::Initialize) {
            return true;
        }
        if self.unsupported.contains(ask.method()) {
            return false;
        }
        let feature = match ask {
            Ask::Initialize => return true,
            Ask::Hover(_) => "Hover",
            Ask::Definition(_) => "Go to definition",
            Ask::References(_) => "Find references",
            Ask::Hints(_) => "Type hints",
            Ask::Fixes(_) => "Quick fixes",
            Ask::Rename { .. } => "Rename",
            Ask::PullDiagnostics(_) => {
                let advertised =
                    self.capabilities
                        .get("diagnosticProvider")
                        .is_some_and(|options| {
                            !options.is_null() && capability_applies(options, &self.lang)
                        });
                return advertised || self.dynamic_supports(ask);
            }
        };
        self.stats.can.contains(&feature) || self.dynamic_supports(ask)
    }

    fn dynamic_supports(&self, ask: &Ask) -> bool {
        self.registrations
            .get(ask.method())
            .into_iter()
            .flatten()
            .any(|registration| capability_applies(&registration.options, &self.lang))
    }

    pub fn register(&mut self, params: &Value) -> Result<(), String> {
        let registrations = params
            .get("registrations")
            .and_then(Value::as_array)
            .ok_or("registrations must be an array")?;
        let mut staged = self.registrations.clone();
        let mut registered = Vec::new();
        for registration in registrations {
            let id = registration
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty() && id.len() <= 256)
                .ok_or("a registration id must be 1 to 256 bytes")?;
            let method = registration
                .get("method")
                .and_then(Value::as_str)
                .filter(|method| !method.is_empty() && method.len() <= 256)
                .ok_or("a registration method must be 1 to 256 bytes")?;
            let options = registration
                .get("registerOptions")
                .cloned()
                .unwrap_or(Value::Null);
            let entries = staged.entry(method.to_owned()).or_default();
            entries.retain(|held| held.id != id);
            entries.push(Registration {
                id: id.to_owned(),
                options,
            });
            registered.push(method.to_owned());
            let total = staged.values().map(Vec::len).sum::<usize>();
            if total > QUEUE {
                return Err(format!("more than {QUEUE} dynamic registrations"));
            }
        }
        self.registrations = staged;
        for method in registered {
            self.unsupported.remove(&method);
        }
        Ok(())
    }

    pub fn unregister(&mut self, params: &Value) -> Result<(), String> {
        let registrations = params
            .get("unregisterations")
            .and_then(Value::as_array)
            .ok_or("unregisterations must be an array")?;
        let mut staged = self.registrations.clone();
        let mut unregistered = Vec::new();
        for registration in registrations {
            let id = registration
                .get("id")
                .and_then(Value::as_str)
                .ok_or("an unregistration needs an id")?;
            let method = registration
                .get("method")
                .and_then(Value::as_str)
                .ok_or("an unregistration needs a method")?;
            let remove = staged.get_mut(method).map(|entries| {
                entries.retain(|held| held.id != id);
                entries.is_empty()
            });
            if remove == Some(true) {
                staged.remove(method);
            }
            unregistered.push(method.to_owned());
        }
        self.registrations = staged;
        for method in unregistered {
            self.unsupported.insert(method);
        }
        Ok(())
    }

    pub fn shown(&self) -> Shown<'_> {
        match &self.state {
            State::Starting => Shown::Starting,
            State::Ready => Shown::Ready(&self.stats),
            State::Failed(why) => Shown::Failed(why, &self.stats),
        }
    }
}

fn capability_applies(options: &Value, lang: &LanguageRef) -> bool {
    match options {
        Value::Bool(enabled) => *enabled,
        Value::Null => true,
        Value::Object(_) => {
            let Some(selectors) = options.get("documentSelector") else {
                return true;
            };
            if selectors.is_null() {
                return true;
            }
            let Some(selectors) = selectors.as_array() else {
                return false;
            };
            selectors.iter().any(|selector| {
                let language = selector
                    .get("language")
                    .and_then(Value::as_str)
                    .is_none_or(|language| language == lang.id());
                let file = selector
                    .get("scheme")
                    .and_then(Value::as_str)
                    .is_none_or(|scheme| scheme == "file");
                // Invariant: a selector this engine cannot evaluate enables nothing; a glob never widens to every file.
                let understood = selector.get("pattern").is_none();
                language && file && understood
            })
        }
        _ => false,
    }
}

/// The program on `PATH`, then in `~/.cargo/bin` and [`MORE_BINS`], past a rustup proxy
/// ([`unproxied`]); never a shell lookup.
pub fn which(program: &str) -> Option<PathBuf> {
    if Path::new(program).is_absolute() {
        return Path::new(program).is_file().then(|| PathBuf::from(program));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let cargo = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo/bin"));
    let found = std::env::split_paths(&path)
        .chain(cargo)
        .chain(MORE_BINS.iter().map(PathBuf::from))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(program))
        .find(|at| at.is_file())?;
    let rustup = std::env::var_os("RUSTUP_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".rustup")));
    Some(match rustup {
        Some(rustup) => unproxied(found, &rustup.join("toolchains")),
        None => found,
    })
}

/// `found` itself, unless it is a rustup proxy: then the program from a toolchain in
/// `toolchains` that has it, since the proxy fails where the folder's toolchain lacks it.
pub fn unproxied(found: PathBuf, toolchains: &Path) -> PathBuf {
    let real = std::fs::canonicalize(&found).ok();
    if real.as_deref().and_then(Path::file_name) != Some("rustup".as_ref()) {
        return found;
    }
    let Some(program) = found.file_name() else {
        return found;
    };
    let listed = std::fs::read_dir(toolchains)
        .into_iter()
        .flatten()
        .flatten();
    let mut have: Vec<PathBuf> = listed
        .map(|toolchain| toolchain.path().join("bin").join(program))
        .filter(|at| at.is_file())
        .collect();
    // ponytail: the last toolchain by name; the folder's own toolchain if versions clash.
    have.sort();
    have.pop().unwrap_or(found)
}

/// Starts a server in `root`, in its own process group, and sends it `initialize`.
#[allow(
    clippy::disallowed_methods,
    reason = "a language server: started by absolute path with an argument list"
)]
pub fn start<C: Send + 'static>(
    lang: crate::model::LanguageRef,
    program: &Path,
    root: &Path,
    generation: Generation,
    events: &SyncSender<Event<C>>,
    client_name: &str,
    trust: TrustProfile,
) -> io::Result<Server> {
    let mut command = Command::new(program);
    command.args(lang.args()).current_dir(root);
    if matches!(trust, TrustProfile::Convenient) {
        command.envs(std::env::vars_os());
    } else {
        command
            .env_clear()
            .envs(restricted_environment(&lang, |key: &str| {
                std::env::var_os(key)
            }));
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()?;
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        kill(&mut child);
        return Err(io::Error::other("its pipes were not made"));
    };
    let (to, queue) = sync_channel(QUEUE);
    let writer = events.clone();
    thread::spawn(move || write_loop(generation, stdin, &queue, &writer));
    let reader = events.clone();
    thread::spawn(move || read_loop(generation, stdout, &reader));
    let (tell, said) = sync_channel(1);
    thread::spawn(move || tell.send(last_line(stderr)));
    let initialization_options = lang.options(trust);
    let mut server = Server {
        lang,
        generation,
        child,
        to,
        state: State::Starting,
        sync: crate::model::SyncKind::Full,
        stats: Stats::default(),
        capabilities: Value::Null,
        registrations: BTreeMap::new(),
        registrations_settled: false,
        unsupported: std::collections::BTreeSet::new(),
        next: RequestId(1),
        pending: BTreeMap::new(),
        held: Vec::new(),
        docs: BTreeMap::new(),
        idle: false,
        said,
    };
    let uri = protocol::uri_of(root);
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let params = json!({
        "processId": std::process::id(),
        "clientInfo": {"name": client_name},
        "rootUri": uri,
        "workspaceFolders": [{"uri": uri, "name": name}],
        "initializationOptions": initialization_options,
        "capabilities": {
            "general": {"positionEncodings": ["utf-16"]},
            "textDocument": {
                "synchronization": {"didSave": false},
                "hover": {"contentFormat": ["markdown", "plaintext"], "dynamicRegistration": true},
                "definition": {"linkSupport": true, "dynamicRegistration": true},
                "references": {"dynamicRegistration": true},
                "inlayHint": {},
                "publishDiagnostics": {},
                "diagnostic": {"dynamicRegistration": true, "relatedDocumentSupport": true},
                "codeAction": {"codeActionLiteralSupport": {"codeActionKind": {"valueSet": ["", "quickfix", "refactor", "source"]}}}
            },
            "workspace": {"workspaceFolders": true},
            "experimental": {"serverStatusNotification": true}
        }
    });
    if let Err(why) = server.call(Ask::Initialize, params) {
        kill(&mut server.child);
        return Err(io::Error::other(why));
    }
    Ok(server)
}

fn restricted_environment(
    lang: &LanguageRef,
    var: impl Fn(&str) -> Option<OsString>,
) -> Vec<(OsString, OsString)> {
    let mut environment = Vec::new();
    let inherited = lang.inherit();
    for key in INHERIT
        .iter()
        .copied()
        .chain(inherited.iter().map(String::as_str))
    {
        if let Some(value) = var(key) {
            environment.push((OsString::from(key), value));
        }
    }
    environment.extend(
        lang.offline(TrustProfile::Restricted)
            .into_iter()
            .map(|(key, value)| (OsString::from(key), OsString::from(value))),
    );
    environment
}

pub fn read_loop<C: Send + 'static>(
    generation: Generation,
    stdout: ChildStdout,
    events: &SyncSender<Event<C>>,
) {
    let mut from = BufReader::new(stdout);
    loop {
        match protocol::read_message(&mut from) {
            Ok(message) => {
                if events.send(Event::Message(generation, message)).is_err() {
                    return;
                }
            }
            Err(ReadError::NotJson) => {}
            Err(error) => {
                let _ = events.send(Event::Ended(generation, End::Read(error)));
                return;
            }
        }
    }
}

/// The last line with words that `stderr` gave before it closed, cut to [`SAID`] characters.
fn last_line(stderr: ChildStderr) -> String {
    let mut from = BufReader::new(stderr);
    let (mut line, mut last) = (Vec::new(), String::new());
    loop {
        line.clear();
        match (&mut from).take(LINE).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return last,
            Ok(_) => {
                let words = String::from_utf8_lossy(&line);
                if !words.trim().is_empty() {
                    last = words.trim().chars().take(SAID).collect();
                }
            }
        }
    }
}

/// Writes what the source queues; the server's stdin closes when the queue's sender goes.
pub fn write_loop<C: Send + 'static>(
    generation: Generation,
    mut stdin: ChildStdin,
    queue: &Receiver<Vec<u8>>,
    events: &SyncSender<Event<C>>,
) {
    for bytes in queue {
        if let Err(error) = stdin.write_all(&bytes).and_then(|()| stdin.flush()) {
            let _ = events.send(Event::Ended(generation, End::Write(error)));
            return;
        }
    }
}

/// Asks each server to shut down, waits for its answer, sends exit, and kills only on timeout.
pub fn stop<C>(servers: Vec<Server>, events: &Receiver<Event<C>>) {
    let deadline = Instant::now()
        .checked_add(GRACE)
        .unwrap_or_else(Instant::now);
    let mut children = Vec::new();
    for server in servers {
        let Server {
            child,
            to,
            state,
            next,
            ..
        } = server;
        if !matches!(state, State::Failed(_))
            && to
                .try_send(protocol::frame(&protocol::request(
                    next,
                    "shutdown",
                    Value::Null,
                )))
                .is_ok()
            && shutdown_answered(next, events, deadline)
        {
            let _ = to.try_send(protocol::frame(&protocol::notification(
                "exit",
                Value::Null,
            )));
        }
        drop(to);
        children.push(child);
    }
    for mut child in children {
        let left = deadline.saturating_duration_since(Instant::now());
        if reap(&mut child, left).is_none() {
            kill(&mut child);
        }
    }
}

fn shutdown_answered<C>(id: RequestId, events: &Receiver<Event<C>>, deadline: Instant) -> bool {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        match events.recv_timeout(left) {
            Ok(Event::Message(_, message)) => {
                if let protocol::Incoming::Answer { id: answered, .. } = protocol::classify(message)
                    && answered == id
                {
                    return true;
                }
            }
            Ok(Event::Ended(_, _) | Event::Done) | Err(_) => return false,
            Ok(Event::Cmd(_)) => {}
        }
    }
}

/// Waits up to `grace` for the child to exit on its own; its status if it did.
pub fn reap(child: &mut Child, grace: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now().checked_add(grace)?;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Kills the child's whole group, then reaps it.
pub fn kill(child: &mut Child) {
    let group = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw);
    if let Some(group) = group {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::Kill);
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn exited(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exited with code {code}"),
        (None, Some(signal)) => format!("was stopped by signal {signal}"),
        (None, None) => "exited".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::path::Path;
    use std::sync::mpsc::sync_channel;
    use std::time::{Duration, Instant};

    use crate::model::{Event, GRACE, Language, TrustProfile};

    const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake/server.py");
    const TIMEOUT: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fake/shutdown-timeout.json"
    );

    #[test]
    fn a_server_that_ignores_shutdown_is_killed_after_grace_without_an_exit_message()
    -> Result<(), Box<dyn Error>> {
        let root = std::env::temp_dir().join(format!("yi-lsp-shutdown-{}", std::process::id()));
        std::fs::create_dir_all(&root)?;
        let (events, inbox) = sync_channel::<Event<()>>(256);
        const LANGUAGE: Language = Language {
            server: "shutdown-timeout",
            language: "Rust",
            id: "rust",
            quiescent: false,
            extensions: &["rs"],
            program: "python3",
            args: &[FAKE, TIMEOUT],
            inherit: &[],
            offline: |_| &[],
            options: |_| serde_json::Value::default(),
        };
        let server = super::start(
            super::LanguageRef::Builtin(&LANGUAGE),
            Path::new("python3"),
            &root,
            super::Generation(1),
            &events,
            "yi-lsp-test",
            TrustProfile::Restricted,
        )?;
        let started = Instant::now();
        super::stop(vec![server], &inbox);
        let elapsed = started.elapsed();
        assert!(
            elapsed >= GRACE,
            "stop returned before the grace period: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "stop did not reap: {elapsed:?}"
        );
        let methods = std::fs::read_to_string(root.join(".fake.methods"))?;
        assert!(!methods.lines().any(|method| method == "exit"), "{methods}");
        Ok(())
    }

    #[test]
    fn a_selector_with_an_unknown_glob_does_not_widen_a_registration() {
        const LANGUAGE: Language = Language {
            server: "selector-test",
            language: "Rust",
            id: "rust",
            quiescent: false,
            extensions: &["rs"],
            program: "unused",
            args: &[],
            inherit: &[],
            offline: |_| &[],
            options: |_| serde_json::Value::default(),
        };
        let selector = |extra: serde_json::Value| {
            let mut filter = serde_json::Map::new();
            filter.insert("language".to_owned(), serde_json::json!("rust"));
            filter.insert("scheme".to_owned(), serde_json::json!("file"));
            if let Some(fields) = extra.as_object() {
                filter.extend(fields.clone());
            }
            serde_json::json!({"documentSelector": [filter]})
        };
        assert!(super::capability_applies(
            &selector(serde_json::json!({})),
            &super::LanguageRef::Builtin(&LANGUAGE)
        ));
        assert!(super::capability_applies(
            &serde_json::json!({"documentSelector": null}),
            &super::LanguageRef::Builtin(&LANGUAGE)
        ));
        assert!(!super::capability_applies(
            &selector(serde_json::json!({"pattern": "src/**"})),
            &super::LanguageRef::Builtin(&LANGUAGE)
        ));
        assert!(!super::capability_applies(
            &serde_json::json!({"documentSelector": [{"language": "go"}]}),
            &super::LanguageRef::Builtin(&LANGUAGE)
        ));
    }

    #[test]
    fn restricted_launch_keeps_only_named_environment_and_applies_offline_overrides() {
        fn offline(_: TrustProfile) -> &'static [(&'static str, &'static str)] {
            &[("GOPROXY", "off")]
        }
        const LANGUAGE: Language = Language {
            server: "environment-test",
            language: "Go",
            id: "go",
            quiescent: false,
            extensions: &["go"],
            program: "unused",
            args: &[],
            inherit: &["CARGO_HOME"],
            offline,
            options: |_| serde_json::Value::default(),
        };
        let environment =
            super::restricted_environment(&super::LanguageRef::Builtin(&LANGUAGE), |key| {
                matches!(
                    key,
                    "HOME" | "CARGO_HOME" | "AWS_SECRET_ACCESS_KEY" | "GOPROXY"
                )
                .then(|| std::ffi::OsString::from(key))
            });
        let value = |wanted: &str| {
            environment
                .iter()
                .rev()
                .find(|(key, _)| key == wanted)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(value("CARGO_HOME"), Some("CARGO_HOME".into()));
        assert_eq!(value("HOME"), Some("HOME".into()));
        assert_eq!(value("GOPROXY"), Some("off".into()));
        assert_eq!(value("AWS_SECRET_ACCESS_KEY"), None);
    }
}
