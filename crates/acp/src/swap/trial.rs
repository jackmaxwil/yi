//! A per-root replace held until its worker is idle, a trial build's pinned file, and the fall
//! back to the installed build when the new one cannot serve.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use yi_types::acp_method::{AcpUpgradeWaiting, AcpWorkerReplaceParams, AcpWorkerReplaceResult};

use super::{BUSY, Stage};
use crate::daemon::{ClientId, Input, Supervisor};

/// A trial build's copy beside the socket, removed when the trial is dropped; the `.image-`
/// prefix is what a fresh server's boot sweeps, so a copy a crash left behind goes too.
pub(crate) struct Trial {
    commit: String,
    version: String,
    pub(super) pin: PathBuf,
}

impl Trial {
    pub(crate) fn label(&self) -> String {
        let version = self.version.strip_prefix("yi ").unwrap_or(&self.version);
        let commit = &self.commit;
        format!("trial build {commit} (yi {version}+trial.{commit})")
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        let _gone = std::fs::remove_file(&self.pin);
    }
}

impl Supervisor {
    /// Invariant: a trial runs a copy the lane cannot rebuild under it, and that copy is what
    /// answers `--version`, so a file that cannot start is refused before any worker retires.
    pub(super) async fn trial_of(
        &self,
        asked: &AcpWorkerReplaceParams,
        binary: &Path,
        id: u64,
    ) -> Result<Option<Trial>, String> {
        let mut trial = match asked.trial.clone() {
            Some(commit) => {
                let name = self.options.socket.file_name().unwrap_or_default();
                let name = format!("{}.image-trial-{}-{id}", name.display(), std::process::id());
                let pin = self.options.socket.with_file_name(name);
                std::fs::copy(binary, &pin)
                    .map_err(|error| format!("cannot copy {}: {error}", binary.display()))?;
                let version = String::new();
                Some(Trial {
                    commit,
                    version,
                    pin,
                })
            }
            None => None,
        };
        let probed = trial.as_ref().map_or(binary, |trial| trial.pin.as_path());
        let version = crate::daemon::handover::probe(probed).await?;
        if let Some(trial) = &mut trial {
            trial.version = version;
        }
        Ok(trial)
    }

    /// The old worker named blockers: the caller hears them at once, and the inventory is asked
    /// again on the server upgrade's clock until none is left.
    pub(super) fn hold(&mut self, root: &str, waiting: Vec<String>) {
        let Some(swap) = self.swap.active.get_mut(root) else {
            return;
        };
        swap.stage = Stage::Held;
        let (id, client, request) = (swap.id, swap.client, swap.request.take());
        let mut held = format!(
            "worker replacement {id} for {root} held until these finish: {}; it then runs by itself",
            waiting.join("; ")
        );
        if let Some(old) = swap.superseded {
            held.push_str(&format!("; it replaced held replacement {old}"));
        }
        if let Some(request) = request {
            let waiting = AcpUpgradeWaiting {
                waiting,
                extra: serde_json::Map::new(),
            };
            let data = serde_json::to_value(waiting).unwrap_or_default();
            let error = json!({"code": BUSY, "message": held, "data": data});
            let line = json!({"jsonrpc": "2.0", "id": request, "error": error});
            self.send_client(client, line.to_string());
        }
        let retry = crate::daemon::handover::RETRY;
        self.schedule_timeout(root, id, Stage::Held, retry);
    }

    pub(crate) fn swap_restoring(&self, root: &str, generation: u64) -> bool {
        let restoring = self.swap.active.get(root);
        restoring.is_some_and(|swap| swap.stage == Stage::Restoring)
            && self.serves(root, generation)
    }

    /// The new build could not serve: its override goes, the installed build is started and
    /// loads the sessions, and the session the swap was to wake hears why in its place.
    pub(crate) async fn fall_back(&mut self, root: &str, why: String) {
        let Some(swap) = self.swap.active.get_mut(root) else {
            return;
        };
        if swap.fell_back.is_some() {
            let why = format!("the installed build did not serve either: {why}");
            return self.finish_swap(root, Some(why));
        }
        let said = format!(
            "{} did not start ({why}); project {root} is back on the installed build",
            swap.label
        );
        if let Some(wake) = &mut swap.asked.wake {
            wake.text.clone_from(&said);
        }
        swap.fell_back = Some(said.clone());
        self.swap.binaries.remove(root);
        self.swap.trials.remove(root);
        if let Some(mut worker) = self.workers.remove(root) {
            let _killed = worker.child.start_kill();
        }
        let started = self.spawn_worker(root);
        if let Err(error) = started {
            return self.finish_swap(root, Some(format!("{said}; it could not start: {error}")));
        }
        if !self.restore_root(root, Some(said)).await {
            let why = "the installed build exited before restoring".to_owned();
            self.finish_swap(root, Some(why));
        }
    }

    /// `/reload project` on a root whose worker is gone: its override is dropped and the
    /// installed build serves it, its sessions resuming from the ledger.
    pub(super) fn restart_dead(&mut self, client: ClientId, id: Value, slash: bool, root: &str) {
        self.swap.binaries.remove(root);
        self.swap.trials.remove(root);
        let own = self.swap.image.spawned().to_path_buf();
        let answer = match self.spawn_worker(root) {
            Ok(()) => {
                let to = self.workers.get(root).map_or(0, |worker| worker.generation);
                let sessions = self.notify_replaced(root, to, &own);
                let text = format!("project {root} started again on {}", own.display());
                let result = crate::method::worker_replace(AcpWorkerReplaceResult {
                    replacement_id: self.swap.fresh_id(),
                    from: 0,
                    to,
                    binary: own.display().to_string(),
                    sessions,
                    extra: serde_json::Map::new(),
                });
                Ok((result, text))
            }
            Err(error) => Err((BUSY, format!("project {root} could not start: {error}"))),
        };
        self.told(client, id, slash, answer);
    }

    /// A worker's own replace, which a root session's approved trial sends: it moves no root but
    /// its own, always waits for idle, and is answered through a client that lives for one line.
    pub(crate) async fn replace_for_worker(&mut self, root: &str, mut frame: Value) {
        let id = frame.get("id").cloned();
        if let Some(params) = frame.get_mut("params").and_then(Value::as_object_mut) {
            params.insert("cwd".to_owned(), json!(root));
            params.insert("whenIdle".to_owned(), json!(true));
        }
        let client = ClientId::MAX.wrapping_sub(self.swap.fresh_id());
        let (sink, mut lines) = tokio::sync::mpsc::channel::<String>(4);
        self.clients.insert(client, sink);
        let (input, asker) = (self.input.clone(), root.to_owned());
        tokio::spawn(async move {
            let reply = lines.recv().await;
            if let Some(reply) = reply.and_then(|line| serde_json::from_str(&line).ok()) {
                let _sent = input.send(Input::WorkerReply(asker, reply));
            }
            let _closed = input.send(Input::ClientClosed(client));
        });
        self.replace(client, id, &frame, false).await;
    }

    /// News of a replace whose request was already answered as held, to the root's panes.
    pub(super) fn notice_root(&self, root: &str, text: &str) {
        for (session, entry) in self.sessions.iter().filter(|(_, e)| e.root == root) {
            let notice = crate::update::notice(text.to_owned());
            let frame = crate::update::update_notification(session, notice);
            for client in &entry.attached {
                self.send_client(*client, frame.to_string());
            }
        }
    }
}
