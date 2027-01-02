//! A follow-up reaches a child however it ended: after a crash, a deletion or a used-up limit it is
//! built again over its own transcript, as the child it was.

use std::path::Path;
use std::sync::Arc;

use crate::git_lane::git;
use crate::scratch::Scratch;
use crate::support::{self, Family};

use serde_json::{Map, Value, json};
use yi_ai::faux::{faux_assistant_message, faux_tool_call};
use yi_types::message::{AgentMessage, StopReason};

type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

struct Rig {
    root: Scratch,
    repo: std::path::PathBuf,
}

impl Rig {
    fn new(label: &str) -> Fallible<Self> {
        let root = Scratch::new(label)?;
        let repo = root.join("repo");
        std::fs::create_dir_all(root.join("yi"))?;
        std::fs::create_dir_all(&repo)?;
        git(&repo, &["init", "-q", "-b", "main"])?;
        std::fs::write(repo.join("README.md"), "first\n")?;
        git(&repo, &["add", "-A"])?;
        git(&repo, &["commit", "-q", "-m", "first"])?;
        let options = yi_session::CreateOptions::default();
        let mut sessions = yi_session::JsonlRepo::new(root.join("yi"), "/work");
        let parent = yi_session::SessionRepo::create(&mut sessions, options)?;
        let file = yi_session::lock_session(&parent).file_path().cloned();
        let file = file.ok_or("a parent with no file")?;
        std::fs::write(root.join("parent"), file.to_string_lossy().as_bytes())?;
        Ok(Self { root, repo })
    }

    /// A Yi started on `state`, a directory holding the parent's session and its children's.
    fn start(&self, state: &Path) -> Fallible<Family> {
        let named = std::fs::read_to_string(self.root.join("parent"))?;
        let within = Path::new(&named).strip_prefix(self.root.join("yi"))?;
        let file = state.join(within);
        let parent = yi_session::open_shared(&file).ok_or("no parent session")?;
        let dir = file.parent().ok_or("no directory")?.to_path_buf();
        Ok(support::family(dir, self.repo.clone(), parent, None))
    }

    /// What is on disk now, as a machine that lost power would find it.
    fn crash(&self, label: &str) -> Fallible<std::path::PathBuf> {
        let copy = self.root.join(label);
        let from = self.root.join("yi");
        let copied = yi_tools::keyless_command("cp")
            .arg("-R")
            .args([&from, &copy])
            .status()?;
        assert!(copied.success());
        Ok(copy)
    }
}

fn call(command: &str) -> AgentMessage {
    let mut args = Map::new();
    args.insert("command".to_owned(), json!(command));
    let call = faux_tool_call("call-1", "bash", args);
    faux_assistant_message(vec![call], StopReason::ToolUse)
}

fn done(text: &str) -> AgentMessage {
    support::priced_reply(text, 0.25)
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn send(family: &Family, message: &str, more: Value) -> Result<Value, String> {
    let mut payload = object(json!({"target": "porter", "message": message, "followup": true}));
    payload.extend(object(more));
    let reply = family.host.send("parent", &payload)?;
    Ok(reply["receipts"][0].clone())
}

fn transcript(family: &Family) -> Fallible<String> {
    let store = family.host.transcript("porter").ok_or("no transcript")?;
    let store = yi_session::lock_session(&store);
    let file = store.file_path().ok_or("no file")?;
    Ok(std::fs::read_to_string(file)?)
}

/// Dies with a restart that loses every child: no address reached one the old process had, so its
/// work was briefed again from nothing, and one built again without its wall could write anywhere.
#[tokio::test]
async fn a_child_cut_off_with_yi_runs_on_after_the_restart_as_the_child_it_was() -> Fallible<()> {
    let rig = Rig::new("yi-continue-crash")?;
    let before = rig.start(&rig.root.join("yi"))?;
    before.queue(vec![call("sleep 3"), done("never seen")])?;
    let asked =
        json!({"name": "porter", "role": "worker", "deny_write": ["secret"], "tokens": 5000});
    before
        .host
        .spawn("port the panes".to_owned(), object(asked))?;
    let host = Arc::clone(&before.host);
    let busy = move || host.status()["members"][0]["tools"].as_u64() > Some(0);
    assert!(support::wait_until(12_000, busy).await);
    let state = rig.crash("after")?;

    let after = rig.start(&state)?;
    after.queue(vec![done("ported")])?;
    assert_eq!(send(&after, "carry on", json!({}))?["state"], "woken");
    assert!(after.reaches("porter", "finished").await);
    assert_eq!(after.host.result("porter", None)?["text"], "ported");

    let kept = transcript(&after)?;
    let at = |needle: &str| {
        kept.find(needle)
            .ok_or_else(|| format!("no {needle}: {kept}"))
    };
    assert!(at("port the panes")? < at("sleep 3")?);
    assert!(at("sleep 3")? < at("built again from its transcript")?);
    let word = kept.rfind("carry on").ok_or("no follow-up")?;
    assert!(at("built again from its transcript")? < word, "{kept}");
    let (then, now) = (before.built.lock(), after.built.lock());
    let (then, now) = (then.map_err(|_| "poisoned")?, now.map_err(|_| "poisoned")?);
    let (then, now) = (then.first().ok_or("none")?, now.first().ok_or("none")?);
    assert!(
        then.wall != yi_runtime::Wall::default(),
        "the fixture is walled"
    );
    assert_eq!(then.wall, now.wall);
    assert_eq!(then.tokens, now.tokens);
    Ok(())
}

/// Dies with a plain follow-up refused until a deadline is named, to a child that only ended
/// because Yi was stopped.
#[tokio::test]
async fn a_child_a_stop_of_yi_ended_carries_on_at_a_plain_follow_up() -> Fallible<()> {
    let rig = Rig::new("yi-continue-stop")?;
    let before = rig.start(&rig.root.join("yi"))?;
    before.queue(vec![call("sleep 20"), done("never seen")])?;
    let asked = json!({"name": "porter", "role": "worker"});
    before
        .host
        .spawn("port the panes".to_owned(), object(asked))?;
    let host = Arc::clone(&before.host);
    let busy = move || host.status()["members"][0]["tools"].as_u64() > Some(0);
    assert!(support::wait_until(12_000, busy).await);
    assert_eq!(before.host.end().await, ["porter"]);
    let state = rig.crash("after")?;

    let after = rig.start(&state)?;
    after.queue(vec![done("ported")])?;
    assert_eq!(send(&after, "carry on", json!({}))?["state"], "woken");
    assert!(after.reaches("porter", "finished").await);
    let kept = transcript(&after)?;
    let told = kept.matches("the parent closed").count();
    assert_eq!(told, 1, "the old stop was read to it again: {kept}");
    Ok(())
}

/// Dies with two follow-ups sent at once to a child no one holds building it twice, two writers on
/// one transcript.
#[tokio::test]
async fn two_follow_ups_at_once_build_one_child() -> Fallible<()> {
    let rig = Rig::new("yi-continue-twice")?;
    let before = rig.start(&rig.root.join("yi"))?;
    before.queue(vec![done("first")])?;
    let asked = json!({"name": "porter", "role": "root"});
    before
        .host
        .spawn("port the panes".to_owned(), object(asked))?;
    assert!(before.reaches("porter", "finished").await);

    let after = rig.start(&rig.crash("after")?)?;
    after.queue(vec![done("one"), done("two")])?;
    let runtime = tokio::runtime::Handle::current();
    let sent: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (["left", "right"].iter())
            .map(|word| {
                let (after, runtime) = (&after, runtime.clone());
                scope.spawn(move || {
                    let _entered = runtime.enter();
                    send(after, word, json!({}))
                })
            })
            .collect();
        threads.into_iter().map(|thread| thread.join()).collect()
    });
    for one in sent {
        one.map_err(|_| "a send panicked")??;
    }
    let host = Arc::clone(&after.host);
    let settled = move || host.status()["members"][0]["state"] == "finished";
    assert!(support::wait_until(12_000, settled).await);
    let built = after.built.lock().map_err(|_| "poisoned")?.len();
    assert_eq!(built, 1);
    let kept = transcript(&after)?;
    assert!(kept.contains("left") && kept.contains("right"), "{kept}");

    Ok(())
}

/// Dies with a name used twice reaching the child that had it first: a name is free again once its
/// child is deleted.
#[tokio::test]
async fn a_deleted_childs_name_reaches_the_last_child_that_had_it() -> Fallible<()> {
    let rig = Rig::new("yi-continue-deleted")?;
    let family = rig.start(&rig.root.join("yi"))?;
    for brief in ["port the panes", "port the menus"] {
        family.queue(vec![done("first")])?;
        let asked = json!({"name": "porter", "role": "root"});
        family.host.spawn(brief.to_owned(), object(asked))?;
        assert!(family.reaches("porter", "finished").await);
        family.host.delete("porter")?;
    }
    let unknown = send(&family, "carry on", json!({"target": "portr"}));
    let unknown = unknown.err().ok_or("taken")?;
    assert!(unknown.contains("starts them again: porter"), "{unknown}");

    // A session forked from this one lists the same child, which is not its to write to.
    let own = yi_session::lock_session(&family.store).file_path().cloned();
    let own = own.ok_or("no file")?;
    let copy = own.with_file_name("fork.jsonl");
    std::fs::copy(&own, &copy)?;
    let store = yi_session::open_shared(&copy).ok_or("no fork")?;
    let dir = own.parent().ok_or("no directory")?.to_path_buf();
    let forked = support::family(dir, rig.repo.clone(), store, None);
    let refused = send(&forked, "carry on", json!({}))
        .err()
        .ok_or("two writers")?;
    assert!(refused.contains("forked from"), "{refused}");
    let unknown = send(&forked, "carry on", json!({"target": "portr"}));
    let unknown = unknown.err().ok_or("taken")?;
    assert!(
        !unknown.contains("porter"),
        "a name it cannot continue: {unknown}"
    );

    family.queue(vec![done("again")])?;
    assert_eq!(send(&family, "carry on", json!({}))?["state"], "woken");
    assert!(family.reaches("porter", "finished").await);
    assert_eq!(family.host.result("porter", None)?["text"], "again");
    let kept = transcript(&family)?;
    assert!(kept.contains("port the menus") && !kept.contains("port the panes"));
    Ok(())
}

/// Dies with a worktree child continued in an empty checkout, its commits stranded on a branch,
/// or in an old one after its parent merged that work and moved on.
#[tokio::test]
async fn a_continued_child_finds_its_own_work_in_its_checkout() -> Fallible<()> {
    let rig = Rig::new("yi-continue-tree")?;
    let before = rig.start(&rig.root.join("yi"))?;
    before.queue(vec![call("echo ported > pane.txt"), done("first")])?;
    let asked = json!({"name": "porter", "role": "root", "isolation": "worktree"});
    before
        .host
        .spawn("port the panes".to_owned(), object(asked))?;
    assert!(before.reaches("porter", "finished").await);
    let merged = before.host.merge_worktree("porter", None);
    assert!(merged.is_ok(), "{merged:?}");
    assert!(rig.repo.join("pane.txt").is_file());
    std::fs::write(rig.repo.join("later.txt"), "the parent's\n")?;
    git(&rig.repo, &["add", "-A"])?;
    git(&rig.repo, &["commit", "-q", "-m", "later"])?;

    before.queue(vec![call("ls; echo more > second.txt"), done("second")])?;
    assert_eq!(
        send(&before, "now the second pane", json!({}))?["state"],
        "woken"
    );
    assert!(before.reaches("porter", "finished").await);
    assert_eq!(before.host.result("porter", None)?["text"], "second");
    let kept = transcript(&before)?;
    assert!(
        kept.contains("later.txt"),
        "cut from the parent's HEAD: {kept}"
    );
    assert!(!rig.repo.join("second.txt").exists(), "its own checkout");
    let again = before.host.merge_worktree("porter", None);
    assert!(again.is_ok(), "{again:?}");
    assert!(rig.repo.join("second.txt").is_file());
    Ok(())
}

/// Dies with a child that used up its limit being a dead end: the parent's only road was a new
/// child that read everything again.
#[tokio::test]
async fn a_child_out_of_tokens_runs_on_new_ones_only_when_its_parent_names_them() -> Fallible<()> {
    let rig = Rig::new("yi-continue-spent")?;
    let family = rig.start(&rig.root.join("yi"))?;
    family.queue(vec![done("half")])?;
    let asked = json!({"name": "porter", "role": "root", "tokens": 100});
    family
        .host
        .spawn("port the panes".to_owned(), object(asked))?;
    let host = Arc::clone(&family.host);
    let ended = move || {
        let state = host.status()["members"][0]["state"].clone();
        state == "failed" || state == "finished"
    };
    assert!(support::wait_until(12_000, ended).await);

    let unfunded = send(&family, "carry on", json!({}))?;
    assert_eq!(unfunded["state"], "inboxed", "{unfunded}");
    assert!(
        unfunded["presented"].to_string().contains("tokens="),
        "{unfunded}"
    );
    // Refused new limits lift none, and take none from a child that still has its own.
    family
        .host
        .set_deadline(std::time::Instant::now().checked_add(std::time::Duration::from_secs(900)));
    let refused = send(
        &family,
        "again",
        json!({"tokens": 9000, "deadline_s": 90_000}),
    );
    assert!(refused.is_err_and(|why| why.contains("ask for less")));
    let unfunded = send(&family, "carry on", json!({"deadline_s": 60}));
    let unfunded = unfunded.err().ok_or("the old tokens again")?;
    assert!(unfunded.contains("tokens="), "{unfunded}");
    family.queue(vec![done("ported"), done("tested")])?;
    assert_eq!(
        send(&family, "carry on", json!({"tokens": 5000}))?["state"],
        "woken"
    );
    assert!(family.reaches("porter", "finished").await);
    assert_eq!(family.host.result("porter", None)?["text"], "ported");
    let refused = send(&family, "again", json!({"deadline_s": 90_000}));
    assert!(refused.is_err_and(|why| why.contains("ask for less")));
    assert_eq!(send(&family, "test it", json!({}))?["state"], "woken");
    let host = Arc::clone(&family.host);
    let tested = move || (host.result("porter", None)).is_ok_and(|said| said["text"] == "tested");
    assert!(support::wait_until(12_000, tested).await);

    family.queue(vec![done("more"), done("past it")])?;
    assert_eq!(
        send(&family, "go on", json!({"tokens": 100}))?["state"],
        "woken"
    );
    let host = Arc::clone(&family.host);
    let over = move || {
        !matches!(
            host.status()["members"][0]["state"].as_str(),
            Some("running" | "starting")
        )
    };
    assert!(support::wait_until(12_000, over).await);
    family.host.delete("porter")?;
    let refused = send(&family, "carry on", json!({}))
        .err()
        .ok_or("a new lease")?;
    assert!(refused.contains("tokens="), "{refused}");
    family.queue(vec![done("at last")])?;
    assert_eq!(
        send(&family, "go on", json!({"tokens": 5000}))?["state"],
        "woken"
    );
    assert!(family.reaches("porter", "finished").await);

    for (wrong, says) in [
        (json!({"tokens": 5000, "followup": false}), "followup=True"),
        (json!({"tokens": 5000, "target": "all"}), "one child"),
    ] {
        let refused = send(&family, "carry on", wrong).err().ok_or("taken")?;
        assert!(refused.contains(says), "{refused}");
    }
    Ok(())
}

/// The ids of the children the parent's file names as spawned, oldest first.
fn spawned(family: &Family) -> Fallible<Vec<String>> {
    let query = yi_session::EntryQuery {
        custom_type: Some(yi_types::subagent::CHILD_ENTRY.to_owned()),
        order: yi_session::EntryOrder::OldestFirst,
        ..Default::default()
    };
    let lines = yi_session::lock_session(&family.store).find_entries(&query)?;
    let ids = lines.into_iter().filter_map(|entry| match entry {
        yi_types::entry::Entry::Custom { data, .. } => {
            let data = data.filter(|data| data["event"] == "spawned")?;
            Some(data["id"].as_str()?.to_owned())
        }
        _ => None,
    });
    Ok(ids.collect())
}

type Said = Arc<std::sync::Mutex<Vec<String>>>;

/// A plan whose todos run as this family's children, and what its engine says of them.
fn planned(rig: &Rig, family: &Family) -> Fallible<(impl Fn(Value) + use<>, Said)> {
    use yi_runtime::plan::{dispatch::SessionDelegate, finish, ops, store::PlanStore, tool};
    let delegate = SessionDelegate::new(
        Arc::clone(&family.host),
        Arc::new(|_, _| {}),
        Arc::new(yi_runtime::fetch::FetchLog::new()),
    );
    let plans = rig.root.join("plans");
    let store = PlanStore::open(plans.clone())?;
    let wall = yi_runtime::Wall::default();
    let served = yi_runtime::fetch::Resolver::new(rig.repo.clone(), wall).with_plans_dir(plans);
    let engine = ops::PlanEngine::new(store, Arc::new(delegate))
        .with_output_resolve(Arc::new(served))
        .with_lane_home(rig.root.join("home"), 1)
        .with_cwd(rig.repo.clone());
    let engine = Arc::new(engine);
    let said = Said::default();
    let heard = Arc::clone(&said);
    let deliver = Arc::new(move |message: AgentMessage, _| {
        if let Ok(mut heard) = heard.lock() {
            heard.push(format!("{message:?}"));
        }
    });
    finish::install(&family.host, &engine, deliver);
    let plan = tool::PlanTool::new(engine, ops::Actor::Owner);
    let repo = rig.repo.clone();
    let run = move |args: Value| {
        let context = yi_tools::ToolContext::new(repo.clone());
        let output = yi_tools::Tool::execute(&plan, object(args), &context);
        assert!(!output.is_error, "{:?}", output.result.content);
    };
    Ok((run, said))
}

fn told(said: &Said) -> Vec<String> {
    said.lock().map(|said| said.clone()).unwrap_or_default()
}

async fn says(said: &Said, words: &str, times: usize) -> bool {
    let count = || {
        told(said)
            .iter()
            .filter(|line| line.contains(words))
            .count()
            == times
    };
    support::wait_until(20_000, count).await
}

/// Dies with every retry of a todo briefing a stranger: the child that knows the code was dropped,
/// and the next one was told only that the last had failed.
#[tokio::test(flavor = "multi_thread")]
async fn a_todos_retry_goes_to_the_child_that_failed_it_and_the_third_to_a_new_one() -> Fallible<()>
{
    let rig = Rig::new("yi-continue-plan")?;
    let family = rig.start(&rig.root.join("yi"))?;
    let (run, said) = planned(&rig, &family)?;
    for _ in 0..3 {
        family.queue(vec![done("I ported it")])?;
    }
    let accept = json!({"command": "echo the pane is missing; test -f pane.txt"});
    let todo = json!({"label": "port", "delegation": {"spec": {}, "accept": accept}});
    run(json!({"op": "init", "goal": "port the panes", "todos": [todo]}));
    assert!(says(&said, "plan: failed", 1).await, "{said:?}");
    run(json!({"op": "retry", "label": "port"}));
    assert!(says(&said, "plan: failed", 2).await, "{said:?}");
    let ids = spawned(&family)?;
    assert_eq!(ids.len(), 1, "the retry is the same child: {ids:?}");
    let kept = family.host.trail(&ids[0]).ok_or("no transcript")?;
    let kept = std::fs::read_to_string(kept)?;
    assert_eq!(kept.matches("I ported it").count(), 2, "{kept}");
    assert!(
        kept.contains("Your previous attempt failed: its check is red"),
        "{kept}"
    );
    assert!(kept.contains("the pane is missing"), "{kept}");

    run(json!({"op": "retry", "label": "port"}));
    assert!(says(&said, "plan: failed", 3).await, "{said:?}");
    let ids = spawned(&family)?;
    assert_eq!(ids.len(), 2, "the third attempt is a new child: {ids:?}");
    Ok(())
}

fn cut_off(cause: &str) -> AgentMessage {
    let mut message = support::hung_up("half an answer");
    if let AgentMessage::Assistant { error_message, .. } = &mut message {
        *error_message = Some(cause.to_owned());
    }
    message
}

/// Dies with a dropped connection throwing away a child's work until its parent notices, and with
/// a child that is never let go: a drop with no tool call since the last one ends it.
#[tokio::test]
async fn a_child_whose_connection_drops_after_it_worked_carries_on_once() -> Fallible<()> {
    let rig = Rig::new("yi-continue-dropped")?;
    let family = rig.start(&rig.root.join("yi"))?;
    let asked = json!({"name": "porter", "role": "root"});
    let reset = "connection reset by peer (os error 54)";
    family.queue(vec![call("true"), cut_off(reset), done("ported")])?;
    family
        .host
        .spawn("port the panes".to_owned(), object(asked))?;
    assert!(family.reaches("porter", "finished").await);
    assert_eq!(family.host.result("porter", None)?["text"], "ported");
    let told = family.reports.lock().map_err(|_| "poisoned")?.clone();
    let went_on = told
        .iter()
        .find(|(line, _)| format!("{line:?}").contains("carried on by itself"));
    let (line, wakes) = went_on.ok_or("the parent heard nothing")?;
    assert!(!wakes && format!("{line:?}").contains(reset), "{told:?}");
    let told = family.notices.lock().map_err(|_| "poisoned")?.clone();
    assert!(!told.iter().any(|line| line.contains("failed")), "{told:?}");

    // Each look at this clock is a read deadline after the last, as it is for a silent provider.
    let late = std::sync::atomic::AtomicU64::new(yi_session::now_ms());
    let step = std::sync::atomic::Ordering::Relaxed;
    let clock = Arc::new(move || late.fetch_add(900_000, step));
    family.host.set_lease_clock(Some(clock), None);
    let silent = "timed out reading response after 900 s (the model's readTimeoutSecs, default 900); raise readTimeoutSecs on the model in the catalog entry; 1 attempt ran, not retried";
    let socket = "WebSocket read: Resource temporarily unavailable (os error 35)";
    let mut ended = Vec::new();
    for (name, script) in [
        ("reset", vec![cut_off(reset), done("no")]),
        ("silent", vec![cut_off(silent), done("no")]),
        ("socket", vec![cut_off(socket), done("no")]),
        (
            "working",
            vec![call("true"), cut_off(reset), done("ported")],
        ),
    ] {
        let dropped = vec![call("true"), cut_off("HTTP 503: overloaded")];
        family.queue([dropped, script].concat())?;
        let asked = object(json!({"name": name, "role": "root"}));
        family.host.spawn("port the panes".to_owned(), asked)?;
        let over = || {
            matches!(
                family.state_of(name).as_deref(),
                Some("failed" | "finished")
            )
        };
        assert!(support::wait_until(12_000, over).await, "{name}");
        ended.push((name, family.state_of(name).unwrap_or_default()));
    }
    let ended: Vec<_> = ended
        .iter()
        .map(|(name, at)| (*name, at.as_str()))
        .collect();
    let still = ["reset", "silent", "socket"].map(|name| (name, "failed"));
    assert_eq!(ended, [&still[..], &[("working", "finished")]].concat());
    Ok(())
}

/// Dies with a supervisor carried on over children its dropped connection had already closed, and
/// with one that ended for good leaving them to run.
#[tokio::test]
async fn a_supervisor_carried_on_keeps_its_children_and_one_that_ended_does_not() -> Fallible<()> {
    let rig = Rig::new("yi-continue-rows")?;
    let family = rig.start(&rig.root.join("yi"))?;
    let drop = || cut_off("connection reset by peer (os error 54)");
    for (name, after, supervisor, row) in [
        ("kept", vec![drop(), done("ported")], "finished", "finished"),
        ("ended", vec![drop(), drop()], "failed", "failed"),
    ] {
        let store = support::memory_store(name);
        let rows = support::family(rig.root.join(name), rig.repo.clone(), store, None);
        rows.queue(vec![call("sleep 2"), done("read")])?;
        rows.host.spawn(
            "read".to_owned(),
            object(json!({"name": "row", "role": "root"})),
        )?;
        *family.nested.lock().map_err(|_| "poisoned")? = Some(Arc::clone(&rows.host));
        family.queue([vec![call("true")], after].concat())?;
        let asked = json!({"name": name, "role": "root"});
        family.host.spawn("port".to_owned(), object(asked))?;
        assert!(family.reaches(name, supervisor).await, "{name}");
        assert!(
            rows.reaches("row", row).await,
            "{name}: {:?}",
            rows.state_of("row")
        );
    }
    Ok(())
}

/// Dies with a retry that can only fail again, or that undoes a stop: what a second try would not
/// change is left to the parent.
#[tokio::test]
async fn only_a_dropped_connection_after_work_is_carried_on_from() -> Fallible<()> {
    let rig = Rig::new("yi-continue-not")?;
    let family = rig.start(&rig.root.join("yi"))?;
    let worked = |cause: &str| vec![call("true"), cut_off(cause), done("no")];
    for (name, script) in [
        (
            "idle",
            vec![
                cut_off("connection reset by peer (os error 54)"),
                done("no"),
            ],
        ),
        ("limited", worked("HTTP 429: slow down")),
        ("quota", worked("HTTP 429 quota exhausted: buy more")),
        ("unkeyed", worked("HTTP 401: bad key")),
        ("refused", worked("HTTP 400: prompt is too long")),
    ] {
        family.queue(script)?;
        let asked = json!({"name": name, "role": "root"});
        family
            .host
            .spawn("port the panes".to_owned(), object(asked))?;
        assert!(family.reaches(name, "failed").await, "{name}");
    }
    Ok(())
}

/// Dies with a retried todo's own files gone: its second attempt is cut a checkout that must hold
/// what the first left there.
#[tokio::test(flavor = "multi_thread")]
async fn a_retried_todo_finds_what_it_left_in_its_checkout() -> Fallible<()> {
    let rig = Rig::new("yi-continue-plan-tree")?;
    let family = rig.start(&rig.root.join("yi"))?;
    let (run, said) = planned(&rig, &family)?;
    family.queue(vec![call("echo half > left.txt"), support::hung_up("half")])?;
    family.queue(vec![
        call("cat left.txt && echo whole > right.txt"),
        done("second"),
    ])?;
    let accept = json!({"command": "test -f left.txt && test -f right.txt"});
    let delegation = json!({"spec": {"role": "worker", "isolation": "worktree"}, "accept": accept});
    let todo = json!({"label": "port", "delegation": delegation});
    run(json!({"op": "init", "goal": "port the panes", "todos": [todo]}));
    assert!(support::wait_until(20_000, || !told(&said).is_empty()).await);
    let first = told(&said);
    run(json!({"op": "retry", "label": "port"}));
    assert!(support::wait_until(20_000, || told(&said).len() > first.len()).await);
    let ids = spawned(&family)?;
    assert_eq!(ids.len(), 1, "{ids:?}");
    // The second attempt reads the first one's file, so acceptance proves it was there.
    let last = told(&said).pop().unwrap_or_default();
    assert!(last.contains("plan: accepted"), "{last}");
    Ok(())
}

/// Dies with a retry that quietly briefs a stranger: its parent believed the child that knew the
/// code had gone on, and never heard that its checkout could not be taken back.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_that_cannot_reach_its_child_says_why() -> Fallible<()> {
    let rig = Rig::new("yi-continue-plan-why")?;
    let family = rig.start(&rig.root.join("yi"))?;
    let (run, said) = planned(&rig, &family)?;
    family.queue(vec![done("first")])?;
    family.queue(vec![done("second")])?;
    let accept = json!({"command": "test -f left.txt"});
    let delegation = json!({"spec": {"role": "worker", "isolation": "worktree"}, "accept": accept});
    let todo = json!({"label": "port", "delegation": delegation});
    run(json!({"op": "init", "goal": "port the panes", "todos": [todo]}));
    assert!(says(&said, "plan: refused", 1).await, "{said:?}");
    let first = spawned(&family)?.pop().ok_or("no child")?;
    // What a sweep that could not commit a dead child's files leaves: its checkout, still there.
    let parent = std::fs::read_to_string(rig.root.join("parent"))?;
    let home = Path::new(&parent).with_file_name("home");
    std::fs::create_dir_all(home.join(".yi/forks").join(&first))?;

    run(json!({"op": "retry", "label": "port"}));
    assert!(says(&said, "plan: refused", 2).await, "{said:?}");
    assert_eq!(spawned(&family)?.len(), 2, "a new child has the todo");
    let told = format!("{:?}", family.reports.lock().map_err(|_| "poisoned")?);
    assert!(
        told.contains("goes to a new child")
            && told.contains(&format!("its checkout {}", home.display())),
        "{told}"
    );
    Ok(())
}

/// Dies with a used-up deadline handed out again because the parent named only tokens.
#[tokio::test(flavor = "multi_thread")]
async fn a_child_out_of_time_gets_more_only_when_its_parent_names_it() -> Fallible<()> {
    let rig = Rig::new("yi-continue-late")?;
    let family = rig.start(&rig.root.join("yi"))?;
    family.queue(vec![call("sleep 30"), done("late")])?;
    let asked = json!({"name": "porter", "role": "root", "tokens": 9000, "deadline_s": 2});
    family.host.spawn("port".to_owned(), object(asked))?;
    let running = send(&family, "faster", json!({"tokens": 9000}));
    let running = running.err().ok_or("two leases")?;
    assert!(!running.contains("rlm.extend"), "{running}");
    assert!(family.reaches("porter", "finished").await);
    // It answered inside the time kept back for that; what is left of its two seconds goes by.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let refused = send(&family, "carry on", json!({"tokens": 5000}));
    let refused = refused.err().ok_or("two more seconds")?;
    assert!(refused.contains("deadline_s="), "{refused}");
    Ok(())
}

/// Dies with a deleted child's last run, slow to stop, reported as the ending of the run a
/// follow-up had started on the same child since.
#[tokio::test(flavor = "multi_thread")]
async fn a_dying_run_does_not_end_the_child_built_after_it() -> Fallible<()> {
    let rig = Rig::new("yi-continue-dying")?;
    let family = rig.start(&rig.root.join("yi"))?;
    let store = support::memory_store("rows");
    let rows = support::family(rig.root.join("rows"), rig.repo.clone(), store, None);
    rows.queue(vec![call("sleep 10"), done("read")])?;
    let row = object(json!({"name": "row", "role": "root"}));
    rows.host.spawn("read".to_owned(), row)?;
    *family.nested.lock().map_err(|_| "poisoned")? = Some(Arc::clone(&rows.host));
    family.queue(vec![done("old")])?;
    let asked = json!({"name": "porter", "role": "root"});
    family.host.spawn("port".to_owned(), object(asked))?;
    let store = family.host.transcript("porter").ok_or("no transcript")?;
    let said = move || {
        let query = yi_session::EntryQuery::default();
        let entries = yi_session::lock_session(&store).find_entries(&query);
        entries.is_ok_and(|entries| format!("{entries:?}").contains("\"old\""))
    };
    assert!(support::wait_until(12_000, said).await);

    // Its row holds that run open, so it sees the delete only at its next look, 5 s on at most.
    family.host.delete("porter")?;
    family.queue(vec![call("sleep 10"), done("new")])?;
    assert_eq!(send(&family, "carry on", json!({}))?["state"], "woken");
    tokio::time::sleep(std::time::Duration::from_secs(8)).await;
    assert_eq!(family.state_of("porter").as_deref(), Some("running"));
    assert!(family.reaches("porter", "finished").await);
    assert_eq!(family.host.result("porter", None)?["text"], "new");
    Ok(())
}
