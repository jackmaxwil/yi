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
use yi_types::acp_method::LspItem;

type Done = Result<(), Box<dyn Error>>;

const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../lsp/tests/fixtures/fake/server.py"
);
const LIB: &str = "fn main() {\n    let café = \"🦀\"; let x = 1;\n    let y = x + 1;\n}\n";

pub(crate) struct Folder {
    pub(crate) root: PathBuf,
    pub(crate) home: PathBuf,
}

impl Folder {
    pub(crate) fn new(name: &str) -> Result<Self, Box<dyn Error>> {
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
    pub(crate) fn service(&self, script: Value) -> Result<LspService, Box<dyn Error>> {
        let language = LanguageRef::Custom(Arc::new(self.language(script)?));
        Ok(LspService::with_language_refs(vec![language]).at_home(&self.home))
    }

    fn language(&self, script: Value) -> Result<CustomLanguage, Box<dyn Error>> {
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
        Ok(CustomLanguage {
            server: "fake".to_owned(),
            language: "Rust".to_owned(),
            id: "rust".to_owned(),
            quiescent: false,
            saves: false,
            extensions: vec!["rs".to_owned()],
            program: "python3".to_owned(),
            args: vec![FAKE.to_owned(), at.to_string_lossy().into_owned()],
            options: None,
        })
    }

    pub(crate) fn heard(&self, file: &str) -> Vec<Value> {
        let text = std::fs::read_to_string(self.root.join(file)).unwrap_or_default();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap_or_else(|_| json!(line)))
            .collect()
    }

    pub(crate) fn query(&self, operation: Operation) -> Query {
        let spot = Spot {
            path: "src/lib.rs".to_owned(),
            line: 2,
            col: 25,
        };
        Query::new(operation, &spot, &self.root)
    }
}

pub(crate) fn until(what: &str, mut done: impl FnMut() -> bool) -> Done {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        if Instant::now() > deadline {
            return Err(format!("never: {what}").into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

pub(crate) fn alive(pid: u32) -> bool {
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
    let waiting = crate::threads::spawn(move || asking.ask(&asked).err());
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
    let waiting = crate::threads::spawn(move || asking.ask(&asked).err());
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

/// Dies with a server's endless list of problems kept whole in the host, or cut with no word of it
/// where a person or the model reads the list.
#[test]
fn a_list_of_problems_past_its_limit_says_what_it_leaves_out() -> Done {
    for pulls in [false, true] {
        for (all, last) in [
            (1000, "日本 999"),
            (
                1001,
                "[…] 999 of 1001 problems of this file kept (KEPT 1000)",
            ),
        ] {
            let folder = Folder::new("many")?;
            let at = json!({"line": 1, "character": 0});
            let one =
                |n| json!({"message": format!("日本 {n}"), "range": {"start": at, "end": at}});
            let list: Vec<_> = (0..all).map(one).collect();
            let script = match pulls {
                true => {
                    json!({"initialize": [{"result": {"capabilities": {"diagnosticProvider": {}}}}],
                    "textDocument/diagnostic": [{"result": {"kind": "full", "items": list}}]})
                }
                false => json!({"textDocument/didOpen": [{"notify": [{"jsonrpc": "2.0",
                    "method": "textDocument/publishDiagnostics",
                    "params": {"uri": "$ROOT/src/lib.rs", "version": 1, "diagnostics": list}}]}]}),
            };
            let service = folder.service(script)?;
            let query = folder.query(Operation::Diagnostics);
            let answer = service.ask(&query).map_err(|why| why.to_string())?;
            let shown = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
            assert_eq!(shown.items.len(), 1000);
            let text = shown.items.last().map(|item| item.text.clone());
            let text = text.unwrap_or_default();
            assert!(text.starts_with(last), "{pulls} {all}: {text}");
            let model = service.for_model(&query).map_err(|why| why.to_string())?.0;
            let read = model[999]["message"].as_str().unwrap_or_default();
            assert!(read.starts_with(last), "{pulls} {all}: {read}");
        }
    }
    Ok(())
}

/// Dies with a C file "still checking" for good: clangd publishes nothing about a text it has
/// checked, as when a letter is typed and taken back before it looked.
#[test]
fn what_was_said_of_a_text_counts_again_once_the_text_is_back() -> Done {
    let folder = Folder::new("same")?;
    let wrong = json!({"message": "日本", "severity": 1, "range": {
        "start": {"line": 1, "character": 25}, "end": {"line": 1, "character": 26}}});
    let published = json!({"notify": [{"jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics", "params": {"uri": "$ROOT/src/lib.rs",
        "version": 1, "diagnostics": [wrong]}}]});
    let service = folder.service(json!({"textDocument/didOpen": [published]}))?;
    let ask = |patience| {
        let query = Query {
            patience,
            ..folder.query(Operation::Diagnostics)
        };
        service.ask(&query).map(|answer| answer.value)
    };
    let long = Duration::from_secs(20);
    let first = ask(long).map_err(|why| why.to_string())?;
    let path = folder.root.join("src/lib.rs");
    std::fs::write(&path, LIB.replace("x = 1", "x = 2"))?;
    let between = ask(Duration::from_millis(700)).err();
    let between = between.ok_or("no server has checked this text")?;
    assert_eq!(between.state(), "starting", "{between}");
    std::fs::write(&path, LIB)?;
    assert_eq!(ask(long).map_err(|why| why.to_string())?, first);
    Ok(())
}

/// Dies with a C file "still checking" for good: a letter was typed, erased and typed again, and
/// clangd's word on the first of the two equal texts came when it had the second.
#[test]
fn a_late_word_on_the_text_that_is_back_counts() -> Done {
    let folder = Folder::new("late")?;
    let publish = |message: &str, version: u32| {
        json!({"notify": [{"jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics", "params": {"uri": "$ROOT/src/lib.rs",
        "version": version, "diagnostics": [{"message": message, "severity": 1, "range": {
            "start": {"line": 1, "character": 25}, "end": {"line": 1, "character": 26}}}]}}]})
    };
    let service = folder.service(json!({"textDocument/didChange":
        [{}, publish("of the text between", 1), publish("late", 2)]}))?;
    let ask = |put: &str, patience| {
        std::fs::write(folder.root.join("src/lib.rs"), LIB.replace("x = 1", put))?;
        let query = Query {
            patience,
            ..folder.query(Operation::Diagnostics)
        };
        Ok::<_, Box<dyn std::error::Error>>(service.ask(&query).map(|answer| answer.value))
    };
    let short = Duration::from_millis(700);
    for put in ["x = 1", "x = 2", "x = 3"] {
        let refused = ask(put, short)?.err().ok_or("it was not checked")?;
        assert_eq!(refused.state(), "starting", "{put}: {refused}");
    }
    let said = ask("x = 2", Duration::from_secs(20))?.map_err(|why| why.to_string())?;
    let list = said
        .pointer("/0/message")
        .or(said.pointer("/0/diagnostics/0/message"));
    assert_eq!(list, Some(&json!("late")), "{said}");
    Ok(())
}

/// Dies with a file "still checking" after a letter was typed and taken back: the question about
/// the letter waited on, and put its text back into the server each time that looked at anything.
#[test]
fn a_question_about_problems_of_an_older_text_ends_and_leaves_the_server_the_new_one() -> Done {
    let folder = Folder::new("back")?;
    // It answers the second question only for the text that one gave.
    let published = json!({"notify": [{"jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics", "params": {"uri": "$ROOT/src/lib.rs",
        "version": 2, "diagnostics": []}}]});
    let service = folder.service(json!({"textDocument/didChange": [published]}))?;
    let ask = |seconds: u64| Query {
        patience: Duration::from_secs(seconds),
        ..folder.query(Operation::Diagnostics)
    };
    let (asking, query) = (service.clone(), ask(10));
    let older = crate::threads::spawn(move || asking.ask(&query).err());
    until("the server has the older text", || {
        let heard = folder.heard(".fake.methods");
        heard.contains(&json!("textDocument/didOpen"))
    })?;
    let path = folder.root.join("src/lib.rs");
    std::fs::write(&path, LIB.replace("x = 1", "x = 2"))?;
    let answer = service.ask(&ask(20)).map_err(|why| why.to_string())?;
    assert_eq!(answer.value, json!([]));
    let older = older.join().map_err(|_| "the question panicked")?;
    assert_eq!(older, Some(Refusal::Stale));
    assert_eq!(folder.heard(".fake.changes").len(), 1, "the texts it got");
    Ok(())
}

/// Dies with the agent told that a server failed: it asked for problems while an app did, some file
/// had unsaved words, and its two texts went into the server in turn without an end.
#[test]
fn problems_on_the_disk_and_in_unsaved_words_are_waited_for_in_turn() -> Done {
    let published = json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
        "params": {"uri": "$ROOT/src/lib.rs", "diagnostics": []}});
    // Unsaved words of the file the agent asks about, and of one neither of the two asks about.
    for typed in ["src/lib.rs", "src/c.rs"] {
        let folder = Folder::new(&typed.replace('/', "-"))?;
        for file in ["src/b.rs", "src/c.rs"] {
            std::fs::write(folder.root.join(file), LIB)?;
        }
        unsaved(&folder, typed, "núcleo")?;
        let service = folder.service(json!({"textDocument/hover":
            [{"notify": [published], "echo": true}]}))?;
        let agent = Query {
            patience: Duration::from_secs(20),
            ..folder.query(Operation::Diagnostics)
        };
        let app = Query {
            path: "src/b.rs".to_owned(),
            drafts: true,
            patience: Duration::from_millis(700),
            ..folder.query(Operation::Diagnostics)
        };
        let asking = service.clone();
        let agent = crate::threads::spawn(move || asking.ask(&agent).map(|answer| answer.text));
        until("the server has the file", || {
            let heard = folder.heard(".fake.methods");
            heard.contains(&json!("textDocument/didOpen"))
        })?;
        let early = service.ask(&app).err();
        let early = early.ok_or("no server has checked it")?;
        assert_eq!(early.state(), "starting", "{typed}: {early}");
        let changes = folder.heard(".fake.changes").len();
        assert!(changes < 2, "{typed}: {changes} changes");
        let hover = service.ask(&folder.query(Operation::Hover));
        hover.map_err(|why| why.to_string())?;
        let agent = agent.join().map_err(|_| "the question panicked")?;
        assert_eq!(&*agent.map_err(|why| why.to_string())?, LIB);
    }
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
    // A write less than 10 ms before a question counts as one after it.
    std::thread::sleep(Duration::from_millis(50));
    let names = [&std, &secret].map(|place| place.to_string_lossy().into_owned());
    let all = [
        ("src/lib.rs", false, "fn main() {"),
        (names[0].as_str(), true, "pub struct Core;"),
        (names[1].as_str(), true, "pub struct Key;"),
    ];
    for (deny, expected) in [(Vec::new(), &all[..]), (vec![secret.clone()], &all[..2])] {
        // A server is refused to a walled session where no sandbox can hold it, as in a Linux test.
        if !deny.is_empty() && !yi_tools::Sandbox::available() {
            continue;
        }
        let query = Query {
            deny,
            ..folder.query(Operation::Definition)
        };
        let answer = service.ask(&query).map_err(|why| why.to_string())?;
        let typed = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
        let shown: Vec<_> = (typed.items.iter())
            .map(|item| (item.path.as_str(), item.outside, item.text.as_str()))
            .collect();
        assert_eq!(shown, expected);
    }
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

/// Dies with a rename over two files whose lines are told by the text on disk while one has an
/// unsaved draft, or that says nothing of the files it reaches.
#[test]
fn a_rename_over_two_files_tells_each_line_in_the_text_a_person_sees() -> Done {
    let folder = Folder::new("files")?;
    let menu = "fn 合() {\n    main(); main();\n}\n";
    std::fs::write(folder.root.join("src/menü.rs"), "fn 合() {}\n")?;
    let ask = yi_types::draft::DraftAsk::Edit {
        at: 0,
        cut: 0,
        put: menu.to_owned(),
        over: yi_types::draft::hash("fn 合() {}\n".as_bytes()),
        hash: yi_types::draft::hash(format!("{menu}fn 合() {{}}\n").as_bytes()),
        was: None,
        base: None,
    };
    yi_runtime::draft::answer(&folder.home, &folder.root, "src/menü.rs", ask)?;
    let named = |line: u32, from: u32| {
        json!({"newText": "né", "range": {"start": {"line": line, "character": from},
            "end": {"line": line, "character": from + 4}}})
    };
    let one = json!({"changes": {"$ROOT/src/lib.rs": [named(0, 3)]}});
    let two = json!({"changes": {"$ROOT/src/lib.rs": [named(0, 3)],
        "$ROOT/src/menü.rs": [named(1, 12), named(1, 4)]}});
    let service = folder.service(json!({
        "textDocument/rename": [{"result": two}, {"result": one}]
    }))?;
    let query = Query {
        drafts: true,
        text: Some("né".to_owned()),
        ..folder.query(Operation::Rename)
    };
    let files = || -> Result<_, Box<dyn Error>> {
        let answer = service.ask(&query).map_err(|why| why.to_string())?;
        let typed = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
        Ok(typed.items.into_iter().next().ok_or("no rename")?.files)
    };
    let two = files()?;
    let told: Vec<_> = (two.iter())
        .flat_map(|file| file.hits.iter().map(move |hit| (file, hit)))
        .map(|(file, hit)| {
            (
                &*file.path,
                file.unsaved,
                hit.line,
                &*hit.text,
                hit.ranges.len(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            ("src/lib.rs", false, 1, "fn main() {", 1),
            ("src/menü.rs", true, 2, "main(); main();", 2)
        ]
    );
    let text = format!("{menu}fn 合() {{}}\n");
    let menu = two.last().ok_or("one file")?;
    assert_eq!(menu.hash, yi_types::draft::hash(text.as_bytes()));
    let cut = (menu.hits.iter().flat_map(|hit| &hit.ranges))
        .map(|range| text.get(range.at..range.at + range.cut));
    assert_eq!(cut.collect::<Vec<_>>(), [Some("main"), Some("main")]);
    assert_eq!(files()?, [], "a change to this file alone needs no list");
    Ok(())
}

/// The unsaved text of `path` is `put` over what the file reads.
fn unsaved(folder: &Folder, path: &str, put: &str) -> Result<String, Box<dyn Error>> {
    let disk = std::fs::read_to_string(folder.root.join(path))?;
    let text = format!("{put}{disk}");
    let ask = yi_types::draft::DraftAsk::Edit {
        at: 0,
        cut: 0,
        put: put.to_owned(),
        over: yi_types::draft::hash(disk.as_bytes()),
        hash: yi_types::draft::hash(text.as_bytes()),
        was: None,
        base: None,
    };
    yi_runtime::draft::answer(&folder.home, &folder.root, path, ask)?;
    Ok(text)
}

/// Dies with a rename that changes the wrong words, or a reference that leads to the wrong line,
/// in a file with unsaved words that this server never opened, or opened and closed for a
/// thirty-third. The scripted server answers from the text it was given, as a real one does.
#[test]
fn unsaved_words_a_server_never_opened_are_the_ones_it_answers_about() -> Done {
    const USE: &str = "pub fn f() -> u32 {\n    crate::twice(2)\n}\n";
    const TYPED: &str = "pub fn gé() -> u32 {\n    crate::other(1)\n}\n";
    let folder = Folder::new("unsaved")?;
    std::fs::write(folder.root.join("src/one.rs"), USE)?;
    let paths: Vec<String> = (0..40).map(|n| format!("src/two{n}.rs")).collect();
    for path in &paths {
        std::fs::write(folder.root.join(path), USE)?;
        unsaved(&folder, path, TYPED)?;
    }
    let service = folder.service(json!({"textDocument/references": [{"find": "twice"}],
        "textDocument/rename": [{"find": "twice"}]}))?;
    let ask = |operation| -> Result<_, Box<dyn Error>> {
        let query = Query {
            drafts: true,
            text: Some("double".to_owned()),
            ..folder.query(operation)
        };
        let answer = service.ask(&query).map_err(|why| why.to_string())?;
        Ok(typed(&service, &query, &answer).map_err(|why| why.to_string())?)
    };
    let found = ask(Operation::References)?.items;
    assert_eq!(found.len(), paths.len() + 1);
    let wrong = |item: &&LspItem| item.text != "crate::twice(2)";
    assert_eq!(found.iter().find(wrong), None);
    let files = ask(Operation::Rename)?.items.remove(0).files;
    assert_eq!(files.len(), paths.len() + 1);
    for file in files {
        let at = file.hits.first().ok_or("no hit")?;
        let line = if file.unsaved { 5 } else { 2 };
        assert_eq!(
            (at.line, &*at.text),
            (line, "crate::twice(2)"),
            "{}",
            file.path
        );
    }
    Ok(())
}

/// Dies with places the server found in other words than the person reads by the time they are
/// shown, with a list of fixes that calls such a one "left out", or with a question asked again
/// for ever about a file no server here is told of.
#[test]
fn a_place_in_words_the_server_did_not_read_is_refused() -> Done {
    let folder = Folder::new("guard")?;
    std::fs::write(folder.root.join("src/two.rs"), "fn 二() {}\n")?;
    std::fs::write(folder.root.join("notes.md"), "# né\n")?;
    let at = json!({"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 4}});
    let edit = json!({"changes": {"$ROOT/src/two.rs": [{"range": at, "newText": "deux"}]}});
    let place = |path: &str| json!([{"uri": format!("$ROOT/{path}"), "range": at}]);
    let service = folder.service(json!({
        "textDocument/references": [{"result": place("src/two.rs")}],
        "textDocument/definition": [{"result": place("notes.md")}],
        "textDocument/rename": [{"result": edit}],
        "textDocument/codeAction": [{"result": [{"title": "Name it", "edit": edit}]}],
    }))?;
    let mut asked = Vec::new();
    for operation in [
        Operation::References,
        Operation::Rename,
        Operation::CodeActions,
        Operation::Definition,
    ] {
        let query = Query {
            drafts: true,
            text: Some("deux".to_owned()),
            ..folder.query(operation)
        };
        let answer = service.ask(&query).map_err(|why| why.to_string())?;
        assert!(typed(&service, &query, &answer).is_ok(), "{operation:?}");
        asked.push((query, answer));
    }
    unsaved(&folder, "src/two.rs", "// é\n")?;
    unsaved(&folder, "notes.md", "é\n")?;
    let refused = (asked.iter()).map(|(query, answer)| {
        let refused = typed(&service, query, answer).err();
        refused.map_or("shown", |why| why.state())
    });
    assert_eq!(
        refused.collect::<Vec<_>>(),
        ["stale", "stale", "stale", "unanswered"]
    );
    Ok(())
}

/// Dies with a rename that changes the wrong words of a file the agent wrote while it was asked,
/// or with one that is refused for ever because the agent has just written.
#[test]
fn a_file_written_during_a_question_is_asked_about_again() -> Done {
    const TWO: &str = "fn a() { twice(2) }\n";
    let folder = Folder::new("during")?;
    let two = folder.root.join("src/two.rs");
    std::fs::write(&two, TWO)?;
    let at = json!({"start": {"line": 0, "character": 9}, "end": {"line": 0, "character": 14}});
    let edit = json!({"changes": {"$ROOT/src/two.rs": [{"range": at, "newText": "double"}]}});
    let service = folder.service(json!({
        "textDocument/rename": [{"hold": true}, {"find": "twice"}],
        "textDocument/hover": [{"release": edit, "echo": true}],
    }))?;
    let query = Query {
        drafts: true,
        text: Some("double".to_owned()),
        ..folder.query(Operation::Rename)
    };
    let (asking, held) = (service.clone(), query.clone());
    let waiting = crate::threads::spawn(move || asking.ask(&held).map_err(|why| why.to_string()));
    until("the rename reaches the server", || {
        (folder.heard(".fake.methods")).contains(&json!("textDocument/rename"))
    })?;
    let before = std::fs::metadata(&two)?.modified()?;
    std::fs::write(&two, format!("fn b() {{ other(1) }}\n{TWO}"))?;
    std::fs::File::options()
        .write(true)
        .open(&two)?
        .set_modified(before)?;
    let hover = service.ask(&folder.query(Operation::Hover));
    hover.map_err(|why| why.to_string())?;
    let answer = waiting.join().map_err(|_| "the question panicked")??;
    let shown = typed(&service, &query, &answer);
    let shown = shown.map(|found| format!("{:?}", found.items.first().map(|item| &item.files)));
    assert_eq!(shown, Err(Refusal::Stale));

    let mut again = None;
    until("the rename asked again is shown", || {
        let answer = service.ask(&query).ok();
        again = answer.and_then(|answer| typed(&service, &query, &answer).ok());
        again.is_some()
    })?;
    let files = again.ok_or("no answer")?.items.remove(0).files;
    let hit = (files.first().and_then(|file| file.hits.first())).ok_or("no hit")?;
    assert_eq!((hit.line, &*hit.text), (2, "fn a() { twice(2) }"));
    Ok(())
}

/// Dies with a definition led to an old line of a file that a shell changed before the question,
/// which its server had not been told of yet, or with one refused for ever.
#[test]
fn a_place_in_a_file_the_server_was_not_told_of_is_asked_about_again() -> Done {
    let folder = Folder::new("untold")?;
    let two = folder.root.join("src/two.rs");
    std::fs::write(&two, "fn one() {}\n")?;
    let at = json!({"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 6}});
    let place = json!([{"uri": "$ROOT/src/two.rs", "range": at}]);
    let service = folder.service(json!({"textDocument/definition": [{"result": place}]}))?;
    let query = Query {
        drafts: true,
        ..folder.query(Operation::Definition)
    };
    let shown = || {
        let answer = service.ask(&query)?;
        typed(&service, &query, &answer).map(|found| found.items.len())
    };
    assert_eq!(shown(), Ok(1));
    std::fs::write(&two, "// é\nfn one() {}\n")?;
    assert_eq!(shown(), Err(Refusal::Stale));
    until("the server is told", || shown() == Ok(1))
}

/// Dies with the agent told of a parameter's places as those of the function it asked for.
#[test]
fn a_symbol_is_asked_about_where_its_own_name_stands() -> Done {
    let folder = Folder::new("anchor")?;
    for (name, line, col) in [
        ("parse", "fn parse(parser: Parser) {}", 4),
        ("run", "def run(run_id):", 5),
        ("größe", "fn größe(größer: u32) {}", 4),
        ("rate", "pub(crate) fn rate(örate: u32) {}", 15),
    ] {
        std::fs::write(folder.root.join("src/lib.rs"), format!("// ö\n{line}\n"))?;
        let _absent = std::fs::remove_file(folder.root.join(".fake.requests"));
        let start = json!({"line": 0, "character": 0});
        let place = json!([{"uri": "$ROOT/src/lib.rs", "range": {"start": start, "end": start}}]);
        let service = folder.service(json!({
            "textDocument/definition": [{"record": true, "result": place}],
        }))?;
        let context = yi_tools::ToolContext::new(folder.root.clone());
        let provider = yi_runtime::lsp_semantic::LspSemanticProvider::new(service);
        let names = [name.to_owned()];
        yi_tools::SemanticProvider::neighborhood(&provider, &names, 0, &folder.root, &context)?;
        let asked = folder.heard(".fake.requests");
        let place = asked
            .first()
            .and_then(|asked| asked.pointer("/params/position"));
        let expected = json!({"line": 1, "character": col - 1});
        assert_eq!(place, Some(&expected), "{line}");
    }
    Ok(())
}

/// Dies with a rename that cannot be put back byte for byte: in a file whose lines end `\r\n`, or in
/// one with no line end at all, given the server's own.
#[test]
fn a_rename_that_brings_line_ends_is_put_back_byte_for_byte() -> Done {
    let folder = Folder::new("ends")?;
    let files = [
        ("src/crlf.rs", "main()\r\né\r\n", "x\r\ny()\r\né\r\n"),
        ("src/none.rs", "main()", "x\ny()"),
    ];
    let range = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 4}});
    let mut changes = serde_json::Map::new();
    for (path, was, _) in files {
        std::fs::write(folder.root.join(path), was)?;
        let edit = json!([{"newText": "x\r\ny", "range": range}]);
        changes.insert(format!("$ROOT/{path}"), edit);
    }
    let service = folder.service(json!({
        "textDocument/rename": [{"result": {"changes": changes}}]
    }))?;
    let query = Query {
        drafts: true,
        text: Some("x".to_owned()),
        ..folder.query(Operation::Rename)
    };
    let answer = service.ask(&query).map_err(|why| why.to_string())?;
    let typed = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
    let found = typed.items.into_iter().next().ok_or("no rename")?.files;
    let edit = |range: yi_types::search::SearchRange| yi_types::edits::Edit {
        id: range.at.to_string(),
        at: range.at,
        cut: range.cut,
        put: range.put.unwrap_or_default(),
    };
    let set: Vec<_> = (found.into_iter())
        .map(|file| yi_types::edits::FileEdits {
            path: file.path,
            hash: Some(file.hash),
            edits: (file.hits.into_iter().flat_map(|hit| hit.ranges).map(edit)).collect(),
        })
        .collect();
    let apply = |set: &[_]| {
        let ask = yi_types::edits::EditsAsk::Apply { keep: None };
        yi_runtime::draft::edits::answer(&folder.home, &folder.root, set, &ask)
    };
    let undo = apply(&set)?.undo;
    for (path, _, now) in files {
        assert_eq!(std::fs::read_to_string(folder.root.join(path))?, now);
    }
    apply(&undo)?;
    for (path, was, _) in files {
        assert_eq!(std::fs::read_to_string(folder.root.join(path))?, was);
    }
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

/// Dies with a host that runs short stopping kernels, which lose names, while language servers
/// nobody asks anything wait on.
#[test]
fn a_short_host_ends_the_servers_that_rest_and_no_other() -> Done {
    let folder = Folder::new("short")?;
    let service = folder.service(json!({"textDocument/hover": [{"echo": true}]}))?;
    service
        .ask(&folder.query(Operation::Hover))
        .map_err(|why| why.to_string())?;
    let server: u32 = std::fs::read_to_string(folder.root.join(".fake.pid"))?
        .trim()
        .parse()?;
    let hour = Duration::from_secs(3600);
    assert!(
        !service.end_idle(hour) && alive(server),
        "one just asked went"
    );
    assert!(
        service.end_idle(Duration::ZERO),
        "the one that rests stayed"
    );
    until("the resting server ends", || !alive(server))?;
    Ok(())
}

/// Dies with a check left running that a server had started in a group of its own.
#[test]
fn a_server_ends_with_what_it_started_in_another_group() -> Done {
    let folder = Folder::new("apart")?;
    let script = json!({"helper": "apart", "textDocument/hover": [{"echo": true}]});
    let service = folder.service(script)?;
    let service = service.limited(Admission::local(1), Duration::from_millis(300), false);
    (service.ask(&folder.query(Operation::Hover))).map_err(|why| why.to_string())?;
    let read = |name: &str| std::fs::read_to_string(folder.root.join(name));
    let (server, helper) = (read(".fake.pid")?.parse()?, read(".fake.helper")?.parse()?);
    until("the server is ended", || !alive(server))?;
    until("its check ends with it", || !alive(helper))
}

/// Dies with the helper of a program that ended by itself left running for good, when words of no
/// protocol are what tells that it is over.
#[test]
fn a_program_that_ended_by_itself_leaves_no_helper() -> Done {
    let folder = Folder::new("usage")?;
    let service = folder.service(json!({"helper": "words", "initialize": [{"exit": 2}]}))?;
    let why = service.ask(&folder.query(Operation::Hover)).err();
    assert_eq!(why.map(|why| why.state()), Some("failed"));
    let helper = std::fs::read_to_string(folder.root.join(".fake.helper"))?;
    let helper = helper.parse()?;
    until("its helper ends with it", || !alive(helper))
}

/// Dies with a server taken for ready, with nothing it can do, by an answer to a question nobody
/// asked, or for broken by an `error` of null beside its result.
#[test]
fn only_the_answer_to_initialize_starts_a_server() -> Done {
    let up = json!({"capabilities": {"hoverProvider": true}});
    let framed = |message: serde_json::Value| {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    };
    let stray = framed(json!({"jsonrpc": "2.0", "id": 999, "result": {}}));
    let beside = framed(json!({"jsonrpc": "2.0", "id": 1, "result": up, "error": null}));
    for begins in [json!({"raw": stray, "result": up}), json!({"raw": beside})] {
        let folder = Folder::new("first")?;
        let service = folder.service(json!({"initialize": [begins],
            "textDocument/hover": [{"echo": true}]}))?;
        let answer = service.ask(&folder.query(Operation::Hover));
        let answer = answer.map_err(|why| why.to_string())?;
        assert!(
            answer.value.to_string().contains("character 25"),
            "{}",
            answer.value
        );
    }
    Ok(())
}

/// Dies with what a server said left on screen as if current: it died while nobody was asking.
#[test]
fn a_server_that_dies_between_questions_is_told_of() -> Done {
    let folder = Folder::new("quiet")?;
    let service = folder.service(json!({"textDocument/hover": [{"echo": true}],
        "textDocument/didSave": [{"exit": 3}]}))?;
    (service.ask(&folder.query(Operation::Hover))).map_err(|why| why.to_string())?;
    let (told, news) = std::sync::mpsc::channel();
    service.listen(move |moved| _ = told.send(moved.clone()));
    service.saved(&folder.root.join("src/lib.rs"));
    let moved = news.recv_timeout(Duration::from_secs(20))?;
    assert_eq!((moved.root, moved.path), (folder.root.clone(), None));
    let why = service.ask(&folder.query(Operation::Hover)).err();
    assert_eq!(why.map(|why| why.state()), Some("failed"));
    Ok(())
}

/// Dies with only the first of the agent's writes told, or with what an idle server said before it
/// ended kept on screen over files the agent changed since.
#[test]
fn every_write_of_the_agent_is_told_of_and_an_ended_server_is_asked_again() -> Done {
    let folder = Folder::new("writes")?;
    let script = json!({"textDocument/hover": [{"echo": true}],
        "workspace/didChangeWatchedFiles": [{"record": true}]});
    let service = folder.service(script.clone())?;
    service.wrote(&folder.root, &[]);
    assert!(service.process_id().is_none(), "a write starts no server");
    (service.ask(&folder.query(Operation::Hover))).map_err(|why| why.to_string())?;
    for name in ["one.rs", "two.rs"] {
        std::fs::write(folder.root.join("src").join(name), "fn é() {}\n")?;
        service.wrote(&folder.root, &[]);
        until("the server hears of it", || {
            format!("{:?}", folder.heard(".fake.requests")).contains(name)
        })?;
    }
    let service = folder.service(script)?;
    let service = service.limited(Admission::local(1), Duration::from_millis(300), false);
    let (told, news) = std::sync::mpsc::channel();
    service.listen(move |moved| _ = told.send(moved.clone()));
    (service.ask(&folder.query(Operation::Hover))).map_err(|why| why.to_string())?;
    let pid = service.process_id().ok_or("no server")?;
    until("it ends unused", || !alive(pid))?;
    while news.recv_timeout(Duration::from_millis(100)).is_ok() {}
    until("the apps are told", || {
        service.wrote(&folder.root, &[]);
        news.try_recv().is_ok()
    })
}

/// Dies with a file clean on screen for ever after another was written or deleted, one that git
/// ignores too, where the server does as clangd: it looks at its files again only at a save.
#[test]
fn a_server_that_looks_again_only_at_a_save_is_told_of_one() -> Done {
    let folder = Folder::new("saves")?;
    let publish = |list: Value| {
        json!({"record": true, "notify": [{"jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": {"uri": "$ROOT/src/lib.rs", "version": 1, "diagnostics": list}}]})
    };
    let wrong = |message: &str| {
        publish(json!([{"message": message, "range": {
            "start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 2}}}]))
    };
    let mut language = folder.language(json!({"textDocument/didOpen": [publish(json!([]))],
        "textDocument/didSave": [wrong("bröken"), wrong("gone"), wrong("built")]}))?;
    language.saves = true;
    let service = LspService::with_language_refs(vec![LanguageRef::Custom(Arc::new(language))]);
    let service = service.at_home(&folder.home);
    let query = folder.query(Operation::Diagnostics);
    let problems = || -> Result<Vec<String>, String> {
        let answer = service.ask(&query).map_err(|why| why.to_string())?;
        let typed = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
        Ok(typed.items.into_iter().map(|item| item.text).collect())
    };
    let other = folder.root.join("src/zöne.rs");
    std::fs::write(&other, "fn é() {}\n")?;
    assert_eq!(problems()?, Vec::<String>::new());
    std::fs::write(&other, "fn é(n: u8) {}\n")?;
    service.wrote(&folder.root, &[]);
    until("the file is looked at again", || {
        problems().is_ok_and(|said| said == ["bröken"])
    })?;
    std::fs::remove_file(&other)?;
    service.wrote(&folder.root, &[]);
    until("and once the other is gone", || {
        problems().is_ok_and(|said| said == ["gone"])
    })?;
    let saved = folder.heard(".fake.requests");
    let saved = saved
        .last()
        .map(|one| one["params"]["textDocument"]["uri"].clone());
    let saved = saved.unwrap_or_default().to_string();
    assert!(saved.contains("z%C3%B6ne.rs"), "{saved}");
    // What a build writes is on no list here, and no app is asked to look for it.
    std::fs::write(folder.root.join(".gitignore"), "gen/\n")?;
    std::fs::create_dir(folder.root.join("gen"))?;
    std::fs::write(folder.root.join("gen/öps.rs"), "fn")?;
    let moved = folder.heard(".fake.methods").into_iter();
    let moved = moved.filter(|one| one == "workspace/didChangeWatchedFiles");
    let moved = moved.count();
    let notices = Arc::new(std::sync::Mutex::new(Vec::new()));
    let heard = Arc::clone(&notices);
    service.listen(move |moved| {
        if let Ok(mut heard) = heard.lock() {
            heard.push(moved.path.clone());
        }
    });
    service.wrote(&folder.root, &[]);
    until("and once a build wrote one", || {
        problems().is_ok_and(|said| said == ["built"])
    })?;
    let now = folder.heard(".fake.methods").into_iter();
    let now = now.filter(|one| one == "workspace/didChangeWatchedFiles");
    assert_eq!(now.count(), moved, "no listed file moved");
    let notices = notices.lock().map_err(|why| why.to_string())?.clone();
    assert_eq!(
        notices,
        [Some("src/lib.rs".to_owned())],
        "of its new problems"
    );
    Ok(())
}

/// Dies with what the agent writes never heard in a folder with many other files, with a project
/// too large to watch whole called watched, or with a file no look reaches told as gone.
#[test]
fn a_project_past_the_limit_is_watched_in_part_and_says_so() -> Done {
    let folder = Folder::new("part")?;
    for n in 0..9 {
        std::fs::write(folder.root.join(format!("a{n}.txt")), "é")?;
    }
    let src = folder.root.join("src");
    std::fs::write(src.join("mé.rs"), "fn é() {}\n")?;
    let script = json!({"textDocument/hover": [{"echo": true}],
        "workspace/didChangeWatchedFiles": [{"record": true}],
        "textDocument/didOpen": [{"notify": [{"jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {"uri": "$ROOT/src/lib.rs", "diagnostics": []}}]}]});
    let service = folder.service(script)?.watching(2);
    let (hover, query) = (
        folder.query(Operation::Hover),
        folder.query(Operation::Diagnostics),
    );
    let says = || -> Result<[Option<String>; 3], String> {
        let (_, source) = service.for_model(&hover).map_err(|why| why.to_string())?;
        let answer = service.ask(&query).map_err(|why| why.to_string())?;
        let typed = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
        let row = service.listed(&folder.root).into_iter().next();
        Ok([typed.note, row.and_then(|row| row.docs), Some(source)])
    };
    let [note, row, source] = says()?;
    assert_eq!(note, None, "two of two");
    assert!(
        !format!("{row:?} {source:?}").contains("watched"),
        "{row:?} {source:?}"
    );
    let told = |name: &str| {
        let told = folder.heard(".fake.requests").into_iter();
        let told = told.flat_map(|one| one["params"]["changes"].as_array().cloned());
        let of = |one: &Value| one["uri"].as_str().is_some_and(|uri| uri.ends_with(name));
        let told: Vec<_> = told
            .flatten()
            .filter(of)
            .map(|one| one["type"].clone())
            .collect();
        told
    };
    std::fs::write(src.join("mé.rs"), "fn é(n: u8) {}\n")?;
    service.wrote(&folder.root, &[]);
    until("the write is heard past the other files", || {
        told("m%C3%A9.rs") == [json!(2)]
    })?;
    // It comes before the one that is no longer reached, and one more is past the limit.
    let (first, last) = (src.join("a.rs"), src.join("z.rs"));
    std::fs::write(&first, "fn a() {}\n")?;
    std::fs::write(&last, "fn z() {}\n")?;
    service.wrote(&folder.root, std::slice::from_ref(&last));
    until("the file a call names is heard of", || {
        told("z.rs") == [json!(1)]
    })?;
    assert_eq!(
        (told("a.rs"), told("m%C3%A9.rs")),
        (vec![json!(1)], vec![json!(2)])
    );
    std::fs::remove_file(&last)?;
    service.wrote(&folder.root, &[last]);
    until("and once it is gone", || {
        told("z.rs") == [json!(1), json!(3)]
    })?;
    std::fs::write(src.join("y.rs"), "fn y() {}\n")?;
    service.wrote(&folder.root, &[src.join("y.rs")]);
    until("a last look is over", || told("y.rs") == [json!(1)])?;
    let part = "Only 2 of the 4 files fake reads here are watched for changes (limits: 2 files, \
                200000 folder entries). Restart reads the rest.";
    let [note, row, source] = says()?;
    assert_eq!(note.as_deref(), Some(part));
    assert!(row.is_some_and(|row| row.ends_with(part)));
    assert!(source.is_some_and(|source| source.ends_with(&format!(" [… {part}]"))));
    Ok(())
}

#[test]
fn one_folder_past_the_limit_is_told_the_limit_while_every_server_works() -> Done {
    let (one, two) = (Folder::new("limit-one")?, Folder::new("limit-two")?);
    let service = one.service(json!({"textDocument/hover": [{"ignore": true}]}))?;
    let service = service.limited(Admission::local(1), Duration::from_secs(600), false);
    let busy = one.query(Operation::Hover);
    let (asked, asking) = (busy.clone(), service.clone());
    let waiting = crate::threads::spawn(move || asking.ask(&asked).err());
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

/// Incident: gopls 0.19 sends its whole reports with an empty `kind`, and one refused question
/// about problems then ended all help for the file.
#[test]
fn a_report_is_read_by_its_items_and_one_without_any_refuses_only_itself() -> Done {
    let folder = Folder::new("kinds")?;
    let problem = json!({"message": "é is unused", "range": {
        "start": {"line": 1, "character": 8}, "end": {"line": 1, "character": 12}}});
    let service = folder.service(json!({
        "initialize": [{"result": {"capabilities": {
            "textDocumentSync": 2, "hoverProvider": true, "diagnosticProvider": {}
        }}}],
        "textDocument/diagnostic": [
            {"result": {"kind": "", "items": [problem]}},
            {"result": {"kind": "partial"}},
        ],
        "textDocument/hover": [{"echo": true}],
    }))?;
    let query = folder.query(Operation::Diagnostics);
    let answer = service.ask(&query).map_err(|why| why.to_string())?;
    let read = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
    let read: Vec<&str> = read.items.iter().map(|item| &*item.text).collect();
    assert_eq!(read, ["é is unused"]);
    let refused = service.ask(&query).err().ok_or("it was read")?;
    assert_eq!(refused.state(), "unanswered");
    let hover = service.ask(&folder.query(Operation::Hover));
    assert_eq!(hover.err().map(|why| why.state()), None);
    Ok(())
}

/// Dies with a chosen row that goes blank because its server had nothing to add.
#[test]
fn an_item_keeps_what_it_had_where_its_server_adds_nothing() -> Done {
    let item = json!({"label": "print", "detail": "fn()", "kind": 3, "data": 1});
    let more = json!({"result": {"documentation": "Prints é.", "detail": null}});
    let mut asked = Vec::new();
    for (name, offers, answer) in [
        ("null", true, json!({"result": null})),
        ("some", true, more),
        (
            "never",
            false,
            json!({"error": {"code": 1, "message": "asked all the same"}}),
        ),
    ] {
        let folder = Folder::new(name)?;
        let service = folder.service(json!({
            "initialize": [{"result": {"capabilities": {
                "textDocumentSync": 2, "completionProvider": {"resolveProvider": offers}
            }}}],
            "textDocument/completion": [{"result": [item]}],
            "completionItem/resolve": [answer],
        }))?;
        let mut query = Query {
            line: 1,
            col: 1,
            ..folder.query(Operation::Completion)
        };
        let answer = service.ask(&query).map_err(|why| why.to_string())?;
        let read = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
        query.operation = Operation::Resolve;
        query.id = read.items.first().and_then(|item| item.id.clone());
        let answer = service.ask(&query).map_err(|why| why.to_string())?;
        let read = typed(&service, &query, &answer).map_err(|why| why.to_string())?;
        let read = read.items.first().ok_or("no item")?;
        asked.push((read.text.clone(), read.detail.clone(), read.docs.clone()));
    }
    let print = |docs: Option<&str>| {
        (
            "print".to_owned(),
            Some("fn()".to_owned()),
            docs.map(str::to_owned),
        )
    };
    assert_eq!(asked, [print(None), print(Some("Prints é.")), print(None)]);
    Ok(())
}

/// Dies with a word renamed that is not the one the person named, whatever an app made of the
/// places after its text moved.
#[test]
fn a_rename_of_another_word_than_the_one_named_is_refused() -> Done {
    let folder = Folder::new("named")?;
    let service = folder.service(json!({"textDocument/rename": [{"result": null}]}))?;
    let asks = |named: Option<&str>| {
        service.ask(&Query {
            line: 1,
            col: 4,
            text: Some("neu".to_owned()),
            named: named.map(str::to_owned),
            ..folder.query(Operation::Rename)
        })
    };
    let moved = yi_types::lang::MOVED;
    let why = asks(Some("né")).err().ok_or("renamed")?;
    assert_eq!((why.state(), &*why.to_string()), ("unanswered", moved));
    let sent = || folder.heard(".fake.methods");
    assert!(!sent().contains(&json!("textDocument/rename")));
    asks(Some("main")).map_err(|why| why.to_string())?;
    // An app from before the name was sent.
    asks(None).map_err(|why| why.to_string())?;
    assert!(sent().contains(&json!("textDocument/rename")));
    Ok(())
}
