//! `_yi/settle`, `_yi/bring` and `_yi/merge` through the built binary: a clash settled by two
//! clients of one server, and main brought into a session's own copy.
use std::error::Error;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use yi_types::draft::hash;
use yi_types::settle::{SettleResult, id_of};

use crate::acp_protocol::git_in;
use crate::daemon::spawn_daemon;
use crate::draft_wire::App;
use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

const FILE: &str = "src/limit.rs";
const WAS: &str = "// 日本\nconst A: u32 = 1;\n\nfn mid() {}\n\nconst B: u32 = 2;\n";

fn mine() -> String {
    WAS.replace("= 1", "= 10").replace("= 2", "= 20")
}

fn theirs() -> String {
    WAS.replace("= 1", "= 11").replace("= 2", "= 22")
}

/// The ids of the clashes a `_yi/settle` answer lists, and how many are open.
fn asked(answer: &Value) -> Result<(Vec<String>, usize), Box<dyn Error>> {
    let result: SettleResult = serde_json::from_value(answer["result"].clone())?;
    let pieces = &result.pieces;
    let ids = pieces.iter().filter_map(|piece| id_of(pieces, piece));
    Ok((ids.collect(), yi_types::settle::left(pieces)))
}

/// Dies with an answer given on the phone the Mac is not told of, or a clash settled in one app
/// still open in the other, or a save that writes another text than the one settled.
#[test]
fn a_clash_is_settled_from_two_apps_and_saved_once() -> TestResult {
    let dir = Scratch::new("yi-settle-wire")?;
    dir.home()?;
    let root = dir.join("folder");
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::write(root.join(FILE), WAS)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let (mut mac, mut phone) = (App::join(&socket, &root)?, App::join(&socket, &root)?);
    for app in [&mut mac, &mut phone] {
        app.ask("open", "_yi/draft", json!({"do": "open"}))?;
    }
    let held = hash(mine().as_bytes());
    let edit = json!({"do": "edit", "at": 0, "cut": WAS.len(), "put": mine(), "over": hash(WAS.as_bytes()), "hash": held});
    mac.ask("edit", "_yi/draft", edit)?;
    std::fs::write(root.join(FILE), theirs())?;
    let begun = mac.ask("start", "_yi/settle", json!({"do": "start"}))?;
    let (ids, left) = asked(&begun)?;
    assert_eq!((ids.len(), left), (2, 2), "{begun}");
    let first = json!({"do": "pick", "id": ids[0], "side": "theirs"});
    let one = mac.ask("one", "_yi/settle", first)?;
    assert_eq!(asked(&one)?.1, 1, "{one}");
    let there = one["result"]["hash"].clone();
    phone.told(|update| update["hash"] == there)?;
    let second = json!({"do": "pick", "id": ids[1], "side": "own", "text": "const B: u32 = 21;\n"});
    let both = phone.ask("two", "_yi/settle", second)?;
    assert_eq!(asked(&both)?.1, 0, "{both}");
    let text = WAS.replace("= 1", "= 11").replace("= 2", "= 21");
    let settled = hash(text.as_bytes());
    mac.told(|update| update["hash"] == settled.as_str())?;
    // By the words that stood there before the phone wrote its own.
    let late =
        json!({"do": "pick", "id": ids[1], "side": "both", "saw": hash(b"const B: u32 = 20;\n")});
    let late = mac.ask("late", "_yi/settle", late)?;
    assert_eq!(late["result"]["stale"], true, "{late}");
    assert_eq!(late["result"]["hash"], settled.as_str(), "{late}");
    let saved = mac.ask("save", "_yi/draft", json!({"do": "save", "hash": settled}))?;
    assert_eq!(saved["result"]["disk"], settled.as_str(), "{saved}");
    assert_eq!(std::fs::read_to_string(root.join(FILE))?, text);
    let gone = json!({"do": "pick", "id": ids[1], "side": "yours"});
    let gone = phone.ask("gone", "_yi/settle", gone)?;
    assert_eq!(gone["result"]["stale"], true, "{gone}");
    let (over, now) = (hash(text.as_bytes()), hash(b"kept\n"));
    let edit = json!({"do": "edit", "at": 0, "cut": text.len(), "put": "kept\n", "over": over, "hash": now});
    mac.ask("again", "_yi/draft", edit)?;
    std::fs::remove_file(root.join(FILE))?;
    let whole = mac.ask("whole", "_yi/settle", json!({"do": "start"}))?;
    let sides = &whole["result"]["whole"];
    assert_eq!(sides["yours"]["text"], "kept\n", "{whole}");
    assert_eq!(sides["theirs"]["bytes"], Value::Null, "{whole}");
    let keep = json!({"do": "pick", "id": "file", "side": "yours"});
    mac.ask("keep", "_yi/settle", keep)?;
    mac.ask("kept", "_yi/draft", json!({"do": "save", "hash": now}))?;
    assert_eq!(std::fs::read_to_string(root.join(FILE))?, "kept\n");
    Ok(())
}

fn text(at: &Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    let out = yi_tools::keyless_command("git")
        .args(args)
        .current_dir(at)
        .output()?;
    Ok(String::from_utf8(out.stdout)?)
}

/// The copy of the project at `root` that its one session works in.
pub(crate) fn lane(root: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let listed = text(root, &["worktree", "list", "--porcelain"])?;
    let mut lanes = listed
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "));
    let lane = PathBuf::from(lanes.next_back().ok_or("no worktree")?);
    assert_ne!(lane.canonicalize()?, root.canonicalize()?, "{listed}");
    Ok(lane)
}

/// What Yi says, before main is asked for and after, where git is too old to bring it in; none
/// where git can. A forge runner has 2.34.
pub(crate) fn too_old(at: &Path) -> Result<Option<String>, Box<dyn Error>> {
    let version = git_in(at, &["--version"])?;
    let (major, minor) = yi_runtime::lane::stage::git_version(&version).ok_or(version)?;
    Ok(((major, minor) < (2, 38)).then(|| {
        format!(
            "Bringing main into this chat needs git 2.38 or newer, and the computer Yi runs on has {major}.{minor}. Update git there, or ask the agent to merge main into this chat."
        )
    }))
}

/// Dies with a merge that clashes leaving the project folder half merged, or with no way from
/// there to main in the session's copy and then the session's work in the project.
#[test]
fn a_merge_that_clashes_is_settled_in_the_sessions_copy() -> TestResult {
    let dir = Scratch::new("yi-bring-wire")?;
    dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::write(root.join(FILE), WAS)?;
    let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    let commit = |at: &Path, said: &str| -> TestResult {
        git_in(at, &["add", "."])?;
        git_in(at, &[&who[..], &["commit", "-qm", said]].concat())?;
        Ok(())
    };
    git_in(&root, &["init", "-q", "-b", "main"])?;
    commit(&root, "Seed")?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut mac = App::join(&socket, &root)?;
    mac.ask("open", "_yi/draft", json!({"do": "open"}))?;
    let lane = lane(&root)?;
    std::fs::write(lane.join(FILE), mine())?;
    commit(&lane, "The session's work")?;
    std::fs::write(root.join(FILE), theirs())?;
    commit(&root, "Main's work")?;

    let refused = mac.verb("merge", "_yi/merge", json!({"dry": false}))?;
    assert_eq!(refused["result"]["clashes"], json!([FILE]), "{refused}");
    assert_eq!(std::fs::read_to_string(root.join(FILE))?, theirs());
    assert_eq!(text(&root, &["status", "--porcelain"])?, "");

    if let Some(why) = too_old(&root)? {
        for ask in ["look", "start"] {
            let told = mac.verb(ask, "_yi/bring", json!({"do": ask}))?;
            assert_eq!(told["result"]["refused"], *why, "{told}");
            assert_eq!(told["result"]["oldGit"], true, "{told}");
        }
        assert_eq!(std::fs::read_to_string(lane.join(FILE))?, mine());
        return Ok(());
    }
    let begun = mac.verb("bring", "_yi/bring", json!({"do": "start"}))?;
    let files = json!([{"path": FILE, "left": 2}]);
    assert_eq!(begun["result"]["files"], files, "{begun}");
    let start = mac.ask("start", "_yi/settle", json!({"do": "start"}))?;
    assert_eq!(start["result"]["merging"], "main", "{start}");
    for (n, id) in asked(&start)?.0.iter().enumerate() {
        let side = if n == 0 { "yours" } else { "both" };
        mac.ask(
            "pick",
            "_yi/settle",
            json!({"do": "pick", "id": id, "side": side}),
        )?;
    }
    assert_eq!(std::fs::read_to_string(lane.join(FILE))?, mine());
    let done = mac.verb("finish", "_yi/bring", json!({"do": "finish"}))?;
    assert!(done["result"].get("active").is_none(), "{done}");
    // Asked as soon as the merge is answered: its record is made by then, once.
    let past = mac.ask("past", "_yi/history", json!({"do": "list"}))?;
    let first = &past["result"]["rows"][0];
    assert_eq!(first["kind"], "commit", "{past}");
    let title = first["title"].as_str().unwrap_or_default();
    assert!(title.starts_with("Merge branch 'main' into "), "{past}");
    let mut made = 0;
    for log in crate::session_files::session_files(&dir.join("sessions"))? {
        let log = std::fs::read_to_string(log)?;
        made += log.matches("\"customType\":\"merged_in\"").count();
    }
    assert_eq!(made, 1);
    let settled = WAS.replace("= 1", "= 10");
    let settled = settled.replace(
        "const B: u32 = 2;",
        "const B: u32 = 20;\nconst B: u32 = 22;",
    );
    assert_eq!(std::fs::read_to_string(lane.join(FILE))?, settled);
    let merged = mac.verb("merged", "_yi/merge", json!({"dry": false}))?;
    assert!(merged["result"].get("refused").is_none(), "{merged}");
    assert_eq!(std::fs::read_to_string(root.join(FILE))?, settled);
    Ok(())
}

/// Dies with a worker swapped out under a merge, or with a git that outlived its worker run beside
/// a second one, or with no way to end it from the app that asks next.
#[test]
fn a_merge_outlives_its_worker_and_is_ended_from_another() -> TestResult {
    let dir = Scratch::new("yi-merge-wire")?;
    let home = dir.home()?;
    let [root, began] = ["repo", "began"].map(|name| dir.join(name));
    std::fs::create_dir_all(&root)?;
    let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    let commit = |at: &Path| -> TestResult {
        git_in(at, &["add", "."])?;
        git_in(at, &[&who[..], &["commit", "-qm", "Work"]].concat())?;
        Ok(())
    };
    git_in(&root, &["init", "-q", "-b", "main"])?;
    std::fs::write(root.join(".gitattributes"), "*.big filter=slow\n")?;
    std::fs::write(root.join(".gitignore"), "sessions/\n")?;
    commit(&root)?;
    let hang = format!("touch '{}'; sleep 600; cat", began.display());
    git_in(&root, &["config", "filter.slow.smudge", &hang])?;
    git_in(&root, &["config", "filter.slow.clean", "cat"])?;
    let faux = ["--model", "faux/faux-1"];
    let command = crate::yi_bin::yi_command(&home);
    let mut client = crate::acp_protocol::AcpClient::spawn_in(command, &root, &faux)?;
    let session = crate::acp_protocol::new_faux_session(&mut client, &root)?;
    let look = json!({"sessionId": session, "dry": true});
    client.request("l", "_yi/merge", look)?;
    let lane = lane(&root)?;
    std::fs::write(lane.join("日.big"), "x\n")?;
    commit(&lane)?;
    let asked = json!({"sessionId": session, "dry": false});
    client.send(&json!({"jsonrpc": "2.0", "id": "m", "method": "_yi/merge", "params": asked}))?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !began.exists() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(began.exists(), "the merge did not begin");
    let swap = client.request("w", "_yi/prepare_replace", json!({}))?;
    let swap = swap.last().ok_or("no answer")?;
    assert_eq!(swap["result"]["prepared"], false, "{swap}");
    let why = swap["result"]["blockers"].to_string();
    assert!(why.contains("a merge is running"), "{swap}");
    drop(client);

    let merge = |stop: bool| {
        let asked = yi_types::lane::MergeParams { dry: stop, stop };
        yi_runtime::environment::merge(&home, &lane, &asked)
    };
    let second = merge(false);
    let stopped = merge(true);
    assert!(second.running, "{second:?}");
    let said = stopped.said.as_deref();
    assert_eq!(said, Some("Stopped. Nothing was changed."));
    assert_eq!(text(&root, &["status", "--porcelain"])?, "");
    Ok(())
}
