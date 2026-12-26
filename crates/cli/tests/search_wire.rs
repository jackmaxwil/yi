//! `_yi/search` and `_yi/edits` through the built binary: the recorded exchange every app replays,
//! and two clients of one server searching and replacing at once.
use std::error::Error;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use yi_types::draft::hash;

use crate::daemon::spawn_daemon;
use crate::scratch::Scratch;
use crate::serve_daemon::DaemonClient;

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
         wait-frame 8000 ask below, or start with\n\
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
         wait-frame 8000 6 matches · 4 files\n\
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
