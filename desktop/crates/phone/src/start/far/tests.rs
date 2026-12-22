//! The phone joined to a recorded far host: Files, Code and Changes filled over the wire, checked
//! against git run in the host's checkout, made again here from the recorder's own recipe.

mod direct;
mod terminal;

use std::collections::BTreeSet;
use std::error::Error;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rune::{Env, Runtime};
use serde_json::{Value, json};
use yd_core::feed::{CHANGES, FILES, FOLDERS, FeedStatus, SourceCmd, Table};
use yd_core::ids::{FeedId, Millis, RowId, ThreadId};
use yd_core::model::Model;
use yd_core::msg::Msg;
use yd_core::reduce::threads::Run;
use yd_core::reduce::turns::{CallId, ToolCall};
use yd_core::row::{Row, Rows};
use yd_core::wire::client::{Link, Stream};
use yd_core::wire::event::{Down, WireEvent};
use yd_ui::shown;
use yd_ui::win::{Win, dispatch};

use crate::root::tests::press;
use crate::root::{MAIN, init, poll, view};
use crate::start;

pub(super) type Check = Result<(), Box<dyn Error>>;

/// Written by `tools/fixtures/far_sources.py` against `yi serve` on `faux/faux-1`.
const FILES_RECORDED: &str = include_str!("../../../../../fixtures/wire/far-sources.jsonl");
const CHANGES_RECORDED: &str = include_str!("../../../../../fixtures/wire/far-changes.jsonl");
/// The commit `main` is at in the recorded files project, as `_yi/branch_diff` named it.
const BASE: &str = "7201399a";
const DATE: &str = "2026-12-01T12:00:00Z";
const PATIENCE: Duration = Duration::from_secs(20);
const LINES: [&str; 10] = [
    "line 1", "line 2", "line 3", "line 4", "line 5", "line 6", "line 7", "line 8", "line 9",
    "line 10",
];

/// `git` in `at` as the recorder ran it, with no config of this machine's.
fn git(at: &Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a test makes the host's checkout again"
    )]
    let out = Command::new("/usr/bin/git")
        .arg("-C")
        .arg(at)
        .args([
            "-c",
            "user.name=far",
            "-c",
            "user.email=far@example.invalid",
        ])
        .args(args)
        .env("GIT_AUTHOR_DATE", DATE)
        .env("GIT_COMMITTER_DATE", DATE)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git {args:?} failed: {said}").into());
    }
    Ok(String::from_utf8(out.stdout)?)
}

fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/far-scratch");
    let at = work.join(name);
    if at.exists() {
        std::fs::remove_dir_all(&at)?;
    }
    std::fs::create_dir_all(&at)?;
    Ok(at)
}

/// The recorder's files project: `rate-limit` committed on `main`, then edits left loose.
fn files_project(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let at = scratch(name)?.join("far-sources");
    std::fs::create_dir_all(at.join("src"))?;
    std::fs::create_dir_all(at.join("docs"))?;
    let write = |path: &str, text: &str| std::fs::write(at.join(path), text);
    git(&at, &["init", "-q", "-b", "main"])?;
    write(".gitignore", "target/\n")?;
    write("README", "seed\n")?;
    write("src/lib.rs", "pub fn one() -> u32 {\n    1\n}\n")?;
    write("docs/old.md", "# Old\n\ngone soon\n")?;
    git(&at, &["add", "-A"])?;
    git(&at, &["commit", "-qm", "Seed"])?;
    git(&at, &["checkout", "-qb", "rate-limit"])?;
    write(
        "src/lib.rs",
        "pub fn one() -> u32 {\n    2\n}\n\npub mod limit;\n",
    )?;
    write("src/limit.rs", "pub const PER_MINUTE: u32 = 60;\n")?;
    std::fs::remove_file(at.join("docs/old.md"))?;
    write("docs/read me.md", "Uploads are limited.\n")?;
    write("docs/.gitignore", "drafts/\n")?;
    let notes = (0..2_280).map(|n| format!("line {n:05}: rate limits é\n"));
    let notes: String = ["# The log\n".to_owned()]
        .into_iter()
        .chain(notes)
        .collect();
    write("notes.txt", &notes)?;
    git(&at, &["add", "-A"])?;
    git(&at, &["commit", "-qm", "Limit uploads"])?;
    write("README", "seed\nand more\n")?;
    write("scratch.txt", "loose\n")?;
    std::fs::create_dir_all(at.join("target"))?;
    write("target/junk.o", "x")?;
    std::fs::create_dir_all(at.join("docs/drafts"))?;
    write("docs/drafts/wip.md", "not yet\n")?;
    Ok(at)
}

/// The recorder's changes project: renames, a copy, a binary, names git quotes or spells with
/// ` => ` or braces, and loose edits.
fn changes_project(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let at = scratch(name)?.join("far-changes");
    std::fs::create_dir_all(at.join("src"))?;
    std::fs::create_dir_all(at.join("docs"))?;
    let write = |path: &str, text: &str| std::fs::write(at.join(path), text);
    let lines = |five: &str, more: &str| {
        let body = LINES.map(|line| if line == "line 5" { five } else { line });
        [body.join("\n").as_str(), "\n", more].concat()
    };
    let kept = lines("line 5", "").replace("line", "kept");
    std::fs::create_dir_all(at.join("d{1}"))?;
    git(&at, &["init", "-q", "-b", "main"])?;
    git(&at, &["config", "diff.renames", "copies"])?;
    write("src/a.rs", &lines("line 5", ""))?;
    write("src/same.rs", "unchanged\n")?;
    write("src/keep.rs", &kept)?;
    write("d{1}/x.txt", &lines("line 5", "").replace("line", "row"))?;
    std::fs::write(at.join("pic.bin"), [0u8, 1, 2, 0])?;
    write("docs/naïve.txt", "hi\n")?;
    git(&at, &["add", "-A"])?;
    git(&at, &["commit", "-qm", "Seed"])?;
    git(&at, &["checkout", "-qb", "topic"])?;
    git(&at, &["mv", "src/a.rs", "src/b.rs"])?;
    write("src/b.rs", &lines("line five", ""))?;
    git(&at, &["mv", "src/same.rs", "src/moved.rs"])?;
    write("café.md", "neu\n")?;
    git(&at, &["mv", "d{1}/x.txt", "d{1}/y.txt"])?;
    write("src/copy.rs", &kept)?;
    write("src/keep.rs", &[kept.as_str(), "kept 11\n"].concat())?;
    write("a => b", "odd\n")?;
    std::fs::write(at.join("pic.bin"), [0u8, 3, 4, 0])?;
    write("docs/naïve.txt", "hi\nbye\n")?;
    git(&at, &["add", "-A"])?;
    git(&at, &["commit", "-qm", "Rename and add"])?;
    write("src/b.rs", &lines("line five", "line 11\n"))?;
    write("loose.txt", "untracked\n")?;
    Ok(at)
}

/// A call's params without the session it names: a test's session is not the recorded one.
fn unsessioned(params: &Value) -> Value {
    let mut params = params.clone();
    if let Some(params) = params.as_object_mut() {
        params.remove("sessionId");
    }
    params
}

/// The recorded host over a socket pair: `initialize`, then each call answered as the recording
/// answered the same call, in whatever order it comes. What it was asked is kept.
#[derive(Clone)]
pub(super) struct Host {
    hello: Value,
    answers: Arc<Vec<(Value, Value)>>,
    far: Option<String>,
    heard: Arc<Mutex<Vec<Value>>>,
    /// While set, every `_yi/read` is refused: the host failing a read, then answering again.
    pub(super) refusing: Arc<AtomicBool>,
    /// The next call of the method named goes as the fault says, once: a link that falls, or no answer.
    pub(super) fault: Arc<Mutex<Option<(&'static str, Fault)>>>,
    /// While set, the host knows no `_yi/read`, `_yi/branch_diff` or `_yi/folders`: a Yi older
    /// than the phone.
    pub(super) old: Arc<AtomicBool>,
}

#[derive(Clone, Copy)]
pub(super) enum Fault {
    Drop,
    Silent,
}

impl Host {
    pub(super) fn recorded(
        recording: &str,
        at: &Path,
        far: Option<&str>,
    ) -> Result<Self, Box<dyn Error>> {
        let text = recording.replace("$PROJECT", &at.display().to_string());
        let frames = text.lines().map(|line| {
            let row: Value = serde_json::from_str(line)?;
            Ok((row["dir"] == "send", row["frame"].clone()))
        });
        let frames = frames.collect::<Result<Vec<_>, serde_json::Error>>()?;
        let answer = |id: &Value| {
            let found = frames
                .iter()
                .find(|(sent, f)| !sent && f["id"] == *id && f.get("method").is_none());
            found.map(|(_, frame)| frame.clone())
        };
        let calls = frames.iter().filter(|(sent, _)| *sent);
        let answers = calls.filter_map(|(_, call)| {
            let asked = json!({"method": call["method"], "params": unsessioned(&call["params"])});
            Some((asked, answer(&call["id"])?))
        });
        let mut answers: Vec<(Value, Value)> = answers.collect();
        let hello = answers.remove(0).1;
        Ok(Self {
            hello,
            answers: Arc::new(answers),
            far: far.map(str::to_owned),
            heard: Arc::default(),
            refusing: Arc::default(),
            fault: Arc::default(),
            old: Arc::default(),
        })
    }

    /// The session the recording made, from its `session/new` answer.
    pub(super) fn session(&self) -> Option<ThreadId> {
        let made = self
            .answers
            .iter()
            .find_map(|(_, answer)| answer.pointer("/result/sessionId"));
        made.and_then(Value::as_str).map(ThreadId::new)
    }

    /// Answers `call` with `result` instead of what the recording holds.
    fn with(mut self, method: &str, params: Value, result: Value) -> Self {
        let mut answers = (*self.answers).clone();
        let call = json!({"method": method, "params": params});
        answers.retain(|(asked, _)| *asked != call);
        answers.insert(0, (call, json!({"jsonrpc": "2.0", "result": result})));
        self.answers = Arc::new(answers);
        self
    }

    /// The next call of `method` goes as `fault` says, once.
    pub(super) fn fail_next(&self, method: &'static str, fault: Fault) {
        if let Ok(mut next) = self.fault.lock() {
            *next = Some((method, fault));
        }
    }

    fn take_fault(&self, method: &str) -> Option<Fault> {
        let mut next = self.fault.lock().ok()?;
        let (named, fault) = (*next)?;
        if named != method {
            return None;
        }
        *next = None;
        Some(fault)
    }

    pub(super) fn heard(&self) -> Vec<Value> {
        self.heard
            .lock()
            .map(|heard| heard.clone())
            .unwrap_or_default()
    }

    fn serve(&self, stream: &UnixStream) -> Option<()> {
        let mut to = stream.try_clone().ok()?;
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            let asked: Value = serde_json::from_str(&line).ok()?;
            if let Ok(mut heard) = self.heard.lock() {
                heard.push(asked.clone());
            }
            match self.take_fault(asked["method"].as_str().unwrap_or_default()) {
                Some(Fault::Drop) => return None,
                Some(Fault::Silent) => continue,
                None => {}
            }
            let method = asked["method"].as_str().unwrap_or_default();
            let recorded = self
                .answers
                .iter()
                .any(|(r, _)| r["method"] == asked["method"]);
            // A method the recording never asked is one an older Yi answers "unknown method"
            // for, as a daemon with no such verb (`_yi/commits`, `_yi/merge`) does.
            let unknown = !recorded && method != "initialize";
            if unknown
                || self.old.load(Ordering::SeqCst)
                    && matches!(method, "_yi/read" | "_yi/branch_diff" | "_yi/folders")
            {
                // An old daemon routes a call with no session to a session, as 0.1341.0 did.
                let error = match method {
                    "_yi/folders" => json!({"code": -32602, "message": "unknown sessionId"}),
                    _ => json!({"code": -32601, "message": format!("unknown method {method}")}),
                };
                let said = json!({"jsonrpc": "2.0", "id": asked["id"], "error": error});
                writeln!(to, "{said}").ok()?;
                continue;
            }
            if asked["method"] == "_yi/read" && self.refusing.load(Ordering::SeqCst) {
                let error = json!({"code": -32602, "message": "the host is busy"});
                let said = json!({"jsonrpc": "2.0", "id": asked["id"], "error": error});
                writeln!(to, "{said}").ok()?;
                continue;
            }
            let call = json!({"method": asked["method"], "params": unsessioned(&asked["params"])});
            let mut answer = match asked["method"].as_str() {
                Some("initialize") => self.hello.clone(),
                _ => match self.answers.iter().find(|(recorded, _)| *recorded == call) {
                    Some((_, answer)) => answer.clone(),
                    None => continue,
                },
            };
            answer["id"] = asked["id"].clone();
            writeln!(to, "{answer}").ok()?;
        }
        Some(())
    }
}

impl Link for Host {
    fn open(&mut self) -> Result<Stream, Down> {
        let failed = |error: std::io::Error| Down::Closed(error.to_string());
        let (ours, theirs) = UnixStream::pair().map_err(failed)?;
        let host = self.clone();
        std::thread::spawn(move || host.serve(&theirs));
        let (read, shut) = (
            ours.try_clone().map_err(failed)?,
            ours.try_clone().map_err(failed)?,
        );
        Ok(Stream {
            read: Box::new(read),
            write: Box::new(ours),
            close: Arc::new(move || drop(shut.shutdown(Shutdown::Both))),
        })
    }

    fn far(&self) -> Option<String> {
        self.far.clone()
    }
}

/// A session working in `folder`, as the host's `_yi/workdir` update names it.
pub(super) fn workdir(id: &ThreadId, folder: &Path) -> Msg {
    let update = json!({"sessionUpdate": "_yi/workdir", "cwd": folder, "lane": null});
    let params = json!({"sessionId": id.as_str(), "update": update});
    let line = json!({"jsonrpc": "2.0", "method": "session/update", "params": params});
    Msg::Wire(WireEvent::Line(line.to_string()))
}

/// The app at phone size joined to `host`, showing session `id` in `folder`.
fn joined(host: &Host, id: &ThreadId, folder: &Path) -> Result<Runtime<Win>, Box<dyn Error>> {
    let mut app = Runtime::new(init(), view, (390.0, 844.0), Env::new(true, 3.0));
    app.poll = Some(poll);
    app.frame(1.0 / 60.0);
    app.resolve_user_presence(Ok(()))?;
    start::connect(&mut app.state, Box::new(host.clone()), Arc::new(|| {}));
    until(&mut app, "the link is up", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    dispatch(&mut app.state, workdir(id, folder));
    shown::show(&mut app.state, id.clone());
    Ok(app)
}

pub(super) fn until(app: &mut Runtime<Win>, what: &str, done: impl Fn(&Model) -> bool) -> Check {
    let began = Instant::now();
    loop {
        app.update(|_, _| {});
        app.frame(1.0 / 60.0);
        if done(&app.state.hub.try_borrow()?.model) {
            return Ok(());
        }
        if began.elapsed() > PATIENCE {
            return Err(format!("never: {what}").into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Draws frames for a while, for a test that waits to see nothing more asked.
fn idle(app: &mut Runtime<Win>) {
    for _ in 0..60 {
        app.update(|_, _| {});
        app.frame(1.0 / 60.0);
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(super) fn rows(table: Option<&Table>) -> Vec<Row> {
    let table = table
        .into_iter()
        .flat_map(|t| (0..t.len()).filter_map(|at| t.get(at)));
    table.cloned().collect()
}

fn find(model: &Model, feed: FeedId, id: &str) -> Option<Row> {
    model.tables.get(feed)?.find(&RowId::new(id)).cloned()
}

fn read(app: &mut Runtime<Win>, path: &str) {
    let ask = SourceCmd::Read(PathBuf::from(path));
    dispatch(&mut app.state, Msg::Source(FILES, ask));
}

/// How many times `heard` asked for `address`, by `_yi/read` from `offset` when one is named.
fn asked(heard: &[Value], address: &str, offset: Option<u64>) -> usize {
    let same = |call: &&Value| {
        call["params"]["address"] == address
            && offset.is_none_or(|from| call["params"]["offset"] == from)
    };
    heard.iter().filter(same).count()
}

fn diffs(heard: &[Value]) -> usize {
    heard
        .iter()
        .filter(|call| call["method"] == "_yi/branch_diff")
        .count()
}

/// Each file `git diff` names over `range`, read with `-z` so no name is quoted:
/// `(old, new, added, removed, letter)`.
type Truth = Vec<(String, String, String, String, String)>;

fn truth(at: &Path, range: &[&str]) -> Result<Truth, Box<dyn Error>> {
    let numstat = git(
        at,
        &[["diff", "-z", "--numstat"].as_slice(), range].concat(),
    )?;
    let status = git(
        at,
        &[["diff", "-z", "--name-status"].as_slice(), range].concat(),
    )?;
    let (mut counts, mut fields) = (Vec::new(), numstat.split('\0'));
    while let Some(head) = fields.next().filter(|head| !head.is_empty()) {
        let mut cells = head.splitn(3, '\t');
        let (added, removed) = (cells.next().unwrap_or(""), cells.next().unwrap_or(""));
        let (old, new) = match cells.next().filter(|path| !path.is_empty()) {
            Some(path) => (path.to_owned(), path.to_owned()),
            None => (
                fields.next().unwrap_or("").to_owned(),
                fields.next().unwrap_or("").to_owned(),
            ),
        };
        counts.push((old, new, added.to_owned(), removed.to_owned()));
    }
    let mut letters = status.split('\0').filter(|field| !field.is_empty());
    let mut files = Vec::new();
    for (old, new, added, removed) in counts {
        let letter = letters.next().unwrap_or("?");
        let paths = if letter.starts_with(['R', 'C']) { 2 } else { 1 };
        letters.nth(paths - 1);
        files.push((
            old,
            new,
            added,
            removed,
            letter.get(..1).unwrap_or("?").to_owned(),
        ));
    }
    Ok(files)
}

/// Holds Changes rows to `git diff` over `range` in `at`, a row a file with its counts, letter and
/// patch. A `spelled` answer has no `-z` forms, so files git's display spelling bends are let be.
fn matches_git(rows: &[Row], at: &Path, range: &[&str], spelled: bool) -> Check {
    let files = truth(at, range)?;
    assert!(!files.is_empty(), "git names no change");
    let bent = |old: &str, new: &str, added: &str| {
        let odd = |name: &str| name.contains(['{', '}']) || name.contains(" => ");
        spelled && (odd(old) || odd(new) || added == "-")
    };
    for (old, new, added, removed, letter) in &files {
        if bent(old, new, added) {
            continue;
        }
        let id = ["change:", new].concat();
        let row = rows.iter().find(|row| row.id.as_str() == id);
        let row = row.ok_or(format!("no change row for {new}"))?;
        let counts = (row.words("added"), row.words("removed"));
        let binary = added == "-";
        let (added, removed) = if binary {
            ("binary", "0")
        } else {
            (added.as_str(), removed.as_str())
        };
        assert_eq!(counts, (Some(added), Some(removed)), "{new}");
        assert_eq!(row.words("status"), Some(letter.as_str()), "{new}");
        let mut args = vec!["diff", "--no-color"];
        args.extend(range);
        args.push("--");
        args.extend(if old == new {
            vec![new.as_str()]
        } else {
            vec![old.as_str(), new.as_str()]
        });
        let mut patch = git(at, &args)?;
        if letter == "C" {
            // Git names the copy's source too, with that file's own edit: the copy's block alone.
            let to = format!("\ncopy to {new}\n");
            let blocks = patch
                .split_inclusive('\n')
                .fold(Vec::<String>::new(), |mut all, line| {
                    match all.last_mut() {
                        Some(block) if !line.starts_with("diff --git ") => block.push_str(line),
                        _ => all.push(line.to_owned()),
                    }
                    all
                });
            patch = blocks
                .into_iter()
                .find(|block| block.contains(&to))
                .unwrap_or_default();
        }
        assert_eq!(row.words("patch"), Some(patch.as_str()), "{new}");
    }
    if !spelled {
        assert_eq!(
            rows.len(),
            files.len() + 1,
            "a row a file, and the repo row"
        );
    }
    Ok(())
}

/// Dies when the tree or a file's text differs from what git and the disk say on the host: a
/// page boundary inside a character, a name with a space, a nested `.gitignore` not read.
#[test]
fn a_far_hosts_files_and_changes_are_what_git_says_on_the_host() -> Check {
    let at = files_project("journey")?;
    let base = git(&at, &["rev-parse", "--short=8", "main"])?;
    assert_eq!(base.trim(), BASE, "the checkout is not the one recorded");
    let host = Host::recorded(FILES_RECORDED, &at, Some("studio"))?;
    let id = host.session().ok_or("no session recorded")?;
    let mut app = joined(&host, &id, &at)?;
    for path in [
        "notes.txt",
        "docs/read me.md",
        "missing.txt",
        "../outside.txt",
    ] {
        read(&mut app, path);
    }
    until(&mut app, "every read is answered", |model| {
        let has =
            |id: &str, cell| find(model, FILES, id).is_some_and(|row| row.get(cell).is_some());
        has("file:notes.txt", "text")
            && has("file:docs/read me.md", "text")
            && has("file:missing.txt", "error")
            && has("file:../outside.txt", "error")
            && rows(model.tables.get(CHANGES)).len() > 1
    })?;
    read(&mut app, "notes.txt");
    until(&mut app, "the kept file is checked", |_| {
        asked(&host.heard(), "local://notes.txt", Some(61_570)) == 1
    })?;
    idle(&mut app);
    let heard = host.heard();
    assert_eq!(
        asked(&heard, "local://notes.txt", Some(1)),
        1,
        "an unchanged file is not read again"
    );
    assert_eq!(
        asked(&heard, "local://notes.txt", Some(51_200)),
        1,
        "the cut row says where to page on"
    );
    assert_eq!(asked(&heard, "local://.", None), 1, "one walk");
    assert!(
        !heard
            .iter()
            .any(|call| call.to_string().contains("outside")),
        "a path outside was sent"
    );
    let hub = app.state.hub.try_borrow()?;
    let model = &hub.model;

    let notes = find(model, FILES, "file:notes.txt").ok_or("no notes row")?;
    let whole = std::fs::read_to_string(at.join("notes.txt"))?;
    assert_eq!(
        notes.words("text"),
        Some(whole.as_str()),
        "the pages joined are the file"
    );
    assert_eq!(notes.get("truncated"), None);
    let spaced = find(model, FILES, "file:docs/read me.md").ok_or("no spaced row")?;
    assert_eq!(spaced.words("text"), Some("Uploads are limited.\n"));
    let missing = find(model, FILES, "file:missing.txt").ok_or("no missing row")?;
    let refused = format!(
        "the server refused: local://missing.txt: not found: {}/missing.txt (-32602)",
        at.display()
    );
    assert_eq!(missing.words("error"), Some(refused.as_str()));
    let outside = find(model, FILES, "file:../outside.txt").ok_or("no outside row")?;
    assert_eq!(
        outside.words("error"),
        Some("the path is outside the working folder")
    );

    let files = rows(model.tables.get(FILES));
    let kind = |kind: &str| -> BTreeSet<String> {
        let of = files.iter().filter(|row| row.words("kind") == Some(kind));
        of.map(|row| row.id.as_str().to_owned()).collect()
    };
    let seen = git(
        &at,
        &["ls-files", "--cached", "--others", "--exclude-standard"],
    )?;
    let seen: BTreeSet<String> = seen.lines().map(str::to_owned).collect();
    assert_eq!(
        kind("file"),
        seen,
        "the tree is what git sees, both .gitignores read"
    );
    assert_eq!(
        kind("folder"),
        BTreeSet::from(["docs".to_owned(), "src".to_owned()])
    );
    let top = "the top folder: 1 hidden by the host's rules, such as a repository's .git";
    let tree = find(model, FILES, "tree").ok_or("no tree row")?;
    assert_eq!(
        tree.words("cut"),
        Some(top),
        "the host's count is shown whole"
    );

    let changes = rows(model.tables.get(CHANGES));
    matches_git(&changes, &at, &[BASE], false)?;
    let repo = find(model, CHANGES, "repo").ok_or("no repo row")?;
    assert_eq!(repo.words("base"), Some(BASE));
    let held = "with uncommitted edits · 1 untracked file not shown";
    assert_eq!(repo.words("commit"), Some(held));
    Ok(())
}

/// Dies when a turn that wrote is not read again once it ends (its end stamped by either clock),
/// when one that only read is, or when the link coming back leaves the feeds as they were.
#[test]
fn a_turn_that_wrote_and_a_link_back_up_read_the_host_again() -> Check {
    let at = files_project("turn")?;
    let host = Host::recorded(FILES_RECORDED, &at, Some("studio"))?;
    let id = host.session().ok_or("no session recorded")?;
    let mut app = joined(&host, &id, &at)?;
    until(&mut app, "the changes arrive", |model| {
        rows(model.tables.get(CHANGES)).len() > 1
    })?;
    idle(&mut app);
    let walks = |host: &Host| asked(&host.heard(), "local://.", None);
    assert_eq!((walks(&host), diffs(&host.heard())), (1, 1));
    // The host's clock runs an hour ahead: `edit` is stamped by it, `write` by this app, later.
    let ahead = 3_600_000;
    let turns = [("read", ahead, 0), ("edit", ahead, 1), ("write", 0, 2)];
    for (name, skew, reads) in turns {
        {
            let mut hub = app.state.hub.try_borrow_mut()?;
            let ended = Millis(hub.model.now.0.saturating_add(skew));
            let thread = hub.model.wire.threads.get_mut(&id).ok_or("no thread")?;
            let transcript = &mut thread.transcript;
            transcript.ends = transcript.ends.saturating_add(1);
            let call = ToolCall {
                id: CallId::new(name),
                name: name.to_owned(),
                ended: Some(ended),
                order: transcript.ends,
                ..ToolCall::default()
            };
            if name != "read" {
                transcript.wrote = transcript.ends;
            }
            transcript.tools.insert(call.id.clone(), call);
            thread.state = Run::Idle { stop: None };
        }
        idle(&mut app);
        assert_eq!(
            (walks(&host), diffs(&host.heard())),
            (1 + reads, 1 + reads),
            "{name}"
        );
    }
    let at_ = Millis(0);
    dispatch(
        &mut app.state,
        Msg::Wire(WireEvent::Down {
            at: at_,
            why: Down::NoServer,
        }),
    );
    idle(&mut app);
    let up = WireEvent::Up {
        at: at_,
        server: String::new(),
        latency: None,
    };
    dispatch(&mut app.state, Msg::Wire(up));
    until(&mut app, "the link back up reads again", |_| {
        diffs(&host.heard()) == 4
    })?;
    Ok(())
}

/// Dies when showing a session in another folder walks the old folder for it first, then the new.
#[test]
fn a_session_in_another_folder_is_walked_once() -> Check {
    let at = files_project("switch")?;
    let other = scratch("switch-other")?;
    let host = Host::recorded(FILES_RECORDED, &at, Some("studio"))?;
    let id = host.session().ok_or("no session recorded")?;
    let mut app = joined(&host, &id, &at)?;
    until(&mut app, "the first walk", |_| {
        asked(&host.heard(), "local://.", None) == 1
    })?;
    idle(&mut app);
    let second = ThreadId::new("01a26400-0000-7000-8000-000000000002");
    dispatch(&mut app.state, workdir(&second, &other));
    if let Ok(mut hub) = app.state.hub.try_borrow_mut() {
        shown::pick(&mut hub, MAIN, second.clone());
    }
    idle(&mut app);
    let heard = host.heard();
    let walked = heard.iter().filter(|call| {
        call["params"]["address"] == "local://." && call["params"]["sessionId"] == second.as_str()
    });
    assert_eq!(walked.count(), 1, "the new session's folder is walked once");
    Ok(())
}

/// Dies with Files and Changes refused on a phone joined to this Mac's own daemon, as the
/// simulator is: the daemon sends a phone its files whichever link the phone came in on.
#[test]
fn a_local_link_reads_files_and_changes_from_its_daemon() -> Check {
    let at = files_project("local")?;
    let host = Host::recorded(FILES_RECORDED, &at, None)?;
    let id = host.session().ok_or("no session recorded")?;
    let mut app = joined(&host, &id, &at)?;
    until(&mut app, "files and changes are read", |model| {
        rows(model.tables.get(FILES)).len() > 1 && rows(model.tables.get(CHANGES)).len() > 1
    })?;
    assert!(host.heard().iter().any(|call| call["method"] == "_yi/read"));
    let hub = app.state.hub.try_borrow()?;
    assert_eq!(hub.model.wire.far, None, "still this Mac's own daemon");
    Ok(())
}

/// Dies with "the server did not answer in time" over Changes: a host whose worker was still
/// starting when the first diff was asked is asked again, and its answer fills the panel.
#[test]
fn a_diff_the_host_answered_late_is_asked_again() -> Check {
    let at = files_project("late")?;
    let host = Host::recorded(FILES_RECORDED, &at, None)?;
    host.fail_next("_yi/branch_diff", Fault::Silent);
    let id = host.session().ok_or("no session recorded")?;
    let mut app = joined(&host, &id, &at)?;
    until(
        &mut app,
        "the changes are read on the second ask",
        |model| rows(model.tables.get(CHANGES)).len() > 1,
    )?;
    assert_eq!(
        diffs(&host.heard()),
        2,
        "asked once more, not again and again"
    );
    Ok(())
}

/// Dies with "the server refused: unknown method _yi/read (-32601)" over Files and Changes: a
/// host whose Yi predates the phone's reads says so, and what to do, in words.
#[test]
fn a_host_too_old_to_read_says_to_update_its_yi() -> Check {
    let at = files_project("old")?;
    let host = Host::recorded(FILES_RECORDED, &at, None)?;
    host.old.store(true, Ordering::SeqCst);
    let id = host.session().ok_or("no session recorded")?;
    let mut app = joined(&host, &id, &at)?;
    let said = |model: &Model, feed| match model.tables.get(feed).map(|t| t.status().clone()) {
        Some(FeedStatus::Error(why)) => Some(why),
        _ => None,
    };
    until(&mut app, "both feeds fail", |model| {
        said(model, FILES).is_some() && said(model, CHANGES).is_some()
    })?;
    app.update(|win, _| dispatch(win, Msg::Source(FOLDERS, SourceCmd::Root("".into()))));
    until(&mut app, "the folders fail", |model| {
        said(model, FOLDERS).is_some()
    })?;
    let hub = app.state.hub.try_borrow()?;
    for feed in [FILES, CHANGES, FOLDERS] {
        let why = said(&hub.model, feed).unwrap_or_default();
        assert_eq!(
            why,
            "Yi on this Mac is older than this app: update it there to use this"
        );
    }
    Ok(())
}

/// Dies with a panel listed as served that no far source fills: All would offer a tile that only
/// ever fails.
#[test]
fn every_panel_a_phone_says_its_host_serves_has_a_source() {
    for (kind, feed) in super::SERVED {
        assert!(
            super::source(feed).is_some(),
            "{kind:?} reads {feed:?}, which nothing fills"
        );
    }
}

/// Dies with Browser greyed on a phone's All, or a typed address that never reaches the host:
/// the page lives on the host, which draws it for the phone.
#[test]
fn a_phone_opens_browser_from_all_and_the_host_opens_the_page() -> Check {
    let at = files_project("browser")?;
    let host = Host::recorded(FILES_RECORDED, &at, Some("studio"))?;
    let id = host.session().ok_or("no session recorded")?;
    let mut app = joined(&host, &id, &at)?;
    press(&mut app, "narrow.bar.all")?;
    press(&mut app, "narrow.all.web")?;
    press(&mut app, ".address.input")?;
    app.key(rune::KeyEvent::from(rune::Key::Text(
        "https://example.com/".into(),
    )));
    app.key(rune::KeyEvent::from(rune::Key::Enter));
    until(&mut app, "the host is asked to open the page", |_| {
        let heard = host.heard();
        heard.iter().any(|call| {
            call["method"] == "_yi/page_open" && call["params"]["url"] == "https://example.com/"
        })
    })?;
    Ok(())
}

/// Dies with VMs greyed on a phone, or its list not what a Mac's shows: no machine host until
/// one is named in Settings, then the named adapter's rows.
#[test]
fn a_phone_lists_vms_as_the_macs_machines_adapter_does() -> Check {
    use yd_core::command::tools::remote::NO_HOST;
    use yd_core::feed::VMS;
    use yd_core::ids::SettingKey;
    use yd_core::settings::schema::SettingValue;
    use yd_core::settings::store::SettingsMsg;

    let at = files_project("vms")?;
    let host = Host::recorded(FILES_RECORDED, &at, Some("studio"))?;
    let id = host.session().ok_or("no session recorded")?;
    let mut app = joined(&host, &id, &at)?;
    press(&mut app, "narrow.bar.all")?;
    press(&mut app, "narrow.all.vms")?;
    until(&mut app, "VMs says no machine host is named", |model| {
        model.tables.get(VMS).map(Table::status) == Some(&FeedStatus::Error(NO_HOST.to_owned()))
    })?;
    let recorded = Some(SettingValue::Text("recorded".into()));
    let named = SettingsMsg::Set(SettingKey::fixed(yd_panes::remote::pane::ADAPTER), recorded);
    dispatch(&mut app.state, Msg::Settings(named));
    until(&mut app, "the recorded machines are listed", |model| {
        !rows(model.tables.get(VMS)).is_empty()
    })?;
    Ok(())
}

/// Dies with Remote desktop greyed on a phone, its screen asked before the pane holds one ("no
/// pane shows this page"), or the recorded machine's picture never drawn.
#[test]
fn a_phone_shows_the_recorded_machines_screen_in_remote_desktop() -> Check {
    use yd_core::feed::REMOTE;
    use yd_core::ids::SettingKey;
    use yd_core::settings::schema::SettingValue;
    use yd_core::settings::store::SettingsMsg;

    let at = files_project("remote")?;
    let host = Host::recorded(FILES_RECORDED, &at, Some("studio"))?;
    let id = host.session().ok_or("no session recorded")?;
    let mut app = joined(&host, &id, &at)?;
    let recorded = Some(SettingValue::Text("recorded".into()));
    let named = SettingsMsg::Set(SettingKey::fixed(yd_panes::remote::pane::ADAPTER), recorded);
    dispatch(&mut app.state, Msg::Settings(named));
    press(&mut app, "narrow.bar.all")?;
    press(&mut app, "narrow.all.remote")?;
    until(
        &mut app,
        "the recorded machine's screen is drawn",
        |model| {
            let table = model.tables.get(REMOTE);
            table.map(Table::status) == Some(&FeedStatus::Live) && !rows(table).is_empty()
        },
    )?;
    Ok(())
}

/// Dies with Plugins or Script greyed on a phone, or a plugin in the phone's own folder never
/// listed or run: a phone runs its own plugins as Desktop runs its own.
#[test]
fn a_phone_lists_and_runs_its_own_plugin_as_the_mac_does() -> Check {
    use yd_panes::script_pane::pane::library::FEED as PLUGINS;
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../panes/src/script_pane/pane/fixtures");
    let at = files_project("plugins")?;
    let plugin = at.join("kept/panes/queue-depth");
    std::fs::create_dir_all(&plugin)?;
    for file in ["plugin.json", "pane.js"] {
        std::fs::copy(fixtures.join(file), plugin.join(file))?;
    }
    let host = Host::recorded(FILES_RECORDED, &at, Some("studio"))?;
    let id = host.session().ok_or("no session recorded")?;
    let mut app = joined(&host, &id, &at)?;
    crate::start::keep_settings_at(&app.state, &at.join("kept"));
    press(&mut app, "narrow.bar.all")?;
    press(&mut app, "narrow.all.plugins")?;
    until(&mut app, "the phone's own plugin is listed", |model| {
        let table = model.tables.get(PLUGINS);
        (0..rows(table).len())
            .filter_map(|at| table?.get(at))
            .any(|row| row.words("name") == Some("queue-depth"))
    })?;
    press(&mut app, "narrow.bar.all")?;
    press(&mut app, "narrow.all.script")?;
    for _ in 0..30 {
        app.frame(1.0 / 60.0);
    }
    let texts: Vec<String> = app
        .elements()
        .iter()
        .filter_map(|e| e.text.clone())
        .collect();
    assert!(
        texts.iter().any(|text| text == "Waiting"),
        "the plugin's view: {texts:?}"
    );
    Ok(())
}
