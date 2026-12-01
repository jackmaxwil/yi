//! A client's `plan.op` (`_yi/host`): the plans it may change, and every command an op sets,
//! judged before the op applies, so what runs at `done` is a string the gate already passed.

use serde_json::{Map, Value};
use yi_types::plan::canonical::Digest;
use yi_types::plan::contract::Decider;
use yi_types::plan::doc::{BlockedOn, Check, Delegation};

use super::declare::Blob;
use super::ops::{OWNER_AGENT, Op, OpRequest, PlanEngine};
use crate::schedule::{GateFn, HeartbeatService};

/// Invariant: every journal record drafted while a client's request runs carries this key; a
/// plan is a client's while its `init` does and no later record by the owner or the person lacks it.
const CLIENT_MARK: &str = "client";

pub(super) fn mark() -> Map<String, Value> {
    let client = crate::kernel::client::from_client();
    (client.then(|| (CLIENT_MARK.to_owned(), Value::Bool(true))))
        .into_iter()
        .collect()
}

/// The ops only the person may apply are left to the engine, which refuses them in its own words.
fn writes(op: &Op) -> bool {
    match op {
        Op::View { .. } | Op::Init { .. } | Op::FuseReset | Op::Resolve { .. } => false,
        Op::Accept { .. } => false,
        Op::Repair { resolutions } => resolutions.is_empty(),
        _ => true,
    }
}

/// A client changes only a plan a client opened; the person's and the model's it views.
pub(super) fn owned(engine: &PlanEngine, request: &OpRequest) -> Result<(), String> {
    if !writes(&request.op) {
        return Ok(());
    }
    // A plan that cannot be read is the engine's to refuse, in its own words.
    let Ok(id) = engine.resolve(request.plan.clone()) else {
        return Ok(());
    };
    let root = super::state::root_of(&id).map_err(|error| error.to_string())?;
    if engine.store().read(&root).is_err() {
        return Ok(());
    }
    let records = (engine.store().journal(&root).read()).map_or_else(|_| Vec::new(), |r| r.records);
    let mut client = false;
    for record in records.iter().filter(|record| !record.is_refusal()) {
        let marked = record.record.extra.get(CLIENT_MARK) == Some(&Value::Bool(true));
        let by = record.record.actor.trim_start_matches("agent://");
        if record.record.op == "init" && record.record.plan == root {
            client = marked;
        } else if by == OWNER_AGENT || by.starts_with("user://") {
            client &= marked;
        }
    }
    match client {
        true => Ok(()),
        false => Err(format!(
            "plan {root} is the person's or the model's, so a client views it and changes nothing: a client changes only a plan a client opened with init, until the person or the model changes it"
        )),
    }
}

/// The command a `cmd` checker or an `example` runner runs, read from the manifest its digest
/// names: the request's own blobs, then the plan's store, the bytes `done` reads.
fn manifest_command(
    engine: &PlanEngine,
    request: &OpRequest,
    digest: &Digest,
    (blobs, artifacts): (&[Blob], &[(String, String)]),
) -> Result<String, String> {
    let sent = (blobs.iter().map(|blob| blob.bytes.clone()))
        .chain(artifacts.iter().map(|(_, text)| text.clone().into_bytes()))
        .find(|bytes| Digest::of(bytes) == *digest);
    let stored = || {
        let id = engine.resolve(request.plan.clone()).ok()?;
        engine.store().artifacts(&id).get(digest).ok()
    };
    let bytes = sent.or_else(stored).ok_or_else(|| {
        format!("a checker names {digest}, which neither the request nor the plan holds, so its command cannot be judged")
    })?;
    let manifest: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    match manifest.get("command").and_then(Value::as_str) {
        Some(command) => Ok(command.to_owned()),
        None => Err(format!("the checker {digest} names no command to judge")),
    }
}

/// The `on` commands, then every check and acceptance command the parsed op sets at any depth: a
/// delegation's `accept` command and each `cmd` checker's and `example` runner's, each judged once.
pub(super) fn judged(
    engine: &PlanEngine,
    request: &OpRequest,
    sent: (&[Blob], &[(String, String)]),
    gate: Option<&GateFn>,
    mut commands: Vec<String>,
) -> Result<(), String> {
    let op = serde_json::to_value(&request.op).map_err(|error| error.to_string())?;
    let mut stack = vec![&op];
    while let Some(value) = stack.pop() {
        match value {
            Value::Object(map) => {
                let delegation = map.get("delegation").cloned();
                if let Some(Ok(Delegation {
                    accept: Check::Command(command),
                    ..
                })) = delegation.map(serde_json::from_value::<Delegation>)
                {
                    commands.push(command);
                }
                let decider = map.get("decider").cloned();
                let runs = match decider.map(serde_json::from_value::<Decider>) {
                    Some(Ok(Decider::Cmd { checker, .. })) => Some(checker.digest),
                    Some(Ok(Decider::Example { runner, .. })) => Some(runner.digest),
                    _ => None,
                };
                if let Some(digest) = runs {
                    commands.push(manifest_command(engine, request, &digest, sent)?);
                }
                stack.extend(map.values());
            }
            Value::Array(items) => stack.extend(items),
            _ => {}
        }
    }
    commands.sort();
    commands.dedup();
    let Some(gate) = gate.filter(|_| !commands.is_empty()) else {
        return match commands.first() {
            Some(command) => Err(format!(
                "`{command}` runs at done, and this session has no gate to judge it"
            )),
            None => Ok(()),
        };
    };
    commands
        .iter()
        .find_map(|command| gate(command))
        .map_or(Ok(()), Err)
}

/// A client's `block` arms its wait in the request itself, counted against the session's
/// standing work and held to the client floor; the id takes it back if the op is refused.
pub(super) fn armed_wait(
    beat: Option<&HeartbeatService>,
    engine: &PlanEngine,
    request: &OpRequest,
) -> Result<Option<String>, String> {
    let Op::Block { label, on, .. } = &request.op else {
        return Ok(None);
    };
    let waits = matches!(on, BlockedOn::Watch(_)) || crate::schedule::clock::wait_of(on).is_some();
    if !waits {
        return Ok(None);
    }
    let beat = beat.ok_or("this session has no scheduler to arm a client's wait")?;
    let plan = engine
        .resolve(request.plan.clone())
        .map_err(|error| error.to_string())?;
    beat.arm_client(&plan, label, on).map(Some)
}
