//! `_yi/lsp` through the built binary and a scripted language server: two apps on one folder's
//! file over the server's socket, one of them typing.
use std::error::Error;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_types::draft::hash;
use yi_types::lang::{Ask, Help};

use crate::acp_protocol::git_in;
use crate::daemon::{spawn_daemon, spawn_daemon_from};
use crate::scratch::Scratch;
use crate::serve_daemon::DaemonClient;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../lsp/tests/fixtures/fake/server.py"
);
const FILE: &str = "src/lib.rs";
const TEXT: &str = "fn main() {\n    let 日本 = \"🦀\"; val\n}\n";

struct App {
    client: DaemonClient,
    session: String,
}

impl App {
    fn join(socket: &Path, root: &Path) -> Result<Self, Box<dyn Error>> {
        let mut client = DaemonClient::connect(socket)?;
        let hello = json!({"protocolVersion": 1, "clientCapabilities": {}});
        client.request("hello", "initialize", hello)?;
        let new = json!({"cwd": root, "mcpServers": []});
        Self::opens(client, new)
    }

    fn opens(mut client: DaemonClient, new: Value) -> Result<Self, Box<dyn Error>> {
        let new = client.request("new", "session/new", new)?;
        let session = new["result"]["sessionId"].as_str().ok_or("no session")?;
        Ok(Self {
            client,
            session: session.to_owned(),
        })
    }

    fn with(&self, ask: Value) -> Result<Value, Box<dyn Error>> {
        let mut params = json!({"sessionId": self.session, "path": FILE});
        let ask = ask.as_object().cloned().unwrap_or_default();
        params.as_object_mut().ok_or("params")?.extend(ask);
        Ok(params)
    }

    /// Asks until the server is up: it starts with the first question.
    fn lang(&mut self, ask: Value) -> Result<Value, Box<dyn Error>> {
        let params = self.with(ask)?;
        loop {
            let said = self.client.request("lang", "_yi/lsp", params.clone())?;
            if said["result"]["state"] != "starting" {
                return Ok(said["result"].clone());
            }
        }
    }
}

pub(crate) fn folder(
    dir: &Scratch,
    script: Value,
    trust: &str,
) -> Result<std::path::PathBuf, Box<dyn Error>> {
    dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::write(root.join(FILE), TEXT)?;
    let at = dir.join("script.json");
    std::fs::write(&at, script.to_string())?;
    let mut config = json!({"lsp": {"servers": [{
        "name": "fake", "language": "Rust", "id": "rust", "extensions": ["rs"],
        "program": "python3", "args": [FAKE, at],
    }]}});
    if !trust.is_empty() {
        config["lsp"]["trust"] = json!(trust);
    }
    std::fs::create_dir_all(dir.join("home/.yi"))?;
    std::fs::write(dir.join("home/.yi/config.json"), config.to_string())?;
    Ok(root)
}

/// Dies with a server's answer or error that moves the cursor or sets the title of the terminal
/// it is printed in.
#[test]
fn yi_lsp_prints_no_control_character_of_a_server() -> TestResult {
    let evil = "\u{1b}]0;owned\u{7}日本\u{9b}2J\r\nnext\tone";
    for (step, args) in [
        (json!({"result": evil}), &["src/lib.rs:1:4"][..]),
        (json!({"result": evil}), &["src/lib.rs:1:4", "--json"]),
        (
            json!({"error": {"code": -1, "message": evil}}),
            &["src/lib.rs:1:4"],
        ),
    ] {
        let dir = Scratch::new("yi-lsp-words")?;
        let script = json!({
            "initialize": [{"result": {"capabilities": {"hoverProvider": true}}}],
            "textDocument/hover": [step],
        });
        let root = folder(&dir, script, "convenient")?;
        let config = dir.join("home/.yi/config.json");
        let mut settings: Value = serde_json::from_slice(&std::fs::read(&config)?)?;
        settings["lsp"]["provider"] = json!("lsp");
        std::fs::write(&config, settings.to_string())?;
        let mut asks = yi_command(&dir.join("home"));
        asks.args(["lsp", "hover"]).args(args).current_dir(&root);
        let said = asks.output()?;
        let said = String::from_utf8([said.stdout, said.stderr].concat())?;
        assert!(said.contains("日本2J"), "{said:?}");
        let drives = |c: char| c.is_control() && c != '\n' && c != '\t';
        assert!(!said.contains(drives), "{said:?}");
    }
    Ok(())
}

/// Dies with an answer about the text on disk while an app shows a draft, a column counted in the
/// protocol's units, a question that holds up the other app's, or a cancel that waits its turn.
#[test]
fn two_apps_ask_about_one_draft_and_a_cancel_overtakes_its_question() -> TestResult {
    let dir = Scratch::new("yi-lsp-wire")?;
    let root = folder(
        &dir,
        json!({
            "initialize": [{"result": {"capabilities": {
                "textDocumentSync": 1, "hoverProvider": true,
                "completionProvider": {"triggerCharacters": ["."]},
            }}}],
            "textDocument/hover": [{"ignore": true}],
            "textDocument/completion": [{"record": true, "result": [
                {"label": "valet", "kind": 6, "detail": "i32", "textEdit": {
                    "newText": "valet",
                    "range": {"start": {"line": 1, "character": 19}, "end": {"line": 1, "character": 23}},
                }},
            ]}],
        }),
        "convenient",
    )?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let (mut mac, mut phone) = (App::join(&socket, &root)?, App::join(&socket, &root)?);
    let typed = TEXT.replace("val\n", "vale\n");
    let held = hash(typed.as_bytes());
    let place = TEXT.find("val\n").ok_or("the word")?;
    let edit = mac.with(json!({
        "do": "edit", "at": place, "cut": 3, "put": "vale",
        "over": hash(TEXT.as_bytes()), "hash": held,
    }))?;
    mac.client.request("edit", "_yi/draft", edit)?;
    let asked = json!({"operation": "completion", "line": 2, "col": 23, "over": held});
    for app in [&mut mac, &mut phone] {
        let said = app.lang(asked.clone())?;
        assert_eq!(
            (&said["state"], &said["hash"]),
            (&json!("ready"), &json!(held)),
            "{said}"
        );
        let item = &said["items"][0];
        assert_eq!(
            (&item["text"], &item["detail"]),
            (&json!("valet"), &json!("i32"))
        );
        let put = &item["edits"][0]["at"];
        // The crab is two of the protocol's units and one character.
        assert_eq!(
            (&put["line"], &put["col"], &put["endCol"]),
            (&json!(2), &json!(19), &json!(23)),
            "{said}"
        );
    }
    let sent = std::fs::read_to_string(root.join(".fake.requests"))?;
    let sent: Value = serde_json::from_str(sent.lines().next().ok_or("no request")?)?;
    assert_eq!(
        sent["params"]["position"],
        json!({"line": 1, "character": 23})
    );

    // The other app's text never arrives here: an answer for it would be misplaced.
    let other = phone
        .lang(json!({"operation": "completion", "line": 2, "col": 23, "over": hash(b"else")}))?;
    assert_eq!(other["state"], "stale", "{other}");

    // The hover is never answered; a completion is, and the cancel ends the hover at once.
    let hover = mac.with(json!({"operation": "hover", "line": 2, "col": 9, "ticket": "h"}))?;
    mac.client.send("hover", "_yi/lsp", hover)?;
    assert_eq!(mac.lang(asked)?["state"], "ready");
    let cancel = mac.with(json!({"operation": "", "ticket": "h"}))?;
    mac.client.send("cancel", "_yi/lsp_cancel", cancel)?;
    let frames = mac.client.read_until(|frame| frame["id"] == "hover")?;
    let ended = frames.last().ok_or("no answer")?;
    assert_eq!(ended["result"]["state"], "cancelled", "{ended}");
    Ok(())
}

/// Dies with the question about a folder asked again in every app, or with a yes that does not
/// outlast the server, or one given before anybody was asked.
#[test]
fn one_app_answers_for_a_folder_and_every_app_on_it_has_the_answer() -> TestResult {
    let dir = Scratch::new("yi-lsp-trust")?;
    dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let trust = |app: &mut App, ask: Value| {
        let params = app.with(ask)?;
        let said = app.client.request("trust", "_yi/lsp", params)?;
        Ok::<_, Box<dyn Error>>(said["result"]["trust"].clone())
    };
    {
        let (daemon, socket) = spawn_daemon(&dir)?;
        let _daemon = crate::reaped::Reaped(daemon);
        let (mut mac, mut phone) = (App::join(&socket, &root)?, App::join(&socket, &root)?);
        let seen = trust(&mut mac, json!({"operation": "servers"}))?;
        assert_eq!(seen, "unasked");
        let given = trust(&mut mac, json!({"operation": "trust", "trusted": true}))?;
        assert_eq!(given, "trusted");
        assert_eq!(
            trust(&mut phone, json!({"operation": "servers"}))?,
            "trusted"
        );
    }
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut later = App::join(&socket, &root)?;
    assert_eq!(
        trust(&mut later, json!({"operation": "servers"}))?,
        "trusted"
    );
    Ok(())
}

/// Dies with a session that was closed while its question was on the way kept in the list of who
/// is told of news: the list only grew, and a client heard about a session it had closed.
#[test]
fn a_closed_session_hears_no_news_of_its_folders_servers() -> TestResult {
    let dir = Scratch::new("yi-lsp-closed")?;
    let news = json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
        "params": {"uri": "$ROOT/src/lib.rs", "diagnostics": []}});
    let script = json!({
        "initialize": [{"result": {"capabilities": {"hoverProvider": true}}}],
        "textDocument/hover": [{"echo": true, "notify": [news]}],
    });
    let root = folder(&dir, script, "convenient")?;
    let mut command = crate::yi_bin::yi_command(&dir.join("home"));
    command.env(yi_types::HOST_SAMPLE_VAR, crate::yi_bin::ROOMY_HOST);
    let model = ["--model", "faux/faux-1"];
    let mut client = crate::acp_protocol::AcpClient::spawn_in(command, &root, &model)?;
    client.request("hello", "initialize", json!({"protocolVersion": 2}))?;
    let mut ids = Vec::new();
    for id in ["shut", "kept"] {
        let new = client.request(id, "session/new", json!({"cwd": root}))?;
        let new = new.last().ok_or("no answer")?;
        ids.push(
            new["result"]["sessionId"]
                .as_str()
                .ok_or("no session")?
                .to_owned(),
        );
    }
    let hover = json!({"path": FILE, "operation": "hover", "line": 2, "col": 9});
    let mut asked = hover.clone();
    asked["sessionId"] = json!(ids[0]);
    client.send(&json!({"jsonrpc": "2.0", "id": "late", "method": "_yi/lsp", "params": asked}))?;
    client.request("close", "session/close", json!({"sessionId": ids[0]}))?;

    let mut heard = Vec::new();
    while heard
        .last()
        .is_none_or(|said: &Value| said["result"]["state"] != "ready")
    {
        heard.extend(client.request("lang", "_yi/lsp", {
            let mut asked = hover.clone();
            asked["sessionId"] = json!(ids[1]);
            asked
        })?);
    }
    let kept = json!(ids[1]);
    let news = |frame: &Value| {
        let update = &frame["params"]["update"]["sessionUpdate"];
        update == "_yi/lsp_changed"
    };
    if !heard.iter().any(news) {
        heard.extend(client.read_until(news)?);
    }
    heard.extend(client.request("last", "session/list", json!({}))?);
    let to: Vec<_> = heard.iter().filter(|frame| news(frame)).collect();
    let strays = to
        .iter()
        .filter(|frame| frame["params"]["sessionId"] != kept);
    assert_eq!(strays.count(), 0, "{to:?}");
    client.finish()
}

/// Dies with a person asked to trust a folder and not told that this machine has no box for its
/// server, or with an app told of a project without a commit in a terminal's words.
#[test]
fn an_app_hears_what_is_missing_in_words_a_person_can_act_on() -> TestResult {
    let dir = Scratch::new("yi-lsp-missing")?;
    let home = dir.home()?;
    let root = folder(&dir, json!({"initialize": [{"exit": 3}]}), "")?;
    // macOS allows no box inside a box, so there Yi starts with none, as on a machine without.
    let command = match cfg!(target_os = "macos") {
        false => crate::yi_bin::yi_command(&home),
        true => {
            let outer = Path::new("/usr/bin/sandbox-exec");
            let mut command = crate::yi_bin::yi_command_at(outer, &home);
            command.args([
                "-p",
                r#"(version 1)(allow default)(deny file-write* (subpath "/usr"))"#,
            ]);
            command.arg(crate::yi_bin::yi_command(&home).get_program());
            command
        }
    };
    let model = ["--model", "faux/faux-1"];
    let mut client = crate::acp_protocol::AcpClient::spawn_in(command, &root, &model)?;
    client.request("hello", "initialize", json!({"protocolVersion": 2}))?;
    let new = client.request("here", "session/new", json!({"cwd": root}))?;
    let here = new.last().ok_or("no answer")?["result"]["sessionId"].clone();
    let here = here.as_str().ok_or("no session")?;
    let hover = json!({"path": FILE, "operation": "hover", "line": 2, "col": 9});
    let servers = json!({"path": "", "operation": "servers"});
    for (id, ask) in [("servers", servers), ("hover", hover.clone())] {
        let said = client.ask_session(id, "_yi/lsp", here, ask)?;
        assert_eq!(said["result"]["trust"], "unasked", "{said}");
        assert!(said["result"]["lacks"].is_string(), "{said}");
    }
    crate::acp_protocol::git_in(&root, &["init", "-q"])?;
    let new = client.request("bare", "session/new", json!({"cwd": root}))?;
    let bare = new.last().ok_or("no answer")?["result"]["sessionId"].clone();
    let bare = bare.as_str().ok_or("no session")?;
    let said = client.ask_session("bare-ask", "_yi/lsp", bare, hover)?;
    assert_eq!(
        said["error"]["message"],
        "This project needs a first commit before its chats get their own copy: commit once, then start a new chat [refusal:lane]"
    );
    Ok(())
}

/// Asks as an app does, and has the answer read by the part the apps share.
fn helped(app: &mut App, help: &mut Help, ask: Ask, at: usize) -> TestResult {
    let mut ask = Some(ask);
    for now in (0..100).map(|n| n * 60_000) {
        if let Some(ask) = ask.take_if(|_| help.ready()) {
            help.ask(ask, at, now);
        }
        for (method, params) in help.next(&app.session, now) {
            let ticket = params.ticket.clone().unwrap_or_default();
            let params = serde_json::to_value(params)?;
            let said = app.client.request("help", method, params)?;
            help.answered(
                &ticket,
                serde_json::from_value(said["result"].clone())?,
                now,
            );
        }
        if help.finding().is_some() || help.offer().is_some() {
            return Ok(());
        }
    }
    Err(format!("no answer: {:?}", help.note()).into())
}

/// Dies with a Windows file whose line ends a completion, a fix, a rename or a format changed, or
/// with a rename lost or misplaced because the file was saved while its answer was on the way.
#[test]
fn a_windows_file_keeps_its_line_ends_through_every_change() -> TestResult {
    let dir = Scratch::new("yi-lsp-crlf")?;
    let edit = |line: u32, from: u32, to: u32, put: &str| {
        json!({"newText": put, "range": {"start": {"line": line, "character": from},
            "end": {"line": line, "character": to}}})
    };
    let here = |edit: Value| json!({"changes": {format!("$ROOT/{FILE}"): [edit]}});
    let clean = json!([{"notify": [{
        "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
        "params": {"uri": format!("$ROOT/{FILE}"), "diagnostics": []},
    }]}]);
    let root = folder(
        &dir,
        json!({
            "initialize": [{"result": {"capabilities": {
                "textDocumentSync": 1, "completionProvider": {}, "codeActionProvider": true,
                "renameProvider": true, "documentFormattingProvider": true,
            }}}],
            "textDocument/didOpen": clean,
            "textDocument/didChange": clean,
            "textDocument/completion": [{"result": [{"label": "one", "insertText": "one(\r\n)"}]}],
            "textDocument/codeAction": [{"result": [
                {"title": "Say it", "edit": here(edit(0, 0, 0, "// é\r\n"))},
            ]}],
            "textDocument/rename": [{"hold": true}],
            "textDocument/didSave": [{"release": here(edit(1, 3, 7, "总"))}],
            "textDocument/formatting": [{"result": [edit(3, 0, 1, "    );\r\n    é();")]}],
        }),
        "convenient",
    )?;
    std::fs::write(root.join(FILE), "fn main() {\r\n    on\r\n}\r\n")?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut app = App::join(&socket, &root)?;
    let read = app.with(json!({"do": "open"}))?;
    let read = app.client.request("open", "_yi/draft", read)?;
    let mut text = read["result"]["text"].as_str().ok_or("no text")?.to_owned();
    assert_eq!(text, "fn main() {\n    on\n}\n");
    let mut help = Help::new(FILE, "app");
    let keep = |app: &mut App, text: &mut String, made: String| -> TestResult {
        let edit = app.with(
            json!({"do": "edit", "at": 0, "cut": text.len(), "put": made,
            "over": hash(text.as_bytes()), "hash": hash(made.as_bytes())}),
        )?;
        let kept = app.client.request("edit", "_yi/draft", edit)?;
        assert_eq!(kept["result"]["hash"], hash(made.as_bytes()), "{kept}");
        *text = made;
        Ok(())
    };
    let save = |app: &mut App, text: &str| -> TestResult {
        let save = app.with(json!({"do": "save", "hash": hash(text.as_bytes())}))?;
        let saved = app.client.request("save", "_yi/draft", save)?;
        assert_eq!(saved["result"]["dirty"], Value::Null, "{saved}");
        Ok(())
    };

    let at = text.find("on\n").ok_or("the word")? + 2;
    help.look(&text, 0);
    help.typed(&text, at, 0);
    helped(&mut app, &mut help, Ask::Complete(None), at)?;
    help.choose(false, 0);
    let made = help.accept(0).ok_or("not taken")?.0;
    keep(&mut app, &mut text, made)?;

    helped(&mut app, &mut help, Ask::Fixes, 0)?;
    let fix = help.found().ok_or("no fix")?.items.remove(0);
    let made = help.fix(&fix, 0).ok_or("not made")?.0;
    keep(&mut app, &mut text, made)?;

    // The save lands while the rename's answer is on the way.
    help.look(&text, 0);
    let at = text.find("main").ok_or("the name")?;
    help.renames(at).ok_or("no name")?;
    help.ask(Ask::Rename("总".to_owned()), at, 0);
    let sent = help.next(&app.session, 0);
    let mut rename = sent
        .into_iter()
        .filter(|(_, one)| one.operation == "rename");
    let (method, asked) = rename.next().ok_or("not asked")?;
    app.client
        .send("rename", method, serde_json::to_value(&asked)?)?;
    let asked_it = || {
        let methods = std::fs::read_to_string(root.join(".fake.methods"));
        methods.is_ok_and(|all| all.contains("rename"))
    };
    assert!((0..1000).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(10));
        asked_it()
    }));
    save(&mut app, &text)?;
    let frames = app.client.read_until(|frame| frame["id"] == "rename")?;
    let said = frames.last().ok_or("no answer")?["result"].clone();
    let ticket = asked.ticket.unwrap_or_default();
    help.answered(&ticket, serde_json::from_value(said.clone())?, 0);
    let edits = help.own_edits().ok_or_else(|| said.to_string())?;
    let made = help.with(&edits, 0).ok_or("not made")?.0;
    keep(&mut app, &mut text, made)?;

    help.look(&text, 0);
    helped(&mut app, &mut help, Ask::Format(None), 0)?;
    let edits = help.own_edits().ok_or("no edits")?;
    let made = help.with(&edits, 0).ok_or("not made")?.0;
    keep(&mut app, &mut text, made)?;
    save(&mut app, &text)?;
    assert_eq!(
        std::fs::read_to_string(root.join(FILE))?,
        "// é\r\nfn 总() {\r\n    one(\r\n    );\r\n    é();\r\n}\r\n"
    );
    Ok(())
}

/// Waits until the server that works in `root` was told that `name` changed, `times` times.
fn told_of(root: &Path, name: &str, times: usize) -> TestResult {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let told = std::fs::read_to_string(root.join(".fake.requests")).unwrap_or_default();
        if told.matches(name).count() >= times {
            return Ok(());
        }
        if Instant::now() > until {
            return Err(format!("{name} was not told {times} times: {told}").into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Dies with a server that works from files another part of Yi wrote since. No question is asked
/// after any of the writes, since a question would have the server told on its way.
#[test]
fn a_server_hears_of_every_change_yi_makes_to_its_folder() -> TestResult {
    let dir = Scratch::new("yi-lsp-hears")?;
    let script = json!({
        "initialize": [{"result": {"capabilities": {"hoverProvider": true}}}],
        "textDocument/hover": [{"echo": true}],
        "workspace/didChangeWatchedFiles": [{"record": true}],
    });
    let root = folder(&dir, script, "convenient")?;
    let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    let commit = |at: &Path| -> TestResult {
        git_in(at, &["add", "."])?;
        // Git stamps to the second: a commit of the undo's own second would be listed after it.
        let made = yi_tools::keyless_command("git")
            .args(who)
            .args(["commit", "-qm", "Work"])
            .env("GIT_COMMITTER_DATE", "@1000000000 +0000")
            .current_dir(at)
            .status()?;
        assert!(made.success());
        Ok(())
    };
    std::fs::write(root.join(".gitignore"), ".fake.*\n")?;
    std::fs::write(root.join("src/née.rs"), "fn née() {}\n")?;
    git_in(&root, &["init", "-q", "-b", "main"])?;
    git_in(&root, &["config", "user.name", "t"])?;
    git_in(&root, &["config", "user.email", "t@example.invalid"])?;
    commit(&root)?;
    // A git that says, once `broken` is there, that it failed at a piece it did put back.
    let (bin, broken, path) = (dir.join("bin"), dir.join("broken"), std::env::var("PATH")?);
    std::fs::create_dir_all(&bin)?;
    let git = format!(
        "#!/bin/sh\nPATH='{path}' git \"$@\"\ncode=$?\ncase \"$*\" in *'apply -R'*)\n  \
         [ ! -e '{}' ] || {{ echo broken >&2; exit 1; }};;\nesac\nexit $code\n",
        broken.display()
    );
    std::fs::write(bin.join("git"), git)?;
    let runs = |at: &Path| {
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(at, mode)
    };
    runs(&bin.join("git"))?;
    let home = dir.join("home");
    let mut command = crate::yi_bin::yi_command(&home);
    command.env("PATH", format!("{}:{path}", bin.display()));
    let model = ["--model", "faux/faux-1"];
    let (daemon, socket) = spawn_daemon_from(command, &dir, &home, &model)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut mac = App::join(&socket, &root)?;
    let hover = json!({"operation": "hover", "line": 2, "col": 9});
    assert_eq!(mac.lang(hover.clone())?["state"], "ready");
    let lane = crate::settle_wire::lane(&root)?;

    let named = json!({"do": "apply", "what": "rename", "files": [{
        "path": "src/née.rs", "hash": hash("fn née() {}\n".as_bytes()),
        "edits": [{"id": "1", "at": 3, "cut": 4, "put": "new"}],
    }]});
    let made = mac.with(named)?;
    let made = mac.client.request("made", "_yi/edits", made)?;
    assert_eq!(made["result"]["files"][0]["state"], "made", "{made}");
    assert_eq!(
        std::fs::read_to_string(lane.join("src/née.rs"))?,
        "fn new() {}\n"
    );
    told_of(&lane, "n%C3%A9e.rs", 1)?;
    let back = mac.with(json!({"do": "apply", "what": "undo", "files": made["result"]["undo"]}))?;
    mac.client.request("back", "_yi/edits", back)?;
    assert_eq!(
        std::fs::read_to_string(lane.join("src/née.rs"))?,
        "fn née() {}\n"
    );
    told_of(&lane, "n%C3%A9e.rs", 2)?;
    let mut past = mac.with(json!({"do": "list"}))?;
    past["path"] = json!("src/née.rs");
    let past = mac.client.request("past", "_yi/history", past)?;
    let rows = past["result"]["rows"].as_array().ok_or("no rows")?;
    let titles: Vec<_> = rows
        .iter()
        .take(2)
        .map(|row| row["title"].clone())
        .collect();
    let says = [
        json!("Put back in an editor"),
        json!("Renamed in an editor"),
    ];
    assert_eq!(titles, says, "{past}");

    std::fs::write(root.join("src/theirs.rs"), "fn theirs() {}\n")?;
    commit(&root)?;
    // A forge runner's git is too old to bring main in.
    if crate::settle_wire::too_old(&root)?.is_none() {
        let bring = mac.with(json!({"do": "start"}))?;
        mac.client.request("bring", "_yi/bring", bring)?;
        let bring = mac.with(json!({"do": "finish"}))?;
        let bring = mac.client.request("finish", "_yi/bring", bring)?;
        assert!(lane.join("src/theirs.rs").exists(), "{bring}");
        told_of(&lane, "src/theirs.rs", 1)?;
    }

    // A session that works in the project folder itself, which has a server of its own.
    let mut client = DaemonClient::connect(&socket)?;
    let hello = json!({"protocolVersion": 1, "clientCapabilities": {}});
    client.request("hello", "initialize", hello)?;
    let here = json!({"yi": {"launch": {"here": true}}});
    let mut there = App::opens(
        client,
        json!({"cwd": root, "mcpServers": [], "_meta": here}),
    )?;
    assert_eq!(there.lang(hover)?["state"], "ready");
    std::fs::write(lane.join("src/ours.rs"), "fn ours() {}\n")?;
    commit(&lane)?;
    let merge = mac.with(json!({"dry": false}))?;
    let merge = mac.client.request("merge", "_yi/merge", merge)?;
    assert!(root.join("src/ours.rs").exists(), "{merge}");
    told_of(&root, "src/ours.rs", 1)?;

    // A person's commit, whose hook writes a file of its own, and a piece put back after it.
    let hook = root.join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\necho 'fn hooked() {}' > src/hooked.rs\n")?;
    runs(&hook)?;
    let piece = |mac: &mut App, text: &str| -> Result<Value, Box<dyn Error>> {
        std::fs::write(lane.join("src/ours.rs"), text)?;
        let look = mac.with(json!({}))?;
        let looked = mac.client.request(text, "_yi/changes", look)?;
        let files = looked["result"]["files"].as_array().ok_or("no files")?;
        let ours = files.iter().find(|file| file["path"] == "src/ours.rs");
        Ok(ours.ok_or("not changed")?.clone())
    };
    let whole = piece(&mut mac, "fn ours() {}\nfn 二() {}\n")?;
    let whole = json!({"path": "src/ours.rs", "id": whole["id"]});
    let asked = mac.with(json!({"message": "Add 二", "pieces": [whole]}))?;
    let done = mac.client.request("commit", "_yi/commit", asked)?;
    assert!(done["result"]["sha"].is_string(), "{done}");
    told_of(&lane, "src/hooked.rs", 1)?;
    for (told, fails) in [(2, false), (3, true)] {
        if fails {
            std::fs::write(&broken, "")?;
        }
        let second = piece(&mut mac, "fn ours() {}\n")?;
        let second = json!({"path": "src/ours.rs", "id": second["hunks"][0]});
        let asked = mac.with(second)?;
        let back = mac.client.request("piece", "_yi/revert_hunk", asked)?;
        assert_eq!(back.get("error").is_some(), fails, "{back}");
        let kept = std::fs::read_to_string(lane.join("src/ours.rs"))?;
        assert_eq!(kept, "fn ours() {}\nfn 二() {}\n", "{back}");
        told_of(&lane, "src/ours.rs", told)?;
    }
    Ok(())
}

/// Dies with `yi lsp install typescript` typed in the home folder blind to the npm that nvm keeps
/// there, with one a project brings run by it, or with such a program listed as installed.
#[test]
fn the_command_line_takes_npm_from_the_home_folder_and_none_of_a_project() -> TestResult {
    let dir = Scratch::new("yi-lsp-npm")?;
    let home = dir.home()?;
    let config = json!({"lsp": {"servers": [{"name": "test", "language": "Test", "id": "test",
        "extensions": ["test"], "program": "yi-test-server"}]}});
    std::fs::create_dir_all(home.join(".yi"))?;
    std::fs::write(home.join(".yi/config.json"), config.to_string())?;
    let project = home.join("wörk/app");
    let nvm = home.join(".nvm/versions/node/v22/bin");
    let own = project.join("node_modules/.bin");
    git_in(&dir, &["init", "-q", project.to_str().ok_or("a path")?])?;
    for bin in [&nvm, &own] {
        std::fs::create_dir_all(bin)?;
        for name in ["npm", "yi-test-server"] {
            let at = bin.join(name);
            std::fs::write(&at, "#!/bin/sh\necho \"ran $0\" >&2\nexit 9\n")?;
            let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
            std::fs::set_permissions(&at, mode)?;
        }
    }
    let run = |bins: &[&Path], at: &Path, args: &[&str]| -> Result<String, Box<dyn Error>> {
        let mut command = crate::yi_bin::yi_command(&home);
        let system = [Path::new("/bin")];
        command.env("PATH", std::env::join_paths(bins.iter().chain(&system))?);
        let out = command.current_dir(at).arg("lsp").args(args).output()?;
        let said = [out.stdout, out.stderr].concat();
        Ok(String::from_utf8_lossy(&said).into_owned())
    };
    let ran = format!("ran {}", nvm.join("npm").display());
    for (bins, at) in [(vec![&*nvm], &home), (vec![&*own, &*nvm], &project)] {
        let said = run(&bins, at, &["install", "typescript"])?;
        assert!(said.contains(&ran), "{}: {said}", at.display());
        let said = run(&bins, at, &["servers"])?;
        assert!(said.contains("test · Test · installed"), "{said}");
    }
    let said = run(&[&own], &project, &["servers"])?;
    assert!(said.contains("test · Test · a project's own"), "{said}");
    Ok(())
}

/// Dies with the key of a provider the person named themselves in a trusted folder's server, which
/// runs the folder's own build scripts.
#[test]
fn a_providers_own_key_variable_does_not_reach_a_server() -> TestResult {
    let dir = Scratch::new("yi-lsp-keys")?;
    let root = folder(&dir, json!({}), "convenient")?;
    let at = dir.join("home/.yi/config.json");
    let mut config: Value = serde_json::from_str(&std::fs::read_to_string(&at)?)?;
    config["providers"] = json!({"mine": {"baseUrl": "http://127.0.0.1:9/v1",
        "api": "openai-completions", "apiKeyEnv": "MY_OWN_SECRET",
        "models": [{"id": "small"}]}});
    let args = config["lsp"]["servers"][0]["args"]
        .as_array()
        .ok_or("no args")?
        .clone();
    let run = "env > \"$0\"; exec python3 \"$@\"";
    let seen = dir.join("seen.env");
    let mut all = vec![json!("-c"), json!(run), json!(seen)];
    all.extend(args);
    config["lsp"]["servers"][0]["program"] = json!("sh");
    config["lsp"]["servers"][0]["args"] = json!(all);
    std::fs::write(&at, config.to_string())?;
    let mut command = crate::yi_bin::yi_command(&dir.join("home"));
    command.env(yi_types::HOST_SAMPLE_VAR, crate::yi_bin::ROOMY_HOST);
    command
        .env("MY_OWN_SECRET", "né-secret")
        .env("NOT_A_KEY", "né-plain");
    let model = ["--model", "faux/faux-1"];
    let mut client = crate::acp_protocol::AcpClient::spawn_in(command, &root, &model)?;
    client.request("hello", "initialize", json!({"protocolVersion": 2}))?;
    let new = client.request("new", "session/new", json!({"cwd": root}))?;
    let session = new.last().ok_or("no answer")?["result"]["sessionId"].clone();
    let ask = json!({"sessionId": session, "path": FILE, "operation": "diagnostics"});
    client.request("lang", "_yi/lsp", ask)?;
    let until = Instant::now() + Duration::from_secs(20);
    let has = |text: &str| {
        std::fs::read_to_string(&seen)
            .unwrap_or_default()
            .contains(text)
    };
    while !has("né-plain") && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(has("né-plain"), "the server's environment was read");
    assert!(!has("né-secret"));
    client.finish()
}

/// Dies with a file still clean on screen after the agent broke it from another one: nothing told
/// the servers of the agent's own writes, and nothing told the apps to ask again.
#[test]
fn what_the_agent_writes_reaches_the_server_and_the_apps() -> TestResult {
    let dir = Scratch::new("yi-lsp-agent")?;
    let script = json!({
        "initialize": [{"result": {"capabilities": {"hoverProvider": true}}}],
        "textDocument/hover": [{"echo": true}],
        "workspace/didChangeWatchedFiles": [{"record": true}],
    });
    let root = folder(&dir, script, "convenient")?;
    // No look at the project comes by there: the calls name the files.
    std::fs::write(root.join(".gitignore"), "made/\n")?;
    let write = |path: &str| json!({"path": path, "content": "fn é() {}\n"});
    let turns = [
        json!({"id": "c1", "tool": "write", "args": write("src/née.rs")}),
        json!({"id": "c2", "tool": "bash", "args": {"command": "echo '//' > src/shell.rs"}}),
        json!({"id": "c3", "tool": "write", "args": write("made/né.rs")}),
        json!({"id": "c4", "tool": "edit",
            "args": {"patch": "[made/né.rs]\nMV made/mové.rs"}}),
        json!({"text": "written"}),
    ];
    let turns = crate::acp_protocol::faux_script(&dir, &turns)?;
    let mut command = crate::yi_bin::yi_command(&dir.join("home"));
    command.env(yi_types::HOST_SAMPLE_VAR, crate::yi_bin::ROOMY_HOST);
    let model = ["--model", "faux/faux-1", "--yolo", "--faux", &turns];
    let mut client = crate::acp_protocol::AcpClient::spawn_in(command, &root, &model)?;
    client.request("hello", "initialize", json!({"protocolVersion": 2}))?;
    let new = client.request("new", "session/new", json!({"cwd": root}))?;
    let session = new.last().ok_or("no answer")?["result"]["sessionId"].clone();
    let session = session.as_str().ok_or("no session")?;
    let hover = json!({"sessionId": session, "path": FILE, "operation": "hover",
        "line": 2, "col": 9});
    loop {
        let said = client.request("lang", "_yi/lsp", hover.clone())?;
        if said.last().ok_or("no answer")?["result"]["state"] == "ready" {
            break;
        }
    }
    let kind = |frame: &Value| frame["params"]["update"]["sessionUpdate"].clone();
    let mut heard = crate::acp_protocol::prompt_until_idle(&mut client, "go", session, "write")?;
    assert!(root.join("src/shell.rs").exists(), "{heard:?}");
    // The last look at the files may come a second after the last write.
    told_of(&root, "n%C3%A9e.rs", 1)?;
    told_of(&root, "src/shell.rs", 1)?;
    told_of(&root, "made/n%C3%A9.rs", 1)?;
    told_of(&root, "made/mov%C3%A9.rs", 1)?;
    if !heard.iter().any(|frame| kind(frame) == "_yi/lsp_changed") {
        heard = client.read_until(|frame| kind(frame) == "_yi/lsp_changed")?;
    }
    assert_eq!(
        heard.last().map(|frame| &frame["params"]["sessionId"]),
        Some(&json!(session))
    );
    client.finish()
}

/// Dies with a file a chat was started without shown by the chat's language server. The wall is
/// named by a link from outside the project, whose folder the server's box spares.
#[test]
fn a_chat_started_with_a_wall_has_it_in_its_servers_box() -> TestResult {
    if !yi_tools::Sandbox::available() {
        return Ok(());
    }
    let dir = Scratch::new("yi-lsp-walled")?;
    let hidden = dir.join("repo/src/hidden.rs");
    let script = json!({
        "initialize": [{"result": {"capabilities": {"hoverProvider": true}}}],
        "textDocument/hover": [{"read": hidden, "result": {"contents": "$READ"}}],
    });
    let root = folder(&dir, script, "")?;
    std::fs::write(&hidden, "hunter2")?;
    let wall = dir.join("wall");
    std::os::unix::fs::symlink(&hidden, &wall)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    for (walls, shows) in [(json!([]), "hunter2"), (json!([wall]), "refused")] {
        let mut client = DaemonClient::connect(&socket)?;
        let hello = json!({"protocolVersion": 1, "clientCapabilities": {}});
        client.request("hello", "initialize", hello)?;
        let launch = json!({"yi": {"launch": {"denyRead": walls}}});
        let new = json!({"cwd": root, "mcpServers": [], "_meta": launch});
        let mut chat = App::opens(client, new)?;
        let said = chat.lang(json!({"operation": "hover", "line": 1, "col": 1}))?;
        assert_eq!(said["items"][0]["text"], shows, "{walls}: {said}");
    }
    Ok(())
}
