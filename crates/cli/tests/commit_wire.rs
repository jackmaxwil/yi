//! `_yi/changes`, `_yi/commit` and `_yi/push` through the built binary: two clients on one
//! session over the server's socket, as the Mac app and a phone hold one folder.
use std::error::Error;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::acp_protocol::{AcpClient, blocking_tool, faux_script, git_in, new_faux_session};
use crate::daemon::spawn_daemon;
use crate::scratch::Scratch;
use crate::serve_daemon::DaemonClient;

type TestResult = Result<(), Box<dyn Error>>;

const FILE: &str = "src/limit 日本.rs";

fn numbered() -> String {
    (1..=30).map(|n| format!("line {n}\n")).collect()
}

struct App {
    client: DaemonClient,
    session: String,
}

impl App {
    fn join(socket: &Path, method: &str, params: Value) -> Result<Self, Box<dyn Error>> {
        let mut client = DaemonClient::connect(socket)?;
        let hello = json!({"protocolVersion": 1, "clientCapabilities": {}});
        client.request("hello", "initialize", hello)?;
        let opened = client.request("open", method, params.clone())?;
        let session = opened["result"]["sessionId"]
            .as_str()
            .or_else(|| params["sessionId"].as_str())
            .ok_or_else(|| format!("no session: {opened}"))?;
        Ok(Self {
            session: session.to_owned(),
            client,
        })
    }

    fn params(&self, more: &Value) -> Result<Value, Box<dyn Error>> {
        let mut params = json!({"sessionId": self.session});
        let more = more.as_object().cloned().unwrap_or_default();
        params.as_object_mut().ok_or("params")?.extend(more);
        Ok(params)
    }

    fn ask(&mut self, id: &str, method: &str, more: &Value) -> Result<Value, Box<dyn Error>> {
        let params = self.params(more)?;
        let answer = self.client.request(id, method, params)?;
        if answer.get("error").is_some() {
            return Err(format!("{method}: {answer}").into());
        }
        Ok(answer["result"].clone())
    }

    /// The next notice of the running commit for which `wanted` holds.
    fn told(&mut self, wanted: impl Fn(&Value) -> bool) -> Result<Value, Box<dyn Error>> {
        let is = |frame: &Value| {
            let update = &frame["params"]["update"];
            update["sessionUpdate"] == "_yi/commit_changed" && wanted(update)
        };
        let frames = self.client.read_until(is);
        let frames = frames.map_err(|error| format!("no app was told so: {error}"))?;
        let notice = frames.last().ok_or("no notice")?;
        Ok(notice["params"]["update"].clone())
    }

    fn answer(&mut self, id: &str) -> Result<Value, Box<dyn Error>> {
        let frames = self.client.read_until(|frame| frame["id"] == id)?;
        Ok(frames.last().ok_or("no answer")?["result"].clone())
    }
}

/// Makes `root` a repository that holds its files in one commit; the folder its hooks go in.
pub(crate) fn set_up(root: &Path) -> Result<PathBuf, Box<dyn Error>> {
    git_in(root, &["init", "-q", "-b", "main"])?;
    let hooks = root.join(".git/hooks");
    std::fs::create_dir_all(&hooks)?;
    for (key, value) in [
        ("user.name", "t"),
        ("user.email", "t@example.invalid"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", hooks.to_str().ok_or("path")?),
    ] {
        git_in(root, &["config", key, value])?;
    }
    git_in(root, &["add", "."])?;
    git_in(root, &["commit", "-qm", "Seed"])?;
    Ok(hooks)
}

/// A repository whose one hook prints a line and waits for `go` beside it.
fn repository(dir: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let root = dir.join("repo");
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::write(root.join(FILE), numbered())?;
    let hooks = set_up(&root)?;
    let hook = hooks.join("pre-commit");
    let go = format!("'{}'", dir.join("go").display());
    let waits = format!(
        "#!/bin/sh\necho 'checking 日本'\nn=0; until [ -e {go} ] || [ $n -gt 1200 ]; do sleep 0.05; n=$((n+1)); done\n"
    );
    std::fs::write(&hook, waits)?;
    std::fs::set_permissions(hook, std::fs::Permissions::from_mode(0o755))?;
    Ok(root)
}

/// The folder the session works in: the checkout its branch is in.
fn folder(root: &Path, branch: &Value) -> Result<PathBuf, Box<dyn Error>> {
    let trees = git_in(root, &["worktree", "list", "--porcelain"])?;
    let on = format!("branch refs/heads/{}", branch.as_str().ok_or("no branch")?);
    let mut trees = trees.split("\n\n");
    let tree = trees.find(|tree| tree.lines().any(|line| line == on));
    let mut lines = tree.ok_or("no folder is on it")?.lines();
    let path = lines.find_map(|line| line.strip_prefix("worktree "));
    Ok(PathBuf::from(path.ok_or("no path")?))
}

/// Dies with a commit's hook hidden from the other app, a Stop only the one that pressed Commit
/// can give, a second commit let in beside the first, or a piece nobody ticked in the commit.
#[test]
fn a_commit_runs_its_hook_in_sight_of_both_apps_and_either_stops_it() -> TestResult {
    let dir = Scratch::new("yi-commit-wire")?;
    dir.home()?;
    let root = repository(&dir)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let new = json!({"cwd": root, "mcpServers": []});
    let mut mac = App::join(&socket, "session/new", new)?;
    let same = json!({"cwd": root, "mcpServers": [], "sessionId": mac.session});
    let mut phone = App::join(&socket, "session/resume", same)?;
    let clean = mac.ask("clean", "_yi/changes", &json!({}))?;
    assert_eq!(clean["files"], json!([]), "{clean}");
    let here = folder(&root, &clean["branch"])?;
    let edited = numbered()
        .replace("line 3\n", "line three\n")
        .replace("line 27\n", "line 27\nnew 日本\n");
    std::fs::write(here.join(FILE), &edited)?;

    let seen = mac.ask("changes", "_yi/changes", &json!({}))?;
    let file = &seen["files"][0];
    assert_eq!(file["path"], FILE, "{seen}");
    let hunks = file["hunks"].as_array().ok_or("no pieces")?;
    assert_eq!(hunks.len(), 2, "{seen}");
    let again = phone.ask("same", "_yi/changes", &json!({"seen": seen["id"]}))?;
    assert_eq!(again["same"], true, "{again}");
    let piece = json!({"path": FILE, "id": file["id"], "hunks": [hunks[1]]});
    let commit = json!({"message": "Add a line\n\nIt is 日本.", "pieces": [piece]});

    let drafted = mac.ask("draft", "_yi/commit_message", &json!({"pieces": [piece]}))?;
    assert!(
        drafted["text"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "{drafted}"
    );

    let params = mac.params(&commit)?;
    mac.client.send("stopped", "_yi/commit", params)?;
    let running = |update: &Value| update["running"] == true && update["output"] != "";
    let told = phone.told(running)?;
    assert_eq!(
        (&told["doing"], &told["output"]),
        (&json!("commit"), &json!("checking 日本\n"))
    );
    let joined = phone.ask("joined", "_yi/changes", &json!({}))?;
    assert_eq!(joined["running"]["output"], "checking 日本\n", "{joined}");
    let second = phone.ask("second", "_yi/commit", &commit)?;
    assert_eq!(
        second["refused"],
        "A commit is already running in this folder."
    );
    phone.ask("stop", "_yi/commit_stop", &json!({}))?;
    let stopped = mac.answer("stopped")?;
    assert_eq!(
        stopped["refused"], "Stopped. Nothing was committed.",
        "{stopped}"
    );
    phone.told(|update| update["running"] == false)?;

    // As another app's replace has the folder: the wait is in sight, and can be stopped.
    let at = here.canonicalize()?;
    let lock = yi_types::draft::hash(at.as_os_str().as_encoded_bytes());
    let lock = dir
        .join("home/.yi/merges")
        .join(lock)
        .with_extension("lock");
    std::fs::write(&lock, "replace")?;
    let replace = std::fs::File::open(&lock)?;
    replace.lock()?;
    // It gives up after three seconds, which a busy machine may take to stop it: then again.
    let mut why = json!(null);
    for turn in 0..5 {
        let (waits, id) = (mac.params(&commit)?, format!("waits {turn}"));
        mac.client.send(&id, "_yi/commit", waits)?;
        let told = phone.told(running)?;
        let waits = format!("Waiting: a replace is running in {}.", at.display());
        assert_eq!(told["output"], waits);
        phone.ask("give up", "_yi/commit_stop", &json!({}))?;
        why = mac.answer(&id)?["refused"].clone();
        phone.told(|update| update["running"] == false)?;
        if !(why.as_str()).is_some_and(|why| why.starts_with("A replace is running in ")) {
            break;
        }
    }
    assert_eq!(why, "Stopped. Nothing was committed.");
    drop(replace);

    std::fs::write(dir.join("go"), "")?;
    let done = phone.ask("commit", "_yi/commit", &commit)?;
    let sha = done["sha"].as_str().ok_or_else(|| format!("{done}"))?;
    assert_eq!(done["output"], "checking 日本\n");
    mac.told(|update| update["running"] == false)?;
    let inside = numbered().replace("line 27\n", "line 27\nnew 日本\n");
    let shown = git_in(&here, &["show", &format!("{sha}:{FILE}")])?;
    assert_eq!(shown.trim_end(), inside.trim_end());
    let left = mac.ask("left", "_yi/changes", &json!({}))?;
    let left = &left["files"][0]["hunks"];
    assert_eq!(left.as_array().map(Vec::len), Some(1), "{left}");

    // Git tells a commit's time in whole seconds: what comes after it in the timeline is a second on.
    let made: u64 = git_in(&here, &["log", "-1", "--format=%ct"])?
        .trim()
        .parse()?;
    while std::time::UNIX_EPOCH.elapsed()?.as_secs() <= made {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let back = json!({"path": FILE, "id": left[0]});
    phone.ask("back", "_yi/revert_hunk", &back)?;
    assert_eq!(std::fs::read_to_string(here.join(FILE))?, inside);
    let past = mac.ask("past", "_yi/history", &json!({"path": FILE, "do": "list"}))?;
    let rows = past["rows"].as_array().ok_or("no timeline")?.iter();
    let kinds: Vec<&Value> = rows.map(|row| &row["kind"]).collect();
    assert_eq!(kinds, ["save", "commit", "commit"], "{past}");

    let bare = dir.join("far.git");
    let bare = bare.to_str().ok_or("path")?;
    git_in(&root, &["init", "-q", "--bare", bare])?;
    git_in(&root, &["remote", "add", "origin", bare])?;
    let to = mac.ask("where", "_yi/changes", &json!({}))?["push"].clone();
    assert_eq!(
        (&to["remote"], &to["new"]),
        (&json!("origin"), &json!(true))
    );
    let branch = to["branch"].as_str().ok_or("no branch")?;
    // Nobody said which branch is this remote's main one, so it is asked for by name.
    let asked = mac.ask("asked", "_yi/push", &json!({"branch": branch}))?;
    assert_eq!(asked["confirm"], branch, "{asked}");
    let yes = json!({"branch": branch, "confirm": branch});
    let pushed = mac.ask("push", "_yi/push", &yes)?;
    assert_eq!(pushed["pushed"], format!("origin/{branch}"), "{pushed}");
    let there = git_in(&root, &["ls-remote", "origin", branch])?;
    assert!(there.starts_with(sha), "{there}");
    Ok(())
}

/// Dies when a host that is told to leave cuts a commit whose lock it holds: the folder is then
/// locked for good, its staging area the reverse of the commit.
#[test]
fn a_host_that_leaves_puts_the_folder_in_order_first() -> TestResult {
    let dir = Scratch::new("yi-commit-leave")?;
    dir.home()?;
    let root = repository(&dir)?;
    let hooks = root.join(".git/hooks");
    std::fs::rename(hooks.join("pre-commit"), hooks.join("post-commit"))?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let mut daemon = crate::reaped::Reaped(daemon);
    let new = json!({"cwd": root, "mcpServers": []});
    let mut mac = App::join(&socket, "session/new", new)?;
    let clean = mac.ask("clean", "_yi/changes", &json!({}))?;
    let here = folder(&root, &clean["branch"])?;
    std::fs::write(here.join(FILE), "日本\n")?;
    let seen = mac.ask("changes", "_yi/changes", &json!({}))?;
    let piece = json!({"path": FILE, "id": seen["files"][0]["id"]});
    let commit = mac.params(&json!({"message": "Say 日本", "pieces": [piece]}))?;
    mac.client.send("commit", "_yi/commit", commit)?;
    mac.told(|update| update["output"] == "checking 日本\n")?;
    crate::serve_signals::signal(&daemon.0.id().to_string(), "TERM")?;
    assert_eq!(daemon.0.wait()?.code(), Some(0));
    let subject = git_in(&here, &["log", "-1", "--format=%s"])?;
    assert_eq!(subject.trim(), "Say 日本");
    assert_eq!(git_in(&here, &["status", "--porcelain"])?.trim(), "");
    let own = git_in(&here, &["rev-parse", "--absolute-git-dir"])?;
    let left: Vec<String> = std::fs::read_dir(own.trim())?
        .filter_map(|entry| Some(entry.ok()?.file_name().to_string_lossy().into_owned()))
        .filter(|name| name.starts_with("yi-commit-") || name.ends_with(".lock"))
        .collect();
    assert_eq!(left, [""; 0]);
    Ok(())
}

/// Dies when a file Yi's running turn just wrote is offered as finished, or stays marked after it.
#[test]
fn a_file_the_running_turn_wrote_is_marked_until_the_turn_ends() -> TestResult {
    let dir = Scratch::new("yi-commit-editing")?;
    dir.home()?;
    git_in(&dir, &["init", "-q", "-b", "main"])?;
    std::fs::write(dir.join("mine.txt"), "mine\n")?;
    let (go, wait) = blocking_tool(&dir);
    let script = faux_script(
        &dir,
        &[
            json!({"tool": "write", "id": "c1", "args": {"path": "yis.txt", "content": "yis\n"}}),
            json!({"tool": "bash", "id": "c2", "args": {"command": wait}}),
            json!({"text": "done"}),
        ],
    )?;
    let flags = ["--model", "faux/faux-1", "--yolo", "--faux", &script];
    let command = crate::yi_bin::yi_command(&dir.join("home"));
    let mut client = AcpClient::spawn_in(command, &dir, &flags)?;
    let session = new_faux_session(&mut client, &dir)?;
    let prompt = json!({"sessionId": session, "prompt": [{"type": "text", "text": "write"}]});
    client.send(
        &json!({"jsonrpc": "2.0", "id": "p", "method": "session/prompt", "params": prompt}),
    )?;
    let title = |frame: &Value| frame["params"]["update"]["title"] == "bash";
    client.read_until(title)?;
    let marked = |answer: &Value| -> Vec<String> {
        let files = answer["result"]["files"].as_array().cloned();
        let files = files.unwrap_or_default().into_iter();
        let editing = files.filter(|file| file["editing"] == true);
        editing
            .map(|file| file["path"].as_str().unwrap_or_default().to_owned())
            .collect()
    };
    let during = client.ask_session("during", "_yi/changes", &session, json!({}))?;
    assert_eq!(marked(&during), ["yis.txt"], "{during}");
    std::fs::write(&go, "")?;
    client.read_until(|frame| frame["params"]["update"]["state"] == "idle")?;
    let after = client.ask_session("after", "_yi/changes", &session, json!({}))?;
    assert!(marked(&after).is_empty(), "{after}");
    client.finish()
}
