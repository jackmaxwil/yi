//! The shape a parent gives a child at spawn: its description, and a full child's answer schema.

use crate::reader_e2e::{Family, Setup, call, child_rows, kwargs, reply, wired_family};
use crate::scratch::Scratch;

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use yi_types::entry::Entry;
use yi_types::subagent::CHILD_ENTRY;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn report() -> Value {
    json!({"type": "object", "properties": {"moved": {"type": "integer"}},
        "required": ["moved"], "additionalProperties": false})
}

async fn full_child(
    answers: &[&str],
) -> Result<(Family, Vec<(String, String)>), Box<dyn std::error::Error>> {
    let looks = |text: &&str| match text.strip_prefix("$ ") {
        Some(command) => call("c1", "bash", json!({"command": command})),
        None => reply(text),
    };
    let script = answers.iter().map(looks).collect();
    let family = wired_family(4, Arc::new(Mutex::new(script)), Setup::default())?;
    let args = json!({"name": "porter", "role": "root", "schema": report()});
    family
        .host
        .spawn("port the panes".to_owned(), kwargs(args))?;
    let rows = child_rows(&family, "porter").await?;
    Ok((family, rows))
}

/// Dies with `schema` refused for a full child: 9 of 26 parents read "answered with text, not
/// JSON" once all the work was done, and nothing had told the child what it owed.
#[tokio::test]
async fn a_full_childs_wrong_shaped_answer_gets_one_repair_turn() -> TestResult {
    let (family, rows) = full_child(&["All ported.", r#"{"moved": 3}"#]).await?;
    let said = |needle: &str| {
        let asked = rows.iter().filter(|(role, _)| role == "user");
        asked.filter(|(_, text)| text.contains(needle)).count()
    };
    assert_eq!(said("end with one JSON object matching this schema"), 1);
    assert_eq!(said("schema retry:"), 1, "{rows:?}");
    let result = family.host.result("porter", Some(&report()))?;
    assert_eq!(result["json"]["moved"], 3);
    Ok(())
}

/// Dies with a full child's repair held to one turn: its parent's next message can join that very
/// run, and got "answer now" after one tool call.
#[tokio::test]
async fn a_full_childs_repair_may_take_the_turns_it_needs() -> TestResult {
    let script = ["All ported.", "$ true", "$ true", r#"{"moved": 3}"#];
    let (family, rows) = full_child(&script).await?;
    let hurried = rows
        .iter()
        .any(|(_, text)| text.contains("No more tool calls"));
    assert!(!hurried, "{rows:?}");
    assert_eq!(family.host.result("porter", None)?["json"]["moved"], 3);
    Ok(())
}

#[tokio::test]
async fn a_schema_no_answer_could_be_judged_by_is_refused_before_the_work() -> TestResult {
    let family = wired_family(4, Arc::new(Mutex::new(Vec::new())), Setup::default())?;
    let refused = |args: Value| {
        let spawned = family.host.spawn("port the panes".to_owned(), kwargs(args));
        spawned.err().unwrap_or_default()
    };
    let unreadable = refused(json!({"role": "root", "schema": {"type": 7}}));
    assert!(unreadable.starts_with("rlm.run schema: "), "{unreadable}");
    let twice = refused(json!({"role": "root", "schema": report(), "check": "true"}));
    assert!(twice.contains("drop schema or check"), "{twice}");
    Ok(())
}

/// Dies with a child named and listed by the first words of its brief: every row of a fan-out
/// read "You are a careful reviewer of".
#[tokio::test]
async fn a_description_names_the_child_and_the_ledger_keeps_what_it_was_asked_to_be() -> TestResult
{
    let root = Scratch::new("yi-child-shape")?;
    let options = yi_session::CreateOptions::default();
    let mut repo = yi_session::JsonlRepo::new(root.to_path_buf(), "/work");
    let parent = yi_session::SessionRepo::create(&mut repo, options)?;
    let setup = Setup {
        parent: Some(Arc::clone(&parent)),
        ..Setup::default()
    };
    let family = wired_family(4, Arc::new(Mutex::new(vec![reply("done")])), setup)?;
    let args = json!({"description": "Port the panes", "context": {"plan": "\"a secret\""}});
    let brief = "You are a careful reviewer of the tree".to_owned();
    let spawned = family.host.spawn(brief, kwargs(args))?;
    let name = spawned["name"].as_str().ok_or("no name")?;
    assert!(name.starts_with("port-the-panes-sub-"), "{name}");
    let children = family.host.children_view();
    let task = &children.first().ok_or("no child")?.update.task;
    assert_eq!(task.as_deref(), Some("Port the panes"));

    let query = yi_session::EntryQuery {
        custom_type: Some(CHILD_ENTRY.to_owned()),
        ..Default::default()
    };
    let lines = yi_session::lock_session(&parent).find_entries(&query)?;
    let Some(Entry::Custom {
        data: Some(data), ..
    }) = lines.first()
    else {
        return Err("no ledger line".into());
    };
    let kept = &data["contract"]["kwargs"];
    assert_eq!(kept["role"], "reader", "the default is written out");
    assert_eq!(kept["deny_write"], json!(["."]), "and its wall with it");
    assert!(
        kept.get("context").is_none(),
        "its first message carries it"
    );
    assert_eq!(data["contract"]["model"], "faux/faux-1");
    Ok(())
}
