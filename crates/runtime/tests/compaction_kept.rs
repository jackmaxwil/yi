use std::error::Error;
use std::sync::Arc;

use serde_json::json;
use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_context::{Settings, Tokens};
use yi_loop::ExecutionMode;
use yi_runtime::{AgentSession, ProviderStream, SessionConfig};
use yi_tools::hashline::format::compute_file_hash;
use yi_types::message::{AgentMessage, StopReason, UserContent};

use crate::faux_model::faux_model;
use crate::scratch::Scratch;

type Fallible = Result<(), Box<dyn Error>>;

fn say(text: &str) -> AgentMessage {
    faux_assistant_message(vec![faux_text(text)], StopReason::Stop)
}

fn call(id: &str, tool: &str, args: serde_json::Value) -> Result<AgentMessage, Box<dyn Error>> {
    let args = args.as_object().cloned().ok_or("arguments")?;
    Ok(faux_assistant_message(
        vec![faux_tool_call(id, tool, args)],
        StopReason::ToolUse,
    ))
}

fn put(tag: &str, line: u64, text: &str) -> serde_json::Value {
    json!({"patch": format!("[lib.rs#{tag}]\nPUT {line}.={line}:\n+{text}")})
}

fn tag(text: &str) -> String {
    compute_file_hash(text).to_string()
}

/// Forty lines, one not ASCII: long enough that the work before the cut leaves the kept tail.
fn source() -> String {
    (1..=40)
        .map(|line| format!("fn step_{line}() {{ /* na\u{ef}ve {line} */ }}\n"))
        .collect()
}

fn session(dir: &std::path::Path, script: Vec<AgentMessage>) -> AgentSession {
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(script);
    let config = SessionConfig {
        system_prompt: "sys".to_owned(),
        model: faux_model(200_000),
        thinking_level: None,
        tool_execution: ExecutionMode::Sequential,
    };
    let mut session = AgentSession::new(config, provider);
    session.use_tools(yi_tools::builtin_tools(), dir.to_path_buf(), None);
    session.enable_compaction_with(Settings {
        keep_recent_tokens: Tokens(3_000),
        ..Settings::default()
    });
    session
}

/// A reply two of which outgrow the kept tail, so the read and the edit before them leave the view.
fn later() -> AgentMessage {
    say(&"later work, step by step. ".repeat(320))
}

async fn work_on(session: &AgentSession) -> Fallible {
    ask(session, "think about the rest").await?;
    ask(session, "and once more").await
}

async fn ask(session: &AgentSession, text: &str) -> Fallible {
    session.prompt(text)?;
    session.wait_idle().await;
    Ok(())
}

async fn compact(session: &AgentSession) -> Fallible {
    assert!(session.compact_now().await?.applied(), "nothing compacted");
    Ok(())
}

fn kept(session: &AgentSession) -> Vec<String> {
    (session.messages().into_iter())
        .filter_map(|message| match message {
            AgentMessage::Custom {
                custom_type,
                content: UserContent::Text(text),
                ..
            } if custom_type == "compaction_kept" => Some(text),
            _ => None,
        })
        .collect()
}

/// Dies with the model's next edit refused after a compaction: the file moved on disk since its
/// last read, so only the text the compaction carried over names the tag this edit uses.
#[tokio::test]
async fn an_edit_right_after_a_compaction_needs_no_read() -> Fallible {
    let dir = Scratch::new("yi-kept-edit")?;
    let path = dir.join("lib.rs");
    let first = source();
    std::fs::write(&path, &first)?;
    let edited = first.replace("fn step_5()", "fn fifth()");
    let formatted = edited.replace("fn step_30()", "pub fn step_30()");
    let session = session(
        &dir,
        vec![
            call("c1", "read", json!({"path": "lib.rs"}))?,
            call(
                "c2",
                "edit",
                put(&tag(&first), 5, "fn fifth() { /* na\u{ef}ve 5 */ }"),
            )?,
            say("renamed"),
            later(),
            later(),
            say("## Goal\nRename the steps"),
            call("c3", "edit", put(&tag(&formatted), 30, "fn thirtieth() {}"))?,
            say("done"),
        ],
    );
    session.attach_store(crate::support::memory_store("kept-edit"))?;
    ask(&session, "rename step five").await?;
    assert_eq!(std::fs::read_to_string(&path)?, edited);
    work_on(&session).await?;
    std::fs::write(&path, &formatted)?;
    compact(&session).await?;
    let carried = kept(&session);
    let [text] = carried.as_slice() else {
        return Err(format!("one carried message, not {carried:?}").into());
    };
    for row in [
        &format!("[lib.rs#{}]", tag(&formatted)),
        "30:pub fn step_30() { /* na\u{ef}ve 30 */ }",
    ] {
        assert!(text.lines().any(|line| line == row), "no {row:?} in {text}");
    }
    ask(&session, "rename step thirty").await?;
    let after = std::fs::read_to_string(&path)?;
    assert!(after.contains("\nfn thirtieth() {}\n"), "{after}");
    Ok(())
}

/// Dies with every compaction adding a copy: the second one drops what the first carried, and
/// says nothing of a file the work since then left alone.
#[tokio::test]
async fn a_second_compaction_replaces_what_the_first_carried() -> Fallible {
    let dir = Scratch::new("yi-kept-twice")?;
    let first = source();
    std::fs::write(dir.join("lib.rs"), &first)?;
    let second = first.replace("fn step_5()", "fn fifth()");
    let session = session(
        &dir,
        vec![
            call("c1", "read", json!({"path": "lib.rs"}))?,
            call(
                "c2",
                "edit",
                put(&tag(&first), 5, "fn fifth() { /* na\u{ef}ve 5 */ }"),
            )?,
            say("renamed"),
            later(),
            later(),
            say("## Goal\nOne"),
            call("c3", "edit", put(&tag(&second), 6, "fn sixth() {}"))?,
            say("renamed"),
            later(),
            later(),
            say("## Goal\nTwo"),
            later(),
            later(),
            say("## Goal\nThree"),
        ],
    );
    session.attach_store(crate::support::memory_store("kept-twice"))?;
    ask(&session, "rename step five").await?;
    work_on(&session).await?;
    compact(&session).await?;
    assert_eq!(kept(&session).len(), 1);
    ask(&session, "rename step six").await?;
    work_on(&session).await?;
    compact(&session).await?;
    let carried = kept(&session);
    assert_eq!(carried.len(), 1, "{carried:?}");
    assert!(carried[0].contains("\n6:fn sixth() {}"), "{}", carried[0]);
    work_on(&session).await?;
    compact(&session).await?;
    assert_eq!(kept(&session), Vec::<String>::new());
    Ok(())
}

/// Dies with `annotate` promising a pinned result stays whole and a compaction dropping it.
#[tokio::test]
async fn a_pinned_result_outlives_a_compaction_and_a_resume() -> Fallible {
    let dir = Scratch::new("yi-kept-pin")?;
    std::fs::write(dir.join("notes.txt"), "the port is 4417\nna\u{ef}ve\n")?;
    let session = session(
        &dir,
        vec![
            call("c1", "read", json!({"path": "notes.txt"}))?,
            say("read"),
            later(),
            later(),
            say("## Goal\nPorts"),
        ],
    );
    let store = crate::support::memory_store("kept-pin");
    session.attach_store(Arc::clone(&store))?;
    ask(&session, "read the notes").await?;
    let result = (session.messages().into_iter())
        .find_map(|message| match message {
            AgentMessage::ToolResult { content, .. } => Some(content),
            _ => None,
        })
        .ok_or("no read result")?;
    let text = yi_types::message::join_text(&result, "");
    let pin = yi_types::reclaim::AnnotationRecord {
        kind: "pin".to_owned(),
        target: Some(yi_types::reclaim::Reclaimed {
            tool_call_id: "c1".to_owned(),
            hash: (yi_runtime::ext::content_hash(&text).chars())
                .take(16)
                .collect(),
            entry_id: None,
        }),
        call: Some("read `notes.txt`".to_owned()),
        note: None,
        extra: serde_json::Map::new(),
    };
    yi_session::lock_session(&store).append_custom_record(&pin)?;
    work_on(&session).await?;
    compact(&session).await?;
    let resumed = self::session(&dir, Vec::new());
    resumed.attach_store(store)?;
    for view in [kept(&session), kept(&resumed)] {
        let [text] = view.as_slice() else {
            return Err(format!("one carried message, not {view:?}").into());
        };
        assert!(
            text.contains("[pinned: read `notes.txt`]\n"),
            "no pin named in {text}"
        );
        assert!(text.contains("\n1:the port is 4417\n"), "{text}");
    }
    Ok(())
}
