//! The split notice: a parent with more different briefs in flight than `family.split` is told
//! that a supervisor exists, in the reply to the spawn that crossed it. It never refuses.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Map, Value};

use super::service::Standing;
use super::{Given, SubagentHost, reader};

/// The owner's starting number: "if you think your work will take more than 4 subagents".
pub(crate) const SPLIT: usize = 4;

/// Invariant: two children share a brief when role, tools, schema and prompt text match, so
/// what varies between same-rule children belongs in the partition, which is left out here.
fn shape(prompt: &str, kwargs: &Map<String, Value>) -> String {
    let said = |key: &str| kwargs.get(key).filter(|value| !value.is_null());
    let part = |key: &str| said(key).map(Value::to_string).unwrap_or_default();
    // A bare call is a reader, as admission makes it: the two spellings are one brief.
    let role = said("role").and_then(Value::as_str).unwrap_or("reader");
    let (tools, schema) = (part("tools"), part("schema"));
    crate::fetch::content_hash(&format!("{role}\0{tools}\0{schema}\0{prompt}"))
}

impl SubagentHost {
    /// Validates, admits, spawns detached, returns the handle at admission.
    pub fn spawn(
        self: &Arc<Self>,
        prompt: String,
        kwargs: Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        self.admit(prompt, kwargs, Standing::Worker, None)
    }

    pub(crate) fn spawn_given(
        self: &Arc<Self>,
        prompt: String,
        kwargs: Map<String, Value>,
        given: Given,
    ) -> Result<Map<String, Value>, String> {
        self.admit(prompt, kwargs, Standing::Worker, Some(given))
    }

    /// `rlm.run`'s road. A plan row's child comes by [`SubagentHost::spawn`] and is not counted:
    /// its brief carries its row's label, so every row would read as a brief of its own.
    pub(crate) fn spawn_counted(
        self: &Arc<Self>,
        prompt: String,
        kwargs: Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let supervises = kwargs.get("role").and_then(Value::as_str) == Some("supervisor");
        let shape = shape(&prompt, &kwargs);
        let mut reply = self.spawn(prompt, kwargs)?;
        let child = reply.get("rlm_child_id").and_then(Value::as_str);
        let briefs = child
            .filter(|_| !supervises)
            .and_then(|id| self.briefs(id, shape));
        let split = crate::levers::get().family_split;
        // Never point a parent at a role its own depth refuses.
        let seat = (self.options.depth, self.options.max_depth);
        let seated = reader::admits(
            Some(reader::Role::Supervisor),
            (false, false),
            seat.0,
            seat.1,
        );
        let Some(briefs) = briefs.filter(|briefs| *briefs > split && seated.is_ok()) else {
            return Ok(reply);
        };
        let line = format!(
            "[{briefs} different briefs in flight, past family.split {split}: a supervisor can take one area and brief its own children, rlm.run(brief, role=\"supervisor\", partition=[...]); children that differ only in what they read are one brief with a different partition each]"
        );
        (self.options.notice)(&line, None);
        let next = reply
            .get("next")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let next = format!("{line}\n{next}").trim_end().to_owned();
        reply.insert("next".to_owned(), next.into());
        Ok(reply)
    }

    /// Marks the child with its brief's shape; the different briefs now in flight when this
    /// one is new among them, `None` when a live child already carries it.
    fn briefs(&self, child: &str, shape: String) -> Option<usize> {
        let mut children = self.children.lock().ok()?;
        let mut live: HashSet<&str> = children
            .values()
            .filter(|record| record.exit.is_none() && !record.rows.shape.is_empty())
            .map(|record| record.rows.shape.as_str())
            .collect();
        // A child that ended before it was marked is not in flight and draws nothing.
        let running = children
            .get(child)
            .is_some_and(|record| record.exit.is_none());
        let fresh = (running && live.insert(&shape)).then_some(live.len());
        children.get_mut(child)?.rows.shape = shape;
        fresh
    }
}
