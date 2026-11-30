//! Remembered answers: `rlm.recall` keys a tool-less reader's answer by its assembled brief, and
//! `rlm.remember` keeps it in one file per key under the session's directory.

use crate::reader_e2e::{Family, Setup, faux_model, kwargs, wired_family};
use crate::scratch::Scratch;

use std::error::Error;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use yi_kernel::client::HostHandlers;

type TestResult = Result<(), Box<dyn Error>>;

const CAP: usize = 65_536;

/// A family whose parent session lives in a file, so it has a directory to remember in.
type Kept = (Scratch, Family, std::path::PathBuf);

fn kept(tag: &str, model: Option<yi_types::model::Model>) -> Result<Kept, Box<dyn Error>> {
    kept_with(tag, model, Vec::new())
}

fn kept_with(
    tag: &str,
    model: Option<yi_types::model::Model>,
    script: Vec<yi_types::message::AgentMessage>,
) -> Result<Kept, Box<dyn Error>> {
    let sessions = Scratch::new(tag)?;
    let parent = yi_session::create_flat_session(sessions.to_path_buf(), "/", None)?;
    let file = yi_session::lock_session(&parent).file_path().cloned();
    let memo = file
        .ok_or("no session file")?
        .with_extension("")
        .join("memo");
    let setup = Setup {
        parent: Some(parent),
        model,
        ..Setup::default()
    };
    let family = wired_family(4, Arc::new(Mutex::new(script)), setup)?;
    Ok((sessions, family, memo))
}

fn verbs(family: &Family) -> yi_runtime::HostRegistry {
    let mut registry = yi_runtime::HostRegistry::default();
    family.host.register(&mut registry);
    registry
}

async fn call(
    registry: &yi_runtime::HostRegistry,
    verb: &str,
    payload: Value,
) -> Result<Map<String, Value>, String> {
    let future = registry
        .dispatch(verb, kwargs(payload))
        .ok_or("no such verb")?;
    future.await
}

async fn recall(
    registry: &yi_runtime::HostRegistry,
    prompt: &str,
    args: Value,
) -> Result<Map<String, Value>, String> {
    call(
        registry,
        "rlm.recall",
        json!({"prompt": prompt, "kwargs": args}),
    )
    .await
}

fn tool_less() -> Value {
    json!({"role": "reader", "tools": [], "partition": ["local://notes.txt"]})
}

fn digest(reply: &Map<String, Value>) -> String {
    reply["digest"].as_str().unwrap_or_default().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stored_answer_is_recalled_for_the_same_brief() -> TestResult {
    let (_sessions, family, _memo) = kept("yi-memo-hit", None)?;
    let registry = verbs(&family);
    let missed = recall(&registry, "Which colour is the sea?", tool_less()).await?;
    assert!(!missed.contains_key("answer"), "{missed:?}");
    let answer = json!({"text": "green", "json": {"colour": "green"}});
    let stored = call(
        &registry,
        "rlm.remember",
        json!({"digest": digest(&missed), "answer": answer}),
    )
    .await?;
    assert_eq!(stored["stored"], true, "{stored:?}");
    let hit = recall(&registry, "Which colour is the sea?", tool_less()).await?;
    assert_eq!((digest(&hit), &hit["answer"]), (digest(&missed), &answer));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_partition_file_is_a_miss_even_with_its_old_timestamp() -> TestResult {
    let (_sessions, family, _memo) = kept("yi-memo-mtime", None)?;
    let registry = verbs(&family);
    let first = recall(&registry, "Which colour is the sea?", tool_less()).await?;
    let answer = json!({"text": "green"});
    call(
        &registry,
        "rlm.remember",
        json!({"digest": digest(&first), "answer": answer}),
    )
    .await?;
    let notes = family.root.join("ws").join("notes.txt");
    let stamp = std::fs::metadata(&notes)?.modified()?;
    // Same length, so a size-and-time check would call the file unchanged.
    std::fs::write(&notes, "red sun\nblue sky\nwhite sea\n")?;
    std::fs::File::options()
        .write(true)
        .open(&notes)?
        .set_modified(stamp)?;
    assert_eq!(std::fs::metadata(&notes)?.modified()?, stamp);
    let after = recall(&registry, "Which colour is the sea?", tool_less()).await?;
    assert_ne!(digest(&after), digest(&first));
    assert!(!after.contains_key("answer"), "{after:?}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_different_model_schema_or_question_is_a_different_digest() -> TestResult {
    let (_sessions, family, _memo) = kept("yi-memo-keys", None)?;
    let registry = verbs(&family);
    let base = digest(&recall(&registry, "Which colour?", tool_less()).await?);
    let mut schema = tool_less();
    schema["schema"] = json!({"type": "object", "properties": {"colour": {"type": "string"}}});
    let schemed = digest(&recall(&registry, "Which colour?", schema).await?);
    let asked = digest(&recall(&registry, "Which shade?", tool_less()).await?);
    let mut other = faux_model(128_000);
    other.id = "faux-2".to_owned();
    let (_other_sessions, second, _) = kept("yi-memo-model", Some(other))?;
    let modelled = digest(&recall(&verbs(&second), "Which colour?", tool_less()).await?);
    let same = digest(&recall(&registry, "Which colour?", tool_less()).await?);
    assert_eq!(base, same);
    for (what, varied) in [
        ("schema", &schemed),
        ("question", &asked),
        ("model", &modelled),
    ] {
        assert_ne!(&base, varied, "{what} left the digest unchanged");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_with_tools_is_never_remembered() -> TestResult {
    let (_sessions, family, _memo) = kept("yi-memo-tools", None)?;
    let registry = verbs(&family);
    for args in [
        json!({"role": "reader"}),
        json!({"role": "reader", "tools": ["read"]}),
        json!({"role": "worker", "tools": []}),
        json!({"role": "root"}),
    ] {
        let refused = recall(&registry, "Which colour?", args.clone()).await;
        let error = refused.err().ok_or_else(|| format!("{args} was keyed"))?;
        assert!(
            error.contains("only a reader with tools=[]"),
            "{args}: {error}"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn sixty_stores_of_one_new_key_leave_one_complete_entry() -> TestResult {
    let (_sessions, family, memo) = kept("yi-memo-sixty", None)?;
    let registry = verbs(&family);
    let key = digest(&recall(&registry, "Which colour?", tool_less()).await?);
    let answer = json!({"text": "g".repeat(60_000)});
    let payload = json!({"digest": key, "answer": answer});
    let stores: Vec<_> = (0..60)
        .map(|_| {
            registry
                .dispatch("rlm.remember", kwargs(payload.clone()))
                .ok_or("no rlm.remember")
        })
        .collect::<Result<_, _>>()?;
    let tasks: Vec<_> = stores.into_iter().map(tokio::spawn).collect();
    for task in tasks {
        let stored = task.await??;
        assert_eq!(stored["stored"], true, "{stored:?}");
    }
    let names: Vec<_> = std::fs::read_dir(memo)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<Result<_, _>>()?;
    assert_eq!(
        names,
        [std::ffi::OsString::from(format!("{key}.json"))],
        "staging litter or a lost entry"
    );
    let hit = recall(&registry, "Which colour?", tool_less()).await?;
    assert_eq!(hit["answer"], answer);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_at_the_entry_cap_is_kept_and_one_byte_past_it_is_named() -> TestResult {
    let (_sessions, family, memo) = kept("yi-memo-cap", None)?;
    let registry = verbs(&family);
    // A JSON string serializes with its two quotes.
    for (key, len, kept) in [("a", CAP, true), ("b", CAP + 1, false)] {
        let digest = key.repeat(64);
        let answer = Value::String("x".repeat(len - 2));
        let reply = call(
            &registry,
            "rlm.remember",
            json!({"digest": digest, "answer": answer}),
        )
        .await?;
        assert_eq!(reply["stored"], kept, "{len}: {reply:?}");
        let file = memo.join(format!("{digest}.json"));
        assert_eq!(file.exists(), kept, "{len}");
        if !kept {
            let note = reply["note"].as_str().unwrap_or_default();
            assert!(
                note.contains("the answer is 65537 bytes, past the memo entry cap of 65536 bytes")
                    && note.contains("rlm.ask(..., remember=True) asks the child again"),
                "{note}"
            );
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_malformed_digest_is_refused_and_a_fileless_session_keeps_nothing() -> TestResult {
    let (_sessions, family, memo) = kept("yi-memo-digest", None)?;
    let registry = verbs(&family);
    let escape = format!("../{}", "a".repeat(61));
    for digest in [
        escape.as_str(),
        &"a".repeat(63),
        &"A".repeat(64),
        &"é".repeat(32),
    ] {
        let refused = call(
            &registry,
            "rlm.remember",
            json!({"digest": digest, "answer": 1}),
        )
        .await;
        let error = refused
            .err()
            .ok_or_else(|| format!("{digest} was stored"))?;
        assert!(error.contains("64 lowercase hex characters"), "{error}");
    }
    assert!(!memo.exists());
    let fileless = wired_family(4, Arc::new(Mutex::new(Vec::new())), Setup::default())?;
    let reply = call(
        &verbs(&fileless),
        "rlm.remember",
        json!({"digest": "c".repeat(64), "answer": 1}),
    )
    .await?;
    assert_eq!(reply["stored"], false);
    assert!(
        reply["note"]
            .as_str()
            .unwrap_or_default()
            .contains("no directory to keep answers in"),
        "{reply:?}"
    );
    Ok(())
}

/// The kernel's `rlm.ask` against the real host verbs: the second ask must not spawn, since the
/// faux queue holds one answer and a second child would end on its empty-queue error.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "tier-2 journey: `just journeys`"]
async fn a_kernel_cell_asks_twice_and_the_second_answer_is_the_kept_one() -> TestResult {
    let script = vec![crate::reader_e2e::reply("{\"colour\": \"green\"}")];
    let (sessions, family, memo) = kept_with("yi-memo-kernel", None, script)?;
    let service = yi_runtime::KernelService::new(yi_runtime::KernelServiceOptions {
        cwd: std::env::temp_dir(),
        home: std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default(),
        session_dir: Some(sessions.to_path_buf()),
        family_dir: None,
        host: Arc::new(verbs(&family)),
        on_restore: None,
        on_boot: None,
        sandbox: None,
        snapshot_key: None,
        per_session_state: false,
        cell_ceiling: None,
    });
    let code = "S = {'type': 'object', 'required': ['colour']}\n\
        ask = lambda: rlm.ask('colour?', 'local://notes.txt', schema=S, tools=[], remember=True)\n\
        a = await ask()\nb = await ask()\nprint('kept', a['json']['colour'], b == a)";
    let cancelled: yi_tools::CancelFlag = Arc::new(|| false);
    let cell = tokio::task::spawn_blocking(move || {
        yi_tools::KernelBridge::execute_cell(&service, code, "", &cancelled, None)
    })
    .await??;
    assert!(
        cell.result.stdout.contains("kept green True"),
        "{:?}",
        cell.result
    );
    assert_eq!(std::fs::read_dir(memo)?.count(), 1);
    Ok(())
}
