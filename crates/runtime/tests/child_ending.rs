//! What a parent is told when a child's run ends badly, and that the call it is told to make
//! works: every test makes that call exactly as the notice printed it.

use std::sync::Arc;

use crate::scratch::Scratch;
use crate::support::{self, Family};

use serde_json::{Map, Value, json};
use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_types::message::{AgentMessage, StopReason};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn rig(label: &str) -> Result<(Scratch, Family), Box<dyn std::error::Error>> {
    let root = Scratch::new(label)?;
    let store = support::memory_store(label);
    let family = support::family(root.to_path_buf(), std::env::temp_dir(), store, None);
    Ok((root, family))
}

fn spawn(family: &Family, script: Vec<AgentMessage>, more: &[(&str, Value)]) -> TestResult {
    family.queue(script)?;
    let named = [("name", json!("porter")), ("role", json!("root"))];
    let kwargs = (named.iter().chain(more))
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect();
    family.host.spawn("port the panes".to_owned(), kwargs)?;
    Ok(())
}

fn errored(cause: &str) -> AgentMessage {
    let mut message = support::hung_up("half an answer");
    if let AgentMessage::Assistant { error_message, .. } = &mut message {
        *error_message = Some(cause.to_owned());
    }
    message
}

fn call(command: &str) -> AgentMessage {
    let mut args = Map::new();
    args.insert("command".to_owned(), json!(command));
    let call = faux_tool_call("call-1", "bash", args);
    faux_assistant_message(vec![call], StopReason::ToolUse)
}

fn notice(family: &Family) -> Result<String, Box<dyn std::error::Error>> {
    let told = family.notices.lock().map_err(|_| "poisoned")?;
    Ok(told.last().ok_or("no notice")?.clone())
}

fn next_line(text: &str) -> Result<&str, String> {
    text.lines()
        .find(|line| line.starts_with("next: "))
        .ok_or_else(|| format!("no next call in: {text}"))
}

/// Makes the `rlm.send(…)` a line prints, as the kernel shim would, and answers its receipt.
fn make(family: &Family, line: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let (_, open) = line.split_once("rlm.send(").ok_or("no rlm.send")?;
    let (args, _) = open.split_once(')').ok_or("no closing bracket")?;
    let limits = args.split(", ").filter_map(|arg| arg.split_once('='));
    let mut quoted = args.split('\'').skip(1).step_by(2);
    let (target, message) = quoted.next().zip(quoted.next()).ok_or("two strings")?;
    let mut payload = Map::new();
    payload.insert("target".to_owned(), json!(target));
    payload.insert("message".to_owned(), json!(message));
    payload.insert("followup".to_owned(), json!(args.contains("followup=True")));
    for (key, value) in limits.filter(|(key, _)| *key != "followup") {
        payload.insert(key.to_owned(), value.parse()?);
    }
    let reply = family.host.send("parent", &payload)?;
    Ok(reply["receipts"][0].clone())
}

/// Dies with the bare failure notice: 35 of 36 children that ended badly were replaced, not
/// continued, because no surface said the child was still there.
#[tokio::test]
async fn the_call_a_bad_ending_prints_runs_the_child_again() -> TestResult {
    let cut = faux_assistant_message(vec![faux_text("part of")], StopReason::Length);
    let endings: [(&str, Vec<AgentMessage>, &str); 4] = [
        ("open", vec![errored("the provider hung up")], "'carry on'"),
        (
            "unrouted",
            vec![errored("HTTP 401: bad key")],
            "before a new child on another provider, ask the person",
        ),
        ("cut", vec![cut; 3], "answer in short parts"),
        (
            "late",
            vec![errored("connection reset by peer")],
            "'carry on'",
        ),
    ];
    for (label, mut script, says) in endings {
        let (_root, family) = rig(&format!("yi-ending-{label}"))?;
        script.push(support::priced_reply("ported", 0.25));
        spawn(&family, script, &[])?;
        assert!(family.reaches("porter", "failed").await, "{label}");
        let told = notice(&family)?;
        assert!(told.contains(says), "{label}: {told}");
        let line = next_line(&told)?.to_owned();
        let refused = family.host.result("porter", None).err().unwrap_or_default();
        assert_eq!(next_line(&refused)?, line, "{label}: result() names it too");
        let status = family.host.status();
        let note = status["members"][0]["note"].as_str().unwrap_or_default();
        assert!(
            note.ends_with(&line),
            "{label}: status names it too: {note}"
        );

        let receipt = make(&family, &line)?;
        assert_eq!(receipt["state"], "woken", "{label}: {receipt}");
        assert!(family.reaches("porter", "finished").await, "{label}");
        let answer = family.host.result("porter", None)?;
        assert_eq!(answer["text"], "ported", "{label}");
    }
    Ok(())
}

/// Dies with a request the provider refused being sent again as it was: the same bytes are
/// refused the same way, so the call named is a new child, not a follow-up.
#[tokio::test]
async fn a_refused_request_is_not_told_to_carry_on() -> TestResult {
    let (_root, family) = rig("yi-ending-refused")?;
    let refused = errored("HTTP 400: prompt is too long");
    spawn(&family, vec![refused], &[])?;
    assert!(family.reaches("porter", "failed").await);
    let told = notice(&family)?;
    let line = next_line(&told)?;
    assert!(line.contains("history://porter/tail/20"), "{told}");
    assert!(!line.contains("rlm.send"), "{told}");
    Ok(())
}

/// Dies with a stopped child that stays stopped: the follow-up its parent is told to send was
/// taken, and the run it woke ended at once as cancelled again. A child that said it failed and
/// then stopped cleanly was handed back as finished.
#[tokio::test]
async fn an_interrupted_child_runs_on_from_its_correction() -> TestResult {
    for kind in ["interrupt", "cancel", "failure"] {
        let (_root, family) = rig(&format!("yi-ending-{kind}"))?;
        let mut script = vec![call("sleep 2"), support::priced_reply("corrected", 0.25)];
        if kind == "failure" {
            script.insert(1, support::priced_reply("I stopped", 0.25));
        }
        spawn(&family, script, &[])?;
        let host = Arc::clone(&family.host);
        let busy = move || host.status()["members"][0]["tools"].as_u64() > Some(0);
        assert!(support::wait_until(12_000, busy).await, "{kind}");
        let mail = |from: &str, to: &str, words: &str, kind: &str| {
            let payload = json!({"target": to, "message": words, "kind": kind});
            let payload = payload.as_object().cloned().unwrap_or_default();
            family.host.send(from, &payload)
        };
        match kind {
            "interrupt" => drop(family.host.interrupt("porter")?),
            "cancel" => drop(mail("parent", "porter", "stop", kind)?),
            _ => drop(mail("porter", "parent", "the fixture is missing", kind)?),
        }
        assert!(family.reaches("porter", "failed").await, "{kind}");
        // A child that sends its failure reads failed before its run has stopped.
        assert!(support::wait_until(12_000, || notice(&family).is_ok()).await);
        let told = notice(&family)?;
        if kind == "cancel" {
            let asked = mail("parent", "porter", "how far?", "request")?;
            let when = asked["receipts"][0]["presented"].as_str();
            assert!(
                when.is_some_and(|when| when.contains("told to stop")),
                "{asked:?}"
            );
        }
        if kind == "failure" {
            assert!(told.contains("the fixture is missing"), "{told}");
            assert!(!told.contains("finished"), "{told}");
        }
        let line = next_line(&told)?;
        assert!(line.contains("<your correction>"), "{kind}: {told}");
        assert_eq!(make(&family, line)?["state"], "woken", "{kind}");
        assert!(family.reaches("porter", "finished").await, "{kind}");
        assert_eq!(family.host.result("porter", None)?["text"], "corrected");
    }
    Ok(())
}

/// Dies with a woken run reported as the run before it: a child that had answered, and whose
/// next run saved nothing, was handed back as finished with its old answer.
#[tokio::test]
async fn a_woken_run_that_cannot_save_reports_its_own_cause() -> TestResult {
    let (root, family) = rig("yi-ending-unsaved")?;
    let files = root.join("children/*/*.jsonl");
    let breaks = format!(
        "for f in {}; do mv \"$f\" \"$f.aside\" && mkdir \"$f\"; done",
        files.display()
    );
    let script = vec![
        support::priced_reply("first", 0.25),
        call(&breaks),
        support::priced_reply("second", 0.25),
    ];
    spawn(&family, script, &[])?;
    family.queue(vec![support::priced_reply("third", 0.25)])?;
    assert!(family.reaches("porter", "finished").await);
    make(&family, "rlm.send('porter', 'again', followup=True)")?;
    assert!(family.reaches("porter", "failed").await);
    let told = notice(&family)?;
    assert!(told.contains("could not save this session"), "{told}");
    let line = next_line(&told)?;
    let gone = make(&family, line).err().ok_or("no refusal")?;
    assert!(gone.to_string().contains("no longer opens"), "{gone}");
    let mends = format!(
        "for f in {}; do rmdir \"$f\" && mv \"$f.aside\" \"$f\"; done",
        files.display()
    );
    let mended = yi_tools::keyless_command("sh")
        .args(["-c", &mends])
        .status()?;
    assert!(mended.success());
    assert_eq!(make(&family, line)?["state"], "woken");
    assert!(family.reaches("porter", "finished").await);
    assert_eq!(family.host.result("porter", None)?["text"], "third");
    Ok(())
}

/// Dies with a failed child's spend counted nowhere: only a run that completed was billed.
#[tokio::test]
async fn a_failed_childs_replies_are_billed_once() -> TestResult {
    let (_root, family) = rig("yi-ending-billed")?;
    let mut paid = call("true");
    if let AgentMessage::Assistant { usage, .. } = &mut paid {
        usage.total_tokens = 120;
        usage.cost.total = serde_json::Number::from_f64(0.5).ok_or("a price")?;
    }
    let script = vec![
        paid,
        errored("the provider hung up"),
        support::priced_reply("ported", 0.25),
    ];
    spawn(&family, script, &[])?;
    assert!(family.reaches("porter", "failed").await);
    let billed = || family.billed.lock().map(|billed| billed.clone());
    assert_eq!(billed().map_err(|_| "poisoned")?, [0.5]);
    let told = notice(&family)?;
    make(&family, next_line(&told)?)?;
    assert!(family.reaches("porter", "finished").await);
    assert_eq!(billed().map_err(|_| "poisoned")?, [0.5, 0.25]);
    Ok(())
}
