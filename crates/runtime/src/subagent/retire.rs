//! How a child leaves the roster: its lane settled, its lease returned, its transcript kept.

use std::sync::Arc;

use serde_json::{Map, Value, json};
use yi_types::event::AgentEvent;
use yi_types::message::{AgentMessage, UserContent};
use yi_types::subagent::ChildExit;

use crate::session::AgentSession;

use super::report::child_entry;
use super::{ChildRecord, INTERRUPTED, Step, SubagentHost, answer_text};

pub(crate) type Retired = (
    String,
    ChildRecord,
    Option<(yi_types::plan::op::Choice, crate::lane::settle::Candidate)>,
);
/// What `retire_as` runs between a settled lane and the record's release.
pub(crate) type Commit<'a> =
    dyn Fn(&ChildRecord, Option<&crate::lane::settle::Candidate>) -> Result<(), String> + 'a;

impl SubagentHost {
    /// Invariant: the one way a record leaves `children`, so every removal publishes one
    /// terminal update; a run it cut short reads `interrupted`, never finished.
    pub(crate) fn retire(&self, target: &str) -> Result<Retired, String> {
        self.retire_as(target, ChildExit::Reaped, &|_, _| Ok(()))
    }

    /// `commit` runs once the lane has settled and before anything is released or published;
    /// its refusal puts the record back, so a repossession's record is never second.
    pub(crate) fn retire_as(
        &self,
        target: &str,
        exit: ChildExit,
        commit: &Commit<'_>,
    ) -> Result<Retired, String> {
        let (key, mut record) = {
            let mut children = self
                .children
                .lock()
                .map_err(|_| "subagent state poisoned")?;
            let key = Self::key_of(&children, target)?;
            // A worktree goes only through a recorded disposition: merge, discard, or the
            // engine's dispose seam, never a removal that drops the only copy of its work.
            if let Some(record) = children.get(&key)
                && let Some(tree) = &record.worktree
                && record.disposition.is_none()
            {
                return Err(format!(
                    "child \"{target}\" holds the worktree {}; rlm.merge_worktree(\"{target}\") or rlm.discard_worktree(\"{target}\") first",
                    tree.path().display()
                ));
            }
            let record = children
                .take(&key)
                .ok_or_else(|| format!("No RLM child matches \"{target}\""))?;
            (key, record)
        };
        let journal = !record.rows.end_journaled;
        let fresh = record.exit.is_none();
        if fresh {
            record.session.stop();
            // A lane refusal stays the cause of a plain removal; a repossession names itself.
            let cause = match exit {
                ChildExit::Reaped => record
                    .error
                    .take()
                    .unwrap_or_else(|| INTERRUPTED.to_owned()),
                other => crate::family::read_exit(Some(other)).verb.to_owned(),
            };
            // Off the roster no run can end it any more, which is all a repossession holds back.
            record.phase = crate::family::Phase::Live;
            record.step(Step::Exit(exit, Some(cause)));
        }
        self.retire_child(&record.session);
        // The lane settles under the journaled choice; one that cannot restores the record.
        let (mut record, settled) = self.settle_or_restore(&key, record)?;
        if let Err(reason) = commit(&record, settled.as_ref().map(|(_, candidate)| candidate)) {
            self.restore(&key, record, &reason);
            return Err(reason);
        }
        if journal {
            record.finish();
            let last = record.exit.unwrap_or(exit);
            let line = record.ended(&key, last);
            self.trail_ended(record.trail.as_ref(), line);
        }
        self.return_lease(&record);
        if let Some(claim) = self.claimed(&record.session_name) {
            claim(record.session_name.clone(), exit, record.error.clone());
        }
        let update = record.update(&key);
        let _ = self.options.events.send(AgentEvent::ChildUpdate { update });
        if let Ok(mut desk) = self.mail.lock() {
            desk.drop_respondent(
                &record.session_name,
                crate::family::read_exit(record.exit).verb,
            );
        }
        Ok((key, record, settled))
    }

    /// Invariant: a reap names the kept transcript, never its text, so an ending costs the
    /// owner one line on every later request and the product is one read away.
    pub fn reap(&self, target: &str) -> Result<Harvest, String> {
        let (_key, record, _settled) = self.retire(target)?;
        let produced = answer_text(&record.session.messages()).is_some();
        let name = record.session_name.clone();
        let kept = (record.session.store())
            .map(|store| self.reaped.keep(name.clone(), store))
            .is_some();
        let held = self.harvests.lock().is_ok_and(|held| held.contains(&name));
        if !held {
            let status = crate::family::read_exit(record.exit).status;
            let status = status.as_str();
            let address = if kept {
                format!("its transcript is history://{name}")
            } else {
                "it kept no transcript".to_owned()
            };
            (self.options.report)(
                AgentMessage::Custom {
                    custom_type: "reap".to_owned(),
                    content: UserContent::Text(format!("reaped {name} ({status}): {address}")),
                    display: true,
                    details: Some(json!({
                        "child": name,
                        "status": status,
                        "error": record.error,
                    })),
                    timestamp: yi_session::now_ms(),
                },
                true,
            );
        }
        Ok(Harvest { name, produced })
    }

    pub fn kept_transcript(&self, target: &str) -> Option<yi_session::SharedSession> {
        self.reaped.get(target)
    }

    pub fn delete(&self, target: &str) -> Result<Map<String, Value>, String> {
        let (key, record, settled) = self.retire(target)?;
        // Its stopped run may still be saving, so a follow-up writes through the same store.
        if let Some(store) = record.session.store() {
            self.reaped.keep(record.session_name.clone(), store);
        }
        let mut reply = Map::new();
        reply.insert("subagent".to_owned(), child_entry(&key, &record));
        if let Some((choice, candidate)) = settled {
            let mut disposition = candidate.as_reply();
            disposition.insert(
                "choice".to_owned(),
                serde_json::to_value(choice).map_err(|error| error.to_string())?,
            );
            reply.insert("disposition".to_owned(), Value::Object(disposition));
        }
        Ok(reply)
    }

    /// Whoever claims a child by name is told its ending, however it ends, and no one else is.
    pub(crate) fn claim(&self, name: &str, told: Arc<super::FinishFn>) {
        if let Ok(mut claims) = self.claims.lock() {
            claims.insert(name.to_owned(), told);
        }
    }

    pub(crate) fn claimed(&self, name: &str) -> Option<Arc<super::FinishFn>> {
        self.claims.lock().ok()?.remove(name)
    }

    pub(crate) fn retire_child(&self, session: &AgentSession) {
        self.ending(session.retire());
    }

    /// Held until it is done, for a close that has to wait for it.
    pub(crate) fn ending(&self, ending: crate::session::ending::Ending) {
        if let Ok(mut endings) = self.endings.lock() {
            endings.retain_mut(|ending| !ending.done());
            endings.push(ending);
        }
    }
}

/// A reap's name and whether it left a product; its worktree's fate is the engine's disposition.
pub struct Harvest {
    pub name: String,
    pub produced: bool,
}
