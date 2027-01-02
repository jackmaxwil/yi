//! One language server's process: started in its own group, its pipes each on a thread,
//! the questions it owes, and how it is stopped.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::model::{
    End, Event, GRACE, Generation, LanguageRef, MORE_BINS, QUEUE, Registration, RequestId, Server,
    State, Stats,
};
use crate::protocol::{self, ReadError};

/// The most of one stderr line kept, in characters, and read, in bytes.
const SAID: usize = 240;
const LINE: u64 = 64 << 10;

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

    pub fn note(&mut self, method: &'static str, params: Value) -> Result<(), String> {
        self.send(&protocol::notification(method, params))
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
pub fn which(program: &str) -> Option<PathBuf> {
    if Path::new(program).is_absolute() {
        return Some(PathBuf::from(program)).filter(|at| at.is_file());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = |dir: &str| std::env::var_os("HOME").map(|home| Path::new(&home).join(dir));
    let found = std::env::split_paths(&path)
        .chain(home(".cargo/bin"))
        .chain(MORE_BINS.iter().map(PathBuf::from))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(program))
        .find(|at| at.is_file())?;
    let rustup = std::env::var_os("RUSTUP_HOME").map(PathBuf::from);
    Some(match rustup.or_else(|| home(".rustup")) {
        Some(rustup) => unproxied(found, &rustup.join("toolchains")),
        None => found,
    })
}

/// `found` itself, unless it is a rustup proxy: then that of the newest toolchain that has it, a
/// channel before any number, since the proxy fails where the folder's toolchain lacks it.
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
    let have = listed.map(|toolchain| toolchain.path().join("bin").join(program));
    let version = |at: &PathBuf| {
        let name = at.ancestors().nth(2).and_then(Path::file_name);
        let name = name.unwrap_or_default().to_string_lossy();
        let numbers = name.split(['.', '-']).map_while(|part| part.parse().ok());
        let numbers: Vec<u64> = numbers.collect();
        (numbers.is_empty(), numbers, at.clone())
    };
    let have = have.filter(|at| at.is_file());
    have.max_by_key(version).unwrap_or(found)
}

/// Opens a file that an agent can write. Invariant: a pipe put there would hold the open until
/// something writes to it, and one of these is opened while a person's question waits.
pub fn regular(at: &Path) -> io::Result<std::fs::File> {
    const NONBLOCK: i32 = if cfg!(target_os = "linux") { 0o4000 } else { 4 };
    let mut options = std::fs::OpenOptions::new();
    let file = options.read(true).custom_flags(NONBLOCK).open(at)?;
    match file.metadata()?.is_file() {
        true => Ok(file),
        false => Err(io::Error::other("this is not a regular file")),
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "a language server: started by absolute path with an argument list"
)]
pub fn command(program: &Path, root: &Path) -> Command {
    let mut command = Command::new(program);
    command.current_dir(root);
    // The project's own code runs under a server, and the model can write that code (#906).
    for variable in yi_types::child_dropped_vars() {
        command.env_remove(variable);
    }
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
    let reader = events.clone();
    let (tell, said) = sync_channel(1);
    let started = (thread::Builder::new())
        .spawn(move || write_loop(generation, stdin, &queue, &writer))
        .and_then(|_| thread::Builder::new().spawn(move || read_loop(generation, stdout, &reader)))
        .and_then(|_| thread::Builder::new().spawn(move || tell.send(last_line(stderr))));
    if let Err(why) = started {
        kill(&mut child);
        return Err(why);
    }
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
        next: crate::model::FIRST,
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
        "workDoneToken": "start",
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
    if let Err(why) = server.request("initialize", params) {
        kill(&mut server.child);
        return Err(io::Error::other(why));
    }
    Ok(server)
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
        next,
        generation,
        ..
    } = server;
    let shutdown = protocol::frame(&protocol::request(next, "shutdown", Value::Null));
    if to.try_send(shutdown).is_ok() && shutdown_answered((generation, next), events, deadline) {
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
            Ok(Event::Cmd(_) | Event::Ended(..)) => {}
        }
    }
}

/// Invariant: no `--` before the group, which dash's `kill` takes for a number and ends nothing; and
/// a second first, in which rust-analyzer or the next Yi ends its `cargo check` in another group.
const WATCH: &str = "read -r _; sleep 1; kill -KILL \"-$1\"";

/// Ends a server's whole group once this process is gone, however it went: its pipe closes then.
pub struct Watch(Child);

impl Watch {
    fn over(server: &Child) -> io::Result<Self> {
        let mut shell = command(Path::new("/bin/sh"), Path::new("/"));
        shell
            .args(["-c", WATCH, "sh"])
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
    // One that is over by itself leaves its helpers; one already reaped is gone, and its number
    // may be another's.
    if reap(child, Duration::ZERO).is_some() || matches!(child.try_wait(), Ok(Some(_))) {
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

    use crate::model::{Event, GRACE, Language};

    const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake/server.py");
    const TIMEOUT: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fake/shutdown-timeout.json"
    );

    /// Dies with 1.97.1 taken for newer than 1.100.0, or one with no such program picked.
    #[test]
    fn a_proxy_gives_way_to_the_newest_toolchain_that_has_the_program() -> Result<(), Box<dyn Error>>
    {
        let root = std::env::temp_dir().join(format!("yi-lsp-toolchains-{}", std::process::id()));
        let bin = |name: &str| root.join("toolchains").join(name).join("bin");
        let has = |at: std::path::PathBuf| {
            std::fs::create_dir_all(&at)?;
            std::fs::write(at.join("ra"), "")
        };
        std::fs::create_dir_all(root.join("proxy"))?;
        std::fs::write(root.join("proxy/rustup"), "")?;
        std::os::unix::fs::symlink("rustup", root.join("proxy/ra"))?;
        std::fs::create_dir_all(bin("1.101.0-é"))?;
        let newest = |name: &str| {
            has(bin(name))?;
            let found = super::unproxied(root.join("proxy/ra"), &root.join("toolchains"));
            Ok::<_, std::io::Error>(found == bin(name).join("ra"))
        };
        for name in ["1.97.1-é", "1.100.0-é", "stable-é"] {
            assert!(newest(name)?, "{name}");
        }
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }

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
            saves: false,
            extensions: &["rs"],
            program: "python3",
            args: &[FAKE, TIMEOUT],
            options: serde_json::Value::default,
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

    /// Dies with a provider key in what a project's build scripts read.
    #[test]
    fn a_server_is_started_without_a_provider_key() {
        let command = super::command(Path::new("/bin/cat"), Path::new("/"));
        let gone: Vec<_> = (command.get_envs())
            .filter_map(|(name, value)| value.is_none().then_some(name))
            .collect();
        assert!(gone.contains(&"ANTHROPIC_API_KEY".as_ref()), "{gone:?}");
        assert_eq!(gone.len(), yi_types::child_dropped_vars().count());
    }

    /// Dies with servers left on a Debian or Ubuntu machine by a worker that was killed.
    #[test]
    fn the_watch_ends_a_group_in_every_shell_a_system_calls_sh() -> Result<(), Box<dyn Error>> {
        use std::os::unix::process::CommandExt as _;
        for shell in ["/bin/sh", "/bin/dash", "/bin/bash", "/bin/zsh"] {
            if !Path::new(shell).is_file() {
                continue;
            }
            let mut server = super::command(Path::new("/bin/sleep"), Path::new("/"));
            let mut server = server.arg("60").process_group(0).spawn()?;
            let mut watch = super::command(Path::new(shell), Path::new("/"));
            watch.args(["-c", super::WATCH, "sh", &server.id().to_string()]);
            watch.stdin(std::process::Stdio::null()).status()?;
            let ended = super::reap(&mut server, Duration::from_secs(5));
            super::kill(&mut server);
            assert!(ended.is_some(), "{shell} ended nothing");
        }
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
}
