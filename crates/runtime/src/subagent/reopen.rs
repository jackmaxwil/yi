//! A follow-up to a child that can start no run as it stands: the session is built again over its
//! kept transcript, from the contract it was spawned with.

use std::path::PathBuf;
use std::sync::{Arc, PoisonError};

use serde_json::{Map, Value};
use yi_types::lease::Lease;
use yi_types::subagent::{ChildContract, ChildExit, ChildSpawned, FailClass};

use super::{ChildRecord, Isolation, PARENT_NAME, Standing, SubagentHost, build, reader, record};
use crate::lease::Ask;
use crate::mail::Draft;
use crate::session::AgentSession;

fn isolation_of(host: &SubagentHost, contract: &ChildContract) -> Result<Isolation, String> {
    let asked = build::parse_isolation(&contract.kwargs)?;
    Ok(build::under_image(asked, host.held_wall().image))
}

/// The spawn's own limits, with any the follow-up named in their place.
fn ask_of(contract: &ChildContract, limits: &Map<String, Value>) -> Result<Ask, String> {
    let mut kwargs = contract.kwargs.clone();
    kwargs.extend(limits.clone());
    Ask::from_kwargs(&kwargs)
}

/// The refusal of a run on limits that ended, which only its parent's own number renews.
fn unnamed(name: &str, limit: &str) -> String {
    format!(
        "child \"{name}\" has used up its {limit}, and only a new number runs it again: rlm.send('{name}', '…', followup=True, {limit}=…)"
    )
}

/// What a rebuilt child is told before the message that woke it.
fn waking(tree: Option<&crate::lane::fork::ChildTree>) -> String {
    let checkout = tree.map_or_else(String::new, |tree| {
        let clash = tree.clash.iter().map(|clash| format!(" But {clash}."));
        format!(
            " Your checkout is a new one at {}, cut from the repository as it is now. Your earlier work there is in it, uncommitted, unless it was merged already or your parent discarded it.{}",
            tree.path().display(),
            clash.collect::<String>()
        )
    });
    format!(
        "[You were continued. This session was built again from its transcript, so check a kernel variable is still there before you use it.{checkout}]"
    )
}

impl ChildRecord {
    /// Invariant: a spent, late or revoked child runs again only on limits its parent named.
    pub(crate) fn exhausted(&self, now: u64) -> bool {
        self.spent.crossed
            || self.deadline_hit
            || self.lease.revoked.is_some()
            || self.lease.deadline_ms.is_some_and(|ends| ends <= now)
    }
}

impl SubagentHost {
    /// The parent's word to a child, which is built again first when it could not take a turn.
    pub(crate) fn send_down(
        self: &Arc<Self>,
        target: &str,
        draft: &Draft,
    ) -> Result<Map<String, Value>, String> {
        self.revive(target, draft)?;
        self.route_mail(PARENT_NAME, target, draft)
    }

    /// A refusal here is this host's own child's; a name it never held is the family's to find.
    pub(crate) fn revive(self: &Arc<Self>, target: &str, draft: &Draft) -> Result<(), String> {
        let one_child = !matches!(target, "all" | PARENT_NAME) && !target.contains("://");
        if !draft.followup || !one_child {
            return Ok(());
        }
        draft.admit(PARENT_NAME)?;
        let limits = &draft.limits;
        // Invariant: two follow-ups at once build one child; the second finds the first's record.
        let _one_at_a_time = self.reviving.lock().unwrap_or_else(PoisonError::into_inner);
        let held = {
            let children = self
                .children
                .lock()
                .map_err(|_| "subagent state poisoned")?;
            match Self::key_of(&children, target) {
                Err(error) if error.contains(super::AMBIGUOUS) => return Err(error),
                key => key.ok().filter(|key| children.get(key).is_some()),
            }
        };
        match held {
            Some(key) => self.reseat(&key, limits),
            None => self.reopen(target, limits),
        }
    }

    /// A child still in the roster: untouched when a message alone wakes it.
    fn reseat(self: &Arc<Self>, key: &str, limits: &Map<String, Value>) -> Result<(), String> {
        let (contract, renew, treeless) = {
            let children = self
                .children
                .lock()
                .map_err(|_| "subagent state poisoned")?;
            let record = children.get(key).ok_or("the child is gone")?;
            let name = &record.session_name;
            if !limits.is_empty() {
                if record.remote {
                    return Err(format!(
                        "child \"{name}\" runs on another machine, which takes no new limits; give a new child what it found"
                    ));
                }
                if record.exit.is_none() {
                    let extend = match record
                        .lease
                        .deadline_ms
                        .filter(|_| limits.contains_key("deadline_s"))
                    {
                        Some(_) => {
                            format!("await rlm.extend(\"{name}\", by_s=…) moves its deadline")
                        }
                        None => {
                            "send without new limits, or name them once it has ended".to_owned()
                        }
                    };
                    return Err(format!("child \"{name}\" is still running: {extend}"));
                }
            }
            let service = matches!(record.standing, Standing::Service(_));
            if service && !limits.is_empty() {
                return Err(format!(
                    "\"{name}\" is a service, which takes new limits only as a new one: rlm.service(...)"
                ));
            }
            let fixed = record.remote || service;
            let isolated = isolation_of(self, &record.contract)? != Isolation::None;
            let treeless = isolated && record.worktree.is_none();
            let class = FailClass::Unsaved;
            let unsaved = record.exit == Some(ChildExit::Failed { class });
            let renew = !limits.is_empty();
            let stuck = (unsaved || treeless) && !record.exhausted(self.lease_now());
            if record.exit.is_none() || fixed || !(renew || stuck) {
                return Ok(());
            }
            let late = record.deadline_hit
                || (record.lease.deadline_ms).is_some_and(|ends| ends <= self.lease_now());
            if renew && late && !limits.contains_key("deadline_s") {
                return Err(unnamed(name, "deadline_s"));
            }
            let mut contract = record.contract.clone();
            // What is left of its tokens moves to the new lease; only a named number adds to it.
            if let Some(cap) = record
                .lease
                .tokens
                .filter(|_| !limits.contains_key("tokens"))
            {
                let left = cap.saturating_sub(record.token_count());
                if renew && (left == 0 || record.spent.crossed) {
                    return Err(unnamed(name, "tokens"));
                }
                contract.kwargs.insert("tokens".to_owned(), left.into());
            }
            (contract, renew, treeless)
        };
        let lease = match renew {
            true => Some(self.renew(key, &ask_of(&contract, limits)?)?),
            false => None,
        };
        let mut tree = None;
        if treeless {
            let mut cast = self.cast_again(&contract)?;
            let in_image = matches!(isolation_of(self, &contract)?, Isolation::Container(_));
            tree = Some(self.recut(key, &contract, in_image, &mut cast)?);
        }
        let note = waking(tree.as_ref());
        if let Some(tree) = tree {
            let container = self.contain(&isolation_of(self, &contract)?, Some(tree.path()))?;
            let mut children = self
                .children
                .lock()
                .map_err(|_| "subagent state poisoned")?;
            let record = children.get_mut(key).ok_or("the child is gone")?;
            // The plan disposed of the tree it managed; this one is the parent's to merge.
            (record.worktree, record.container, record.managed) = (Some(tree), container, false);
        }
        let built = self.rebuild(key, &|_| false);
        let built = built.and_then(|session| match treeless {
            true => self.recut_done(key).map(|()| session),
            false => Ok(session),
        });
        if let Ok(mut children) = self.children.lock()
            && let Some(record) = children.get_mut(key)
        {
            (record.concluding, record.concluded_runs) = (false, 0);
            if treeless && built.is_err() {
                // The next follow-up cuts it again, and tells the child what this one could not.
                record.worktree = None;
            }
        }
        let session = built?;
        self.schedule_deadline(lease.and_then(|lease| lease.deadline_ms));
        self.watch(key.to_owned(), &session);
        session.deliver(crate::session::task(&note), false);
        Ok(())
    }

    /// The child's checkout, cut again; what its parent should hear of it is queued, not woken for.
    fn recut(
        &self,
        id: &str,
        contract: &ChildContract,
        in_image: bool,
        cast: &mut build::Cast,
    ) -> Result<crate::lane::fork::ChildTree, String> {
        let (tree, rows) = self.fork_child_tree(id, &contract.kwargs, in_image, cast)?;
        if !rows.is_empty() {
            let source = yi_types::message::HostSource::Lifecycle;
            let rows = format!("[the new checkout of {id}: {}]", rows.join("; "));
            (self.options.report)(crate::session::host_text(source, &rows), false);
        }
        Ok(tree)
    }

    fn recut_done(&self, id: &str) -> Result<(), String> {
        let (home, cwd) = (&self.options.home, &self.options.cwd);
        crate::lane::Pool::open(home, cwd, self.options.lane_slots)
            .and_then(|pool| crate::lane::fork::recut_done(&pool, id))
            .map_err(|error| error.to_string())
    }

    /// Settles what the last lease left and draws the next one on the same record.
    pub(super) fn renew(&self, key: &str, ask: &Ask) -> Result<Lease, String> {
        let (lease, settled) = {
            let mut children = self
                .children
                .lock()
                .map_err(|_| "subagent state poisoned")?;
            let drawn = self.redraw(&mut children, key, ask)?;
            let record = children.get_mut(key).ok_or("the child is gone")?;
            // Invariant: the kept transcript was charged to the lease that ended with it, so the
            // next one is billed from where its own turns begin.
            record.billed_from = record.session.messages().len();
            (record.spent, record.deadline_hit) = (record::Billing::default(), false);
            drawn
        };
        self.journal_settled(settled);
        Ok(lease)
    }

    fn cast_again(&self, contract: &ChildContract) -> Result<build::Cast, String> {
        let mut kwargs = contract.kwargs.clone();
        let (now, _) = (self.options.defaults)();
        if !kwargs.contains_key("model") && super::models::selector_of(&now) != contract.model {
            kwargs.insert("model".to_owned(), contract.model.as_str().into());
        }
        kwargs.insert("thinking".to_owned(), contract.thinking.as_str().into());
        let mut cast = self.cast(&kwargs, &isolation_of(self, contract)?, None)?;
        if let Some(reader) = cast.3.as_mut() {
            let partition = kwargs.get("partition").and_then(Value::as_array);
            reader.fenced = partition.is_some_and(|urls| !urls.is_empty());
        }
        Ok(cast)
    }

    /// The record's next session over the same transcript, in its own tree and under its own wall.
    /// `stopped` is asked again under the lock, since nothing held the record while it was built.
    pub(super) fn rebuild(
        self: &Arc<Self>,
        key: &str,
        stopped: &dyn Fn(&Standing) -> bool,
    ) -> Result<Arc<AgentSession>, String> {
        let (name, contract, dir, store, lease, tree, container) = {
            let children = self
                .children
                .lock()
                .map_err(|_| "subagent state poisoned")?;
            let record = children.get(key).ok_or("the child is gone")?;
            let tree = record
                .worktree
                .as_ref()
                .map(|tree| tree.path().to_path_buf());
            let container = record.container.as_ref().map(|up| up.name().to_owned());
            let store = record.session.store();
            (
                record.session_name.clone(),
                record.contract.clone(),
                record.session_dir.clone(),
                store,
                record.lease.clone(),
                tree,
                container,
            )
        };
        // A store that refused one entry refuses every later one; its file is a true prefix.
        let refused = store.as_ref().and_then(|store| {
            let store = yi_session::lock_session(store);
            store.refusal().and_then(|_| store.file_path().cloned())
        });
        let store = match refused {
            None => store,
            Some(file) => Some(yi_session::open_shared(&file).ok_or_else(|| {
                format!("child \"{name}\" cannot be continued: its transcript {} no longer opens; give a new child what it found", file.display())
            })?),
        };
        let mut cast = self.cast_again(&contract)?;
        if let Some(tree) = &tree {
            cast.2 = self.wall_into(std::mem::take(&mut cast.2), tree);
        }
        cast.2.container = container.or(cast.2.container);
        let (session, family) = self.build(cast, &name, &dir, tree.as_deref(), &lease, store)?;
        reader::shape_root(&session, &contract.kwargs);
        let session = Arc::new(session);
        let dead = {
            let mut children = self
                .children
                .lock()
                .map_err(|_| "subagent state poisoned")?;
            match children.get_mut(key) {
                Some(record) if !stopped(&record.standing) => {
                    if matches!(record.standing, Standing::Service(_)) {
                        super::service::watch_kernel(&session);
                    }
                    record.family = family;
                    std::mem::replace(&mut record.session, Arc::clone(&session))
                }
                _ => {
                    drop(children);
                    self.retire_child(&session);
                    return Err("it was stopped while its next run was being built".to_owned());
                }
            }
        };
        self.options.family_live.enroll(&session);
        // A queued or woken receipt is owed a turn: what the dead run never drained moves on.
        session.adopt_pending(&dead);
        // Not retired: the next run has its id, so what is kept under it is this child's still.
        self.ending(dead.unload());
        // A request parked on the dead session is refused by name, never answered by this one.
        if let Ok(mut desk) = self.mail.lock() {
            desk.drop_respondent(&name, "respawned");
        }
        Ok(session)
    }

    /// A child no record names: deleted, or spawned before this Yi started. A name no ledger line
    /// holds is left to the delivery, which answers it.
    fn reopen(self: &Arc<Self>, target: &str, limits: &Map<String, Value>) -> Result<(), String> {
        if let Some((line, path)) = self.last_spawned(target) {
            let (session, note) = self.bring_back(&line, &path, limits)?;
            session.deliver(crate::session::task(&note), false);
        }
        Ok(())
    }

    /// Hands a plan's next attempt to the child that made the last. False when a new child is the
    /// better one: asked for differently, failed twice, or its request refused as it stands.
    pub(crate) fn try_again(
        self: &Arc<Self>,
        name: &str,
        kwargs: &Map<String, Value>,
        brief: &str,
    ) -> bool {
        let _one_at_a_time = self.reviving.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((line, path)) = self.last_spawned(name).filter(|_| !self.holds(name)) else {
            return false;
        };
        let same = line.contract.as_ref().is_some_and(|contract| {
            let mut asked = kwargs.clone();
            if line.role.as_deref() == Some("reader") {
                reader::walls_writes(&mut asked);
            }
            let limit = |key: &str| matches!(key, "tokens" | "deadline_s");
            asked.retain(|key, _| !limit(key));
            let mut was = contract.kwargs.clone();
            was.retain(|key, _| !limit(key));
            asked == was
        });
        let ended = (self.options.store)()
            .map(|store| super::trail::endings(&yi_session::lock_session(&store), &line.id))
            .unwrap_or_default();
        let refused = (ended.first())
            .is_some_and(|last| super::ending::refuses(last.exit, last.error.as_deref()));
        if !same || refused || ended.len() > 1 {
            return false;
        }
        let (session, note) = match self.bring_back(&line, &path, kwargs) {
            Ok(back) => back,
            Err(why) => {
                let source = yi_types::message::HostSource::Lifecycle;
                let row = format!("[{name}'s next attempt goes to a new child: {why}]");
                (self.options.report)(crate::session::host_text(source, &row), false);
                return false;
            }
        };
        session.deliver(crate::session::task(&format!("{note}\n\n{brief}")), true);
        true
    }

    fn bring_back(
        self: &Arc<Self>,
        line: &ChildSpawned,
        path: &PathBuf,
        limits: &Map<String, Value>,
    ) -> Result<(Arc<AgentSession>, String), String> {
        let name = line.name.as_str();
        let refused = |why: &str| {
            format!(
                "child \"{name}\" cannot be continued: {why}. Read history://{name}/tail/20 and give a new child what it found"
            )
        };
        let contract = self.continuable(line, path).map_err(|why| refused(&why))?;
        let last = (self.options.store)()
            .map(|store| super::trail::endings(&yi_session::lock_session(&store), &line.id))
            .and_then(|ended| ended.into_iter().next());
        let named = |key: &str| limits.contains_key(key);
        let (spent, late) = (FailClass::LeaseSpent, FailClass::Deadline);
        match last.as_ref().map(|last| last.exit) {
            Some(ChildExit::Failed { class: why }) if why == spent && !named("tokens") => {
                return Err(unnamed(name, "tokens"));
            }
            Some(ChildExit::Failed { class: why }) if why == late && !named("deadline_s") => {
                return Err(unnamed(name, "deadline_s"));
            }
            Some(ChildExit::Repossessed) if limits.is_empty() => {
                return Err(unnamed(name, "deadline_s"));
            }
            _ => {}
        }
        let mut limits = limits.clone();
        if let Some(cap) = (contract.kwargs.get("tokens").and_then(Value::as_u64))
            .filter(|_| !limits.contains_key("tokens"))
        {
            let left = cap.saturating_sub(last.map_or(0, |last| last.tokens));
            if left == 0 {
                return Err(unnamed(name, "tokens"));
            }
            limits.insert("tokens".to_owned(), left.into());
        }
        let kept = self.reaped.get(name).filter(|store| {
            let store = yi_session::lock_session(store);
            store.file_path() == Some(path) && store.refusal().is_none()
        });
        let store = kept.or_else(|| yi_session::open_shared(path));
        let store = store.ok_or_else(|| {
            format!(
                "child \"{name}\" cannot be continued: its transcript is gone; brief a new child"
            )
        })?;
        if let Ok(mut desk) = self.mail.lock() {
            desk.number_past(&store);
        }
        let ask = ask_of(&contract, &limits)?;
        let check = super::optional_string(&contract.kwargs, "check")?;
        self.admits_one(check.as_deref())?;
        let isolation = isolation_of(self, &contract)?;
        let mut cast = self.cast_again(&contract)?;
        let reads = (cast.3.as_ref()).is_some_and(|reader| reader.role == reader::Role::Reader);
        let standing = if reads {
            Standing::Reader
        } else {
            Standing::Worker
        };
        let (reserved, lease) = self.reserve(name, &ask, &standing)?;
        let id = line.id.as_str();
        let tree = match isolation {
            Isolation::None => None,
            _ => {
                let in_image = matches!(isolation, Isolation::Container(_));
                Some(self.recut(id, &contract, in_image, &mut cast)?)
            }
        };
        let note = waking(tree.as_ref());
        let cwd = tree.as_ref().map(|tree| tree.path());
        let container = self.contain(&isolation, cwd)?;
        cast.2.container = (container.as_ref().map(|up| up.name().to_owned())).or(cast.2.container);
        let dir = path.parent().map_or_else(PathBuf::new, PathBuf::from);
        let (session, family) = self.build(cast, name, &dir, cwd, &lease, Some(store))?;
        reader::shape_root(&session, &contract.kwargs);
        let session = Arc::new(session);
        self.options.family_live.enroll(&session);
        let role = line.role.as_deref().unwrap_or("root");
        let task = line.task.clone().unwrap_or_default();
        let rows = record::ChildRows::new(Some(line.session.clone()), role, task);
        let deadline_ms = lease.deadline_ms;
        let mut record = ChildRecord::new(name, dir, (contract, lease), standing, rows, &session);
        record.trail = self.parent_file();
        record.spawned_by = line.spawned_by.clone();
        (record.worktree, record.container, record.family) = (tree, container, family);
        (record.parent_close, record.check) = (ask.parent_close, check);
        record.billed_from = session.messages().len();
        // Ended until the message that asked for it wakes it, as any idle child is.
        (record.exit, record.concluding) = (Some(ChildExit::Interrupted), false);
        if record.worktree.is_some() {
            self.recut_done(id)?;
        }
        self.enter(id, record)?;
        drop(reserved);
        self.schedule_deadline(deadline_ms);
        self.watch(id.to_owned(), &session);
        Ok((session, note))
    }

    pub(super) fn continuable(
        &self,
        line: &ChildSpawned,
        path: &std::path::Path,
    ) -> Result<ChildContract, String> {
        let Some(contract) = line.contract.clone() else {
            return Err(
                "an older Yi spawned it and kept no record of its role, tools and walls".to_owned(),
            );
        };
        if line.role.as_deref() == Some("service") {
            return Err("it was a service, and rlm.service starts one".to_owned());
        }
        if matches!(
            super::remote::host_of(&contract.kwargs),
            Ok(Some(_)) | Err(_)
        ) {
            return Err("it ran on another machine".to_owned());
        }
        if contract.kwargs.contains_key("tree") {
            return Err(
                "it worked in a tree you forked, and that tree is no longer its own".to_owned(),
            );
        }
        // A forked session copies the lines of children that are the other session's to run.
        if !path.starts_with(self.children_dir()) {
            return Err("it is a child of the session this one was forked from".to_owned());
        }
        if contract.cwd != self.options.cwd.to_string_lossy() {
            return Err(format!(
                "it worked in {}, and this session is somewhere else",
                contract.cwd
            ));
        }
        Ok(contract)
    }
}
