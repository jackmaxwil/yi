//! A kernel child's hand-back: its worktree settled, merged into the parent, and its check read.

use super::fork::{ChildTree, SettledTree};
use super::settle::*;
use super::{BranchName, Pool, Sha};
use crate::subagent::{ChildRecord, SubagentHost};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::{Duration, Instant};
use yi_types::plan::doc::AgentId;
use yi_types::plan::op::Choice;

/// What a host reads off a child's lane for the engine: the candidate committed while quiescent,
/// the quiescence it read, and the checkout it was read in, where a `local://` output resolves.
#[derive(Debug, Clone)]
pub struct Held {
    pub candidate: Candidate,
    pub quiescence: Quiescence,
    pub path: PathBuf,
}

impl Held {
    /// Refuses what a reap that keeps the work would, while nothing has landed yet.
    pub(crate) fn settles(&self, by: &AgentId, pool: &Pool) -> Result<(), String> {
        if !self.quiescence.is_quiet() {
            return Err(format!(
                "the child {by} still runs {} command(s) in its lane; done waits for it",
                self.quiescence.running_commands()
            ));
        }
        super::fork::keep_on_branch(pool, &self.path, &self.candidate)
            .map_err(|error| error.to_string())
    }
}

impl SubagentHost {
    fn record_mut<'a>(
        children: &'a mut std::collections::HashMap<String, ChildRecord>,
        target: &str,
    ) -> Result<(String, &'a mut ChildRecord), String> {
        let key = Self::key_of(children, target)?;
        let record = children
            .get_mut(&key)
            .ok_or_else(|| format!("No RLM child matches \"{target}\""))?;
        Ok((key, record))
    }

    /// The delegate's read: the child's lane committed as its candidate while quiescent, with
    /// the checkout cloned and no lock held, and nothing marked on the record; `None` has no lane.
    pub fn candidate_of(&self, target: &str) -> Result<Option<Held>, String> {
        let checkout = {
            let mut children = self
                .children
                .lock()
                .map_err(|_| "subagent state poisoned")?;
            let (_, record) = Self::record_mut(&mut children, target)?;
            match record.worktree.as_ref() {
                Some(lane) => lane.checkout(),
                None => return Ok(None),
            }
        };
        let (path, session, branch, base) = checkout;
        let quiescence = quiescence_of_jobs(&path);
        let candidate = candidate_of(&path, &session, &branch, base, &quiescence, self.deadline())
            .map_err(|error| error.to_string())?;
        Ok(Some(Held {
            candidate,
            quiescence,
            path,
        }))
    }

    /// Invariant: the choice is set on the record only once its disposition record is committed,
    /// so `delete` and the reap never delete a branch on a choice the journal does not carry.
    pub fn mark_disposed(&self, target: &str, choice: Choice) -> Result<(), String> {
        let mut children = self
            .children
            .lock()
            .map_err(|_| "subagent state poisoned")?;
        let (_, record) = Self::record_mut(&mut children, target)?;
        record.disposition = Some(choice);
        Ok(())
    }

    /// A child the plan engine dispatched: the kernel's merge and discard are refused for it,
    /// since its branch goes only through `submit` and a journaled disposition (section 6.6).
    pub fn mark_managed(&self, target: &str) -> Result<(), String> {
        let mut children = self
            .children
            .lock()
            .map_err(|_| "subagent state poisoned")?;
        let (_, record) = Self::record_mut(&mut children, target)?;
        record.managed = true;
        Ok(())
    }

    /// The checker for `name`'s result: in the child's own container when it has one.
    fn child_checker(&self, name: &str) -> crate::goal::Checker {
        let children = self.children.lock();
        let children = children.as_deref().ok();
        let record = children.and_then(|all| all.get(&Self::key_of(all, name).ok()?));
        let own = record.and_then(|record| record.container.as_ref());
        own.map_or_else(|| self.checker(), |own| self.checker().placed_in(own))
    }

    /// A result's check on the child's tree as it stands: a fork's in a warm directory, so what it
    /// ignored stays out; a child with no tree of its own, in place.
    pub(crate) fn child_check(&self, name: &str, check: &str) -> Result<(), String> {
        let timeout = crate::goal::DEFAULT_CHECK_TIMEOUT_MS;
        let cwd = self
            .cwd_of(name)
            .unwrap_or_else(|| self.options.cwd.clone());
        let checker = self.child_checker(name);
        if !cwd.starts_with(super::fork::forks_dir(&self.options.home)) {
            return crate::goal::run_check(check, &cwd, timeout, &checker);
        }
        let pool = super::Pool::open(&self.options.home, &cwd, self.options.lane_slots)
            .map_err(|error| error.to_string())?;
        let commit =
            super::warm::snapshot(&cwd, self.deadline()).map_err(|error| error.to_string())?;
        let run = warm_run(
            &pool,
            &commit,
            &cwd,
            check,
            self.deadline(),
            Duration::from_millis(timeout),
            &checker,
        )?;
        match run.verdict {
            super::warm::Verdict::Green => Ok(()),
            super::warm::Verdict::Red { exit } => {
                let code = exit.map_or_else(|| "signal".to_owned(), |code| code.to_string());
                Err(format!("exit {code}\n{}", run.output()))
            }
            super::warm::Verdict::Abstain { why } => Err(format!("it did not run: {why}")),
        }
    }

    /// The one settle a reap or a delete runs: the branch kept, or deleted once its pin is the
    /// record's. A settle refused before the release puts the lane back, so the slot stays held.
    pub fn settle_lane(
        lane: &mut Option<ChildTree>,
        choice: Option<Choice>,
        deadline: Option<Instant>,
    ) -> Result<Option<(Choice, Candidate)>, String> {
        let Some(held) = lane.take() else {
            return Ok(None);
        };
        let choice = choice.unwrap_or(Choice::Retained);
        let quiescence = quiescence_of_jobs(held.path());
        let settled = match held.settle(choice, &quiescence, deadline) {
            Ok(settled) => settled,
            Err((kept, error)) => {
                *lane = Some(*kept);
                return Err(error.to_string());
            }
        };
        let candidate = match choice {
            Choice::Retained => settled.candidate,
            Choice::Discarded => settled.discard().map_err(|error| error.to_string())?,
        };
        Ok(Some((choice, candidate)))
    }

    /// `settle_lane` for a record taken off `children`: a settle that fails puts the record back
    /// under `key` with its lane, permit and the refusal as its error, and the call fails.
    pub(crate) fn settle_or_restore(
        &self,
        key: &str,
        mut record: ChildRecord,
    ) -> Result<(ChildRecord, Option<(Choice, Candidate)>), String> {
        match Self::settle_lane(&mut record.worktree, record.disposition, self.deadline()) {
            Ok(settled) => Ok((record, settled)),
            Err(reason) => {
                self.restore(key, record, &format!("its lane is held: {reason}"));
                Err(reason)
            }
        }
    }

    /// A removal that could not finish puts the record back under its key, the cause on it.
    pub(crate) fn restore(&self, key: &str, mut record: ChildRecord, cause: &str) {
        record.step(crate::subagent::Step::Held(cause.to_owned()));
        if let Ok(mut children) = self.children.lock() {
            children.insert(key.to_owned(), record);
            children.touch(key, crate::family::Cause::Held);
        }
    }

    /// Worktree hand-back through the acceptance mechanics: settled, staged, published under the
    /// generation check (one retry on a moved parent); a conflict answers `merged: false`.
    pub fn merge_worktree(
        &self,
        target: &str,
        check: Option<&str>,
    ) -> Result<Map<String, Value>, String> {
        let gate = self.check_gate.get().map(|gates| &gates.0);
        if let Some(refused) = check.and_then(|check| gate?(check)) {
            return Err(format!(
                "the check is refused before it runs on the host: {refused}"
            ));
        }
        let (lane, name) = self.take_settled_worktree(target, None)?;
        let pool = lane.pool().clone();
        let deadline = self.deadline();
        let quiescence = quiescence_of_jobs(lane.path());
        let settled = match lane.settle(Choice::Retained, &quiescence, deadline) {
            Ok(settled) => settled,
            Err((kept, error)) => {
                self.put_back_worktree(target, *kept);
                return Err(error.to_string());
            }
        };
        let branch = settled.candidate.branch.clone();
        self.land_settled(settled, check, &name, &pool, deadline)
            .map_err(|error| match pool.branch_exists(&branch) {
                Ok(true) if !error.contains(branch.as_str()) => format!(
                    "{error}; the child's lane is released and its work is kept on branch {branch}"
                ),
                _ => error,
            })
    }

    /// Past the settle the tree is gone and the commit is on its branch, so a failure from here on
    /// has to say where the work went.
    fn land_settled(
        &self,
        settled: SettledTree,
        check: Option<&str>,
        name: &str,
        pool: &Pool,
        deadline: Option<Instant>,
    ) -> Result<Map<String, Value>, String> {
        let mut reply = settled.candidate.as_reply();
        let parent = self.options.cwd.clone();
        let files = changed_files(&parent, &settled.candidate, deadline)
            .map_err(|error| error.to_string())?;
        if let Some(wall) = self.strict("rlm.merge_worktree") {
            let names = files.as_array().into_iter().flatten();
            let names = names.filter_map(|file| file["path"].as_str().map(str::to_owned));
            self.refuse_writes(&wall, "rlm.merge_worktree", &names.collect::<Vec<_>>())?;
        }
        reply.insert("files".to_owned(), files);
        let budget = Duration::from_millis(crate::goal::DEFAULT_CHECK_TIMEOUT_MS);
        let red = check
            .map(|check| {
                red_check(
                    pool,
                    &settled.candidate.commit,
                    &parent,
                    check,
                    deadline,
                    budget,
                    &self.checker(),
                )
            })
            .transpose()?
            .flatten();
        if let Some((capture, cap)) = red {
            let kept = settled.candidate.branch.as_str();
            let commit = settled.candidate.commit.as_str();
            reply.insert("merged".to_owned(), Value::Bool(false));
            let check = check.unwrap_or_default();
            reply.insert(
                "check".to_owned(),
                verdict(&capture, &cap, &parent, check, commit),
            );
            let kept_branch = pool.branch_exists(&settled.candidate.branch);
            let next = if kept_branch.map_err(|error| error.to_string())? {
                format!(
                    "The check failed, so this checkout is unchanged and the child's lane is released; its work is kept on branch {kept}. `git merge {kept}` lands it anyway, and `git branch -D {kept}` drops it."
                )
            } else {
                "The check failed, so this checkout is unchanged and the child's lane is released; the child left no commit main lacks, so no branch was kept.".to_owned()
            };
            reply.insert("next".to_owned(), json!(next));
            return Ok(reply);
        }
        let mut attempt = 0u8;
        let (expected, found) = loop {
            attempt = attempt.saturating_add(1);
            let _integration = INTEGRATION.lock().unwrap_or_else(PoisonError::into_inner);
            let generation = generation_of(&parent, deadline).map_err(|error| error.to_string())?;
            let session = format!("stage-{name}");
            let prepared = super::stage::merged(
                pool,
                &parent,
                &session,
                &generation,
                &settled.candidate.commit,
                deadline,
            )
            .map_err(|error| error.to_string())?;
            let staging = match prepared {
                Prepared::Conflict { base, conflicts } => {
                    reply.insert("merged".to_owned(), Value::Bool(false));
                    reply.insert(
                        "parent_base".to_owned(),
                        Value::String(base.as_str().to_owned()),
                    );
                    reply.insert(
                        "conflict_provenance".to_owned(),
                        serde_json::to_value(conflicts).map_err(|error| error.to_string())?,
                    );
                    // Invariant: the lane is already off the record, so `rlm.discard_worktree`
                    // would answer "no worktree"; the branch is dropped with git.
                    let kept = settled.candidate.branch.as_str();
                    reply.insert(
                        "next".to_owned(),
                        json!(format!(
                            "This checkout is unchanged and the child's lane is released; its work is kept on branch {kept}. `git merge {kept}` here stops at the conflicts listed, to resolve and commit, and `git branch -D {kept}` drops the work."
                        )),
                    );
                    return Ok(reply);
                }
                Prepared::Merged(staging) => staging,
            };
            let branch = generation.head.branch().map(BranchName::as_str);
            let published = publish(
                &parent,
                &generation.base,
                branch,
                &staging.integrated,
                deadline,
            )
            .map_err(|error| error.to_string())?;
            staging.release().map_err(|error| error.to_string())?;
            match published {
                Publish::Published { at, how, kept } => {
                    reply.insert("merged".to_owned(), Value::Bool(true));
                    reply.insert(
                        "integrated".to_owned(),
                        Value::String(at.as_str().to_owned()),
                    );
                    reply.insert(
                        "published".to_owned(),
                        serde_json::to_value(how).map_err(|error| error.to_string())?,
                    );
                    if how == Published::RefOnly {
                        reply.insert("kept_yours".to_owned(), json!(kept));
                        reply.insert("next".to_owned(), json!(KEPT_YOURS));
                    }
                    let _merged_branch_goes_with_the_slot =
                        pool.drop_branch("-d", settled.candidate.branch.as_str(), deadline);
                    return Ok(reply);
                }
                Publish::Moved { expected, found } => {
                    if attempt > 1 {
                        break (expected, found);
                    }
                }
            }
        };
        Err(format!(
            "the parent moved from {} to {} while the merge was prepared, twice; the candidate {} is retained on branch {}: merge that branch by hand, the child's lane is released",
            expected.short(),
            found.short(),
            settled.candidate.commit.short(),
            settled.candidate.branch.as_str()
        ))
    }

    /// The `Discarded` disposition for a kernel-driven child: settled, then the branch deleted.
    pub fn discard_worktree(
        &self,
        target: &str,
        force: bool,
    ) -> Result<Map<String, Value>, String> {
        self.discard_within(target, force, Duration::from_secs(5), false)
    }

    /// The same disposition for a fold, which runs for every folded child inside one host call:
    /// a killed job gets a short grace, and a tree whose jobs outlive it is handed back.
    pub(crate) fn discard_folded(&self, target: &str) -> Result<Map<String, Value>, String> {
        self.discard_within(target, true, Duration::from_millis(250), true)
    }

    fn discard_within(
        &self,
        target: &str,
        force: bool,
        grace: Duration,
        hand_back_live: bool,
    ) -> Result<Map<String, Value>, String> {
        let (lane, _) = self.take_settled_worktree(target, Some(force))?;
        let (stopped, quiescence) = stop_jobs_under(lane.path(), grace);
        let live = quiescence.running.len();
        if hand_back_live && live > 0 {
            self.put_back_worktree(target, lane);
            return Err(format!(
                "{live} jobs are still running under its tree: rlm.discard_worktree(\"{target}\", force=True) once they finish"
            ));
        }
        let settled = match lane.settle(Choice::Discarded, &quiescence, self.deadline()) {
            Ok(settled) => settled,
            Err((kept, error)) => {
                self.put_back_worktree(target, *kept);
                return Err(error.to_string());
            }
        };
        let candidate = settled.discard().map_err(|error| error.to_string())?;
        let mut reply = candidate.as_reply();
        reply.insert("discarded".to_owned(), Value::Bool(true));
        if let Some(row) = stopped {
            reply.insert("stopped".to_owned(), Value::String(row));
        }
        reply.insert("merged".to_owned(), Value::Bool(false));
        Ok(reply)
    }

    /// A failure before the tree retired hands it back to the record, so a retry finds it and it
    /// waits on no retention sweep with nothing naming it.
    fn put_back_worktree(&self, target: &str, tree: ChildTree) {
        if let Ok(mut children) = self.children.lock()
            && let Ok((_, record)) = Self::record_mut(&mut children, target)
        {
            record.worktree = Some(tree);
        }
    }

    /// Invariant: taken off the record, so a tree is never handed back twice; never for a
    /// child the plan engine dispatched, whose branch goes through `submit` or a disposition.
    fn take_settled_worktree(
        &self,
        target: &str,
        discarding: Option<bool>,
    ) -> Result<(ChildTree, String), String> {
        let mut children = self
            .children
            .lock()
            .map_err(|_| "subagent state poisoned")?;
        let (_, record) = Self::record_mut(&mut children, target)?;
        if record.managed {
            return Err(format!(
                "child \"{target}\" was dispatched by the plan: its worktree is accepted through plan.op submit and done, or disposed by fail or drop, never merged here"
            ));
        }
        if record.exit.is_none() {
            return Err(format!(
                "child \"{target}\" is still running; wait for it before touching its worktree"
            ));
        }
        if let Some(tree) = record.worktree.as_ref().filter(|tree| tree.carries_dirt()) {
            match discarding {
                None => {
                    return Err(format!(
                        "child \"{target}\" took a tree that carries uncommitted files, which a commit would claim as its work: fold its files with rlm.tree().merge(h.tree), then rlm.delete_subagent(\"{target}\"); rlm.discard_worktree(\"{target}\") drops it when it only holds the files it was forked with"
                    ));
                }
                Some(false) if !tree.unchanged_since_fork() => {
                    return Err(format!(
                        "child \"{target}\" changed the uncommitted files it was forked with, and discarding drops those changes: fold them with rlm.tree().merge(h.tree) then rlm.delete_subagent(\"{target}\"), or rlm.discard_worktree(\"{target}\", force=True) to drop them"
                    ));
                }
                Some(_) => {}
            }
        }
        let lane = record
            .worktree
            .take()
            .ok_or_else(|| format!("child \"{target}\" has no worktree: isolation was none, or it was already merged or discarded"))?;
        Ok((lane, record.session_name.clone()))
    }
}

/// A hand-back's `check` on the settled commit, under the session deadline or `budget` with none;
/// `None` is a pass, otherwise the capture and what bounded it. Past a bound is no pass either.
fn red_check(
    pool: &super::Pool,
    commit: &Sha,
    parent: &Path,
    check: &str,
    deadline: Option<Instant>,
    budget: Duration,
    checker: &crate::goal::Checker,
) -> Result<Option<(yi_tools::CommandCapture, String)>, String> {
    let run = warm_run(pool, commit, parent, check, deadline, budget, checker)?;
    let cap = deadline.map_or_else(
        || format!("the {} ms check timeout", budget.as_millis()),
        |_| "the session deadline".to_owned(),
    );
    Ok(match (run.verdict, run.capture) {
        (super::warm::Verdict::Green, _) => None,
        (_, Some(capture)) => Some((capture, cap)),
        (super::warm::Verdict::Red { .. }, None) => Some((never_ran(), cap)),
        (super::warm::Verdict::Abstain { why }, None) => return Err(why),
    })
}

/// A check in a warm directory: the queue the session deadline or [`super::warm::CHECK_QUEUE`]
/// allows, and the budget that deadline leaves. One shape, so the two callers cannot drift.
fn warm_run(
    pool: &super::Pool,
    commit: &Sha,
    parent: &Path,
    check: &str,
    deadline: Option<Instant>,
    budget: Duration,
    checker: &crate::goal::Checker,
) -> Result<super::warm::WarmRun, String> {
    let warm = pool.warm().map_err(|error| error.to_string())?;
    let queue_until = deadline
        .or_else(|| Instant::now().checked_add(super::warm::CHECK_QUEUE))
        .unwrap_or_else(Instant::now);
    let left = deadline.map(|at| at.saturating_duration_since(Instant::now()));
    let checked = left.map_or(budget, |left| left.min(budget));
    Ok(super::warm::check_commit(
        &warm,
        commit,
        parent,
        check,
        queue_until,
        checked,
        checker,
    ))
}

/// No process behind it: a verdict's reply reads this as a check that was cut, with its reason.
fn never_ran() -> yi_tools::CommandCapture {
    yi_tools::CommandCapture {
        stdout: String::new(),
        stderr: String::new(),
        exit_code: None,
        cancelled: true,
        truncated: false,
        kill_error: None,
        spill: None,
        cut: None,
        stdout_cut: false,
        rows: Vec::new(),
    }
}

/// A red check's `{exit, tail}` through [`crate::goal::check_view`]; its rerun is the check on
/// `commit` in a scratch worktree, since the released lane's slot is reused.
fn verdict(
    capture: &yi_tools::CommandCapture,
    cap: &str,
    parent: &Path,
    check: &str,
    commit: &str,
) -> Value {
    let rerun = format!(
        "d=$(mktemp -d) && git worktree add -q --detach \"$d\" {commit} && (cd \"$d\" && {check}); s=$?; git worktree remove --force \"$d\"; exit $s"
    );
    let view = crate::goal::check_view(&rerun, parent, None, capture);
    let cut = capture.cancelled.then(|| {
        let call = crate::goal::rerun_in(parent, &rerun);
        format!("[… cut at {cap}; the rest: bash ({call}) > view.log 2>&1, then read view.log]\n")
    });
    let exit = capture.exit_code.filter(|_| !capture.cancelled);
    json!({"exit": exit, "tail": format!("{}{view}", cut.unwrap_or_default())})
}

#[cfg(test)]
mod tests {
    use super::super::hostgit::by_hand as git;
    use super::*;

    /// Dies with the fold handing back a tree whose job the kill reaches: a plain background command
    /// dies inside the grace, here a minute, since a loaded Mac's process list outlasts the fold's.
    #[tokio::test]
    async fn a_fold_discards_a_tree_whose_job_the_kill_reaches()
    -> Result<(), Box<dyn std::error::Error>> {
        let rig = crate::plan::rig::rig_of(vec![crate::plan::rig::reply("done")], false)?;
        let root = rig.host.cwd_of("main").ok_or("the host has no folder")?;
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
        let commit = ["commit", "-q", "--allow-empty", "-m", "first"];
        git(&root, &["init", "-q", "-b", "main"])?;
        git(&root, &[&who[..], &commit].concat())?;
        let asked = json!({"name": "kid", "role": "root", "isolation": "worktree"});
        let asked = asked.as_object().cloned().unwrap_or_default();
        rig.host.spawn("look".to_owned(), asked)?;
        for _ in 0..3_000 {
            let mut children = rig.host.children_view().into_iter();
            if children.any(|child| child.update.exit.is_some()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let at = rig.host.cwd_of("kid").ok_or("the child has no tree")?;
        let never: yi_tools::CancelFlag = std::sync::Arc::new(|| false);
        yi_tools::jobs::spawn_job("sleep 600", &at, &never, None, None)?;
        let reply = (rig.host).discard_within("kid", true, Duration::from_secs(60), true)?;
        assert_eq!(reply["discarded"], true, "{reply:?}");
        let stopped = reply["stopped"].as_str().unwrap_or_default();
        assert!(stopped.contains("sleep 600"), "{reply:?}");
        assert!(
            !at.exists(),
            "the fold kept a tree whose job the kill reached"
        );
        Ok(())
    }
}
