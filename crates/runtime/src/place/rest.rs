//! The boxes of a session that was unloaded: stopped, kept, and started again by its next use.
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use super::{Boxes, CALL, Live, Place, free_port, lock, random_hex, snapshot, ssh_run, stop_group};

/// An unloaded session's boxes, stopped, for that session to take back. Invariant: a worker that
/// exits calls [`forget_all`], since a static is never dropped.
static PARKED: Mutex<BTreeMap<String, Parked>> = Mutex::new(BTreeMap::new());

#[derive(Clone)]
pub struct Parked {
    place: Place,
    boxes: Arc<Mutex<Boxes>>,
    kept: bool,
}

impl Parked {
    /// Stops every box that runs and what serves it, or, of a session that will not be back,
    /// removes them. Invariant: under the lock, so a session back at once waits for the stop.
    pub(crate) fn rest(self) {
        let Ok(mut boxes) = lock(&self.boxes) else {
            return;
        };
        if !self.kept {
            let (program, cwd) = (boxes.program.clone(), boxes.cwd.clone());
            let live = std::mem::take(&mut boxes.live);
            return drop(Boxes { program, cwd, live });
        }
        for (name, live) in &mut boxes.live {
            self.place.rest(name, live);
        }
    }
}

/// Takes the boxes an unloaded session had kept, which go as the answer is dropped. That blocks;
/// taken at once, they are not those of a session opened again by that id meanwhile.
#[must_use]
pub fn forget(session: &str) -> Option<Parked> {
    lock(&PARKED).ok()?.remove(session)
}

pub fn forget_all() {
    let all = lock(&PARKED).map(|mut parked| std::mem::take(&mut *parked));
    drop(all);
}

impl Place {
    /// This session's boxes, with the ones an unload put to rest taken back first.
    pub(super) fn held(&self) -> Result<std::sync::MutexGuard<'_, Boxes>, String> {
        let mut boxes = lock(&self.boxes)?;
        if !self.adopted.swap(true, Ordering::Relaxed)
            && let Some(id) = self.session_id()
            && let Some(parked) = lock(&PARKED)?.remove(&id)
        {
            boxes.live.append(&mut lock(&parked.boxes)?.live);
        }
        Ok(boxes)
    }

    fn session_id(&self) -> Option<String> {
        let store = (self.store)()?;
        Some(yi_session::lock_session(&store).metadata().id.clone())
    }

    /// Takes every box from this session, kept for `session` when it may come back.
    pub(crate) fn park(&self, session: Option<&str>) -> Parked {
        let live = lock(&self.boxes)
            .map(|mut boxes| std::mem::take(&mut boxes.live))
            .unwrap_or_default();
        let parked = Parked {
            place: self.clone(),
            kept: session.is_some() && !live.is_empty(),
            boxes: Arc::new(Mutex::new(Boxes {
                program: self.program.clone(),
                cwd: self.cwd.clone(),
                live,
            })),
        };
        if let (true, Some(session), Ok(mut all)) = (parked.kept, session, lock(&PARKED)) {
            all.insert(session.to_owned(), parked.clone());
        }
        parked
    }

    pub(super) fn rest(&self, name: &str, live: &mut Live) {
        let Some(serve) = live.serve else {
            return;
        };
        live.resumes = snapshot::runs(&live.dir);
        if live.resumes {
            let stop = ["stop".to_owned(), name.to_owned()];
            let _one_that_will_not_stop_is_still_removed_at_the_close =
                self.remote(live, &stop, CALL);
            snapshot::update_box(&live.dir, |state| "stopped".clone_into(&mut state.status));
        }
        stop_group(serve);
        if let Some(remote) = &live.remote {
            let pid = format!("{}/serve.pid", yi_tools::quoted(&remote.dir));
            let script = format!("kill $(cat {pid}) 2>/dev/null");
            let _a_serve_already_gone_is_fine =
                ssh_run(&self.program, &self.cwd, &remote.dest, &script, CALL);
        }
        live.serve = None;
    }

    pub(super) fn wake(&self, name: &str, live: &mut Live) -> Result<(), String> {
        let (port, key) = (free_port()?, random_hex(16)?);
        let serve = match &live.remote {
            None => self.serve_local(&live.dir, None, port, &key)?,
            Some(remote) => (self.serve_remote(&live.dir, remote, None, port, &key))
                .map_err(|(error, _)| error)?,
        };
        super::note_serve(&live.dir, serve);
        let woken = Live {
            serve: Some(serve),
            port,
            key,
            ..live.clone()
        };
        let started = self.ready(&woken).and_then(|()| {
            let start = ["start".to_owned(), name.to_owned()];
            match woken.resumes {
                true => self.remote(&woken, &start, CALL)?.ok("start").map(drop),
                false => Ok(()),
            }
        });
        if let Err(error) = started {
            stop_group(serve);
            return Err(error);
        }
        if woken.resumes {
            snapshot::update_box(&live.dir, |state| "running".clone_into(&mut state.status));
        }
        *live = woken;
        Ok(())
    }
}
