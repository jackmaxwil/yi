use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::json;
use yi_lsp::admission::Permits;
use yi_types::acp_method::LSP_PERMIT_METHOD;

const ADMISSION_WAIT: Duration = Duration::from_millis(250);
const ASK: Duration = Duration::from_secs(2);

/// How many language servers may run, counted by the daemon where one answers, else here.
#[derive(Clone)]
pub struct Admission {
    here: Arc<Mutex<Permits>>,
    daemon: Option<PathBuf>,
    most: usize,
}

/// One running server's place under the limit, given back when it is dropped.
pub(super) struct Permit {
    here: Arc<Mutex<Permits>>,
    daemon: Option<PathBuf>,
    owner: String,
    root: String,
}

impl Admission {
    #[doc(hidden)]
    pub fn local(most: usize) -> Self {
        Self::counted(Arc::default(), most)
    }

    #[doc(hidden)]
    pub fn counted(permits: Arc<Mutex<Permits>>, most: usize) -> Self {
        Self {
            here: permits,
            daemon: None,
            most: most.max(1),
        }
    }

    #[doc(hidden)]
    pub fn daemon(socket: PathBuf, most: usize) -> Self {
        Self {
            here: Arc::default(),
            daemon: Some(socket),
            most: most.max(1),
        }
    }

    pub(super) fn of(home: &Path, most: usize) -> Self {
        match std::env::var_os(yi_types::SERVED_WORKER_VAR) {
            Some(_) => Self::daemon(crate::reload::socket_for_home(home), most),
            None => Self::local(most),
        }
    }

    pub(super) fn admit(&self, root: &Path) -> Result<Permit, String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let permit = Permit {
            here: Arc::clone(&self.here),
            daemon: self.daemon.clone(),
            owner: format!(
                "lsp:{}:{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ),
            root: root.to_string_lossy().into_owned(),
        };
        let until = Instant::now() + ADMISSION_WAIT;
        loop {
            match permit.acquire(self.most) {
                Ok(()) => return Ok(permit),
                Err(why) if Instant::now() >= until => return Err(why),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

impl Permit {
    fn acquire(&self, most: usize) -> Result<(), String> {
        let full = format!(
            "{most} language servers already run and the limit is {most} (lsp.maxServers); close a project or raise it"
        );
        // A daemon that is being replaced, or listens elsewhere, must not end language help.
        let counted = self.daemon.as_deref();
        let counted = counted.and_then(|socket| self.call(socket, "acquire", most).ok());
        let admitted = counted.unwrap_or_else(|| {
            let (owner, root) = (self.owner.clone(), self.root.clone());
            self.count().acquire(owner, root, most).is_ok()
        });
        admitted.then_some(()).ok_or(full)
    }

    fn count(&self) -> MutexGuard<'_, Permits> {
        self.here.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn call(&self, socket: &Path, action: &str, most: usize) -> Result<bool, String> {
        let params =
            json!({"owner": self.owner, "root": self.root, "action": action, "maxServers": most});
        let request =
            json!({"jsonrpc": "2.0", "id": 1, "method": LSP_PERMIT_METHOD, "params": params});
        let answer = crate::reload::daemon_ask(socket, &request.to_string(), ASK)?;
        Ok(answer["admitted"] == true)
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.count().release(&self.owner);
        if let Some(socket) = &self.daemon {
            let _gone = self.call(socket, "release", 1);
        }
    }
}
