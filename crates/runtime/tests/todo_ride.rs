//! A work call names the todo it serves and the list follows the calls: a tick is the call
//! that proved it, a failed call ticks nothing, and no tool ever sees the label.

use std::error::Error;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_loop::interrupt::InterruptSignal;
use yi_loop::tool::ToolFuture;
use yi_loop::{AgentTool, ToolOutcome};
use yi_runtime::ride::{Label, Proof, Ride, parse};
use yi_runtime::todo::coupling::landed;
use yi_runtime::todo::{Op, TodoStore};
use yi_types::event::ToolResult;
use yi_types::message::{AgentMessage, Content, StopReason};
use yi_types::model::ToolDef;
use yi_types::plan::doc::{Todo, TodoStateName};

type TestResult = Result<(), Box<dyn Error>>;

const LIST: &str = "- [ ] Write the note\n- [ ] Commit the note\n- [ ] Report";

/// What the tool under the wrapper returns next, and every argument map it was handed.
struct Fake {
    name: &'static str,
    next: Mutex<(String, Value, bool)>,
    seen: Mutex<Vec<Map<String, Value>>>,
    /// The list to read as the tool runs, and how many items it found open each time.
    watch: Mutex<Option<Arc<TodoStore>>>,
    open: Mutex<Vec<String>>,
}

impl Fake {
    fn new(name: &'static str) -> Arc<Self> {
        Arc::new(Self {
            name,
            next: Mutex::new(("ok".to_owned(), json!({"exitCode": 0}), false)),
            seen: Mutex::new(Vec::new()),
            watch: Mutex::new(None),
            open: Mutex::new(Vec::new()),
        })
    }

    fn returns(&self, text: &str, details: Value, is_error: bool) -> TestResult {
        *self.next.lock().map_err(|_| "poisoned")? = (text.to_owned(), details, is_error);
        Ok(())
    }
}

impl AgentTool for Fake {
    fn definition(&self) -> ToolDef {
        ToolDef {
            name: self.name.to_owned(),
            description: String::new(),
            parameters: json!({"type": "object", "properties": {"command": {"type": "string"}}}),
            freeform: None,
        }
    }

    fn execute<'a>(
        &'a self,
        _id: &'a str,
        args: Map<String, Value>,
        _signal: &'a InterruptSignal,
    ) -> ToolFuture<'a> {
        Box::pin(async move {
            let (text, details, is_error) = self
                .next
                .lock()
                .map(|next| next.clone())
                .unwrap_or_default();
            if let Ok(mut seen) = self.seen.lock() {
                seen.push(args);
            }
            let watched = self.watch.lock().ok().and_then(|watch| watch.clone());
            if let (Some(store), Ok(mut open)) = (watched, self.open.lock()) {
                open.push(store.list().progress().open.to_string());
            }
            let result = ToolResult {
                content: vec![faux_text(&text)],
                details,
                usage: None,
                added_tool_names: None,
                terminate: None,
            };
            ToolOutcome { result, is_error }
        })
    }
}

struct Bench {
    todos: Arc<TodoStore>,
    fake: Arc<Fake>,
    tool: Arc<dyn AgentTool>,
    proof: Proof,
}

fn rig(session: &str, tool: &'static str) -> Result<Bench, Box<dyn Error>> {
    let store = Arc::new(Mutex::new(yi_session::SessionStore::in_memory(
        yi_session::SessionMetadata {
            id: session.to_owned(),
            created_at: 0,
            parent_session_id: None,
            name: None,
        },
    )));
    let todos = TodoStore::new(Arc::new(move || Some(store.clone())), "main");
    todos.apply(
        Op::Set {
            list: LIST.to_owned(),
        },
        None,
    )?;
    let fake = Fake::new(tool);
    let proof = Proof::default();
    let handle = {
        let todos = Arc::clone(&todos);
        Arc::new(move || Some(Arc::clone(&todos)))
    };
    let tool = Ride::wrap(fake.clone(), handle, Arc::clone(&proof));
    Ok(Bench {
        todos,
        fake,
        tool,
        proof,
    })
}

fn args(command: &str, todo: Option<&str>) -> Map<String, Value> {
    let mut args = Map::new();
    args.insert("command".to_owned(), json!(command));
    if let Some(todo) = todo {
        args.insert("todo".to_owned(), json!(todo));
    }
    args
}

async fn run(bench: &Bench, command: &str, todo: Option<&str>) -> String {
    let outcome = bench
        .tool
        .execute("call", args(command, todo), &InterruptSignal::default())
        .await;
    let mut text = String::new();
    for part in &outcome.result.content {
        if let Content::Text { text: chunk, .. } = part {
            text.push_str(chunk);
        }
    }
    text
}

fn state(todos: &TodoStore, id: &str) -> Result<(TodoStateName, Option<String>), Box<dyn Error>> {
    let list = todos.list();
    let todo: &Todo = (list
        .items()
        .find(|item| item.id.as_ref().is_some_and(|have| have.as_str() == id)))
    .ok_or("no such id")?;
    Ok((TodoStateName::of(&todo.state), todo.evidence.clone()))
}

#[tokio::test]
async fn naming_a_later_todo_closes_the_one_before_on_its_last_successful_call() -> TestResult {
    let bench = rig("ride-move-on", "bash")?;
    bench
        .fake
        .returns("wrote note.txt", json!({"exitCode": 0}), false)?;
    let quiet = run(&bench, "echo hi > note.txt", Some("t1")).await;
    assert_eq!(
        quiet, "wrote note.txt",
        "a call under the item already running says nothing"
    );
    bench
        .fake
        .returns("[main 1a2b3c] note", json!({"exitCode": 0}), false)?;
    let moved = run(&bench, "git commit -m note", Some("t2")).await;
    assert!(
        moved.ends_with(
            "[todo: t1 done · now running: t2 \"Commit the note\" (2 of 3) · proof: wrote note.txt]"
        ),
        "{moved}"
    );
    let read = yi_types::todo_row::Moved::read(moved.lines().next_back().unwrap_or_default());
    assert_eq!(
        (read.closed.as_deref(), read.proof.as_deref()),
        (Some("t1"), Some("wrote note.txt")),
        "a client reads the row back as what moved"
    );
    assert_eq!(
        read.open
            .map(|open| (open.id, open.label, open.at, open.of)),
        Some(("t2".to_owned(), "Commit the note".to_owned(), 2, 3))
    );
    let (first, evidence) = state(&bench.todos, "t1")?;
    assert_eq!(first, TodoStateName::Done);
    assert_eq!(
        evidence.as_deref(),
        Some("`echo hi > note.txt`: wrote note.txt")
    );
    assert_eq!(state(&bench.todos, "t2")?.0, TodoStateName::Running);
    Ok(())
}

#[tokio::test]
async fn a_call_marked_done_ticks_only_when_it_lands() -> TestResult {
    let bench = rig("ride-done", "bash")?;
    bench
        .fake
        .returns("FAILED (failures=1)", json!({"exitCode": 1}), false)?;
    let failed = run(&bench, "python3 -m unittest", Some("t1 done")).await;
    assert!(
        failed.ends_with("[todo: t1 still running: this call did not succeed]"),
        "{failed}"
    );
    bench
        .fake
        .returns("record: refused\nexit=128", json!({"exitCode": 0}), false)?;
    run(&bench, "just commit; echo \"exit=$?\"", Some("t1 done")).await;
    assert_eq!(
        state(&bench.todos, "t1")?.0,
        TodoStateName::Running,
        "a failing status the command printed ticked the item"
    );
    bench.fake.returns(
        "started",
        json!({"exitCode": 0, "backgrounded": true, "job": 3}),
        false,
    )?;
    run(&bench, "just check", Some("t1 done")).await;
    assert_eq!(
        state(&bench.todos, "t1")?.0,
        TodoStateName::Running,
        "a command that became a job ticked the item"
    );
    assert!(
        bench.proof.lock().map_err(|_| "poisoned")?.is_none(),
        "a call that did not land was kept as proof"
    );
    bench
        .fake
        .returns("Ran 5 tests\n\nOK", json!({"exitCode": 0}), false)?;
    let landed = run(&bench, "python3 -m unittest", Some("t1 done")).await;
    assert!(
        landed.ends_with("[todo: t1 done by this call · next: t2 \"Commit the note\" (2 of 3)]"),
        "{landed}"
    );
    assert_eq!(
        state(&bench.todos, "t1")?,
        (
            TodoStateName::Done,
            Some("`python3 -m unittest`: OK".to_owned())
        )
    );
    Ok(())
}

#[tokio::test]
async fn a_work_call_with_no_todo_adopts_the_running_item() -> TestResult {
    let bench = rig("ride-adopt", "bash")?;
    bench
        .tool
        .validate(&args("ls", None))
        .map_err(|why| format!("the running item is the intent this call serves: {why}"))?;
    bench
        .fake
        .returns("note.txt", json!({"exitCode": 0}), false)?;
    run(&bench, "echo hi > note.txt", None).await;
    run(&bench, "true", Some("t3")).await;
    assert_eq!(
        state(&bench.todos, "t1")?,
        (
            TodoStateName::Done,
            Some("`echo hi > note.txt`: note.txt".to_owned())
        ),
        "the unlabelled call's proof is what closes the item it ran under"
    );
    bench.tool.validate(&args("ls", Some("t1")))?;
    bench.todos.replace_with(
        |list| {
            let mut list = list.clone();
            list.extra.insert("plan".to_owned(), json!("p1"));
            Some(list)
        },
        "engine",
    );
    bench
        .tool
        .validate(&args("ls", None))
        .map_err(|why| format!("an open plan owns the list: {why}"))?;
    let driven = rig("ride-drive", "bash")?;
    driven.todos.replace_with(
        |list| {
            let mut list = list.clone();
            for item in list
                .phases
                .iter_mut()
                .flat_map(|phase| phase.items.iter_mut())
            {
                item.extra
                    .insert(yi_types::todo::DRIVE_KEY.to_owned(), json!(true));
            }
            Some(list)
        },
        "drive",
    );
    driven
        .tool
        .validate(&args("ls", None))
        .map_err(|why| format!("the runtime's own row asked for a label: {why}"))?;
    let reader = rig("ride-reader", "read")?;
    reader.tool.validate(&args("ls", None))?;
    assert!(
        reader
            .tool
            .definition()
            .parameters
            .pointer("/properties/todo")
            .is_none()
    );
    assert!(
        bench
            .tool
            .definition()
            .parameters
            .pointer("/properties/todo")
            .is_some()
    );
    Ok(())
}

#[tokio::test]
async fn the_tool_never_sees_the_label_and_the_answer_closes_the_last_item() -> TestResult {
    let bench = rig("ride-answer", "bash")?;
    run(&bench, "true", Some("t3")).await;
    let seen = bench.fake.seen.lock().map_err(|_| "poisoned")?.clone();
    assert_eq!(seen, vec![args("true", None)]);
    let fake = Fake::new("answer");
    let handle = {
        let todos = Arc::clone(&bench.todos);
        Arc::new(move || Some(Arc::clone(&todos)))
    };
    let answer = Ride::wrap(fake, handle, Arc::clone(&bench.proof));
    answer
        .execute("call", args("", Some("done")), &InterruptSignal::default())
        .await;
    assert_eq!(
        state(&bench.todos, "t3")?,
        (TodoStateName::Done, Some("`true`: ok".to_owned()))
    );
    Ok(())
}

#[tokio::test]
async fn an_answer_that_names_its_todo_with_done_closes_it() -> TestResult {
    let bench = rig("ride-answer-needle", "bash")?;
    run(&bench, "true", Some("t3")).await;
    let fake = Fake::new("answer");
    let handle = {
        let todos = Arc::clone(&bench.todos);
        Arc::new(move || Some(Arc::clone(&todos)))
    };
    let answer = Ride::wrap(fake, handle, Arc::clone(&bench.proof));
    answer
        .execute(
            "call",
            args("", Some("t3 done")),
            &InterruptSignal::default(),
        )
        .await;
    assert_eq!(
        state(&bench.todos, "t3")?,
        (TodoStateName::Done, Some("`true`: ok".to_owned()))
    );
    Ok(())
}

#[tokio::test]
async fn an_answer_cannot_use_another_todos_proof() -> TestResult {
    let bench = rig("ride-answer-other-proof", "bash")?;
    bench
        .fake
        .returns("third item", json!({"exitCode": 0}), false)?;
    run(&bench, "work on third", Some("t3")).await;
    let handle = {
        let todos = Arc::clone(&bench.todos);
        Arc::new(move || Some(Arc::clone(&todos)))
    };
    let answer = Ride::wrap(Fake::new("answer"), handle, Arc::clone(&bench.proof));
    answer
        .execute(
            "call",
            args("", Some("t2 done")),
            &InterruptSignal::default(),
        )
        .await;
    assert_eq!(state(&bench.todos, "t2")?, (TodoStateName::Running, None));
    assert_eq!(state(&bench.todos, "t3")?, (TodoStateName::Pending, None));

    bench
        .fake
        .returns("second item", json!({"exitCode": 0}), false)?;
    run(&bench, "work on second", Some("t2")).await;
    answer
        .execute(
            "call",
            args("", Some("t2 done")),
            &InterruptSignal::default(),
        )
        .await;
    assert_eq!(
        state(&bench.todos, "t2")?,
        (
            TodoStateName::Done,
            Some("`work on second`: second item".to_owned())
        )
    );
    Ok(())
}

fn answer_for(bench: &Bench) -> Arc<dyn AgentTool> {
    let handle = {
        let todos = Arc::clone(&bench.todos);
        Arc::new(move || Some(Arc::clone(&todos)))
    };
    Ride::wrap(Fake::new("answer"), handle, Arc::clone(&bench.proof))
}

/// Dies as a recorded turn did (claude-haiku-5-5, 2026-12-02): the answer named its own item
/// `t3 done`, the gate inside the answer still saw t3 open, and the answer was held.
#[tokio::test]
async fn an_answer_that_names_its_running_item_done_closes_it_before_it_runs() -> TestResult {
    let bench = rig("ride-answer-names", "bash")?;
    run(&bench, "true", Some("t3")).await;
    // A tick clears the held proof, as the turn's `t1 done` had before its answer.
    bench.proof.lock().map_err(|_| "poisoned")?.take();
    let mut said = args("", Some("t3 done"));
    said.insert("summary".to_owned(), json!("Done: the note is in.\nMore."));
    let fake = Fake::new("answer");
    *fake.watch.lock().map_err(|_| "poisoned")? = Some(Arc::clone(&bench.todos));
    let handle = {
        let todos = Arc::clone(&bench.todos);
        Arc::new(move || Some(Arc::clone(&todos)))
    };
    let answer = Ride::wrap(fake.clone(), handle, Arc::clone(&bench.proof));
    answer
        .execute("call", said, &InterruptSignal::default())
        .await;
    let evidence = Some("`answer`: Done: the note is in.".to_owned());
    assert_eq!(state(&bench.todos, "t3")?, (TodoStateName::Done, evidence));
    let open = fake.open.lock().map_err(|_| "poisoned")?.clone();
    assert_eq!(
        open,
        ["2"],
        "t3 was still open when the answer's own gate ran"
    );
    Ok(())
}

/// Dies as the same turn did next: it ticked the item with `todo`, named it again on the
/// answer, and the label started the finished item afresh, so the answer was held again.
#[tokio::test]
async fn naming_a_finished_item_leaves_it_finished() -> TestResult {
    let bench = rig("ride-named-done", "bash")?;
    let text = run(&bench, "true", Some("t1 done")).await;
    assert!(text.contains("t1 done by this call"), "{text}");
    let before = state(&bench.todos, "t1")?;
    for label in ["t1", "t1 done"] {
        let row = run(&bench, "true", Some(label)).await;
        assert_eq!(state(&bench.todos, "t1")?, before, "{label}: {row}");
        assert!(!row.contains("now running: t1"), "{label}: {row}");
    }
    let answer = answer_for(&bench);
    answer
        .execute(
            "call",
            args("", Some("t1 done")),
            &InterruptSignal::default(),
        )
        .await;
    assert_eq!(state(&bench.todos, "t1")?, before);
    Ok(())
}

#[test]
fn a_call_that_names_its_todo_counts_as_moving_the_list() {
    let message = faux_assistant_message(
        vec![faux_tool_call("c1", "bash", args("git status", Some("t2")))],
        StopReason::ToolUse,
    );
    let result = AgentMessage::ToolResult {
        tool_call_id: "c1".to_owned(),
        tool_name: "bash".to_owned(),
        content: vec![faux_text("ok")],
        details: None,
        usage: None,
        added_tool_names: None,
        is_error: false,
        timestamp: 0,
    };
    assert_eq!(landed(&message, &[result]), (0, true));
}

#[test]
fn a_label_names_a_todo_and_says_whether_the_call_finishes_it() {
    let label = |needle: Option<&str>, done: bool| Label {
        needle: needle.map(str::to_owned),
        done,
    };
    assert_eq!(parse("t2"), label(Some("t2"), false));
    assert_eq!(parse("t2 done"), label(Some("t2"), true));
    assert_eq!(parse("done t3 if all tests pass"), label(Some("t3"), true));
    assert_eq!(parse("start t4"), label(Some("t4"), false));
    assert_eq!(parse("done"), label(None, true));
    assert_eq!(
        parse("done t4 evidence=`git log -1` 1857054"),
        label(Some("t4"), true)
    );
}

async fn answer(bench: &Bench, summary: &str) -> String {
    let mut args = Map::new();
    args.insert("summary".to_owned(), json!(summary));
    let outcome = bench
        .tool
        .execute("call", args, &InterruptSignal::default())
        .await;
    let mut text = String::new();
    for part in &outcome.result.content {
        if let Content::Text { text: chunk, .. } = part {
            text.push_str(chunk);
        }
    }
    text
}

#[tokio::test]
async fn an_unnamed_work_call_gets_one_note_per_running_item() -> TestResult {
    let bench = rig("ride-note", "bash")?;
    bench.fake.returns("ok", json!({"exitCode": 0}), false)?;
    let note = "[todo: no item named; running t1 Write the note; put todo=\"t1\" on the call]";
    let first = run(&bench, "ls", None).await;
    assert!(first.ends_with(note), "{first}");
    let second = run(&bench, "ls", None).await;
    assert_eq!(
        second, "ok",
        "the note repeats for the same running item: {second}"
    );
    let named = run(&bench, "ls", Some("t1")).await;
    assert_eq!(named, "ok", "a named call carries no note: {named}");
    let again = run(&bench, "ls", None).await;
    assert!(again.ends_with(note), "{again}");
    Ok(())
}

#[test]
fn the_todo_field_help_is_constant_and_says_unnamed_does_not_finish() -> TestResult {
    let bench = rig("ride-help", "bash")?;
    let bash = bench.tool.definition().parameters["properties"]["todo"]["description"].clone();
    assert_eq!(
        bash.as_str(),
        Some(
            "the item this call works on: `t2`, or `t2 done` to finish; no field counts toward the running item and does not finish it"
        )
    );
    bench.todos.apply(
        Op::Set {
            list: "- [ ] Only one".to_owned(),
        },
        None,
    )?;
    assert_eq!(
        bench.tool.definition().parameters["properties"]["todo"]["description"],
        bash,
        "the field text is constant across list changes"
    );
    let answer = rig("ride-help-a", "answer")?;
    assert_eq!(
        answer.tool.definition().parameters["properties"]["todo"]["description"].as_str(),
        Some("the item this answer names: `t2 done` closes it")
    );
    Ok(())
}

fn hold(bench: &Bench) -> TestResult {
    *bench.proof.lock().map_err(|_| "poisoned")? = Some((
        yi_types::plan::doc::TodoLabel::new("t1")?,
        "`echo hi`: note.txt".to_owned(),
    ));
    Ok(())
}

#[tokio::test]
async fn an_answer_closes_the_running_item_only_with_a_held_proof_and_a_clean_summary() -> TestResult
{
    let bench = rig("ride-answer", "answer")?;
    bench.todos.apply(
        Op::Set {
            list: "- [ ] Write the note".to_owned(),
        },
        None,
    )?;
    let bare = answer(&bench, "Done: wrote it").await;
    assert!(!bare.contains("t1 done"), "{bare}");
    assert_eq!(state(&bench.todos, "t1")?.0, TodoStateName::Running);
    hold(&bench)?;
    let problem = answer(&bench, "Problem: could not write it").await;
    assert!(!problem.contains("t1 done"), "{problem}");
    let ready = answer(&bench, "Ready: please review").await;
    assert!(!ready.contains("t1 done"), "{ready}");
    assert_eq!(state(&bench.todos, "t1")?.0, TodoStateName::Running);
    let closed = answer(&bench, "Done: wrote it").await;
    assert!(closed.contains("t1 done"), "{closed}");
    assert!(closed.contains("note.txt"), "{closed}");
    assert_eq!(state(&bench.todos, "t1")?.0, TodoStateName::Done);
    Ok(())
}

#[tokio::test]
async fn an_answer_does_not_close_a_second_open_row_a_drive_row_or_a_red_check() -> TestResult {
    let bench = rig("ride-answer-negative", "answer")?;
    bench.todos.apply(
        Op::Set {
            list: "- [ ] Write the note\n- [ ] Commit".to_owned(),
        },
        None,
    )?;
    hold(&bench)?;
    let two = answer(&bench, "Done: wrote it").await;
    assert!(!two.contains("t1 done"), "{two}");
    assert_eq!(state(&bench.todos, "t1")?.0, TodoStateName::Running);
    let driven = rig("ride-answer-drive", "answer")?;
    driven.todos.apply(
        Op::Set {
            list: "- [ ] Write the note".to_owned(),
        },
        None,
    )?;
    driven.todos.replace_with(
        |list| {
            let mut list = list.clone();
            for item in list
                .phases
                .iter_mut()
                .flat_map(|phase| phase.items.iter_mut())
            {
                item.extra
                    .insert(yi_types::todo::DRIVE_KEY.to_owned(), json!(true));
            }
            Some(list)
        },
        "engine",
    );
    hold(&driven)?;
    let drive = answer(&driven, "Done: wrote it").await;
    assert!(!drive.contains("t1 done"), "{drive}");
    let checked = rig("ride-answer-check", "answer")?;
    checked.todos.apply(
        Op::Set {
            list: "- [ ] Write the note".to_owned(),
        },
        None,
    )?;
    checked.todos.replace_with(
        |list| {
            let mut list = list.clone();
            for item in list
                .phases
                .iter_mut()
                .flat_map(|phase| phase.items.iter_mut())
            {
                yi_types::todo::RowCheck {
                    command: "false".to_owned(),
                    last: yi_types::todo::CheckLast::red("abc"),
                }
                .put(item);
            }
            Some(list)
        },
        "engine",
    );
    hold(&checked)?;
    let red = answer(&checked, "Done: wrote it").await;
    assert!(!red.contains("t1 done"), "{red}");
    Ok(())
}

#[test]
fn the_environment_todos_line_names_the_running_item_and_open_ids() -> TestResult {
    let bench = rig("ride-env", "bash")?;
    let line = yi_runtime::todo::text::env_line(&bench.todos.list());
    assert_eq!(line, "0/3 · running: t1 Write the note · open: t2, t3");
    bench.todos.apply(
        Op::Set {
            list: "- [ ] a\n- [ ] b\n- [ ] c\n- [ ] d\n- [ ] e\n- [ ] f\n- [ ] g\n- [ ] h"
                .to_owned(),
        },
        None,
    )?;
    let capped = yi_runtime::todo::text::env_line(&bench.todos.list());
    assert_eq!(
        capped,
        "0/8 · running: t1 a · open: t2, t3, t4, t5, t6 [… 5 of 7 todo ids (ENV_TODO_IDS 5); the rest: todo view]"
    );
    Ok(())
}
