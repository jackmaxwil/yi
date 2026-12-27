use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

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
            return Err(SecretError::Refused(message));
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

    pub fn keep(&self, name: &str) -> Result<(), SecretError> {
        match self.request(&BrokerRequest::Keep {
            name: SecretName(name.to_owned()),
        })? {
            BrokerResponse::Stored => Ok(()),
            other => Err(SecretError::Refused(format!(
                "unexpected broker reply: {other:?}"
            ))),
        }
    }

    pub fn set_security_cli(&self, path: &Path) -> Result<(), SecretError> {
        match self.request(&BrokerRequest::SetSecurityCli {
            path: path.to_owned(),
        })? {
            BrokerResponse::Stored => Ok(()),
            other => Err(SecretError::Refused(format!(
                "unexpected broker reply: {other:?}"
            ))),
        }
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

struct BrokerState {
    values: BTreeMap<SecretName, SecretValue>,
    registry: SecretRegistry,
    path: PathBuf,
    home: PathBuf,
    security_cli: PathBuf,
}

impl BrokerState {
    fn load(home: &Path) -> Result<Self, SecretError> {
        let path = home.join(".yi/secrets.broker.json");
        let mut state = Self {
            values: BTreeMap::new(),
            security_cli: std::env::var_os("YI_SECURITY_CLI")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/usr/bin/security")),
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
        state.load_kept()?;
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

    fn load_kept(&mut self) -> Result<(), SecretError> {
        if !cfg!(target_os = "macos") {
            return Ok(());
        }
        let names: Vec<String> = self
            .registry
            .entries
            .iter()
            .filter(|(_, entry)| entry.custody != Custody::Never)
            .map(|(name, _)| name.0.clone())
            .collect();
        for name in names {
            let Ok(output) = yi_tools::command(&self.security_cli)
                .arg("find-generic-password")
                .arg("-s")
                .arg(keychain_service(&name))
                .arg("-w")
                .output()
            else {
                continue;
            };
            if !output.status.success() {
                continue;
            }
            let value = String::from_utf8_lossy(&output.stdout)
                .trim_end_matches('\n')
                .to_owned();
            if !value.is_empty() {
                self.values.insert(SecretName(name), SecretValue(value));
            }
        }
        Ok(())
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
                self.persist()?;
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
                self.persist()?;
                Ok(BrokerResponse::Stored)
            }
            BrokerRequest::Mask { text } => Ok(BrokerResponse::Masked {
                text: self.mask_text(&text),
            }),
            BrokerRequest::Names => Ok(BrokerResponse::Names {
                names: self.values.keys().cloned().collect(),
            }),
            BrokerRequest::Routes => Ok(BrokerResponse::Routes {
                entries: self.registry.entries.clone(),
            }),
            BrokerRequest::Keep { name } => self.keep_secret(&name),
            BrokerRequest::SetSecurityCli { path } => {
                self.security_cli = path;
                Ok(BrokerResponse::Stored)
            }
            BrokerRequest::Spawn { command, cwd } => self.spawn_command(&command, cwd),
        }
    }

    fn keep_secret(&self, name: &SecretName) -> Result<BrokerResponse, SecretError> {
        let Some(value) = self.values.get(name) else {
            return Err(SecretError::Refused(format!("no secret named {}", name.0)));
        };
        if self
            .registry
            .entries
            .get(name)
            .is_none_or(|entry| entry.custody == Custody::Never)
        {
            return Err(SecretError::Refused(format!("{} is not granted", name.0)));
        }
        if !self.security_cli.exists() {
            return Err(SecretError::Refused(
                "persistence uses the OS keychain and is available on macOS only".to_owned(),
            ));
        }
        let exe = std::env::current_exe()?;
        let mut child = yi_tools::command(&self.security_cli)
            .arg("add-generic-password")
            .arg("-s")
            .arg(format!("yi.secret.{}", name.0))
            .arg("-T")
            .arg(&exe)
            .arg("-w")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or_else(|| SecretError::Refused("security stdin is closed".to_owned()))?
            .write_all(value.expose().as_bytes())?;
        let output = child.wait_with_output()?;
        if !output.status.success() {
            return Err(SecretError::Refused(
                String::from_utf8_lossy(&output.stderr).to_string(),
            ));
        }
        let _ = self.audit("keep", &name.0, 0);
        Ok(BrokerResponse::Stored)
    }

    fn spawn_command(&self, command: &str, cwd: PathBuf) -> Result<BrokerResponse, SecretError> {
        let placeholders = regex::Regex::new(r"\{\{secret:([a-z0-9._-]+)\}\}")
            .map_err(|error| SecretError::Refused(error.to_string()))?;
        for captures in placeholders.captures_iter(command) {
            let name = SecretName(captures[1].to_owned());
            if !self.values.contains_key(&name) {
                return Err(SecretError::Refused(format!("no secret named {}", name.0)));
            }
        }
        if self.registry.entries.iter().any(|(name, entry)| {
            entry.custody == Custody::Wire
                && command.contains(&format!("{{{{secret:{}}}}}", name.0))
        }) {
            return Err(SecretError::Refused(
                "a wire secret must not be substituted; the broker adds the header".to_owned(),
            ));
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
        stream.set_read_timeout(Some(std::time::Duration::from_secs(10)))?;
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
        let (entry, value, host) = {
            let state = shared
                .lock()
                .map_err(|_| SecretError::Refused("broker lock poisoned".to_owned()))?;
            let Some(entry) = state.registry.entries.get(&SecretName(name.clone())) else {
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
            let Some(value) = state.values.get(&SecretName(name.clone())) else {
                return Ok((403, "text/plain".to_owned(), "no such secret".to_owned()));
            };
            (entry.clone(), value.clone(), host)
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
            .timeout(std::time::Duration::from_secs(60))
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
                let result = shared
                    .lock()
                    .map_err(|_| SecretError::Refused("broker lock poisoned".to_owned()));
                match result {
                    Ok(mut state) => match state.handle(request) {
                        Ok(response) => response,
                        Err(error) => BrokerResponse::Error {
                            message: error.to_string(),
                        },
                    },
                    Err(error) => BrokerResponse::Error {
                        message: error.to_string(),
                    },
                }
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

pub fn host_header(name: &str) -> (Option<String>, Option<String>) {
    match name.split('.').next().unwrap_or_default() {
        "github" => (
            Some("api.github.com".to_owned()),
            Some("Authorization: token {}".to_owned()),
        ),
        "slack" => (
            Some("slack.com".to_owned()),
            Some("Authorization: Bearer {}".to_owned()),
        ),
        "google" => (
            Some("generativelanguage.googleapis.com".to_owned()),
            Some("x-goog-api-key: {}".to_owned()),
        ),
        _ => (None, None),
    }
}

pub fn security_path() -> PathBuf {
    std::env::var_os("YI_SECURITY_CLI")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/bin/security"))
}

/// Writes one value to the OS keychain on stdin, never argv, so a process list shows no secret.
pub fn keychain_keep(name: &str, value: &str) -> Result<(), SecretError> {
    let exe = std::env::current_exe()?;
    let mut child = yi_tools::command(security_path())
        .arg("add-generic-password")
        .arg("-s")
        .arg(keychain_service(name))
        .arg("-T")
        .arg(&exe)
        .arg("-w")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or_else(|| SecretError::Refused("security stdin is closed".to_owned()))?
        .write_all(value.as_bytes())?;
    let output = child.wait_with_output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(SecretError::Refused(
        String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    ))
}

pub fn keychain_forget(name: &str) -> Result<bool, SecretError> {
    let output = yi_tools::command(security_path())
        .arg("delete-generic-password")
        .arg("-s")
        .arg(keychain_service(name))
        .output()?;
    if output.status.success() {
        return Ok(true);
    }
    let said = String::from_utf8_lossy(&output.stderr);
    if said.contains("could not be found") || said.contains("The specified item") {
        return Ok(false);
    }
    Err(SecretError::Refused(said.trim().to_owned()))
}
