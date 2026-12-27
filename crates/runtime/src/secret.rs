use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use sha2::Digest;
use yi_types::secret::{
    BrokerRequest, BrokerResponse, Custody, RegistryEntry, SecretName, SecretRegistry, SecretValue,
};

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("HOME is not set")]
    NoHome,
    #[error("could not start the secret broker: {0}")]
    Spawn(String),
    #[error("secret broker I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("secret broker protocol failed: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the broker registry failed its hash check: {0}")]
    Registry(String),
    #[error("secret broker refused: {0}")]
    Refused(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

pub(crate) fn has_placeholder(command: &str) -> bool {
    command.contains("{{secret:")
}

impl From<String> for SecretError {
    fn from(value: String) -> Self {
        Self::Refused(value)
    }
}

pub struct SecretBroker {
    child: Mutex<Child>,
    port: u16,
    _running: Option<std::fs::File>,
}

impl SecretBroker {
    pub fn spawn(home: &Path) -> Result<Self, SecretError> {
        let exe = std::env::current_exe()?;
        Self::spawn_with(&exe, home)
    }

    pub fn spawn_with(exe: &Path, home: &Path) -> Result<Self, SecretError> {
        let mut child = yi_tools::command(exe)
            .arg("__broker")
            .env("HOME", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let port = {
            let stdout = child
                .stdout
                .as_mut()
                .ok_or_else(|| SecretError::Refused("broker stdout is closed".to_owned()))?;
            let mut line = String::new();
            BufReader::new(stdout).read_line(&mut line)?;
            match serde_json::from_str::<BrokerResponse>(&line)? {
                BrokerResponse::Ready { port } => port,
                other => {
                    return Err(SecretError::Refused(format!(
                        "unexpected broker greeting: {other:?}"
                    )));
                }
            }
        };
        Ok(Self {
            child: Mutex::new(child),
            port,
            _running: home
                .join(REGISTRY)
                .exists()
                .then(|| running(home))
                .flatten(),
        })
    }

    pub fn pid(&self) -> Result<u32, SecretError> {
        Ok(self
            .child
            .lock()
            .map_err(|_| SecretError::Refused("broker lock poisoned".to_owned()))?
            .id())
    }

    pub fn route(&self, name: &str) -> String {
        format!("http://127.0.0.1:{}/r/{name}", self.port)
    }

    fn request(&self, request: &BrokerRequest) -> Result<BrokerResponse, SecretError> {
        let mut child = self
            .child
            .lock()
            .map_err(|_| SecretError::Refused("broker lock poisoned".to_owned()))?;
        let stdin = child
            .stdin
            .as_mut()
            .ok_or_else(|| SecretError::Refused("broker stdin is closed".to_owned()))?;
        serde_json::to_writer(&mut *stdin, request)?;
        stdin.write_all(b"\n")?;
        stdin.flush()?;
        let stdout = child
            .stdout
            .as_mut()
            .ok_or_else(|| SecretError::Refused("broker stdout is closed".to_owned()))?;
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line)?;
        let response: BrokerResponse = serde_json::from_str(&line)?;
        if let BrokerResponse::Error { message } = response {
            // The broker words its own refusal with the same opening, and its tool ends in a newline.
            let said = message.trim_end();
            let said = said.strip_prefix("secret broker refused: ").unwrap_or(said);
            return Err(SecretError::Refused(said.to_owned()));
        }
        Ok(response)
    }

    pub fn put(&self, name: &str, value: &str) -> Result<(), SecretError> {
        let response = self.request(&BrokerRequest::Put {
            name: SecretName(name.to_owned()),
            value: SecretValue(value.to_owned()),
        })?;
        match response {
            BrokerResponse::Stored => Ok(()),
            other => Err(SecretError::Refused(format!(
                "unexpected broker reply: {other:?}"
            ))),
        }
    }

    pub fn mask(&self, text: &str) -> Result<String, SecretError> {
        let response = self.request(&BrokerRequest::Mask {
            text: text.to_owned(),
        })?;
        match response {
            BrokerResponse::Masked { text } => Ok(text),
            other => Err(SecretError::Refused(format!(
                "unexpected broker reply: {other:?}"
            ))),
        }
    }

    pub fn names(&self) -> Result<Vec<SecretName>, SecretError> {
        match self.request(&BrokerRequest::Names)? {
            BrokerResponse::Names { names } => Ok(names),
            other => Err(SecretError::Refused(format!(
                "unexpected broker reply: {other:?}"
            ))),
        }
    }

    pub fn routes(&self) -> Result<BTreeMap<SecretName, RegistryEntry>, SecretError> {
        match self.request(&BrokerRequest::Routes)? {
            BrokerResponse::Routes { entries } => Ok(entries),
            other => Err(SecretError::Refused(format!(
                "unexpected broker reply: {other:?}"
            ))),
        }
    }

    pub fn grant(
        &self,
        name: &str,
        custody: Custody,
        host: Option<String>,
        header: Option<String>,
    ) -> Result<(), SecretError> {
        let response = self.request(&BrokerRequest::Grant {
            name: SecretName(name.to_owned()),
            custody,
            host,
            header,
            method: None,
            path_prefix: None,
        })?;
        match response {
            BrokerResponse::Stored => Ok(()),
            other => Err(SecretError::Refused(format!(
                "unexpected broker reply: {other:?}"
            ))),
        }
    }

    pub fn rewrite_command(&self, command: &str) -> Result<String, SecretError> {
        let mut rewritten = command.to_owned();
        for (name, entry) in self.routes()? {
            if entry.custody != Custody::Wire {
                continue;
            }
            if rewritten.contains(&format!("{{{{secret:{}}}}}", name.0)) {
                return Err(SecretError::Refused(format!(
                    "a wire secret must not be substituted: {}",
                    name.0
                )));
            }
            let Some(host) = entry.host else {
                continue;
            };
            let needle = if host.starts_with("http://") || host.starts_with("https://") {
                host
            } else {
                format!("https://{host}")
            };
            if rewritten.contains(&needle) {
                rewritten = rewritten.replace(&needle, &self.route(&name.0));
            }
        }
        Ok(rewritten)
    }

    pub fn spawn_command(&self, command: &str, cwd: &Path) -> Result<SpawnOutput, SecretError> {
        let response = self.request(&BrokerRequest::Spawn {
            command: command.to_owned(),
            cwd: cwd.to_owned(),
        })?;
        match response {
            BrokerResponse::Spawn {
                status,
                stdout,
                stderr,
            } => Ok(SpawnOutput {
                status,
                stdout,
                stderr,
            }),
            other => Err(SecretError::Refused(format!(
                "unexpected broker reply: {other:?}"
            ))),
        }
    }

    pub fn grant_scoped(
        &self,
        name: &str,
        custody: Custody,
        host: Option<String>,
        header: Option<String>,
        method: Option<String>,
        path_prefix: Option<String>,
    ) -> Result<(), SecretError> {
        let response = self.request(&BrokerRequest::Grant {
            name: SecretName(name.to_owned()),
            custody,
            host,
            header,
            method,
            path_prefix,
        })?;
        match response {
            BrokerResponse::Stored => Ok(()),
            other => Err(SecretError::Refused(format!(
                "unexpected broker reply: {other:?}"
            ))),
        }
    }
}

impl Drop for SecretBroker {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

const REGISTRY: &str = ".yi/secrets.broker.json";

/// The registry on disk names what the keychain holds; a value pasted into a chat dies with it.
struct BrokerState {
    values: BTreeMap<SecretName, SecretValue>,
    registry: SecretRegistry,
    path: PathBuf,
    home: PathBuf,
}

impl BrokerState {
    fn load(home: &Path) -> Result<Self, SecretError> {
        let path = home.join(REGISTRY);
        let mut state = Self {
            values: BTreeMap::new(),
            registry: SecretRegistry {
                version: 1,
                entries: BTreeMap::new(),
                digest: String::new(),
            },
            path,
            home: home.to_owned(),
        };
        let raw = match std::fs::read(&state.path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(state),
            Err(error) => return Err(SecretError::Io(error)),
        };
        state.registry = serde_json::from_slice(&raw)?;
        if state.registry.version != 1 || state.registry.digest != digest(&state.registry.entries) {
            return Err(SecretError::Registry(state.path.display().to_string()));
        }
        Ok(state)
    }

    fn persist(&self) -> Result<(), SecretError> {
        if let Some(parent) = self.path.parent() {
            yi_session::create_owner_only_dir(parent)?;
        }
        let registry = SecretRegistry {
            version: 1,
            entries: self.registry.entries.clone(),
            digest: digest(&self.registry.entries),
        };
        let bytes = serde_json::to_vec_pretty(&registry)?;
        yi_session::replace_file(&self.path, &bytes)?;
        Ok(())
    }

    /// Whether `name` may be spent and its value is still in the keychain alone.
    fn unread(&self, name: &SecretName) -> bool {
        let entry = self.registry.entries.get(name);
        !self.values.contains_key(name)
            && entry.is_some_and(|entry| entry.custody != Custody::Never)
            && crate::roots::security_tool().exists()
    }

    fn mask_text(&self, text: &str) -> String {
        let mut values: Vec<(&SecretName, &SecretValue)> = self.values.iter().collect();
        values.sort_by_key(|(_, value)| std::cmp::Reverse(value.0.len()));
        let mut masked = text.to_owned();
        for (name, value) in values {
            if value.0.len() >= 8 {
                masked = masked.replace(value.expose(), &format!("{{{{secret:{}}}}}", name.0));
            }
        }
        masked
    }

    fn handle(&mut self, request: BrokerRequest) -> Result<BrokerResponse, SecretError> {
        match request {
            BrokerRequest::Put { name, value } => {
                self.values.insert(name.clone(), value);
                self.registry.entries.entry(name).or_default();
                Ok(BrokerResponse::Stored)
            }
            BrokerRequest::Grant {
                name,
                custody,
                host,
                header,
                method,
                path_prefix,
            } => {
                if !self.values.contains_key(&name) {
                    return Err(SecretError::Refused(format!("no secret named {}", name.0)));
                }
                self.registry.entries.insert(
                    name,
                    RegistryEntry {
                        custody,
                        host,
                        header,
                        method,
                        path_prefix,
                    },
                );
                Ok(BrokerResponse::Stored)
            }
            BrokerRequest::Mask { text } => Ok(BrokerResponse::Masked {
                text: self.mask_text(&text),
            }),
            BrokerRequest::Names => Ok(BrokerResponse::Names {
                names: (self.values.keys())
                    .chain(
                        self.registry
                            .entries
                            .keys()
                            .filter(|name| self.unread(name)),
                    )
                    .cloned()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            }),
            BrokerRequest::Routes => Ok(BrokerResponse::Routes {
                entries: self.registry.entries.clone(),
            }),
            BrokerRequest::Spawn { command, cwd } => self.spawn_command(&command, cwd),
        }
    }

    fn spawn_command(&self, command: &str, cwd: PathBuf) -> Result<BrokerResponse, SecretError> {
        if self.registry.entries.iter().any(|(name, entry)| {
            entry.custody == Custody::Wire
                && command.contains(&format!("{{{{secret:{}}}}}", name.0))
        }) {
            return Err(SecretError::Refused(
                "a wire secret must not be substituted; the broker adds the header".to_owned(),
            ));
        }
        let placeholders = regex::Regex::new(r"\{\{secret:([a-z0-9._-]+)\}\}")
            .map_err(|error| SecretError::Refused(error.to_string()))?;
        for captures in placeholders.captures_iter(command) {
            let name = SecretName(captures[1].to_owned());
            if !self.values.contains_key(&name) {
                return Err(SecretError::Refused(format!("no secret named {}", name.0)));
            }
        }
        let mut filled = command.to_owned();
        let mut spent = Vec::new();
        for (name, entry) in &self.registry.entries {
            if entry.custody != Custody::Box {
                continue;
            }
            if let Some(value) = self.values.get(name) {
                filled = filled.replace(&format!("{{{{secret:{}}}}}", name.0), value.expose());
                spent.push(name.0.clone());
            }
        }
        let sandbox = yi_tools::sandbox::Sandbox::for_workspace(&cwd, &self.home, None);
        let (program, args) = sandbox.wrap("bash", &["-c", &filled]);
        let mut process = yi_tools::command(program);
        process.args(args).current_dir(&cwd);
        let cancelled: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(|| false);
        let capture = yi_tools::run_captured(process, None, &cancelled, yi_tools::OUTPUT_CAP)?;
        let status = capture.exit_code.unwrap_or(-1);
        for name in &spent {
            let _ = self.audit("spawn", name, status);
        }
        Ok(BrokerResponse::Spawn {
            status,
            stdout: self.mask_text(&capture.stdout),
            stderr: self.mask_text(&capture.stderr),
        })
    }
}

fn digest(entries: &BTreeMap<SecretName, RegistryEntry>) -> String {
    let bytes = serde_json::to_vec(entries).unwrap_or_default();
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn route_client(mut stream: TcpStream, shared: Arc<Mutex<BrokerState>>) {
    let result = (|| -> Result<(u16, String, String), SecretError> {
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut first = String::new();
        reader.read_line(&mut first)?;
        let mut content_type = None;
        let mut length = 0_usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line)?;
            if line == "\r\n" || line == "\n" {
                break;
            }
            let lower = line.to_ascii_lowercase();
            if let Some(value) = lower.strip_prefix("content-length:") {
                length = value.trim().parse().unwrap_or(0);
            }
            if let Some(value) = lower.strip_prefix("content-type:") {
                content_type = Some(value.trim().to_owned());
            }
        }
        let mut body = vec![0_u8; length];
        reader.read_exact(&mut body)?;
        let mut parts = first.split_whitespace();
        let method = parts.next().unwrap_or("GET").to_owned();
        let target = parts.next().unwrap_or("/").to_owned();
        let route = target.strip_prefix("/r/").unwrap_or(target.as_str());
        let (name, path) = match route.split_once('/') {
            Some((name, path)) => (name.to_owned(), format!("/{path}")),
            None => (route.to_owned(), "/".to_owned()),
        };
        let secret = SecretName(name.clone());
        let (entry, host) = {
            let state = shared
                .lock()
                .map_err(|_| SecretError::Refused("broker lock poisoned".to_owned()))?;
            let Some(entry) = state.registry.entries.get(&secret) else {
                return Ok((403, "text/plain".to_owned(), "no such route".to_owned()));
            };
            if entry.custody != Custody::Wire {
                return Ok((403, "text/plain".to_owned(), "not a wire grant".to_owned()));
            }
            if entry
                .method
                .as_ref()
                .is_some_and(|allowed| allowed != &method)
            {
                return Ok((
                    403,
                    "text/plain".to_owned(),
                    "method not granted".to_owned(),
                ));
            }
            if entry
                .path_prefix
                .as_ref()
                .is_some_and(|prefix| !path.starts_with(prefix))
            {
                return Ok((403, "text/plain".to_owned(), "path not granted".to_owned()));
            }
            if path.split('/').any(|part| part == "..") {
                return Ok((400, "text/plain".to_owned(), "bad path".to_owned()));
            }
            let Some(host) = entry.host.clone() else {
                return Ok((403, "text/plain".to_owned(), "no host granted".to_owned()));
            };
            (entry.clone(), host)
        };
        if let Err(why) = ready(&shared, &secret) {
            return Ok((403, "text/plain".to_owned(), why.to_string()));
        }
        let value = (shared.lock())
            .map_err(|_| SecretError::Refused("broker lock poisoned".to_owned()))?
            .values
            .get(&secret)
            .cloned();
        let Some(value) = value else {
            return Ok((403, "text/plain".to_owned(), "no such secret".to_owned()));
        };
        let upstream = if host.starts_with("http://") || host.starts_with("https://") {
            format!("{host}{path}")
        } else {
            format!("https://{host}{path}")
        };
        let pem = crate::roots::system_pem()?;
        let roots = crate::roots::root_store(&pem)?;
        let config = crate::tls::client_config(roots)?;
        let agent = ureq::AgentBuilder::new()
            .tls_config(Arc::new(config))
            .try_proxy_from_env(false)
            .timeout(Duration::from_secs(60))
            .build();
        let mut request = agent.request(&method, &upstream);
        if let Some(header) = entry.header.as_ref() {
            let (name, template) = header
                .split_once(':')
                .ok_or_else(|| SecretError::Refused("bad header template".to_owned()))?;
            request = request.set(name.trim(), &template.replace("{}", value.expose()));
        }
        if let Some(content_type) = content_type {
            request = request.set("Content-Type", &content_type);
        }
        request = request.set("Accept", "application/json");
        let response = if body.is_empty() {
            request.call()
        } else {
            request.send_bytes(&body)
        };
        let response = match response {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(error) => {
                return Ok((502, "text/plain".to_owned(), error.to_string()));
            }
        };
        let status = response.status();
        let content_type = response
            .header("content-type")
            .unwrap_or("application/octet-stream")
            .to_owned();
        let text = response.into_string().map_err(SecretError::Io)?;
        let state = shared
            .lock()
            .map_err(|_| SecretError::Refused("broker lock poisoned".to_owned()))?;
        let _ = state.audit("route", &name, status.into());
        Ok((status, content_type, state.mask_text(&text)))
    })();
    let (status, content_type, body) = match result {
        Ok(result) => result,
        Err(error) => (500, "text/plain".to_owned(), error.to_string()),
    };
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        _ => "Response",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

impl BrokerState {
    fn audit(&self, operation: &str, name: &str, status: i32) -> std::io::Result<()> {
        let path = self.home.join(".yi/secrets.audit.jsonl");
        if let Some(parent) = path.parent() {
            yi_session::create_owner_only_dir(parent)?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.append(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path)?;
        let record = serde_json::json!({"operation": operation, "name": name, "status": status});
        serde_json::to_writer(&mut file, &record).map_err(std::io::Error::other)?;
        file.write_all(b"\n")
    }
}

/// Reads what `request`'s command is filled with, off the state lock, so a route still answers.
fn filling(shared: &Mutex<BrokerState>, request: &BrokerRequest) -> Result<(), SecretError> {
    let BrokerRequest::Spawn { command, .. } = request else {
        return Ok(());
    };
    let entries = (shared.lock())
        .map_err(|_| SecretError::Refused("broker lock poisoned".to_owned()))?
        .registry
        .entries
        .clone();
    (entries.iter())
        .filter(|(name, entry)| {
            entry.custody == Custody::Box && command.contains(&format!("{{{{secret:{}}}}}", name.0))
        })
        .try_for_each(|(name, _)| ready(shared, name))
}

pub fn broker_main() -> i32 {
    let Some(home) = std::env::var_os("HOME") else {
        eprintln!("yi __broker: HOME is not set");
        return 1;
    };
    let state = match BrokerState::load(Path::new(&home)) {
        Ok(state) => state,
        Err(error) => {
            eprintln!("yi __broker: {error}");
            return 1;
        }
    };
    let listener = match TcpListener::bind(("127.0.0.1", 0)) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("yi __broker: {error}");
            return 1;
        }
    };
    let port = match listener.local_addr() {
        Ok(address) => address.port(),
        Err(error) => {
            eprintln!("yi __broker: {error}");
            return 1;
        }
    };
    let shared = Arc::new(Mutex::new(state));
    let routes = Arc::clone(&shared);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let shared = Arc::clone(&routes);
            thread::spawn(move || route_client(stream, shared));
        }
    });
    let mut stdout = std::io::stdout();
    let greeting = serde_json::json!(BrokerResponse::Ready { port });
    if let Err(error) = serde_json::to_writer(&mut stdout, &greeting)
        .map_err(std::io::Error::other)
        .and_then(|()| stdout.write_all(b"\n"))
        .and_then(|()| stdout.flush())
    {
        eprintln!("yi __broker: {error}");
        return 1;
    }
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(error) => {
                eprintln!("yi __broker: {error}");
                return 1;
            }
        };
        let response = match serde_json::from_str::<BrokerRequest>(&line) {
            Ok(request) => {
                let answer = filling(&shared, &request).and_then(|()| {
                    let mut state = shared
                        .lock()
                        .map_err(|_| SecretError::Refused("broker lock poisoned".to_owned()))?;
                    state.handle(request)
                });
                answer.unwrap_or_else(|error| BrokerResponse::Error {
                    message: error.to_string(),
                })
            }
            Err(error) => BrokerResponse::Error {
                message: error.to_string(),
            },
        };
        let written = serde_json::to_writer(&mut stdout, &response)
            .map_err(std::io::Error::other)
            .and_then(|()| stdout.write_all(b"\n"))
            .and_then(|()| stdout.flush());
        if let Err(error) = written {
            eprintln!("yi __broker: {error}");
            return 1;
        }
    }
    0
}

pub fn keychain_service(name: &str) -> String {
    format!("yi.secret.{name}")
}

pub fn remember(
    home: &Path,
    name: &str,
    host: Option<String>,
    header: Option<String>,
) -> Result<(), SecretError> {
    let mut state = BrokerState::load(home)?;
    let custody = if host.is_some() {
        Custody::Wire
    } else {
        Custody::Box
    };
    state.registry.entries.insert(
        SecretName(name.to_owned()),
        RegistryEntry {
            custody,
            host,
            header,
            method: None,
            path_prefix: None,
        },
    );
    state.persist()
}

pub fn forget(home: &Path, name: &str) -> Result<bool, SecretError> {
    let mut state = BrokerState::load(home)?;
    let removed = state
        .registry
        .entries
        .remove(&SecretName(name.to_owned()))
        .is_some();
    if removed {
        state.persist()?;
    }
    Ok(removed)
}

pub fn remembered(home: &Path) -> Result<Vec<(String, Custody, Option<String>)>, SecretError> {
    let state = BrokerState::load(home)?;
    Ok(state
        .registry
        .entries
        .into_iter()
        .map(|(name, entry)| (name.0, entry.custody, entry.host))
        .collect())
}

/// The longest value kept. The tool's command line holds 4,095 bytes, and this one takes two hex
/// digits a byte; past its end the tool prints what it was given.
const VALUE_MAX: usize = 1024;

/// Keeps one value in the OS keychain, the whole command on the tool's stdin, so no process list
/// shows it. Incident: asked by `-w`, the tool reads the terminal when there is one, not its stdin.
pub fn keychain_keep(name: &str, value: &str) -> Result<(), SecretError> {
    let size = value.len();
    if size > VALUE_MAX {
        return Err(SecretError::Refused(format!(
            "a secret is at most {VALUE_MAX} bytes, and this one is {size}"
        )));
    }
    if !crate::roots::security_tool().exists() {
        return Err(SecretError::Refused(
            "persistence uses the OS keychain and is available on macOS only".to_owned(),
        ));
    }
    let hex = yi_types::pairing::hex(value.as_bytes());
    let plain = value.bytes().all(|byte| (b' '..=b'~').contains(&byte));
    let given = match plain && !value.starts_with(DIGITS) {
        true => format!("-X {hex}"),
        false => format!("-w {DIGITS}{hex}"),
    };
    let service = keychain_service(name);
    // Incident: kept for `yi` alone, by `-T`, macOS asked the person at each agent's read, since it
    // is the tool that reads. What the tool makes it may read, so any program of the person's may too.
    let line = format!("add-generic-password -a yi -s {service} {given}\n");
    may_ask_again(name);
    let kept = security(&["-i"], Some(line), ANSWER);
    kept.map(|_| ()).map_err(|why| {
        SecretError::Refused(match why.contains("already exists") {
            true => format!(
                "{name} is kept already, and Yi may ask the keychain for it again now. This value did not take its place: `yi secret rm {name}` removes the kept one, and then another can be given."
            ),
            false => why,
        })
    })
}

pub fn keychain_forget(name: &str) -> Result<bool, SecretError> {
    may_ask_again(name);
    let service = keychain_service(name);
    match security(&["delete-generic-password", "-s", &service], None, ANSWER) {
        Ok(_) => Ok(true),
        Err(why) if why.contains(MISSING) => Ok(false),
        Err(why) => Err(SecretError::Refused(why)),
    }
}

/// How long the person has to answer what the keychain asks, a little under the console's wait.
const ANSWER: Duration = Duration::from_secs(100);
/// How a reason opens when nobody answered, which is no refusal.
const UNANSWERED: &str = "no answer in ";
/// Of the item: a process with no keychain at all is told that a "default keychain" could not be.
const MISSING: &str = "item could not be found";
/// Opens a value kept as its digits: the tool prints one that is not plain ASCII as bare hex,
/// and a token that is hex itself would read the same.
const DIGITS: &str = "yi-hex:";

fn unanswered() -> String {
    format!("{UNANSWERED}{} seconds", ANSWER.as_secs())
}

/// Runs the keychain's tool, `line` on its stdin; what it printed, or why it refused.
fn security(args: &[&str], line: Option<String>, wait: Duration) -> Result<String, String> {
    let mut tool = yi_tools::command(crate::roots::security_tool());
    tool.args(args);
    let line = line.map(String::into_bytes);
    let ran = yi_tools::run_captured_until(tool, line, None, wait, yi_tools::OUTPUT_CAP)?;
    if ran.cancelled {
        return Err(unanswered());
    }
    if ran.exit_code == Some(0) {
        return Ok(ran.stdout);
    }
    let why = ran.stderr.lines().next().unwrap_or("it gave no reason");
    Err(why.rsplit(": ").next().unwrap_or(why).to_owned())
}

fn keychain_read(name: &str, wait: Duration) -> Result<SecretValue, String> {
    let service = keychain_service(name);
    let held = security(&["find-generic-password", "-s", &service, "-w"], None, wait)?;
    let held = held.strip_suffix('\n').unwrap_or(&held);
    let Some(digits) = held.strip_prefix(DIGITS) else {
        return Ok(SecretValue::new(held));
    };
    let byte = |at: usize| u8::from_str_radix(digits.get(at..at.saturating_add(2))?, 16).ok();
    let bytes: Option<Vec<u8>> = (0..digits.len()).step_by(2).map(byte).collect();
    let value = bytes.and_then(|bytes| String::from_utf8(bytes).ok());
    value
        .map(SecretValue)
        .ok_or_else(|| "it is not a value Yi kept".to_owned())
}

/// One file for each value the keychain refused, saying why. Every chat reads them, so one refusal
/// holds for all; the last Yi to end leaves them for the next to clear.
fn refusals(home: &Path) -> PathBuf {
    home.join(".yi/secrets.refused")
}

/// Held for as long as a Yi runs. One that finds no other running clears what was refused.
pub fn running(home: &Path) -> Option<std::fs::File> {
    yi_session::create_owner_only_dir(&home.join(".yi")).ok()?;
    let held = yi_session::try_lock_file(&home.join(".yi/secrets.lock")).ok()?;
    if held.is_ok() {
        let _none_were_refused = std::fs::remove_dir_all(refusals(home));
    }
    let held = held.unwrap_or_else(|others| others);
    held.lock_shared().ok()?;
    Some(held)
}

/// The person took `name` up by hand, so its next need may ask them.
fn may_ask_again(name: &str) {
    if let Some(home) = yi_tools::plugin::home() {
        let _none_was_refused = std::fs::remove_file(refusals(&home).join(name));
    }
}

/// A message of the person's own lets what they were asked while away be asked again. Agents that
/// go on alone send none: no question follows another while nobody is there to answer.
pub(crate) fn heard(message: &yi_types::message::AgentMessage) {
    if message.attribution() != yi_types::message::Attribution::User {
        return;
    }
    let refused = yi_tools::plugin::home().and_then(|home| std::fs::read_dir(refusals(&home)).ok());
    let asked = refused.into_iter().flatten();
    for file in asked.flatten().map(|entry| entry.path()) {
        if std::fs::read_to_string(&file).is_ok_and(|why| why.starts_with(UNANSWERED)) {
            let _may_ask_again = std::fs::remove_file(file);
        }
    }
}

/// Has the value of `name` read at its first need. Incident: read at each start, every secret put
/// a question on the person's screen; now one is asked at a time, and none again once refused.
fn ready(shared: &Mutex<BrokerState>, name: &SecretName) -> Result<(), SecretError> {
    let state = || {
        shared
            .lock()
            .map_err(|_| SecretError::Refused("broker lock poisoned".to_owned()))
    };
    let home = state()?.home.clone();
    if !state()?.unread(name) {
        return Ok(());
    }
    let (label, refused) = (&name.0, refusals(&home));
    let until = Instant::now() + ANSWER;
    // The system frees the lock of a reader that dies.
    let one_at_a_time = loop {
        match yi_session::try_lock_file(&refused.join(".lock"))? {
            Ok(held) => break Some(held),
            Err(_) if Instant::now() < until => thread::sleep(Duration::from_millis(50)),
            Err(_) => break None,
        }
    };
    if !state()?.unread(name) {
        return Ok(());
    }
    let refused = refused.join(label);
    let why = match std::fs::read_to_string(&refused) {
        Ok(why) => why,
        Err(_) if one_at_a_time.is_none() => unanswered(),
        Err(_) => match keychain_read(label, until.saturating_duration_since(Instant::now())) {
            Ok(value) => {
                state()?.values.insert(name.clone(), value);
                return Ok(());
            }
            Err(why) if why.contains(MISSING) => {
                forget(&home, label)?;
                state()?.registry.entries.remove(name);
                return Err(SecretError::Refused(format!(
                    "{label} is not in the keychain; the person can give it with /secret {label}"
                )));
            }
            Err(why) => {
                std::fs::write(&refused, &why)?;
                why
            }
        },
    };
    let again = match why.starts_with(UNANSWERED) {
        true => "Yi may ask again once the person sends a message".to_owned(),
        false => format!(
            "Yi asks for it again only once the person gives /secret {label} or starts Yi anew; `yi secret rm {label}` removes it"
        ),
    };
    Err(SecretError::Refused(format!(
        "the keychain did not give {label}: {}. {again}.",
        why.trim_end_matches('.')
    )))
}
