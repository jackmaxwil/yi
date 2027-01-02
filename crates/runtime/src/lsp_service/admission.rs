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
    owed: Owed,
}

/// Owners whose release the daemon did not take. Incident: one missed release held its place under
/// the limit for as long as the worker ran; each is released again before the next server starts.
type Owed = Arc<Mutex<Vec<String>>>;

/// One running server's place under the limit, given back when it is dropped.
pub(super) struct Permit {
    here: Arc<Mutex<Permits>>,
    daemon: Option<PathBuf>,
    owner: String,
    root: String,
    owed: Owed,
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
            owed: Owed::default(),
        }
    }

    #[doc(hidden)]
    pub fn daemon(socket: PathBuf, most: usize) -> Self {
        Self {
            here: Arc::default(),
            daemon: Some(socket),
            most: most.max(1),
            owed: Owed::default(),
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
        let permit = |owner| Permit {
            here: Arc::clone(&self.here),
            daemon: self.daemon.clone(),
            owner,
            root: root.to_string_lossy().into_owned(),
            owed: Arc::clone(&self.owed),
        };
        let owed = std::mem::take(&mut *held(&self.owed));
        owed.into_iter().map(permit).for_each(drop);
        let permit = permit(format!(
            "lsp:{}:{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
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
            held(&self.here).acquire(owner, root, most).is_ok()
        });
        admitted.then_some(()).ok_or(full)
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
        held(&self.here).release(&self.owner);
        if let Some(socket) = &self.daemon
            && self.call(socket, "release", 1).is_err()
        {
            held(&self.owed).push(std::mem::take(&mut self.owner));
        }
    }
}

fn held<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    /// Dies with a release the daemon missed never sent again: the place it held under the limit
    /// stayed taken until the worker ended.
    #[test]
    fn a_release_the_daemon_missed_is_sent_again_before_the_next_server()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = crate::scratch::Scratch::new("lsp-owed")?;
        let socket = dir.join("d.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket)?;
        let (tell, told) = std::sync::mpsc::channel();
        crate::threads::spawn(move || -> std::io::Result<()> {
            let mut missed = false;
            for stream in listener.incoming() {
                let mut stream = BufReader::new(stream?);
                let mut line = String::new();
                stream.read_line(&mut line)?;
                let asked: serde_json::Value = serde_json::from_str(&line)?;
                let said = |key: &str| asked["params"][key].as_str().unwrap_or("").to_owned();
                let (action, owner) = (said("action"), said("owner"));
                let lost = action == "release" && !std::mem::replace(&mut missed, true);
                let _ = tell.send((action, owner));
                if !lost {
                    let answer = json!({"jsonrpc": "2.0", "id": 1, "result": {"admitted": true}});
                    writeln!(stream.get_mut(), "{answer}")?;
                }
            }
            Ok(())
        });
        let admission = Admission::daemon(socket, 1);
        drop(admission.admit(Path::new("/a"))?);
        let second = admission.admit(Path::new("/b"))?;
        let heard: Vec<(String, String)> = told.try_iter().collect();
        let first = heard.first().map(|(_, owner)| owner.clone());
        let first = first.ok_or("the daemon heard nothing")?;
        let want = [
            ("acquire", &first),
            ("release", &first),
            ("release", &first),
            ("acquire", &second.owner),
        ];
        let heard: Vec<(&str, &String)> = heard.iter().map(|(a, o)| (a.as_str(), o)).collect();
        assert_eq!(heard, want);
        Ok(())
    }
}
