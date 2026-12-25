//! `_yi/draft` through the built binary: two clients on two sessions of one folder, over the
//! server's socket, as the Mac app and a phone hold one file open.
use std::error::Error;
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_types::draft::{AcpDraftChanged, Buffer, DraftAsk, DraftResult, draft_file, hash};

use crate::acp_protocol::git_in;
use crate::daemon::spawn_daemon;
use crate::scratch::Scratch;
use crate::serve_daemon::DaemonClient;

type TestResult = Result<(), Box<dyn Error>>;

const FILE: &str = "src/limit.rs";
const TEXT: &str = "fn limit() {\n    // 日本\n}\n";

pub(crate) struct App {
    pub(crate) client: DaemonClient,
    pub(crate) session: String,
}

impl App {
    pub(crate) fn join(
        socket: &std::path::Path,
        root: &std::path::Path,
    ) -> Result<Self, Box<dyn Error>> {
        let mut client = DaemonClient::connect(socket)?;
        let hello = json!({"protocolVersion": 1, "clientCapabilities": {}});
        client.request("hello", "initialize", hello)?;
        let new = json!({"cwd": root, "mcpServers": []});
        let new = client.request("new", "session/new", new)?;
        let session = new["result"]["sessionId"].as_str().ok_or("no session")?;
        Ok(Self {
            client,
            session: session.to_owned(),
        })
    }

    fn draft(&mut self, id: &str, ask: Value) -> Result<Value, Box<dyn Error>> {
        self.ask(id, "_yi/draft", ask)
    }

    /// `method` asked of [`FILE`] in this app's session.
    pub(crate) fn ask(
        &mut self,
        id: &str,
        method: &str,
        mut ask: Value,
    ) -> Result<Value, Box<dyn Error>> {
        ask["path"] = json!(FILE);
        self.verb(id, method, ask)
    }

    /// `method` asked of this app's session.
    pub(crate) fn verb(
        &mut self,
        id: &str,
        method: &str,
        mut ask: Value,
    ) -> Result<Value, Box<dyn Error>> {
        ask["sessionId"] = json!(self.session);
        self.client.request(id, method, ask)
    }

    /// The next notice that the draft or its file moved, for which `wanted` holds.
    pub(crate) fn told(
        &mut self,
        wanted: impl Fn(&Value) -> bool,
    ) -> Result<Value, Box<dyn Error>> {
        let is = |frame: &Value| {
            let update = &frame["params"]["update"];
            update["sessionUpdate"] == "_yi/draft_changed" && wanted(update)
        };
        let frames = self.client.read_until(is)?;
        let notice = frames.last().ok_or("no notice")?;
        Ok(notice["params"]["update"].clone())
    }
}

/// Dies with a draft kept per session, a notice sent only to the one that typed, a save that
/// overwrites, or a change on disk nobody is told of.
#[test]
fn a_draft_typed_in_one_app_is_the_other_apps_and_no_save_overwrites() -> TestResult {
    let dir = Scratch::new("yi-draft-wire")?;
    dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(root.join("src"))?;
    let file = root.join(FILE);
    std::fs::write(&file, TEXT)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let (mut mac, mut phone) = (App::join(&socket, &root)?, App::join(&socket, &root)?);
    assert_ne!(mac.session, phone.session);
    for app in [&mut mac, &mut phone] {
        let opened = app.draft("open", json!({"do": "open"}))?;
        assert_eq!(opened["result"]["text"], TEXT, "{opened}");
    }
    let typed = TEXT.replace("limit", "mine");
    let held = hash(typed.as_bytes());
    let edit = json!({"do": "edit", "at": 3, "cut": 5, "put": "mine", "over": hash(TEXT.as_bytes()), "hash": held});
    let kept = mac.draft("edit", edit)?;
    assert_eq!(kept["result"]["dirty"], true, "{kept}");
    let notice = phone.told(|update| update["hash"] == held.as_str())?;
    assert_eq!(
        (&notice["dirty"], &notice["path"]),
        (&json!(true), &json!(FILE))
    );
    let read = phone.draft("read", json!({"do": "open"}))?;
    assert_eq!(read["result"]["text"], typed, "{read}");
    let stale = json!({"do": "edit", "at": 3, "cut": 5, "put": "x", "over": hash(TEXT.as_bytes()), "hash": hash(b"other")});
    let stale = phone.draft("stale", stale)?;
    assert_eq!(stale["result"]["stale"], true, "{stale}");

    let theirs = TEXT.replace("limit", "yis");
    std::fs::write(&file, &theirs)?;
    let on_disk = hash(theirs.as_bytes());
    phone.told(|update| update["disk"] == on_disk.as_str())?;
    let refused = phone.draft("save", json!({"do": "save", "hash": held}))?;
    assert_eq!(refused["result"]["theirs"], theirs, "{refused}");
    assert_eq!(std::fs::read_to_string(&file)?, theirs);
    let keep = phone.draft("keep", json!({"do": "keep", "disk": on_disk}))?;
    assert_eq!(keep["result"]["base"], on_disk.as_str(), "{keep}");
    let saved = phone.draft("saved", json!({"do": "save", "hash": held}))?;
    assert!(saved["result"].get("dirty").is_none(), "{saved}");
    assert_eq!(std::fs::read_to_string(&file)?, typed);
    let settled = mac.told(|update| update["disk"] == held.as_str())?;
    assert_eq!(settled["dirty"], false);
    let dropped = phone.draft("drop", json!({"do": "drop", "hash": held}))?;
    assert_eq!(dropped["result"]["text"], typed, "{dropped}");
    let gone = json!({"sessionId": phone.session, "path": "../home/key", "do": "open"});
    let outside = phone.client.request("outside", "_yi/draft", gone)?;
    assert!(outside.get("error").is_some(), "{outside}");
    Ok(())
}

/// Dies with a change to the file never told when it lands as the host keeps an edit: the person
/// types on over a file that is no longer there. The write follows the draft's own as fast as it can.
#[test]
fn a_file_changed_as_an_edit_is_kept_is_told() -> TestResult {
    let dir = Scratch::new("yi-draft-race")?;
    let home = dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(root.join("src"))?;
    let file = root.join(FILE);
    std::fs::write(&file, TEXT)?;
    let kept = draft_file(&home, &file.canonicalize()?);
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut mac = App::join(&socket, &root)?;
    let node = |at: &std::path::Path| std::fs::metadata(at).ok().map(|meta| meta.ino());
    let mut held = TEXT.to_owned();
    for round in 0..5 {
        let (typed, theirs) = (
            format!("{TEXT}// é{round}\n"),
            format!("fn yis{round}() {{}}\n"),
        );
        let edit = json!({
            "sessionId": mac.session, "path": FILE, "do": "edit", "at": 0, "cut": held.len(),
            "put": typed, "over": hash(held.as_bytes()), "hash": hash(typed.as_bytes()),
        });
        let was = node(&kept);
        std::thread::scope(|scope| -> TestResult {
            let wrote = scope.spawn(|| {
                let until = Instant::now() + Duration::from_secs(20);
                while node(&kept) == was && Instant::now() < until {}
                std::fs::write(&file, &theirs)
            });
            mac.client.send("edit", "_yi/draft", edit)?;
            wrote.join().map_err(|_| "the writer died")??;
            Ok(())
        })?;
        let on_disk = hash(theirs.as_bytes());
        mac.told(|update| update["disk"] == on_disk.as_str())
            .map_err(|error| format!("round {round}: {error}"))?;
        held = typed;
    }
    Ok(())
}

/// Dies with an app's own save told back to it as a change from outside: the host looks at a saved
/// file once more, and the app that saved would read it again or ask which text to keep.
#[test]
fn a_save_is_not_a_change_from_outside_to_the_app_that_saved() -> TestResult {
    let dir = Scratch::new("yi-draft-echo")?;
    dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::write(root.join(FILE), TEXT.replace('\n', "\r\n"))?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut mac = App::join(&socket, &root)?;
    let (mut buffer, mut text) = (Buffer::new(), String::new());
    for turn in ["open", "type"] {
        let ask = buffer.next(&text).ok_or(turn)?;
        let kept = mac.draft(turn, serde_json::to_value(ask)?)?;
        let kept: DraftResult = serde_json::from_value(kept["result"].clone())?;
        text = (buffer.answered(Ok(kept), &text).replace).unwrap_or(text);
        text = text.replace("limit", "mine");
    }
    buffer.save();
    let ask = buffer.next(&text).ok_or("no save")?;
    assert!(matches!(ask, DraftAsk::Save { .. }), "{ask:?}");
    let mut save = serde_json::to_value(ask)?;
    save["sessionId"] = json!(mac.session);
    save["path"] = json!(FILE);
    mac.client.send("save", "_yi/draft", save)?;
    let (mut told, mut answered) = (0, false);
    // The save's own notice, and the one of the next look at the file.
    while told < 2 || !answered {
        let frames = mac.client.read_until(|_| true)?;
        let frame = frames.last().ok_or("no frame")?;
        let update = &frame["params"]["update"];
        if frame["id"] == "save" {
            let saved: DraftResult = serde_json::from_value(frame["result"].clone())?;
            assert!(buffer.answered(Ok(saved), &text).saved, "{frame}");
            answered = true;
        } else if update["sessionUpdate"] == "_yi/draft_changed" && update["dirty"] == false {
            let notice: AcpDraftChanged = serde_json::from_value(update.clone())?;
            assert!(!buffer.told(&notice) || !answered, "{update}");
            told += 1;
        }
    }
    assert!(buffer.clash().is_none() && !buffer.dirty(&text));
    let on_disk = std::fs::read_to_string(root.join(FILE))?;
    assert_eq!(on_disk, "fn mine() {\r\n    // 日本\r\n}\r\n");
    Ok(())
}

/// Dies with the project folder's own file refused in a session that works in its own checkout,
/// or the edit landing in that checkout, or its notice told as the checkout's file.
#[test]
fn a_session_in_its_own_checkout_edits_the_project_folder_by_whole_path() -> TestResult {
    let dir = Scratch::new("yi-draft-project")?;
    dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::write(root.join(FILE), TEXT)?;
    git_in(&root, &["init", "-q", "-b", "main"])?;
    git_in(&root, &["add", "."])?;
    let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    git_in(&root, &[&who[..], &["commit", "-qm", "Seed"]].concat())?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut mac = App::join(&socket, &root)?;
    let whole = root.join(FILE).display().to_string();
    let typed = TEXT.replace("limit", "mine");
    let held = hash(typed.as_bytes());
    let mut ask = |id: &str, path: &str, ask: Value| {
        let mut params = json!({"sessionId": mac.session, "path": path});
        let ask = ask.as_object().cloned().unwrap_or_default();
        params.as_object_mut().ok_or("params")?.extend(ask);
        mac.client.request(id, "_yi/draft", params)
    };
    let edit = json!({"do": "edit", "at": 3, "cut": 5, "put": "mine", "over": hash(TEXT.as_bytes()), "hash": held});
    let kept = ask("edit", &whole, edit)?;
    assert_eq!(kept["result"]["path"], whole.as_str(), "{kept}");
    let lane = ask("lane", FILE, json!({"do": "open"}))?;
    assert_eq!(lane["result"]["text"], TEXT, "the checkout's file: {lane}");
    let saved = ask("save", &whole, json!({"do": "save", "hash": held}))?;
    assert!(saved["result"].get("dirty").is_none(), "{saved}");
    assert_eq!(std::fs::read_to_string(root.join(FILE))?, typed);
    let lane = ask("again", FILE, json!({"do": "open"}))?;
    assert_eq!(lane["result"]["text"], TEXT, "{lane}");
    std::fs::write(root.join(FILE), "gone on\n")?;
    let on_disk = hash(b"gone on\n");
    let notice = mac.told(|update| update["disk"] == on_disk.as_str())?;
    assert_eq!(notice["path"], whole.as_str());
    Ok(())
}

/// Dies with the agent writing a file the person has unsaved edits to and never told so, told so of
/// a file they do not, or their words lost to its write.
#[test]
fn an_agent_that_writes_a_file_under_unsaved_edits_is_told() -> TestResult {
    use yi_runtime::faux::{faux_assistant_message, faux_text, faux_tool_call};
    use yi_types::message::StopReason;
    let dir = Scratch::new("yi-draft-told")?;
    dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::write(root.join(FILE), TEXT)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut mac = App::join(&socket, &root)?;
    let held = hash(TEXT.replace("limit", "mine").as_bytes());
    mac.draft(
        "edit",
        json!({"do": "edit", "at": 3, "cut": 5, "put": "mine", "over": hash(TEXT.as_bytes()), "hash": held}),
    )?;
    let mut script = Vec::new();
    for (id, path) in [("c1", FILE), ("c2", "src/other.rs")] {
        let args = json!({"path": path, "content": "fn yis() {}\n"});
        let call = faux_tool_call(id, "write", args.as_object().cloned().unwrap_or_default());
        script.push(faux_assistant_message(vec![call], StopReason::ToolUse));
    }
    script.push(faux_assistant_message(
        vec![faux_text("done")],
        StopReason::Stop,
    ));
    let lines: Result<Vec<_>, _> = script.iter().map(serde_json::to_string).collect();
    let at = dir.join("script.jsonl");
    std::fs::write(&at, lines?.join("\n"))?;
    let said = crate::yi_bin::yi_command(&dir.join("home"))
        .args(["ask", "--json", "--yolo", "--model", "faux/faux-1"])
        .arg("--faux")
        .arg(&at)
        .arg("--cwd")
        .arg(&root)
        .arg("write both")
        .current_dir(&root)
        .output()?;
    let said = String::from_utf8(said.stdout)?;
    let row = |file: &str| {
        format!(
            "[the user has unsaved edits to {}",
            root.join(file).display()
        )
    };
    let real = |row: String| row.replace("/private/var/", "/var/");
    let said = said.replace("/private/var/", "/var/");
    assert!(said.contains(&real(row(FILE))), "{said}");
    assert!(!said.contains(&real(row("src/other.rs"))), "{said}");
    assert_eq!(std::fs::read_to_string(root.join(FILE))?, "fn yis() {}\n");
    let kept = mac.draft("read", json!({"do": "open"}))?;
    assert_eq!(kept["result"]["hash"], held.as_str(), "{kept}");
    Ok(())
}
