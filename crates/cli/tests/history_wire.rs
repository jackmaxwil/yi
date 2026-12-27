//! `_yi/history` through the built binary: a file an agent, a person and git each changed, asked
//! about by two clients over the server's socket, and a version of it put back through the draft.
use std::error::Error;
use std::path::Path;

use serde_json::{Value, json};
use yi_runtime::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_types::draft::hash;
use yi_types::history::HistoryRow;
use yi_types::message::StopReason;

use crate::acp_protocol::git_in;
use crate::daemon::spawn_daemon;
use crate::scratch::Scratch;
use crate::serve_daemon::DaemonClient;

type TestResult = Result<(), Box<dyn Error>>;

const FILE: &str = "src/limit rate.rs";
const FIRST: &str = "fn limit() {\n    // 日本\n}\n";

struct App {
    client: DaemonClient,
    session: String,
    asked: usize,
}

impl App {
    fn join(socket: &Path, root: &Path) -> Result<Self, Box<dyn Error>> {
        let mut client = DaemonClient::connect(socket)?;
        let hello = json!({"protocolVersion": 1, "clientCapabilities": {}});
        client.request("hello", "initialize", hello)?;
        let new = json!({"cwd": root, "mcpServers": []});
        let new = client.request("new", "session/new", new)?;
        let session = new["result"]["sessionId"].as_str().ok_or("no session")?;
        Ok(Self {
            client,
            session: session.to_owned(),
            asked: 0,
        })
    }

    fn ask(&mut self, method: &str, path: &str, ask: Value) -> Result<Value, Box<dyn Error>> {
        self.asked = self.asked.saturating_add(1);
        let mut params = json!({"sessionId": self.session, "path": path});
        let ask = ask.as_object().cloned().unwrap_or_default();
        params.as_object_mut().ok_or("params")?.extend(ask);
        let id = format!("{}{}", method.trim_start_matches("_yi/"), self.asked);
        let answer = self.client.request(&id, method, params)?;
        match answer.get("result") {
            Some(result) => Ok(result.clone()),
            None => Err(answer.to_string().into()),
        }
    }
}

/// One turn of the faux model over the folder: a write of each text, then words.
fn turn(dir: &Scratch, root: &Path, prompt: &str, texts: &[&str]) -> TestResult {
    let mut script = Vec::new();
    for (at, text) in texts.iter().enumerate() {
        let args = json!({"path": FILE, "content": text});
        let args = args.as_object().cloned().unwrap_or_default();
        let call = faux_tool_call(&format!("c{at}"), "write", args);
        script.push(faux_assistant_message(vec![call], StopReason::ToolUse));
    }
    let done = vec![faux_text("done")];
    script.push(faux_assistant_message(done, StopReason::Stop));
    let lines: Result<Vec<_>, _> = script.iter().map(serde_json::to_string).collect();
    let at = dir.join("script.jsonl");
    std::fs::write(&at, lines?.join("\n"))?;
    let said = crate::yi_bin::yi_command(&dir.join("home"))
        .args(["ask", "--json", "--yolo", "--model", "faux/faux-1"])
        .arg("--faux")
        .arg(&at)
        .arg("--session-dir")
        .arg(dir.join("sessions"))
        .arg("--cwd")
        .arg(root)
        .arg(prompt)
        .current_dir(root)
        .output()?;
    match said.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&said.stderr).into_owned().into()),
    }
}

/// Dies with a change of the file missing from the list, credited to another, a version that
/// cannot be read back, a restore that writes past the draft, or a line whose writer is unknown.
#[test]
fn a_files_past_is_told_to_every_client_and_a_version_goes_back_as_a_draft() -> TestResult {
    let dir = Scratch::new("yi-history-wire")?;
    dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::write(root.join(FILE), FIRST)?;
    git_in(&root, &["init", "-q", "-b", "main"])?;
    git_in(&root, &["add", "."])?;
    let who = [
        "-c",
        "user.name=Ada",
        "-c",
        "user.email=ada@example.invalid",
    ];
    // Git stamps to the second: made in the second of the save that puts its text back, the commit
    // would be listed after it.
    let made = yi_tools::keyless_command("git")
        .args(who)
        .args(["commit", "-qm", "Limit the rate"])
        .env("GIT_COMMITTER_DATE", "@1000000000 +0000")
        .current_dir(&root)
        .status()?;
    assert!(made.success());
    let second = FIRST.replace("limit()", "limit(n: u32)");
    turn(&dir, &root, "Take the limit as a number", &[&second])?;

    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let (mut mac, mut phone) = (App::join(&socket, &root)?, App::join(&socket, &root)?);
    let whole = root.join(FILE).display().to_string();
    let put = "// mine\n";
    let third = format!("{put}{second}");
    let edit = json!({"do": "edit", "at": 0, "cut": 0, "put": put,
        "over": hash(second.as_bytes()), "hash": hash(third.as_bytes())});
    mac.ask("_yi/draft", &whole, edit)?;
    mac.ask(
        "_yi/draft",
        &whole,
        json!({"do": "save", "hash": hash(third.as_bytes())}),
    )?;

    let list = phone.ask("_yi/history", &whole, json!({"do": "list"}))?;
    let rows = list["rows"].as_array().ok_or("rows")?;
    let told: Vec<_> = (rows.iter())
        .map(|row| {
            (
                row["kind"].as_str(),
                row["title"].as_str(),
                row["added"].as_u64(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            (Some("save"), Some("Saved in an editor"), Some(1)),
            (Some("step"), Some(&*format!("write {FILE}")), Some(1)),
            (Some("commit"), Some("Limit the rate"), Some(3)),
        ],
        "{list}"
    );
    assert_eq!(list["path"], whole.as_str());
    let (step, commit) = (&rows[1], &rows[2]);
    assert_eq!(step["turn"], "Take the limit as a number");
    let between = json!({"do": "compare", "was": step["was"], "now": step["now"]});
    let shown = phone.ask("_yi/history", &whole, between)?;
    let patch = shown["patch"].as_str().ok_or("a patch")?;
    assert!(
        patch.contains("+fn limit(n: u32) {") && !patch.contains("mine"),
        "{patch}"
    );
    let read = phone.ask("_yi/read", "", json!({"address": commit["now"]}))?;
    assert!(read.to_string().contains("日本"), "{read}");

    let wrote = mac.ask("_yi/why", &whole, json!({"lines": [1, 2, 3]}))?;
    let by = |at: usize| wrote["answers"][at]["by"]["title"].as_str();
    assert_eq!(
        (by(0), by(1)),
        (Some("Saved in an editor"), step["title"].as_str())
    );
    assert_eq!(wrote["answers"][2]["subject"], "Limit the rate", "{wrote}");

    let back = json!({"do": "text", "version": commit["now"]});
    let back = phone.ask("_yi/history", &whole, back)?;
    assert_eq!(back["text"], FIRST);
    let edit = json!({"do": "edit", "at": 0, "cut": third.len(), "put": FIRST,
        "over": hash(third.as_bytes()), "hash": hash(FIRST.as_bytes())});
    phone.ask("_yi/draft", &whole, edit)?;
    assert_eq!(
        std::fs::read_to_string(root.join(FILE))?,
        third,
        "only a draft"
    );
    mac.ask(
        "_yi/draft",
        &whole,
        json!({"do": "save", "hash": hash(FIRST.as_bytes())}),
    )?;
    assert_eq!(std::fs::read_to_string(root.join(FILE))?, FIRST);
    let list = mac.ask("_yi/history", &whole, json!({"do": "list"}))?;
    assert_eq!(
        (&list["total"], &list["rows"][0]["kind"]),
        (&json!(4), &json!("save"))
    );

    // Renamed by hand and then committed, which no turn of Yi's saw.
    let (new, now) = ("src/速度 cap.rs", root.join("src/速度 cap.rs"));
    std::fs::rename(root.join(FILE), &now)?;
    let now = now.display().to_string();
    let before = phone.ask("_yi/history", &now, json!({"do": "list"}))?;
    let same = |list: &Value| -> Result<Vec<Value>, Box<dyn Error>> {
        let rows = list["rows"].as_array().ok_or("rows")?;
        Ok(rows.iter().map(|row| row["id"].clone()).collect())
    };
    assert_eq!(same(&before)?, same(&list)?, "{before}");
    git_in(&root, &["add", "-A"])?;
    git_in(&root, &[&who[..], &["commit", "-qm", "Name it"]].concat())?;
    let after = phone.ask("_yi/history", &now, json!({"do": "list"}))?;
    assert_eq!(same(&after)?.get(1..), Some(&*same(&list)?), "{after}");
    let row: HistoryRow = serde_json::from_value(after["rows"][0].clone())?;
    assert_eq!(row.under(), format!("Ada · renamed from {FILE}"));
    let at = row.now.as_deref().map(yi_types::url::version_path);
    assert!(at.is_some_and(|at| at.ends_with(new)), "{row:?}");

    let out = mac.ask("_yi/history", "../home/key", json!({"do": "list"}));
    assert!(out.is_err_and(|why| why.to_string().contains("outside")));
    Ok(())
}
