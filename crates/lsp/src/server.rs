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

    /// Sends a question whose answer the caller waits for by its id.
    pub fn request(&mut self, method: &str, params: Value) -> Result<RequestId, String> {
        let id = self.next;
        self.next = self.next.next();
        self.send(&protocol::request(id, method, params))?;
        Ok(id)
    }

    /// Whether the server takes `method` for a file of `language`, as it said at the start or since.
    pub fn can(&self, method: &str, language: &str) -> bool {
        // The rest of an item is offered in the options of the list it came in.
        let (list, rest) = match method {
            "completionItem/resolve" => ("textDocument/completion", true),
            "codeAction/resolve" => ("textDocument/codeAction", true),
            method => (method, false),
        };
        let provider = PROVIDERS.iter().find(|(known, _)| *known == list);
        let options = provider.and_then(|(_, key)| self.capabilities.get(*key));
        let since = self.registrations.get(list).into_iter().flatten();
        !self.unsupported.contains(method)
            && options
                .filter(|options| !options.is_null())
                .into_iter()
                .chain(since.map(|registration| &registration.options))
                .filter(|options| !rest || options["resolveProvider"] == true)
                .any(|options| capability_applies(options, language))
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
                            !options.is_null() && capability_applies(options, self.lang.id())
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
            .any(|registration| capability_applies(&registration.options, self.lang.id()))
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
        }
        self.registrations = staged;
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

/// Each question and what a server that takes it says it provides.
const PROVIDERS: [(&str, &str); 13] = [
    ("textDocument/inlayHint", "inlayHintProvider"),
    ("textDocument/hover", "hoverProvider"),
    ("textDocument/definition", "definitionProvider"),
    ("textDocument/references", "referencesProvider"),
    ("textDocument/rename", "renameProvider"),
    ("textDocument/codeAction", "codeActionProvider"),
    ("textDocument/completion", "completionProvider"),
    ("textDocument/signatureHelp", "signatureHelpProvider"),
    ("textDocument/formatting", "documentFormattingProvider"),
    (
        "textDocument/rangeFormatting",
        "documentRangeFormattingProvider",
    ),
    ("textDocument/documentSymbol", "documentSymbolProvider"),
    ("workspace/symbol", "workspaceSymbolProvider"),
    (crate::model::PULL, "diagnosticProvider"),
];

fn capability_applies(options: &Value, lang: &str) -> bool {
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
                    .is_none_or(|language| language == lang);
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
pub fn which(program: &str, root: &Path) -> Option<PathBuf> {
    find(program, root, |_| true)
}

/// [`which`] past every program the folder itself holds, however `PATH` came to name it.
pub fn which_outside(program: &str, root: &Path) -> Option<PathBuf> {
    find(program, root, |at| !of_folder(at, root))
}

/// Whether `at`, or the folder it is found in, is really under `root`.
pub fn of_folder(at: &Path, root: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let root = real(root);
    [Some(at), at.parent()]
        .into_iter()
        .flatten()
        .any(|path| real(path).starts_with(&root))
}

fn find(program: &str, root: &Path, takes: impl Fn(&Path) -> bool) -> Option<PathBuf> {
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
        .find(|at| at.is_file() && takes(at))?;
    Some(match rustup_home() {
        Some(rustup) => unproxied(found, &rustup, root),
        None => found,
    })
}

fn rustup_home() -> Option<PathBuf> {
    let set = std::env::var_os("RUSTUP_HOME").map(PathBuf::from);
    set.or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".rustup")))
}

/// The rustup toolchain a folder is worked on with: the one named in the environment, by the
/// nearest `rust-toolchain`, or by default. One named by a path is the project's own program.
fn toolchain(rustup: &Path, root: &Path) -> Option<String> {
    let named = |text: String, key: &str| {
        let value = |line: &str| {
            let (name, value) = line.split_once('=')?;
            let value = value.trim().trim_matches('"').to_owned();
            (name.trim() == key).then_some(value)
        };
        let whole = text.lines().next().filter(|_| text.lines().count() == 1);
        let whole = whole.filter(|line| !line.contains('=')).map(str::trim);
        text.lines().find_map(value).or(whole.map(str::to_owned))
    };
    let read = |at: PathBuf| std::fs::read_to_string(at).ok();
    let nearest = root.ancestors().find_map(|dir| {
        read(dir.join("rust-toolchain")).or_else(|| read(dir.join("rust-toolchain.toml")))
    });
    std::env::var("RUSTUP_TOOLCHAIN")
        .ok()
        .or_else(|| nearest.and_then(|text| named(text, "channel")))
        .or_else(|| named(read(rustup.join("settings.toml"))?, "default_toolchain"))
        .filter(|name| !name.is_empty() && !name.contains(['/', '\\']))
}

/// `found` itself, unless it is a rustup proxy: then the program from the folder's toolchain, or
/// from another that has it, since the proxy fails where the folder's toolchain lacks it.
pub fn unproxied(found: PathBuf, rustup: &Path, root: &Path) -> PathBuf {
    let real = std::fs::canonicalize(&found).ok();
    if real.as_deref().and_then(Path::file_name) != Some("rustup".as_ref()) {
        return found;
    }
    let Some(program) = found.file_name() else {
        return found;
    };
    let toolchains = rustup.join("toolchains");
    let wanted = toolchain(rustup, root).unwrap_or_default();
    let listed = std::fs::read_dir(&toolchains)
        .into_iter()
        .flatten()
        .flatten();
    let mut have: Vec<PathBuf> = listed
        .map(|toolchain| toolchain.path().join("bin").join(program))
        .filter(|at| at.is_file())
        .collect();
    // The folder's own sorts last; a name without its platform (`1.94.0`) is the start of one.
    have.sort_by_key(|at| {
        let own = at.strip_prefix(&toolchains).ok();
        let own = own.and_then(|own| own.to_str()?.strip_prefix(&wanted));
        (
            own.is_some_and(|rest| rest.starts_with(['/', '-'])) && !wanted.is_empty(),
            at.clone(),
        )
    });
    have.pop().unwrap_or(found)
}

#[allow(
    clippy::disallowed_methods,
    reason = "a language server: started by absolute path with an argument list"
)]
pub fn command(program: &Path, root: &Path) -> Command {
    let mut command = Command::new(program);
    command.current_dir(root);
    command
}

/// Starts a server in `root`, in its own process group, and sends it `initialize`.
pub fn start<C: Send + 'static>(
    lang: LanguageRef,
    mut command: Command,
    initialization_options: Value,
    root: &Path,
    generation: Generation,
    events: &SyncSender<Event<C>>,
    client_name: &str,
) -> io::Result<Server> {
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
    let watch = match Watch::over(&child) {
        Ok(watch) => watch,
        Err(why) => {
            kill(&mut child);
            return Err(why);
        }
    };
    let (to, queue) = sync_channel(QUEUE);
    let writer = events.clone();
    thread::spawn(move || write_loop(generation, stdin, &queue, &writer));
    let reader = events.clone();
    thread::spawn(move || read_loop(generation, stdout, &reader));
    let (tell, said) = sync_channel(1);
    thread::spawn(move || tell.send(last_line(stderr)));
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
        unsupported: std::collections::BTreeSet::new(),
        next: RequestId(1),
        pending: BTreeMap::new(),
        held: Vec::new(),
        docs: BTreeMap::new(),
        idle: false,
        said,
        _watch: watch,
    };
    let uri = protocol::uri_of(root);
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let params = json!({
        // Incident: a server asked to watch this process cannot see it from its box, and ended.
        "processId": null,
        "clientInfo": {"name": client_name},
        "rootUri": uri,
        "workspaceFolders": [{"uri": uri, "name": name}],
        "initializationOptions": initialization_options,
        "capabilities": {
            "general": {"positionEncodings": ["utf-16"]},
            "textDocument": {
                "synchronization": {"didSave": true},
                "hover": {"contentFormat": ["markdown", "plaintext"], "dynamicRegistration": true},
                "definition": {"linkSupport": true, "dynamicRegistration": true},
                "references": {"dynamicRegistration": true},
                "inlayHint": {},
                "completion": {
                    "contextSupport": true,
                    "completionItem": {"snippetSupport": false, "documentationFormat": ["markdown", "plaintext"],
                        "resolveSupport": {"properties": ["documentation", "detail", "additionalTextEdits"]}}
                },
                "signatureHelp": {"signatureInformation": {"documentationFormat": ["markdown", "plaintext"],
                    "parameterInformation": {"labelOffsetSupport": true}, "activeParameterSupport": true}},
                "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
                "formatting": {},
                "rangeFormatting": {},
                "rename": {},
                "publishDiagnostics": {"versionSupport": true},
                "diagnostic": {"dynamicRegistration": true, "relatedDocumentSupport": true},
                "codeAction": {"dataSupport": true, "resolveSupport": {"properties": ["edit"]}, "codeActionLiteralSupport": {"codeActionKind": {"valueSet": ["", "quickfix", "refactor", "source"]}}}
            },
            "workspace": {
                "workspaceFolders": true,
                "symbol": {},
                "diagnostics": {"refreshSupport": true},
                "didChangeWatchedFiles": {"dynamicRegistration": true},
                "workspaceEdit": {"documentChanges": true}
            },
            "experimental": {"serverStatusNotification": true}
        }
    });
    if let Err(why) = server.call(Ask::Initialize, params) {
        kill(&mut server.child);
        return Err(io::Error::other(why));
    }
    Ok(server)
}

/// The few variables a server in a folder nobody trusted is given: none that names a secret, and
/// the tools beside its own program ahead of whatever the folder would choose.
pub fn restricted_environment(
    lang: &LanguageRef,
    program: &Path,
    root: &Path,
) -> Vec<(OsString, OsString)> {
    let mut environment = kept_environment(lang, |key| std::env::var_os(key));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs = program.parent().map(Path::to_path_buf).into_iter();
    let dirs = dirs
        .chain(std::env::split_paths(&path))
        .chain(MORE_BINS.iter().map(PathBuf::from))
        .filter(|dir| dir.is_absolute() && !of_folder(dir, root));
    if let Ok(path) = std::env::join_paths(dirs) {
        environment.push(("PATH".into(), path));
    }
    let toolchain = program
        .parent()
        .and_then(Path::parent)
        .filter(|dir| dir.parent().and_then(Path::file_name) == Some("toolchains".as_ref()));
    let own = toolchain.and_then(Path::file_name).map(OsString::from);
    // Named even for a server from elsewhere: a proxy reads a `path` from the folder's own file.
    let named = own.or_else(|| Some(self::toolchain(&rustup_home()?, root)?.into()));
    environment.extend(named.map(|name| ("RUSTUP_TOOLCHAIN".into(), name)));
    environment
}

fn kept_environment(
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

/// Asks a server to shut down, waits for its answer, sends exit, and leaves nothing of its group.
pub fn close<C>(server: Server, events: &Receiver<Event<C>>) {
    let deadline = Instant::now()
        .checked_add(GRACE)
        .unwrap_or_else(Instant::now);
    let Server {
        mut child,
        to,
        state,
        next,
        generation,
        ..
    } = server;
    let shutdown = protocol::frame(&protocol::request(next, "shutdown", Value::Null));
    if !matches!(state, State::Failed(_))
        && to.try_send(shutdown).is_ok()
        && shutdown_answered((generation, next), events, deadline)
    {
        let _ = to.try_send(protocol::frame(&protocol::notification(
            "exit",
            Value::Null,
        )));
    }
    drop(to);
    let left = deadline.saturating_duration_since(Instant::now());
    let _status = reap(&mut child, left);
    kill(&mut child);
}

fn shutdown_answered<C>(
    asked: (Generation, RequestId),
    events: &Receiver<Event<C>>,
    deadline: Instant,
) -> bool {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        match events.recv_timeout(left) {
            Ok(Event::Message(from, message)) => {
                if let protocol::Incoming::Answer { id, .. } = protocol::classify(message)
                    && (from, id) == asked
                {
                    return true;
                }
            }
            Ok(Event::Ended(from, _)) if from == asked.0 => return false,
            Err(_) => return false,
            Ok(Event::Cmd(_) | Event::Ended(..) | Event::Done) => {}
        }
    }
}

/// Ends a server's whole group once this process is gone, however it went: its pipe closes then.
pub struct Watch(Child);

impl Watch {
    fn over(server: &Child) -> io::Result<Self> {
        let mut shell = command(Path::new("/bin/sh"), Path::new("/"));
        shell
            .args(["-c", "read -r _; kill -KILL -- \"-$1\"", "sh"])
            .arg(server.id().to_string())
            .env_clear()
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        shell.spawn().map(Self)
    }
}

/// Invariant: it goes before its pipe does, or it would end a group whose number is another's.
impl Drop for Watch {
    fn drop(&mut self) {
        let _gone = self.0.kill();
        let _reaped = self.0.wait();
    }
}

fn group_of(child: &Child) -> Option<rustix::process::Pid> {
    let id = i32::try_from(child.id()).ok()?;
    rustix::process::Pid::from_raw(id)
}

/// Waits up to `grace` for the child to exit on its own, and ends the helpers it left; its status
/// if it did. Invariant: while its own exit is unread no other process can have its number.
pub fn reap(child: &mut Child, grace: Duration) -> Option<ExitStatus> {
    use rustix::process::{WaitId, WaitidOptions, waitid};
    let deadline = Instant::now().checked_add(grace)?;
    let group = group_of(child)?;
    let look = WaitidOptions::EXITED | WaitidOptions::NOHANG | WaitidOptions::NOWAIT;
    loop {
        if let Ok(Some(_exited)) = waitid(WaitId::Pid(group), look) {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::Kill);
            return child.wait().ok();
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Kills the child's whole group, then reaps it.
pub fn kill(child: &mut Child) {
    // A child already reaped is gone, and its number may be another's.
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    if let Some(group) = group_of(child) {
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
        let mut command = super::command(Path::new("python3"), &root);
        command.args([FAKE, TIMEOUT]);
        let server = super::start(
            super::LanguageRef::Builtin(&LANGUAGE),
            command,
            serde_json::Value::Null,
            &root,
            super::Generation(1),
            &events,
            "yi-lsp-test",
        )?;
        let started = Instant::now();
        super::close(server, &inbox);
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
            "rust"
        ));
        assert!(super::capability_applies(
            &serde_json::json!({"documentSelector": null}),
            "rust"
        ));
        assert!(!super::capability_applies(
            &selector(serde_json::json!({"pattern": "src/**"})),
            "rust"
        ));
        assert!(!super::capability_applies(
            &serde_json::json!({"documentSelector": [{"language": "go"}]}),
            "rust"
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
        let environment = super::kept_environment(&super::LanguageRef::Builtin(&LANGUAGE), |key| {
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
