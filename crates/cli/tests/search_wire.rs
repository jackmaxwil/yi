//! `_yi/search` and `_yi/edits` through the built binary: the recorded exchange every app replays,
//! and two clients of one server searching and replacing at once.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_types::draft::hash;

use crate::daemon::spawn_daemon;
use crate::scratch::Scratch;
use crate::serve_daemon::{DaemonClient, wait_until};

type TestResult = Result<(), Box<dyn Error>>;

const RECORDED: &str = "01a22be3-5766-78a5-8871-d142132c58d9";

/// The folder of the approved picture: six places, one of them a sentence.
pub(crate) fn atlas(root: &Path) -> std::io::Result<()> {
    let blank = |count: usize| "\n".repeat(count);
    let files = [
        (
            "README.md",
            format!(
                "# atlas-api\n{}LIMIT sets how many uploads a user gets.\n",
                blank(29)
            ),
        ),
        (
            "src/middleware/rate_limit.rs",
            format!(
                "// 日本 · rate limits\n\nconst LIMIT: u32 = 30;\n{}        self.tokens = LIMIT;\n",
                blank(11)
            ),
        ),
        (
            "src/routes/upload.rs",
            format!(
                "use crate::middleware::RateLimit;\n{}pub fn routes() -> Router {{\n    Router::new()\n        .route(\"/upload\", post(upload))\n        .layer(RateLimit::per_user(LIMIT))\n}}\n",
                blank(19)
            ),
        ),
        (
            "tests/upload.rs",
            format!(
                "{}    for _ in 0..LIMIT {{\n{}    assert_eq!(sent, LIMIT);\n",
                blank(7),
                blank(5)
            ),
        ),
        ("target/out.txt", "LIMIT\n".to_owned()),
        ("Cargo.lock", "LIMIT\n".to_owned()),
    ];
    for (path, text) in files {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap_or(root))?;
        std::fs::write(file, text)?;
    }
    Ok(())
}

struct Served {
    client: DaemonClient,
    session: String,
}

impl Served {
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
        })
    }

    /// Sends the recorded `request` as this session's and answers the reply as it was recorded.
    fn replay(&mut self, request: &str) -> Result<String, Box<dyn Error>> {
        let request: Value = serde_json::from_str(&request.replace(RECORDED, &self.session))?;
        let id = request["id"].as_str().ok_or("an id")?;
        let method = request["method"].as_str().ok_or("a method")?;
        let mut reply = self.client.request(id, method, request["params"].clone())?;
        // How long it took is the one part no two runs share.
        if let Some(ms) = reply.pointer_mut("/result/ms") {
            *ms = json!(0);
        }
        Ok(serde_json::to_string(&reply)?)
    }
}

fn exchange(name: &str) -> std::io::Result<Vec<String>> {
    let methods =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../types/tests/fixtures/acp/methods");
    let text = std::fs::read_to_string(methods.join(name))?;
    Ok(text.lines().map(str::to_owned).collect())
}

/// Dies with any key of either verb's answer moved: every app draws from these recorded bytes.
#[test]
fn a_search_and_its_replace_are_answered_as_recorded() -> TestResult {
    let dir = Scratch::new("yi-search-wire")?;
    dir.home()?;
    let root = dir.join("repo");
    atlas(&root)?;
    let limit = "src/middleware/rate_limit.rs";
    let on_disk = std::fs::read_to_string(root.join(limit))?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut app = Served::join(&socket, &root)?;
    let typed = format!("{on_disk}// é\n");
    let edit = json!({
        "sessionId": app.session, "path": limit, "do": "edit", "at": on_disk.len(), "cut": 0,
        "put": "// é\n", "over": hash(on_disk.as_bytes()), "hash": hash(typed.as_bytes()),
    });
    let kept = app.client.request("draft", "_yi/draft", edit)?;
    assert_eq!(kept["result"]["dirty"], true, "{kept}");
    let mut replayed = 0_usize;
    for name in ["search-v1.jsonl", "edits-v1.jsonl"] {
        for pair in exchange(name)?.chunks(2) {
            let [request, reply] = pair else {
                return Err("a request without its reply".into());
            };
            assert_eq!(&app.replay(request)?, reply, "{name}: {request}");
            replayed = replayed.saturating_add(1);
        }
    }
    assert_eq!(replayed, 7);
    assert_eq!(std::fs::read_to_string(root.join(limit))?, on_disk);
    Ok(())
}

/// Dies with a replace written over another app's words, or with an app never told that the file
/// it has open was replaced in.
#[test]
fn a_replace_over_another_apps_words_writes_nothing_and_both_apps_hear_of_the_next() -> TestResult {
    let dir = Scratch::new("yi-search-two")?;
    dir.home()?;
    let root = dir.join("repo");
    atlas(&root)?;
    let limit = "src/middleware/rate_limit.rs";
    let on_disk = std::fs::read_to_string(root.join(limit))?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let (mut mac, mut phone) = (Served::join(&socket, &root)?, Served::join(&socket, &root)?);
    let search = |session: &str| {
        json!({"sessionId": session, "app": "one", "query": "LIMIT", "case": true,
            "include": "src, tests", "replace": "UPLOAD_LIMIT"})
    };
    let edits = |found: &Value, session: &str| -> Result<Value, Box<dyn Error>> {
        let files = found["result"]["files"].as_array().ok_or("files")?;
        let files = files.iter().map(|file| {
            let hits = file["hits"].as_array().into_iter().flatten();
            let ranges = hits.flat_map(|hit| hit["ranges"].as_array().into_iter().flatten());
            let edits = ranges.map(|range| {
                json!({"id": format!("{}:{}", file["path"], range["at"]), "at": range["at"],
                    "cut": range["cut"], "put": range["put"]})
            });
            json!({"path": file["path"], "hash": file["hash"], "edits": edits.collect::<Vec<_>>()})
        });
        let files: Vec<Value> = files.collect();
        Ok(json!({"sessionId": session, "do": "apply", "files": files}))
    };
    let open = json!({"sessionId": phone.session, "path": limit, "do": "open"});
    phone.client.request("open", "_yi/draft", open)?;
    let stale = mac
        .client
        .request("find", "_yi/search", search(&mac.session))?;
    let typed = format!("{on_disk}// é\n");
    let edit = json!({
        "sessionId": phone.session, "path": limit, "do": "edit", "at": on_disk.len(), "cut": 0,
        "put": "// é\n", "over": hash(on_disk.as_bytes()), "hash": hash(typed.as_bytes()),
    });
    phone.client.request("type", "_yi/draft", edit)?;

    let refused = edits(&stale, &mac.session)?;
    let refused = mac.client.request("stale", "_yi/edits", refused)?;
    let states = |reply: &Value| -> Vec<String> {
        let files = reply["result"]["files"].as_array().into_iter().flatten();
        files
            .filter_map(|file| Some(file["state"].as_str()?.to_owned()))
            .collect()
    };
    assert_eq!(
        states(&refused),
        ["moved", "untouched", "untouched"],
        "{refused}"
    );
    let upload = std::fs::read_to_string(root.join("tests/upload.rs"))?;
    assert!(!upload.contains("UPLOAD_LIMIT"), "{upload}");

    let older = search(&mac.session);
    mac.client.send("older", "_yi/search", older)?;
    let found = mac
        .client
        .request("newer", "_yi/search", search(&mac.session))?;
    assert!(found["result"].get("stopped").is_none(), "{found}");
    assert_eq!(found["result"]["files"][0]["unsaved"], true, "{found}");
    let change = edits(&found, &mac.session)?;
    let made = mac.client.request("fresh", "_yi/edits", change)?;
    assert_eq!(states(&made), ["made", "made", "made"], "{made}");
    phone.client.read_until(|frame| {
        let update = &frame["params"]["update"];
        update["sessionUpdate"] == "_yi/draft_changed"
            && update["hash"] == made["result"]["files"][0]["hash"]
    })?;
    assert_eq!(
        std::fs::read_to_string(root.join(limit))?,
        on_disk,
        "the draft changed, not the file"
    );
    let upload = std::fs::read_to_string(root.join("tests/upload.rs"))?;
    assert!(
        upload.contains("assert_eq!(sent, UPLOAD_LIMIT);"),
        "{upload}"
    );
    Ok(())
}

/// Dies with a replace over many files, or its undo, missing from a file's timeline or in it more
/// than once, or with words only changed in a draft listed as a save.
#[test]
fn a_replace_and_its_undo_are_each_one_save_in_every_files_timeline() -> TestResult {
    let dir = Scratch::new("yi-search-past")?;
    dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(root.join("src"))?;
    let (before, after) = ("LIMIT 日本\nLIMIT\n", "CAP 日本\nCAP\n");
    let paths: Vec<String> = (0..10).map(|at| format!("src/é {at}.rs")).collect();
    for path in &paths {
        std::fs::write(root.join(path), before)?;
    }
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut app = Served::join(&socket, &root)?;
    let draft = paths.last().ok_or("no file")?;
    let typed = format!("{before}// é\n");
    let edit = json!({
        "sessionId": app.session, "path": draft, "do": "edit", "at": before.len(), "cut": 0,
        "put": "// é\n", "over": hash(before.as_bytes()), "hash": hash(typed.as_bytes()),
    });
    app.client.request("type", "_yi/draft", edit)?;
    let second = before.rfind("LIMIT").ok_or("no LIMIT")?;
    let files = paths.iter().map(|path| {
        let text = if path == draft {
            typed.as_str()
        } else {
            before
        };
        let edits = [(0, "one"), (second, "two")];
        let edits = edits.map(|(at, id)| json!({"id": id, "at": at, "cut": 5, "put": "CAP"}));
        json!({"path": path, "hash": hash(text.as_bytes()), "edits": edits})
    });
    let files: Vec<Value> = files.collect();
    let mut saves = |id: &str, files: Value| -> Result<(Value, Vec<Value>), Box<dyn Error>> {
        let edits = json!({"sessionId": app.session, "do": "apply", "files": files});
        let made = app.client.request(id, "_yi/edits", edits)?;
        let mut lists = Vec::new();
        for path in &paths {
            let list = json!({"sessionId": app.session, "path": path, "do": "list"});
            let list = app.client.request(path, "_yi/history", list)?;
            assert!(list.get("error").is_none(), "{list}");
            let rows = list["result"]["rows"].as_array().into_iter().flatten();
            let brief = |row: &Value| json!([row["kind"], row["added"], row["removed"]]);
            lists.push(rows.map(brief).collect::<Value>());
        }
        Ok((made["result"]["undo"].clone(), lists))
    };
    let (undo, replaced) = saves("replace", json!(files))?;
    assert_eq!(std::fs::read_to_string(root.join("src/é 0.rs"))?, after);
    let (_, undone) = saves("undo", undo)?;
    assert_eq!(std::fs::read_to_string(root.join("src/é 0.rs"))?, before);
    for (lists, times) in [(replaced, 1), (undone, 2)] {
        let (kept, written) = lists.split_last().ok_or("no list")?;
        assert_eq!(kept, &json!([]), "only the draft changed");
        for rows in written {
            assert_eq!(rows, &json!(vec![json!(["save", 2, 2]); times]));
        }
    }
    Ok(())
}

/// Dies with a replace held up while its saves are recorded, or a timeline asked for meanwhile
/// answered without them. The git that keeps a saved text waits here for as long as `hold` is there.
#[test]
fn a_replace_answers_before_its_saves_are_recorded_and_a_timeline_waits_for_them() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new("yi-search-held")?;
    let home = dir.home()?;
    let (root, bin, hold) = (dir.join("repo"), dir.join("bin"), dir.join("hold"));
    std::fs::create_dir_all(&root)?;
    std::fs::create_dir_all(&bin)?;
    std::fs::write(root.join("é.rs"), "LIMIT\n")?;
    let path = std::env::var("PATH")?;
    let (git, held) = (bin.join("git"), hold.display());
    let script = format!(
        "#!/bin/sh\ncase \" $* \" in *\" hash-object \"*)\n  n=0\n  \
         while [ -e '{held}' ] && [ $n -lt 80 ]; do\n    \
         : > '{held}.met'; n=$((n+1)); sleep 0.5\n  done ;;\nesac\n\
         PATH='{path}' exec git \"$@\"\n"
    );
    std::fs::write(&git, script)?;
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755))?;
    let mut command = crate::yi_bin::yi_command(&home);
    command.env("PATH", format!("{}:{path}", bin.display()));
    let flags = ["--model", "faux/faux-1"];
    let (daemon, socket) = crate::daemon::spawn_daemon_from(command, &dir, &home, &flags)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut app = Served::join(&socket, &root)?;
    std::fs::write(&hold, "")?;
    let edit = json!({"id": "one", "at": 0, "cut": 5, "put": "CAP"});
    let file = json!({"path": "é.rs", "hash": hash("LIMIT\n".as_bytes()), "edits": [edit]});
    let edits = json!({"sessionId": app.session, "do": "apply", "files": [file]});
    let made = app.client.request("replace", "_yi/edits", edits)?;
    assert_eq!(made["result"]["files"][0]["state"], "made", "{made}");
    let list = json!({"sessionId": app.session, "path": "é.rs", "do": "list"});
    app.client.send("past", "_yi/history", list)?;
    let peek = json!({"sessionId": app.session, "path": "é.rs", "do": "peek"});
    // Answered after the timeline was asked for, so the worker has that ask in hand.
    app.client.request("peek", "_yi/draft", peek)?;
    wait_until(Instant::now() + Duration::from_secs(15), || {
        Ok(dir.join("hold.met").exists())
    })?;
    std::fs::remove_file(&hold)?;
    let frames = app.client.read_until(|frame| frame["id"] == "past")?;
    let rows = &frames.last().ok_or("no timeline")?["result"]["rows"];
    assert_eq!(rows[0]["kind"], "save", "{rows}");
    Ok(())
}

/// Dies with a file open in an editor no longer told of, once a search pane has shown as many
/// files as one worker watches.
#[test]
fn looking_through_a_search_leaves_open_files_watched() -> TestResult {
    let dir = Scratch::new("yi-search-peek")?;
    dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    std::fs::write(root.join("open.rs"), "mine é\n")?;
    for at in 0..64 {
        std::fs::write(root.join(format!("{at}.rs")), "LIMIT\n")?;
    }
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let (mut editor, mut pane) = (Served::join(&socket, &root)?, Served::join(&socket, &root)?);
    let open = json!({"sessionId": editor.session, "path": "open.rs", "do": "open"});
    editor.client.request("open", "_yi/draft", open)?;
    for at in 0..64 {
        let peek = json!({"sessionId": pane.session, "path": format!("{at}.rs"), "do": "peek"});
        let seen = pane.client.request("peek", "_yi/draft", peek)?;
        assert_eq!(seen["result"]["text"], "LIMIT\n", "{seen}");
    }
    std::fs::write(root.join("open.rs"), "the agent's\n")?;
    editor
        .client
        .read_until(|frame| frame["params"]["update"]["sessionUpdate"] == "_yi/draft_changed")?;
    Ok(())
}

/// Dies with a worker swapped under a replace, which leaves files changed, the app that asked
/// never told, and no undo.
#[test]
fn a_worker_is_not_swapped_under_a_replace() -> TestResult {
    let dir = Scratch::new("yi-search-swap")?;
    let home = dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    std::fs::write(root.join("a.rs"), "LIMIT\n")?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut app = Served::join(&socket, &root)?;
    // The replace waits for the lock this test holds, so it is running when the swap is asked.
    let lock = std::fs::File::create(home.join(".yi/drafts.lock"))?;
    lock.lock()?;
    let edit = json!({"id": "1", "at": 0, "cut": 5, "put": "é"});
    let file = json!({"path": "a.rs", "hash": hash(b"LIMIT\n"), "edits": [edit]});
    let edits = json!({"sessionId": app.session, "do": "apply", "files": [file]});
    app.client.send("edits", "_yi/edits", edits)?;
    let binary = crate::yi_bin::yi_command(&home);
    let swap = json!({"cwd": root, "binary": Path::new(binary.get_program())});
    let refused = app.client.request("swap", "_yi/worker_replace", swap)?;
    let why = refused["error"]["message"].as_str().unwrap_or_default();
    let running = "a replace or an undo over several files is running";
    assert!(why.contains(running), "{refused}");
    drop(lock);
    let made = app.client.read_until(|frame| frame["id"] == "edits")?;
    let made = made.last().ok_or("no answer")?;
    assert_eq!(made["result"]["files"][0]["state"], "made", "{made}");
    assert_eq!(std::fs::read_to_string(root.join("a.rs"))?, "é\n");
    Ok(())
}

/// Dies with the terminal's pane replacing a line that was dropped, sending the replace twice,
/// losing its undo, or leaving the chat without the lines added to it.
#[test]
fn the_terminal_finds_replaces_puts_back_and_adds_to_the_chat() -> TestResult {
    let dir = Scratch::new("yi-search-pane")?;
    dir.home()?;
    let root = dir.join("repo");
    atlas(&root)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let script = "wait-frame 8000 no sessions for this root\n\
         key alt-n\n\
         wait-frame 8000 ask below\n\
         key alt-f\n\
         wait-frame 8000 Type what to find in this folder.\n\
         type LIMIT\n\
         wait-frame 8000 matches · 6 files\n\
         key tab\n\
         type UPLOAD_LIMIT\n\
         key tab\n\
         key tab\n\
         type target, *.lock\n\
         key tab\n\
         key space\n\
         wait-frame 8000 6 matches · 4 files\n\
         wait-frame 8000 replace 6\n\
         key down\n\
         key space\n\
         wait-frame 8000 5 of 6 chosen · 3 files\n\
         key down\n\
         key down\n\
         key down\n\
         key down\n\
         wait-frame 8000 self.tokens = LIMIT;\n\
         snap chosen\n\
         key r\n\
         wait-frame 8000 Replaced 5 in 3 files\n\
         wait-frame 8000 self.tokens = UPLOAD_LIMIT;  \n\
         key r\n\
         snap replaced\n\
         key u\n\
         wait-frame 8000 Put back 5 in 3 files\n\
         wait-frame 8000 @ add to chat\n\
         key @\n\
         wait-frame 8000 tests/upload.rs#L14 assert_eq!(sent, LIMIT);\n\
         snap added\n\
         quit\n";
    let frames = dir.join("frames");
    let frames = frames.display().to_string();
    let extra = ["--frames", &frames, "--size", "150x46"];
    let limits = root.join("src/middleware/rate_limit.rs");
    let before = std::fs::read_to_string(&limits)?;
    crate::console_drive::run_console(&dir, &socket, &root, script, &extra)?;
    assert_eq!(std::fs::read_to_string(&limits)?, before);
    Ok(())
}

/// Dies with the palette finding no text, naming the wrong file or line, opening nothing on Enter,
/// or dropping the words on the way to the Search pane.
#[test]
fn the_palette_finds_a_line_opens_it_and_hands_its_words_to_the_search_pane() -> TestResult {
    let dir = Scratch::new("yi-search-palette")?;
    dir.home()?;
    let root = dir.join("repo");
    atlas(&root)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let script = "wait-frame 8000 no sessions for this root\n\
         key alt-n\n\
         wait-frame 8000 ask below\n\
         key alt-/\n\
         wait-frame 8000 commands, chats, text in files\n\
         type per_user\n\
         wait-frame 8000 search files for per_user\n\
         wait-frame 8000 upload.rs:24  .layer(RateLimit::per_user(LIMIT))\n\
         snap found\n\
         key down\n\
         key enter\n\
         wait-frame 8000 Router::new()\n\
         snap opened\n\
         key alt-/\n\
         type LIMIT\n\
         wait-frame 8000 matches · 6 files\n\
         key enter\n\
         wait-frame 8000 replace  nothing\n\
         quit\n";
    let frames = dir.join("frames");
    let frames = frames.display().to_string();
    let extra = ["--frames", &frames, "--size", "150x46"];
    crate::console_drive::run_console(&dir, &socket, &root, script, &extra)?;
    Ok(())
}
