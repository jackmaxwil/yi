use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde_json::json;
use yi_lsp::admission::Permits;

use super::LspService;

const ADMISSION_WAIT: Duration = Duration::from_millis(250);

pub(super) enum AdmissionMode {
    Local(Arc<std::sync::Mutex<Permits>>),
    Daemon(PathBuf),
}

pub(super) struct Admission {
    pub(super) mode: AdmissionMode,
    pub(super) owner: String,
    pub(super) max_servers: usize,
    pub(super) held: bool,
}

static LOCAL_PERMITS: OnceLock<Arc<std::sync::Mutex<Permits>>> = OnceLock::new();
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

pub(super) fn local_permits() -> Arc<std::sync::Mutex<Permits>> {
    LOCAL_PERMITS
        .get_or_init(|| Arc::new(std::sync::Mutex::new(Permits::default())))
        .clone()
}

pub(super) fn next_owner() -> String {
    format!(
        "lsp:{}:{}",
        std::process::id(),
        NEXT_OWNER.fetch_add(1, Ordering::SeqCst)
    )
}

impl LspService {
    pub fn set_admission(&mut self, home: &Path, max_servers: usize) {
        self.distribution_home = Some(home.to_path_buf());
        self.admission.max_servers = max_servers.max(1);
        if std::env::var_os(yi_types::SERVED_WORKER_VAR).is_some() {
            self.admission.mode = AdmissionMode::Daemon(crate::reload::socket_for_home(home));
        }
        self.propagate_policy();
    }

    #[doc(hidden)]
    pub fn share_permits_for_test(&mut self, permits: Arc<std::sync::Mutex<Permits>>, max: usize) {
        self.admission.mode = AdmissionMode::Local(permits);
        self.admission.max_servers = max.max(1);
    }

    #[doc(hidden)]
    pub fn set_daemon_permits_for_test(&mut self, socket: PathBuf, max_servers: usize) {
        self.admission.mode = AdmissionMode::Daemon(socket);
        self.admission.max_servers = max_servers.max(1);
    }

    pub(super) fn admit(&mut self, root: &Path) -> Result<(), String> {
        if self.admission.held {
            return Ok(());
        }
        let deadline = Instant::now() + ADMISSION_WAIT;
        loop {
            let owner = self.admission.owner.clone();
            let root_text = root.to_string_lossy().into_owned();
            let max = self.admission.max_servers;
            let attempt = match &self.admission.mode {
                AdmissionMode::Local(permits) => {
                    let mut permits = permits
                        .lock()
                        .map_err(|_| "language permit lock failed".to_owned())?;
                    permits.acquire(owner, root_text, max).map_err(|busy| {
                        format!(
                            "{} language servers are already running (limit {busy_limit}); retry after {busy_retry} ms",
                            busy.count,
                            busy_limit = busy.limit,
                            busy_retry = busy.retry_after_ms
                        )
                    })
                }
                AdmissionMode::Daemon(socket) => {
                    let request = json!({"jsonrpc":"2.0","id":1,"method":yi_types::acp_method::LSP_PERMIT_METHOD,"params":{"owner":owner,"root":root_text,"action":"acquire","maxServers":max}});
                    match crate::reload::daemon_ask(
                        socket.as_path(),
                        &request.to_string(),
                        super::GRACE,
                    ) {
                        Ok(answer) if answer["admitted"] == true => Ok(()),
                        Ok(answer) => Err(format!(
                            "the daemon refused a language-server permit; retry after {} ms",
                            answer["retryAfterMs"].as_u64().unwrap_or(50)
                        )),
                        Err(why) => Err(why),
                    }
                }
            };
            match attempt {
                Ok(()) => {
                    self.admission.held = true;
                    return Ok(());
                }
                Err(why) if Instant::now() >= deadline => {
                    return Err(format!("{why}; the 250 ms admission wait is exhausted"));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    pub(super) fn release_admission(&mut self) {
        if !self.admission.held {
            return;
        }
        let owner = self.admission.owner.clone();
        match &self.admission.mode {
            AdmissionMode::Local(permits) => {
                if let Ok(mut permits) = permits.lock() {
                    permits.release(&owner);
                }
            }
            AdmissionMode::Daemon(socket) => {
                let root = self
                    .root
                    .as_ref()
                    .map_or_else(String::new, |root| root.to_string_lossy().into_owned());
                let request = json!({"jsonrpc":"2.0","id":1,"method":yi_types::acp_method::LSP_PERMIT_METHOD,"params":{"owner":owner,"root":root,"action":"release"}});
                let _released =
                    crate::reload::daemon_ask(socket.as_path(), &request.to_string(), super::GRACE);
            }
        }
        self.admission.held = false;
    }
}
