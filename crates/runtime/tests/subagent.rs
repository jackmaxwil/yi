//! The host's own rules for a child: how an exit reads, and what a spawn may draw (D215).

use crate::scratch;
use crate::support;

use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use yi_runtime::family::{MemberState, read_exit};
use yi_types::subagent::{ChildActivity, ChildExit, ChildStatus, ChildUpdate, FailClass};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Dies with `read_exit` as the one reading: give any surface its own mapping and one of these
/// rows splits, which is the TUI showing `completed` for a child the model was told had failed.
#[test]
fn status_state_and_notice_derive_from_one_exit() -> TestResult {
    let provider = ChildExit::Failed {
        class: FailClass::Provider,
    };
    let rows = [
        (
            None,
            ChildStatus::Running,
            MemberState::Running,
            "running",
            "running",
        ),
        (
            Some(ChildExit::Completed),
            ChildStatus::Completed,
            MemberState::Finished,
            "finished",
            "done",
        ),
        (
            Some(provider),
            ChildStatus::Error,
            MemberState::Failed,
            "failed",
            "failed",
        ),
        (
            Some(ChildExit::Interrupted),
            ChildStatus::Error,
            MemberState::Failed,
            "interrupted",
            "cancelled",
        ),
        (
            Some(ChildExit::Reaped),
            ChildStatus::Error,
            MemberState::Failed,
            "reaped",
            "reaped",
        ),
        (
            Some(ChildExit::Repossessed),
            ChildStatus::Error,
            MemberState::Failed,
            "repossessed",
            "revoked",
        ),
        (
            Some(ChildExit::Other),
            ChildStatus::Error,
            MemberState::Failed,
            "ended",
            "failed",
        ),
    ];
    for (exit, status, state, verb, row) in rows {
        let reading = read_exit(exit);
        assert_eq!(
            (reading.status, reading.state, reading.verb, reading.row),
            (status, state, verb, row)
        );
    }
    // The wire keeps its three status words; the exit rides beside them and may be absent.
    let old = r#"{"id":"sub-1","name":"a","status":"error","activity":"waiting","toolUseCount":0,"tokenCount":0}"#;
    let parsed: ChildUpdate = serde_json::from_str(old)?;
    assert_eq!((&parsed.status, parsed.exit), (&ChildStatus::Error, None));
    assert_eq!(serde_json::to_string(&parsed)?, old);
    let typed = ChildUpdate {
        exit: Some(provider),
        ..parsed
    };
    assert!(
        serde_json::to_string(&typed)?.ends_with(r#""exit":{"kind":"failed","class":"provider"}}"#)
    );
    Ok(())
}

fn kwargs(pairs: &[(&str, Value)]) -> Map<String, Value> {
    std::iter::once(("role", json!("root")))
        .chain(pairs.iter().cloned())
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

fn family(label: &str) -> Result<(scratch::Scratch, support::Family), Box<dyn std::error::Error>> {
    let root = scratch::Scratch::new(label)?;
    let store = support::memory_store(label);
    let family = support::family(root.to_path_buf(), std::env::temp_dir(), store, None);
    Ok((root, family))
}

/// Dies with no `cost` on a member: the parent sees tokens but not the dollars a child spent,
/// which is the reader-model choice made blind to price.
#[tokio::test]
async fn status_reports_the_summed_cost_of_a_child() -> TestResult {
    let (_root, family) = family("yi-status-cost")?;
    family
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("priced"))]))?;
    assert!(family.reaches("priced", "finished").await);
    let status = family.host.status();
    let members = status["members"].as_array().ok_or("no members")?;
    let member = members
        .iter()
        .find(|member| member["name"] == "priced")
        .ok_or("no priced member")?;
    assert_eq!(member["cost"], json!(0.25), "{member}");
    Ok(())
}

/// Dies with the refusal in `draw`: clamp instead and a child told it has ten minutes is cut
/// at two with no word why, which is the silent failure the both-numbers refusal replaces.
#[tokio::test]
async fn a_deadline_past_the_parents_bound_is_refused_with_both_numbers() -> TestResult {
    let (_root, family) = family("yi-lease-deadline")?;
    family
        .host
        .set_deadline(Instant::now().checked_add(Duration::from_secs(120)));
    let spawn = |name: &str, seconds: u64| {
        let asked = kwargs(&[("name", json!(name)), ("deadline_s", json!(seconds))]);
        family.host.spawn("work".to_owned(), asked)
    };
    let refused = spawn("greedy", 600)
        .err()
        .ok_or("a ten minute ask was admitted")?;
    assert!(refused.contains("600000 ms"), "the ask is named: {refused}");
    let bound = refused
        .split_whitespace()
        .filter_map(|word| word.parse::<u64>().ok())
        .find(|number| (80_000..=90_000).contains(number));
    assert!(bound.is_some(), "the parent's bound is named: {refused}");
    assert!(family.built.lock().map_err(|_| "poisoned")?.is_empty());

    spawn("modest", 60)?;
    family
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("heir"))]))?;
    let built = family.built.lock().map_err(|_| "poisoned")?;
    assert_eq!(built[0].deadline, Some(Duration::from_secs(60)));
    let inherited = built[1]
        .deadline
        .ok_or("an omitted deadline inherits the bound")?;
    assert!(
        (Duration::from_secs(80)..=Duration::from_secs(90)).contains(&inherited),
        "the parent's clock less its cleanup grace: {inherited:?}"
    );
    drop(built);

    family.host.set_deadline(Some(Instant::now()));
    let expired = spawn("late", 1)
        .err()
        .ok_or("an expired parent leased time")?;
    assert!(expired.contains("has passed"), "{expired}");
    Ok(())
}

/// Dies with a silent zero or tiny lease near the parent's clock: admission must refuse and
/// tell the parent both numbers, while an explicit shorter ask stays the caller's choice.
#[tokio::test]
async fn an_inherited_window_under_the_minimum_is_refused_but_an_explicit_short_deadline_is_kept()
-> TestResult {
    let (_root, family) = family("yi-lease-min-deadline")?;
    family
        .host
        .set_deadline(Instant::now().checked_add(Duration::from_secs(80)));
    let refused = family
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("short"))]))
        .err()
        .ok_or("an under-minimum inherited deadline was admitted")?;
    assert!(
        refused.contains("60000 ms") && refused.contains("cleanup"),
        "the minimum and cleanup reserve are named: {refused}"
    );
    assert!(
        family.built.lock().map_err(|_| "poisoned")?.is_empty(),
        "nothing was built"
    );

    family.host.spawn(
        "work".to_owned(),
        kwargs(&[("name", json!("explicit")), ("deadline_s", json!(30))]),
    )?;
    assert_eq!(
        family.built.lock().map_err(|_| "poisoned")?[0].deadline,
        Some(Duration::from_secs(30))
    );

    family.host.set_deadline(None);
    family
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("free"))]))?;
    assert_eq!(
        family.built.lock().map_err(|_| "poisoned")?[1].deadline,
        None,
        "no parent clock and no ask means no work deadline"
    );
    Ok(())
}

/// Dies with the old grant-span arithmetic: a slow admission would start the child's clock at
/// build time and hand it the whole lease again instead of what remained from the grant.
#[tokio::test]
async fn a_child_deadline_counts_from_the_grant_clock_not_build_completion() -> TestResult {
    let (_root, family) = family("yi-lease-grant-clock")?;
    let ticks = Arc::new(AtomicU64::new(1_000_000));
    let clock = Arc::clone(&ticks);
    family.host.set_lease_clock(
        Some(Arc::new(move || clock.fetch_add(1_000, Ordering::SeqCst))),
        None,
    );
    family.host.spawn(
        "work".to_owned(),
        kwargs(&[("name", json!("from-grant")), ("deadline_s", json!(60))]),
    )?;
    let built = family.built.lock().map_err(|_| "poisoned")?;
    let deadline = built[0].deadline.ok_or("the explicit deadline was lost")?;
    assert!(
        deadline < Duration::from_secs(60) && deadline >= Duration::from_secs(55),
        "the build clock was read after the grant: {deadline:?}"
    );
    Ok(())
}

/// Dies with the child's clock stamped on the parent's host while wiring the child's plan:
/// every later spawn from the live parent is refused once that shorter clock elapses.
#[tokio::test]
async fn a_child_build_leaves_the_parents_lease_deadline_alone() -> TestResult {
    let root = scratch::Scratch::new("yi-lease-parent-clock")?;
    for dir in ["project", "home", "rlm", "plans"] {
        std::fs::create_dir_all(root.join(dir))?;
    }
    yi_runtime::admission::fix_roomy_sample();
    let provider = Arc::new(yi_runtime::ProviderStream::new(None));
    let config = || yi_runtime::SessionConfig {
        system_prompt: String::new(),
        model: crate::faux_model::faux_model(128_000),
        thinking_level: None,
        tool_execution: yi_loop::ExecutionMode::Sequential,
    };
    let mut parent_session = yi_runtime::AgentSession::new(config(), Arc::clone(&provider));
    let parent_host = yi_runtime::attach_runtime(
        &mut parent_session,
        yi_runtime::RuntimeWiring {
            deadline: Some(Duration::from_secs(120)),
            ..crate::wiring::root_wiring(Arc::clone(&provider), &root)
        },
    );
    let link = yi_runtime::ParentLink {
        child_name: "probe".to_owned(),
        host: Arc::downgrade(&parent_host),
        supervises: false,
    };
    let mut child_session = yi_runtime::AgentSession::new(config(), Arc::clone(&provider));
    let _child_host = yi_runtime::attach_runtime(
        &mut child_session,
        yi_runtime::RuntimeWiring {
            depth: 1,
            parent_link: Some(link),
            deadline: Some(Duration::from_millis(100)),
            ..crate::wiring::root_wiring(Arc::clone(&provider), &root)
        },
    );
    tokio::time::sleep(Duration::from_millis(150)).await;
    let spawn = |name: &str, seconds: u64| {
        let asked = kwargs(&[("name", json!(name)), ("deadline_s", json!(seconds))]);
        parent_host.spawn("work".to_owned(), asked)
    };
    let refused = spawn("greedy", 600)
        .err()
        .ok_or("the parent's real clock was ignored")?;
    assert!(refused.contains("600000 ms"), "the ask is named: {refused}");
    let bound = refused
        .split_whitespace()
        .filter_map(|word| word.parse::<u64>().ok())
        .find(|number| (80_000..=90_000).contains(number));
    assert!(
        bound.is_some(),
        "the parent's real bound is named: {refused}"
    );
    let admitted = spawn("after", 10)?;
    assert_eq!(admitted["name"], json!("after"));
    parent_host.close();
    Ok(())
}

/// Dies with a child on a different read bound than a root: a child writes a whole document
/// in one response from a thinking model, so both defaults carry the same 900 s wait.
#[tokio::test]
async fn a_child_and_a_root_share_the_default_read_deadline() -> TestResult {
    let (_root, family) = family("yi-child-deadline")?;
    family
        .host
        .spawn("write".to_owned(), kwargs(&[("name", json!("author"))]))?;
    let built = family.built.lock().map_err(|_| "poisoned")?;
    assert_eq!(built[0].read_timeout_secs, Some(900));
    Ok(())
}

/// Dies with the reservation in `draw` and `Children::reserved`: mint instead and two children
/// each draw the whole budget, so the root's one budget is spent twice.
#[tokio::test]
async fn a_spawn_asking_past_the_parents_deadline_or_tokens_is_refused_with_both_numbers()
-> TestResult {
    let (_root, family) = family("yi-lease-tokens")?;
    family
        .host
        .set_grant(yi_runtime::Wall::default(), Some(5_000));
    let spawn = |name: &str, tokens: u64| {
        let asked = kwargs(&[("name", json!(name)), ("tokens", json!(tokens))]);
        family.host.spawn("work".to_owned(), asked)
    };
    spawn("first", 3_000)?;
    let refused = spawn("second", 3_000)
        .err()
        .ok_or("the budget was leased twice")?;
    assert!(
        refused.contains("3000") && refused.contains("2000 of its 5000"),
        "the ask and what is left are both named: {refused}"
    );
    spawn("third", 2_000)?;
    assert_eq!(
        family.built.lock().map_err(|_| "poisoned")?[1].tokens,
        Some(2_000)
    );
    let zero = spawn("fourth", 0)
        .err()
        .ok_or("a zero lease was admitted")?;
    assert!(zero.contains("positive"), "{zero}");
    Ok(())
}

/// Dies with the refusal in `Ask::from_kwargs`: admit it and a child outlives its parent with
/// nobody holding its address, budget, inbox, artifacts or deadline.
#[tokio::test]
async fn abandon_is_refused_until_a_supervisor_exists() -> TestResult {
    let (_root, family) = family("yi-lease-abandon")?;
    let spawn = |policy: Value| {
        let asked = kwargs(&[("name", json!("orphan")), ("parent_close", policy)]);
        family.host.spawn("work".to_owned(), asked)
    };
    for policy in [json!("abandon"), json!({"policy": "abandon"})] {
        let refused = spawn(policy).err().ok_or("abandon was admitted")?;
        assert!(refused.contains("abandon"), "{refused}");
    }
    assert!(family.built.lock().map_err(|_| "poisoned")?.is_empty());
    spawn(json!({"policy": "terminate", "grace_ms": 5_000}))?;
    Ok(())
}

/// Dies with `Wall::under` at spawn: drop it and a walled child hands its own child the file
/// it was walled off from, by spawning it with no wall at all.
#[tokio::test]
async fn a_child_cannot_spawn_with_a_smaller_wall_than_its_parent() -> TestResult {
    let (_root, family) = family("yi-lease-wall")?;
    let held = yi_runtime::Wall {
        deny_write: vec!["/repo/spec.md".into()],
        deny_read: vec!["/repo/secrets".into()],
        deny_url: vec!["kernel://".to_owned()],
        container: None,
        isolated: false,
        ..Default::default()
    };
    family.host.set_grant(held.clone(), None);
    family
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("bare"))]))?;
    let own = kwargs(&[("name", json!("own")), ("deny_url", json!(["plan://"]))]);
    family.host.spawn("work".to_owned(), own)?;
    let built = family.built.lock().map_err(|_| "poisoned")?;
    assert_eq!(
        built[0].wall, held,
        "no wall asked for is still the parent's wall"
    );
    assert_eq!(built[1].wall.deny_write, held.deny_write);
    assert_eq!(built[1].wall.deny_url, ["plan://", "kernel://"]);
    Ok(())
}

/// Dies with the spawn's own isolation assigned over `Wall::under`'s, or a container left out of
/// it: a contained child's plain child writes the board, and the root unpickles what it put.
#[tokio::test]
async fn an_isolated_parents_unisolated_child_stays_contained() -> TestResult {
    let (_bare_root, bare) = family("yi-lease-unisolated")?;
    bare.host
        .spawn("work".to_owned(), kwargs(&[("name", json!("bare"))]))?;
    let plain = bare.built.lock().map_err(|_| "poisoned")?[0]
        .wall
        .contained();
    assert!(!plain, "a plain child of a root keeps the board");
    let (_root, walled) = family("yi-lease-isolated")?;
    let held = yi_runtime::Wall {
        isolated: true,
        ..yi_runtime::Wall::default()
    };
    walled.host.set_grant(held, None);
    walled
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("bare"))]))?;
    let built = walled.built.lock().map_err(|_| "poisoned")?;
    assert!(built[0].wall.contained(), "{:?}", built[0].wall);
    let (_boxed_root, boxed) = family("yi-lease-container")?;
    let held = yi_runtime::Wall {
        container: Some("alpine".to_owned()),
        ..yi_runtime::Wall::default()
    };
    boxed.host.set_grant(held, None);
    boxed
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("bare"))]))?;
    let child = &boxed.built.lock().map_err(|_| "poisoned")?[0].wall;
    assert!(
        child.contained(),
        "a container's child is contained: {child:?}"
    );
    Ok(())
}

/// Dies with `seen` advanced by every reply: the run loop's own cursor moves the model's bare
/// one past a child it never saw, so its next bare wait blocks to the cap on a finished child.
#[tokio::test]
async fn a_cursor_carrying_wait_leaves_the_bare_cursor_alone() -> TestResult {
    use yi_kernel::client::HostHandlers;
    let (_root, family) = family("yi-wait-cursor")?;
    let mut registry = yi_runtime::HostRegistry::default();
    family.host.register(&mut registry);
    let wait = |cursor: Option<u64>| {
        let mut payload = kwargs(&[("timeout_ms", json!(1_000))]);
        if let Some(cursor) = cursor {
            payload.insert("cursor".to_owned(), json!(cursor));
        }
        registry.dispatch("rlm.wait", payload)
    };
    family
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("a"))]))?;
    assert!(family.reaches("a", "finished").await);
    let bare = wait(None).ok_or("rlm.wait")?.await?;
    let epoch = bare["cursor"].as_u64().ok_or("cursor")?;
    family
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("b"))]))?;
    assert!(family.reaches("b", "finished").await);
    wait(Some(epoch)).ok_or("rlm.wait")?.await?;
    let started = Instant::now();
    let again = wait(None).ok_or("rlm.wait")?.await?;
    assert!(
        started.elapsed() < Duration::from_millis(900),
        "b moved since the bare waiter last looked"
    );
    assert!(
        again["changed"]
            .as_array()
            .is_some_and(|names| names.iter().any(|name| name.as_str() == Some("b"))),
        "{again:?}"
    );
    Ok(())
}

/// Dies with the reap recorded at the finish's epoch: the waiter had read `a` finish, so the reap
/// was no news, and with `b` live the next bare wait slept to its timeout. The reap wakes it once,
/// named: a wake naming no one answered `rlm.wait(300)` in 20 ms, four times.
#[tokio::test]
async fn a_bare_wait_wakes_once_on_the_reap_of_a_child_it_saw_finish() -> TestResult {
    use yi_kernel::client::HostHandlers;
    let root = scratch::Scratch::new("yi-wait-reap")?;
    let store = support::memory_store("yi-wait-reap");
    let family = support::family(
        root.to_path_buf(),
        std::env::temp_dir(),
        store,
        Some("sleep 3"),
    );
    let mut registry = yi_runtime::HostRegistry::default();
    family.host.register(&mut registry);
    let wait = || {
        let payload = kwargs(&[("timeout_ms", json!(1_000))]);
        registry.dispatch("rlm.wait", payload)
    };
    family
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("a"))]))?;
    assert!(family.reaches("a", "finished").await);
    family
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("b"))]))?;
    wait().ok_or("rlm.wait")?.await?;
    family.host.delete("a")?;
    let started = Instant::now();
    let again = wait().ok_or("rlm.wait")?.await?;
    assert!(
        started.elapsed() < Duration::from_millis(900),
        "the reap is news: {again:?}"
    );
    let names = again["changed"].as_array().ok_or("changed")?;
    assert!(names.contains(&json!("a")), "{again:?}");
    let later = wait().ok_or("rlm.wait")?.await?;
    let names = later["changed"].as_array().ok_or("changed")?;
    assert!(!names.contains(&json!("a")), "a reap wakes once: {later:?}");
    Ok(())
}

/// Dies with a reap erasing the move it ends: `a` exits and is reaped between two bare waits
/// while `b` runs, so the second read nothing, slept, and held the plan's notice on `a`.
#[tokio::test]
async fn a_bare_wait_wakes_on_a_child_that_ended_and_was_reaped_unseen() -> TestResult {
    use yi_kernel::client::HostHandlers;
    let root = scratch::Scratch::new("yi-wait-unseen")?;
    let store = support::memory_store("yi-wait-unseen");
    let family = support::family(
        root.to_path_buf(),
        std::env::temp_dir(),
        store,
        Some("sleep 3"),
    );
    let mut registry = yi_runtime::HostRegistry::default();
    family.host.register(&mut registry);
    let wait = || {
        let payload = kwargs(&[("timeout_ms", json!(1_000))]);
        registry.dispatch("rlm.wait", payload)
    };
    for name in ["a", "b"] {
        let named = kwargs(&[("name", json!(name))]);
        family.host.spawn("work".to_owned(), named)?;
    }
    wait().ok_or("rlm.wait")?.await?;
    family.host.interrupt("a")?;
    assert!(family.reaches("a", "failed").await);
    family.host.delete("a")?;
    let started = Instant::now();
    let again = wait().ok_or("rlm.wait")?.await?;
    assert!(
        started.elapsed() < Duration::from_millis(900),
        "a's end is news to this waiter: {again:?}"
    );
    let names = again["changed"].as_array().ok_or("changed")?;
    assert!(names.contains(&json!("a")), "{again:?}");
    Ok(())
}

/// Dies with `yi ask` holding on `busy`, which a stuck child keeps true: a finished run stayed
/// open until its deadline, 1303 s after the last answer. A moving child of either kind holds.
#[tokio::test]
async fn an_ended_owner_turn_waits_on_a_moving_child() -> TestResult {
    let root = scratch::Scratch::new("yi-ask-hold")?;
    let store = support::memory_store("yi-ask-hold");
    let family = support::family(
        root.to_path_buf(),
        std::env::temp_dir(),
        store,
        Some("sleep 3"),
    );
    family
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("mine"))]))?;
    assert!(family.host.busy());
    assert!(
        family.host.holds_owner(),
        "the model's own rlm.run child holds the run"
    );
    family
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("plan/todo"))]))?;
    assert!(
        family.host.holds_owner(),
        "a moving plan child holds the run"
    );
    Ok(())
}

/// Dies with `settling` bumped inside the finish hook: between the exit and the hook `busy`
/// reads false, and `yi ask` ends before the finish reaches the owner.
#[tokio::test]
async fn a_finishing_child_keeps_the_host_busy_from_its_exit() -> TestResult {
    let (_root, family) = family("yi-settling-gap")?;
    let seen: std::sync::Arc<std::sync::Mutex<Vec<bool>>> = std::sync::Arc::default();
    let (host, told) = (std::sync::Arc::downgrade(&family.host), seen.clone());
    let hook: std::sync::Arc<yi_runtime::subagent::FinishFn> =
        std::sync::Arc::new(move |_name, _exit, _error| {
            if let (Some(host), Ok(mut told)) = (host.upgrade(), told.lock()) {
                told.push(host.busy());
            }
            false
        });
    family.host.set_finished(hook);
    family
        .host
        .spawn("work".to_owned(), kwargs(&[("name", json!("a"))]))?;
    assert!(family.reaches("a", "finished").await);
    assert_eq!(*seen.lock().map_err(|_| "poisoned")?, [true]);
    Ok(())
}

/// Dies with a refused timeout replaced by the five-minute cap: `rlm.wait(-5)` answered
/// `timeout_ms: 300000, clamped: false`, and `rlm.receive(-1)` slept the whole cap unasked.
#[tokio::test]
async fn a_negative_or_non_numeric_timeout_is_refused_naming_it() -> TestResult {
    use yi_kernel::client::HostHandlers;
    let (_root, family) = family("yi-wait-negative")?;
    let mut registry = yi_runtime::HostRegistry::default();
    family.host.register(&mut registry);
    let config = yi_runtime::SessionConfig {
        system_prompt: "sys".to_owned(),
        model: support::faux_model(128_000),
        thinking_level: None,
        tool_execution: yi_loop::ExecutionMode::Sequential,
    };
    let provider = std::sync::Arc::new(yi_runtime::ProviderStream::new(None));
    let session = yi_runtime::AgentSession::new(config, provider);
    yi_runtime::mailbox::register_receive(&session, &family.host, &mut registry);
    for asked in [json!(-5_000), json!("soon")] {
        let payload = kwargs(&[
            ("timeout_ms", asked.clone()),
            ("target", json!("a")),
            ("message", json!("hi")),
        ]);
        for verb in ["rlm.wait", "rlm.receive", "agent_message.request"] {
            let call = registry.dispatch(verb, payload.clone()).ok_or(verb)?;
            match tokio::time::timeout(Duration::from_secs(5), call).await {
                Ok(Err(refusal)) => {
                    assert!(refusal.contains(&asked.to_string()), "{verb}: {refusal}")
                }
                Ok(Ok(reply)) => return Err(format!("{verb}({asked}) answered {reply:?}").into()),
                Err(_) => return Err(format!("{verb}({asked}) waited past 5 s").into()),
            }
        }
    }
    Ok(())
}

/// Dies with a miss naming nothing: `rlm.result("no-such")` said only that nothing matched,
/// where `rlm.status` names the children there are.
#[tokio::test]
async fn an_unknown_child_is_refused_naming_the_children_there_are() -> TestResult {
    let (_root, family) = family("yi-no-such-child")?;
    for name in ["b", "a"] {
        let named = kwargs(&[("name", json!(name))]);
        family.host.spawn("work".to_owned(), named)?;
    }
    let refusal = family
        .host
        .result("no-such", None)
        .err()
        .ok_or("no-such matched")?;
    assert_eq!(
        refusal,
        "No RLM child matches \"no-such\"; the children are: a, b"
    );
    Ok(())
}

/// Dies with no hard stop: a child held in a tool ran past its work deadline while the host
/// recorded it `Interrupted` and kept the slot live.
#[tokio::test]
async fn a_child_still_running_at_its_deadline_fails_with_deadline_class() -> TestResult {
    let root = scratch::Scratch::new("yi-deadline-stop")?;
    let store = support::memory_store("deadline-stop");
    let family = support::family(
        root.to_path_buf(),
        std::env::temp_dir(),
        store,
        Some("sleep 1000"),
    );
    let now = Arc::new(AtomicU64::new(1_000_000));
    let clock = Arc::clone(&now);
    let timers = Arc::new(AtomicU64::new(0));
    let timer_count = Arc::clone(&timers);
    family.host.set_lease_clock(
        Some(Arc::new(move || clock.load(Ordering::SeqCst))),
        Some(Arc::new(move |_| {
            timer_count.fetch_add(1, Ordering::SeqCst);
        })),
    );
    family.host.spawn(
        "hold".to_owned(),
        kwargs(&[("name", json!("stalled")), ("deadline_s", json!(5))]),
    )?;
    let mut executing = false;
    for _ in 0..400 {
        if family
            .host
            .children_view()
            .iter()
            .any(|view| view.update.activity == ChildActivity::Executing)
        {
            executing = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(executing, "the child never reached its held tool");
    assert_eq!(timers.load(Ordering::SeqCst), 1, "the deadline was armed");
    now.fetch_add(6_000, Ordering::SeqCst);
    assert!(
        family.host.expire().await.is_empty(),
        "a deadline stop is not a repossession"
    );
    assert!(
        family.reaches("stalled", "failed").await,
        "the child never failed: {:?}",
        family.state_of("stalled")
    );
    let views = family.host.children_view();
    let view = views.first().ok_or("the record was reaped")?;
    assert_eq!(
        view.update.exit,
        Some(ChildExit::Failed {
            class: FailClass::Deadline
        })
    );
    assert!(
        view.update
            .error
            .as_deref()
            .is_some_and(|error| error.contains("deadline ended the run")),
        "{:?}",
        view.update.error
    );
    Ok(())
}

#[tokio::test]
async fn a_child_that_answers_before_its_deadline_still_completes() -> TestResult {
    let (_root, family) = family("yi-deadline-complete")?;
    family.host.spawn(
        "work".to_owned(),
        kwargs(&[("name", json!("quick")), ("deadline_s", json!(30))]),
    )?;
    assert!(family.reaches("quick", "finished").await);
    let views = family.host.children_view();
    assert_eq!(views[0].update.exit, Some(ChildExit::Completed));
    Ok(())
}

/// Dies with an extension that arms no timer: the old deadline would hard-stop a child the
/// parent has already extended.
#[tokio::test]
async fn a_parent_extension_moves_a_live_childs_deadline_and_journals_it() -> TestResult {
    let root = scratch::Scratch::new("yi-extend-deadline")?;
    let store = support::memory_store("extend-deadline");
    let family = support::family(
        root.to_path_buf(),
        std::env::temp_dir(),
        store,
        Some("sleep 1000"),
    );
    let now = Arc::new(AtomicU64::new(2_000_000));
    let clock = Arc::clone(&now);
    let timers = Arc::new(AtomicU64::new(0));
    let timer_count = Arc::clone(&timers);
    family.host.set_lease_clock(
        Some(Arc::new(move || clock.load(Ordering::SeqCst))),
        Some(Arc::new(move |_| {
            timer_count.fetch_add(1, Ordering::SeqCst);
        })),
    );
    family.host.spawn(
        "hold".to_owned(),
        kwargs(&[("name", json!("extendible")), ("deadline_s", json!(5))]),
    )?;
    let mut reached = false;
    for _ in 0..400 {
        if family
            .host
            .children_view()
            .iter()
            .any(|view| view.update.activity == ChildActivity::Executing)
        {
            reached = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(reached, "the child never reached its held tool");
    let reply = family.host.extend("extendible", 10_000)?;
    assert!(
        reply["extended"]
            .as_str()
            .is_some_and(|id| id.starts_with("sub-"))
    );
    assert_eq!(reply["previous_deadline_ms"], json!(2_005_000));
    assert_eq!(reply["deadline_ms"], json!(2_015_000));
    assert_eq!(timers.load(Ordering::SeqCst), 2);
    assert_eq!(family.extensions().len(), 1);
    now.fetch_add(6_000, Ordering::SeqCst);
    assert!(family.host.expire().await.is_empty());
    assert_eq!(
        family.state_of("extendible").as_deref(),
        Some("running"),
        "the old deadline must not stop an extended child"
    );
    now.fetch_add(10_000, Ordering::SeqCst);
    assert!(family.host.expire().await.is_empty());
    assert!(family.reaches("extendible", "failed").await);
    let views = family.host.children_view();
    assert_eq!(
        views[0].update.exit,
        Some(ChildExit::Failed {
            class: FailClass::Deadline
        })
    );
    let ended = family.host.extend("extendible", 1_000).err();
    assert!(
        ended
            .as_ref()
            .is_some_and(|error| error.contains("already ended")),
        "{ended:?}"
    );
    Ok(())
}

fn frozen_lease_clock(family: &support::Family) -> Arc<AtomicU64> {
    let now = Arc::new(AtomicU64::new(1_000_000));
    let clock = Arc::clone(&now);
    family
        .host
        .set_lease_clock(Some(Arc::new(move || clock.load(Ordering::SeqCst))), None);
    now
}

#[tokio::test]
async fn a_parent_cannot_extend_a_child_writing_its_last_word() -> TestResult {
    let root = scratch::Scratch::new("yi-extend-last-word")?;
    let store = support::memory_store("extend-last-word");
    let family = support::family(
        root.to_path_buf(),
        std::env::temp_dir(),
        store,
        Some("sleep 1000"),
    );
    let now = frozen_lease_clock(&family);
    family.hold.arm("text_delta", 1);
    family.host.spawn(
        "hold".to_owned(),
        kwargs(&[("name", json!("finishing")), ("deadline_s", json!(5))]),
    )?;
    assert!(
        support::wait_until(4_500, || family.hold.reached()).await,
        "the final answer never started"
    );
    let views = family.host.children_view();
    let child = views.first().ok_or("the child disappeared")?;
    let store = child.session.store().ok_or("the child has no transcript")?;
    let entries =
        yi_session::lock_session(&store).find_entries(&yi_session::EntryQuery::default())?;
    assert!(entries.iter().any(|entry| matches!(entry, yi_types::entry::Entry::Message { message, .. } if message.plain_text().contains("[deadline] Time is up"))), "the held stream is not the forced final answer");
    let refusal = family.host.extend("finishing", 10_000);
    assert_eq!(
        refusal,
        Err("child \"finishing\" is writing its final answer and cannot be extended".to_owned())
    );
    assert!(
        family.extensions().is_empty(),
        "a refused extension was journaled"
    );
    now.store(1_005_000, Ordering::SeqCst);
    assert!(family.host.expire().await.is_empty());
    assert!(
        family.reaches("finishing", "failed").await,
        "the original deadline did not stop the child"
    );
    let views = family.host.children_view();
    assert_eq!(
        views.first().ok_or("the child disappeared")?.update.exit,
        Some(ChildExit::Failed {
            class: FailClass::Deadline
        })
    );
    assert!(family.hold.release());
    Ok(())
}

#[tokio::test]
async fn an_extension_without_a_deadline_or_past_the_parent_bound_is_refused() -> TestResult {
    let root = scratch::Scratch::new("yi-extend-refused")?;
    let store = support::memory_store("extend-refused");
    let family = support::family(
        root.to_path_buf(),
        std::env::temp_dir(),
        store,
        Some("sleep 1000"),
    );
    family
        .host
        .spawn("hold".to_owned(), kwargs(&[("name", json!("undeadlined"))]))?;
    let refused = family.host.extend("undeadlined", 5_000).err();
    assert!(
        refused
            .as_ref()
            .is_some_and(|error| error.contains("no deadline")),
        "{refused:?}"
    );
    let root = scratch::Scratch::new("yi-extend-bound")?;
    let store = support::memory_store("extend-bound");
    let held = support::family(
        root.to_path_buf(),
        std::env::temp_dir(),
        store,
        Some("sleep 1000"),
    );
    frozen_lease_clock(&held);
    held.host.spawn(
        "hold".to_owned(),
        kwargs(&[("name", json!("bounded")), ("deadline_s", json!(5))]),
    )?;
    held.host
        .set_deadline(Instant::now().checked_add(Duration::from_secs(40)));
    let error = held
        .host
        .extend("bounded", 10_000)
        .err()
        .ok_or("over-bound extension")?;
    assert!(
        error.contains("1015000") && error.contains("parent's bound is 1009"),
        "both the asked and bound deadlines are named: {error}"
    );
    Ok(())
}
