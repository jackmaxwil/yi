//! What a person at an editor meets of a language server that is slow, dies, or is asked two
//! things at once: each against the scripted server, with the script the case needs.

use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_lsp::model::{CustomLanguage, LanguageRef, Spot};
use yi_runtime::lsp_service::{Admission, LspService, Operation, Query, Refusal, typed};

type Done = Result<(), Box<dyn Error>>;

const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../lsp/tests/fixtures/fake/server.py"
);
const LIB: &str = "fn main() {\n    let café = \"🦀\"; let x = 1;\n    let y = x + 1;\n}\n";

struct Folder {
    root: PathBuf,
    home: PathBuf,
}

impl Folder {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let base = std::env::temp_dir().join(format!("yi-lsp-life-{name}-{}", std::process::id()));
        let (root, home) = (base.join("project"), base.join("home"));
        std::fs::create_dir_all(root.join("src"))?;
        std::fs::create_dir_all(&home)?;
        std::fs::write(root.join("src/lib.rs"), LIB)?;
        Ok(Self {
            root: root.canonicalize()?,
            home,
        })
    }

    /// A server that can do everything and answers as `script` says.
    fn service(&self, script: Value) -> Result<LspService, Box<dyn Error>> {
        let mut whole = json!({"initialize": [{"result": {"capabilities": {
            "textDocumentSync": 2, "hoverProvider": true, "definitionProvider": true,
            "referencesProvider": true, "renameProvider": true, "completionProvider": {},
            "codeActionProvider": true, "documentSymbolProvider": true
        }}}]});
        for (method, steps) in script.as_object().ok_or("a script is an object")? {
            whole[method] = steps.clone();
        }
        let at = self.home.join("script.json");
        std::fs::write(&at, whole.to_string())?;
        let language = LanguageRef::Custom(Arc::new(CustomLanguage {
            server: "fake".to_owned(),
            language: "Rust".to_owned(),
            id: "rust".to_owned(),
            quiescent: false,
            extensions: vec!["rs".to_owned()],
            program: "python3".to_owned(),
            args: vec![FAKE.to_owned(), at.to_string_lossy().into_owned()],
            inherit: Vec::new(),
            offline: Vec::new(),
            options: None,
            restricted_options: None,
            convenient_options: None,
        }));
        Ok(LspService::with_language_refs(vec![language]).at_home(&self.home))
    }

    fn heard(&self, file: &str) -> Vec<Value> {
        let text = std::fs::read_to_string(self.root.join(file)).unwrap_or_default();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap_or_else(|_| json!(line)))
            .collect()
    }

    fn query(&self, operation: Operation) -> Query {
        let spot = Spot {
            path: "src/lib.rs".to_owned(),
            line: 2,
            col: 25,
        };
        Query::new(operation, &spot, &self.root)
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) -> Done {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        if Instant::now() > deadline {
            return Err(format!("never: {what}").into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn alive(pid: u32) -> bool {
    let out = yi_tools::command("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output();
    out.is_ok_and(|out| {
        let state = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        !state.is_empty() && !state.starts_with('Z')
    })
}

#[test]
fn a_cancelled_question_ends_at_once_and_the_server_answers_the_next() -> Done {
    let folder = Folder::new("cancel")?;
    let service =
        folder.service(json!({"textDocument/hover": [{"ignore": true}, {"echo": true}]}))?;
    let query = folder.query(Operation::Hover);
    let (asked, flag) = (query.clone(), Arc::clone(&query.cancelled));
    let asking = service.clone();
    let waiting = std::thread::spawn(move || asking.ask(&asked).err());
    until("the hover reaches the server", || {
        folder
            .heard(".fake.methods")
            .contains(&json!("textDocument/hover"))
    })?;
    let pid = service.process_id();
    let at = Instant::now();
    flag.store(true, Ordering::SeqCst);
    service.look();
    let ended = waiting.join().map_err(|_| "the question panicked")?;
    assert_eq!(ended, Some(Refusal::Cancelled));
    assert!(at.elapsed() < Duration::from_secs(5), "{:?}", at.elapsed());
    service
        .ask(&folder.query(Operation::Hover))
        .map_err(|why| why.to_string())?;
    assert_eq!(service.process_id(), pid, "a cancel restarted the server");
    assert!(
        folder
            .heard(".fake.methods")
            .contains(&json!("$/cancelRequest"))
    );
    Ok(())
}

#[test]
fn a_question_the_server_never_answers_holds_up_no_other() -> Done {
    let folder = Folder::new("two")?;
    let service = folder.service(json!({"textDocument/hover": [{"ignore": true}],
        "textDocument/definition": [{"result": []}]}))?;
    let stuck = folder.query(Operation::Hover);
    let (asked, asking) = (stuck.clone(), service.clone());
    let waiting = std::thread::spawn(move || asking.ask(&asked).err());
    until("the hover reaches the server", || {
        folder
            .heard(".fake.methods")
            .contains(&json!("textDocument/hover"))
    })?;
    let at = Instant::now();
    service
        .ask(&folder.query(Operation::Definition))
        .map_err(|why| why.to_string())?;
    assert!(at.elapsed() < Duration::from_secs(5), "{:?}", at.elapsed());
    stuck.cancelled.store(true, Ordering::SeqCst);
    service.look();
    waiting.join().map_err(|_| "the question panicked")?;
    Ok(())
}

#[test]
fn a_file_changed_outside_the_editor_is_announced_before_a_whole_project_question() -> Done {
    let folder = Folder::new("watched")?;
    let service = folder.service(json!({"textDocument/references": [{"result": []}],
        "workspace/didChangeWatchedFiles": [{"record": true}]}))?;
    let ask = || {
        service
            .ask(&folder.query(Operation::References))
            .map_err(|why| why.to_string())
    };
    ask()?;
    std::fs::write(folder.root.join("src/née.rs"), "fn new() {}\n")?;
    ask()?;
    std::fs::remove_file(folder.root.join("src/née.rs"))?;
    ask()?;
    let told = folder.heard(".fake.requests");
    let kinds: Vec<_> = told
        .iter()
        .map(|one| one["params"]["changes"][0]["type"].clone())
        .collect();
    assert_eq!(kinds, [json!(1), json!(3)], "{told:?}");
    let uri = told[0]["params"]["changes"][0]["uri"]
        .as_str()
        .unwrap_or_default();
    assert!(uri.ends_with("/src/n%C3%A9e.rs"), "{uri}");
    Ok(())
}

#[test]
fn a_server_that_died_says_why_gives_its_place_back_and_is_started_again() -> Done {
    let folder = Folder::new("dies")?;
    let service = folder.service(json!({"textDocument/hover": [{"exit": 3}],
        "textDocument/definition": [{"result": []}]}))?;
    let service = service.limited(Admission::local(1), Duration::from_secs(600), false);
    let ask = |operation| service.ask(&folder.query(operation)).map(|_| ());
    let why = ask(Operation::Hover)
        .err()
        .ok_or("a dead server answered")?;
    assert_eq!(why.state(), "failed");
    assert!(why.to_string().contains("exited"), "{why}");
    let first = std::fs::read_to_string(folder.root.join(".fake.pid"))?;
    until("it is started again", || ask(Operation::Definition).is_ok())?;
    assert_ne!(
        std::fs::read_to_string(folder.root.join(".fake.pid"))?,
        first
    );
    Ok(())
}

#[test]
fn problems_of_an_older_text_are_never_given_as_todays() -> Done {
    let folder = Folder::new("old")?;
    let publish = |message: &str, version: u32| {
        json!({"notify": [{"jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics", "params": {"uri": "$ROOT/src/lib.rs",
        "version": version, "diagnostics": [{"message": message, "severity": 1, "range": {
            "start": {"line": 1, "character": 25}, "end": {"line": 1, "character": 26}}}]}}]})
    };
    let service = folder.service(json!({"textDocument/didOpen": [publish("old", 1)],
        "textDocument/didChange": [publish("late old", 1), publish("new", 3)]}))?;
    let ask = |patience| {
        let query = Query {
            patience,
            ..folder.query(Operation::Diagnostics)
        };
        let answer = service.ask(&query)?;
        typed(&service, &query, &answer)
    };
    let first = ask(Duration::from_secs(20)).map_err(|why| why.to_string())?;
    let at = first
        .items
        .first()
        .and_then(|item| item.at)
        .ok_or("no problem")?;
    assert_eq!((at.line, at.col, at.end_col), (2, 25, 26), "past the crab");
    std::fs::write(
        folder.root.join("src/lib.rs"),
        LIB.replace("x = 1", "x = 2"),
    )?;
    let refused = ask(Duration::from_millis(700))
        .err()
        .ok_or("an old problem was shown")?;
    assert_eq!(refused.state(), "starting", "{refused}");
    std::fs::write(
        folder.root.join("src/lib.rs"),
        LIB.replace("x = 1", "x = 3"),
    )?;
    let now = ask(Duration::from_secs(20)).map_err(|why| why.to_string())?;
    let said: Vec<_> = now.items.iter().map(|item| item.text.as_str()).collect();
    assert_eq!(said, ["new"]);
    Ok(())
}

#[test]
fn a_place_outside_the_folder_is_shown_as_outside_and_a_walled_one_is_not_shown() -> Done {
    let folder = Folder::new("outside")?;
    let std = folder.home.join("core.rs");
    let secret = folder.home.join("secret.rs");
    std::fs::write(&std, "pub struct Core;\n")?;
    std::fs::write(&secret, "pub struct Key;\n")?;
    let (std, secret) = (std.canonicalize()?, secret.canonicalize()?);
    let at = |uri: String| {
        json!({"uri": uri, "range": {"start": {"line": 0, "character": 11},
        "end": {"line": 0, "character": 15}}})
    };
    let service = folder.service(json!({"textDocument/definition": [{"result": [
        at("$ROOT/src/lib.rs".to_owned()), at(yi_lsp::protocol::uri_of(&std)),
        at(yi_lsp::protocol::uri_of(&secret))]}]}))?;
    let query = Query {
        deny: vec![secret],
        ..folder.query(Operation::Definition)
    };
    let answer = service.ask(&query).map_err(|why| why.to_string())?;
    let typed = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
    let shown: Vec<_> = (typed.items.iter())
        .map(|item| (item.path.as_str(), item.outside, item.text.as_str()))
        .collect();
    let std = std.to_string_lossy().into_owned();
    assert_eq!(
        shown,
        [
            ("src/lib.rs", false, "fn main() {"),
            (std.as_str(), true, "pub struct Core;")
        ]
    );
    Ok(())
}

#[test]
fn an_app_is_answered_about_its_draft_and_the_model_about_the_file() -> Done {
    let folder = Folder::new("draft")?;
    let service = folder.service(json!({"textDocument/didOpen": [{"record": true}],
        "textDocument/didChange": [{"record": true}], "textDocument/hover": [{"echo": true}]}))?;
    let text = LIB.replace("main", "núcleo");
    let ask = yi_types::draft::DraftAsk::Edit {
        at: 3,
        cut: 4,
        put: "núcleo".to_owned(),
        over: yi_types::draft::hash(LIB.as_bytes()),
        hash: yi_types::draft::hash(text.as_bytes()),
        was: None,
        base: None,
    };
    yi_runtime::draft::answer(&folder.home, &folder.root, "src/lib.rs", ask)?;
    let app = Query {
        drafts: true,
        over: Some(yi_types::draft::hash(text.as_bytes())),
        ..folder.query(Operation::Hover)
    };
    let answer = service.ask(&app).map_err(|why| why.to_string())?;
    assert_eq!(&*answer.text, text);
    let model = service
        .ask(&folder.query(Operation::Hover))
        .map_err(|why| why.to_string())?;
    assert_eq!(&*model.text, LIB);
    let told = folder.heard(".fake.requests");
    assert_eq!(told[0]["params"]["textDocument"]["text"], json!(text));
    let unseen = Query {
        over: Some(yi_types::draft::hash(b"another text")),
        ..app
    };
    assert_eq!(service.ask(&unseen).err(), Some(Refusal::Stale));
    Ok(())
}

#[test]
fn an_idle_server_ends_and_leaves_no_helper_behind() -> Done {
    let folder = Folder::new("idle")?;
    let service =
        folder.service(json!({"helper": true, "textDocument/hover": [{"echo": true}]}))?;
    let service = service.limited(Admission::local(1), Duration::from_millis(300), false);
    service
        .ask(&folder.query(Operation::Hover))
        .map_err(|why| why.to_string())?;
    let read = |name: &str| -> Result<u32, Box<dyn Error>> {
        Ok(std::fs::read_to_string(folder.root.join(name))?
            .trim()
            .parse()?)
    };
    let (server, helper) = (read(".fake.pid")?, read(".fake.helper")?);
    until("the idle server ends", || !alive(server))?;
    until("its helper ends with it", || !alive(helper))?;
    Ok(())
}

#[test]
fn one_folder_past_the_limit_is_told_the_limit_while_every_server_works() -> Done {
    let (one, two) = (Folder::new("limit-one")?, Folder::new("limit-two")?);
    let service = one.service(json!({"textDocument/hover": [{"ignore": true}]}))?;
    let service = service.limited(Admission::local(1), Duration::from_secs(600), false);
    let busy = one.query(Operation::Hover);
    let (asked, asking) = (busy.clone(), service.clone());
    let waiting = std::thread::spawn(move || asking.ask(&asked).err());
    until("the first server works", || {
        one.heard(".fake.methods")
            .contains(&json!("textDocument/hover"))
    })?;
    let why = service
        .ask(&two.query(Operation::Hover))
        .err()
        .ok_or("over the limit")?;
    assert_eq!(why.state(), "full");
    assert!(
        why.to_string().contains("limit is 1 (lsp.maxServers)"),
        "{why}"
    );
    busy.cancelled.store(true, Ordering::SeqCst);
    service.look();
    waiting.join().map_err(|_| "the question panicked")?;
    Ok(())
}

#[test]
fn an_answer_the_server_took_back_is_asked_for_again() -> Done {
    let folder = Folder::new("took-back")?;
    let moved = json!({"error": {"code": -32801, "message": "content modified"}});
    let service = folder.service(json!({"textDocument/hover": [moved, {"echo": true}]}))?;
    let answer = service.ask(&folder.query(Operation::Hover));
    let answer = answer.map_err(|why| why.to_string())?;
    assert_eq!(
        answer.value["contents"]["value"],
        json!("line 1 character 25")
    );
    Ok(())
}

#[test]
fn a_slow_first_answer_is_a_server_starting_and_a_slow_later_one_is_not() -> Done {
    let folder = Folder::new("first")?;
    let service = folder.service(json!({
        "textDocument/hover": [{"ignore": true}, {"echo": true}, {"ignore": true}]
    }))?;
    let query = Query {
        patience: Duration::from_millis(400),
        ..folder.query(Operation::Hover)
    };
    let state = |query: &Query| service.ask(query).err().map(|why| why.state());
    assert_eq!(state(&query), Some("starting"));
    // A server slow to start may not have been asked yet, and then leaves the next one out.
    let patient = Query {
        patience: Duration::from_secs(5),
        ..query.clone()
    };
    until("it answers", || state(&patient).is_none())?;
    assert_eq!(state(&query), Some("failed"));
    Ok(())
}
