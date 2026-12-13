//! The phone joined to a recorded far host: Files, Code and Changes filled over the wire, checked
//! against git run in the host's checkout, made again here from the recorder's own recipe.

use std::collections::BTreeSet;
use std::error::Error;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use rune::{Env, Runtime};
use serde_json::Value;
use yd_core::feed::{CHANGES, FILES, FeedStatus, LSP, SourceCmd, Table};
use yd_core::ids::{RowId, ThreadId};
use yd_core::model::Model;
use yd_core::msg::Msg;
use yd_core::row::{Row, Rows, Value as Cell};
use yd_core::wire::client::{Link, Stream};
use yd_core::wire::event::{Down, WireEvent};
use yd_ui::shown;
use yd_ui::win::{Win, dispatch};

use crate::root::{init, poll, view};
use crate::start::{self, FAR};

pub(super) type Check = Result<(), Box<dyn Error>>;

/// Written by `tools/fixtures/far_sources.py` against `yi serve` on `faux/faux-1`.
const RECORDED: &str = include_str!("../../../../fixtures/wire/far-sources.jsonl");
const SESSION: &str = "01a2637f-0ba1-7ed2-8dba-14c781a35fc7";
/// The commit `main` is at in the recorded checkout, as `_yi/branch_diff` named it.
const BASE: &str = "7201399a";
const DATE: &str = "2026-12-01T12:00:00Z";
const PATIENCE: Duration = Duration::from_secs(20);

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

/// The recorder's project: `main` with a seed, then `rate-limit` with its changes committed.
fn project(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/far-scratch");
    let at = work.join(name).join("project");
    if at.exists() {
        std::fs::remove_dir_all(&at)?;
    }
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
    let notes = (0..2_280).map(|n| format!("line {n:05}: rate limits é\n"));
    write(
        "notes.txt",
        &["# The log\n".to_owned()]
            .into_iter()
            .chain(notes)
            .collect::<String>(),
    )?;
    git(&at, &["add", "-A"])?;
    git(&at, &["commit", "-qm", "Limit uploads"])?;
    std::fs::create_dir_all(at.join("target"))?;
    write("target/junk.o", "x")?;
    Ok(at)
}

/// The recorded host over a socket pair: `initialize`, then the session's own updates, then each
/// call answered as the recording answered the same call, in whatever order it comes.
#[derive(Clone)]
pub(super) struct Host {
    hello: Value,
    told: Vec<Value>,
    answers: Vec<(Value, Value)>,
    far: Option<String>,
    heard: Sender<Value>,
    /// While set, every `_yi/read` is refused: the host failing a read, then answering again.
    pub(super) refusing: Arc<AtomicBool>,
    /// Set once, the next `_yi/read` closes the connection unanswered: a link that falls.
    pub(super) dropping: Arc<AtomicBool>,
}

impl Host {
    fn recorded(at: &Path, far: Option<&str>) -> Result<(Self, Receiver<Value>), Box<dyn Error>> {
        Self::replay(RECORDED, at, far)
    }

    /// The host of any recording whose `$PROJECT` is `at`.
    pub(super) fn replay(
        recording: &str,
        at: &Path,
        far: Option<&str>,
    ) -> Result<(Self, Receiver<Value>), Box<dyn Error>> {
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
        let answers = calls.filter_map(|(_, call)| Some((call.clone(), answer(&call["id"])?)));
        let mut answers: Vec<(Value, Value)> = answers.collect();
        let hello = answers.remove(0).1;
        let told = frames
            .iter()
            .filter(|(sent, f)| !sent && f["method"] == "session/update");
        let (heard, said) = channel();
        let host = Self {
            hello,
            told: told.map(|(_, frame)| frame.clone()).collect(),
            answers,
            far: far.map(str::to_owned),
            heard,
            refusing: Arc::default(),
            dropping: Arc::default(),
        };
        Ok((host, said))
    }

    fn serve(&self, stream: &UnixStream) -> Option<()> {
        let mut to = stream.try_clone().ok()?;
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            let asked: Value = serde_json::from_str(&line).ok()?;
            self.heard.send(asked.clone()).ok();
            if asked["method"] == "_yi/read" && self.dropping.swap(false, Ordering::SeqCst) {
                return None;
            }
            if asked["method"] == "_yi/read" && self.refusing.load(Ordering::SeqCst) {
                let said = serde_json::json!({"jsonrpc": "2.0", "id": asked["id"], "error": {"code": -32602, "message": "the host is busy"}});
                writeln!(to, "{said}").ok()?;
                continue;
            }
            let same = |(call, _): &&(Value, Value)| {
                call["method"] == asked["method"] && call["params"] == asked["params"]
            };
            let (mut answer, told) = match asked["method"].as_str() {
                Some("initialize") => (self.hello.clone(), self.told.as_slice()),
                _ => match self.answers.iter().find(same) {
                    Some((_, answer)) => (answer.clone(), &[][..]),
                    None => continue,
                },
            };
            answer["id"] = asked["id"].clone();
            writeln!(to, "{answer}").ok()?;
            for frame in told {
                writeln!(to, "{frame}").ok()?;
            }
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

/// The app at phone size joined to `host`, showing the recorded session once the host names it.
fn joined(host: Host) -> Result<Runtime<Win>, Box<dyn Error>> {
    joined_as(host, SESSION, (390.0, 844.0))
}

/// The app of `size` joined to `host`, showing the session its recording made.
pub(super) fn joined_as(
    host: Host,
    session: &str,
    size: (f32, f32),
) -> Result<Runtime<Win>, Box<dyn Error>> {
    let mut app = Runtime::new(init(), view, size, Env::new(true, 3.0));
    app.poll = Some(poll);
    start::connect(&mut app.state, Box::new(host), Arc::new(|| {}));
    let id = ThreadId::new(session);
    until(&mut app, "the host names the session", |model| {
        model.wire.threads.contains_key(&id)
    })?;
    shown::show(&mut app.state, id);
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

pub(super) fn rows(table: Option<&Table>) -> Vec<Row> {
    let table = table
        .into_iter()
        .flat_map(|t| (0..t.len()).filter_map(|at| t.get(at)));
    table.cloned().collect()
}

fn find(model: &Model, feed: yd_core::ids::FeedId, id: &str) -> Option<Row> {
    model.tables.get(feed)?.find(&RowId::new(id)).cloned()
}

fn read(app: &mut Runtime<Win>, path: &str) {
    let ask = SourceCmd::Read(PathBuf::from(path));
    dispatch(&mut app.state, Msg::Source(FILES, ask));
}

/// Dies when the tree, a file's text or a change differs from what git and the disk say on the
/// host: a page boundary inside a character, a name with a space, a deleted file's letter.
#[test]
fn a_far_hosts_files_and_changes_are_what_git_says_on_the_host() -> Check {
    let at = project("journey")?;
    let base = git(&at, &["rev-parse", "--short=8", "main"])?;
    assert_eq!(base.trim(), BASE, "the checkout is not the one recorded");
    let (host, heard) = Host::recorded(&at, Some("studio"))?;
    let mut app = joined(host)?;
    for path in [
        "notes.txt",
        "docs/read me.md",
        "missing.txt",
        "../outside.txt",
    ] {
        read(&mut app, path);
    }
    until(&mut app, "the files and changes arrive", |model| {
        let text = |path| find(model, FILES, path).and_then(|row| row.words("text").map(str::len));
        let changed = rows(model.tables.get(CHANGES)).len();
        text("file:notes.txt").is_some() && text("file:docs/read me.md").is_some() && changed > 1
    })?;
    until(&mut app, "every read is answered", |model| {
        let error =
            |path| find(model, FILES, path).and_then(|row| row.words("error").map(str::len));
        error("file:missing.txt").is_some() && error("file:../outside.txt").is_some()
    })?;
    let hub = app.state.hub.try_borrow()?;
    let model = &hub.model;

    let notes = find(model, FILES, "file:notes.txt").ok_or("no notes row")?;
    let whole = std::fs::read_to_string(at.join("notes.txt"))?;
    assert_eq!(
        notes.words("text"),
        Some(whole.as_str()),
        "the pages joined are the file"
    );
    assert_eq!(
        notes.words("lines"),
        Some(whole.lines().count().to_string().as_str())
    );
    assert_eq!(notes.get("truncated"), None);
    let asked: Vec<Value> = heard.try_iter().collect();
    let paged = asked
        .iter()
        .filter(|call| call["params"]["address"] == "local://notes.txt");
    let offsets: Vec<u64> = paged
        .filter_map(|call| call["params"]["offset"].as_u64())
        .collect();
    // A refresh as the session is named may read the file again, from offset 1.
    assert!(
        offsets.starts_with(&[1, 51_200]),
        "the first page's cut row says where to page on: {offsets:?}"
    );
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
    assert!(
        !asked
            .iter()
            .any(|call| call.to_string().contains("outside")),
        "a path outside was sent"
    );

    let files = rows(model.tables.get(FILES));
    let kind = |kind: &str| -> BTreeSet<String> {
        let of = files.iter().filter(|row| row.words("kind") == Some(kind));
        of.map(|row| row.id.as_str().to_owned()).collect()
    };
    let tracked: BTreeSet<String> = git(&at, &["ls-files"])?
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        kind("file"),
        tracked,
        "the tree is what git sees, target/ left out"
    );
    assert_eq!(
        kind("folder"),
        BTreeSet::from(["docs".to_owned(), "src".to_owned()])
    );
    let cut = find(model, FILES, "tree").ok_or("no tree row")?;
    assert_eq!(cut.get("truncated"), Some(&Cell::Flag(true)));
    let hidden = ".: 6 of 7 entries listed · 1 behind this session's deny_read or the read gate";
    assert!(
        cut.words("cut")
            .is_some_and(|said| said.starts_with(hidden)),
        "{cut:?}"
    );

    let changes = rows(model.tables.get(CHANGES));
    let change = |path: &str| {
        changes
            .iter()
            .find(|row| row.id.as_str() == ["change:", path].concat())
    };
    let numstat = git(&at, &["diff", "--numstat", BASE, "HEAD"])?;
    let letters = git(&at, &["diff", "--name-status", BASE, "HEAD"])?;
    for (line, named) in numstat.lines().zip(letters.lines()) {
        let mut cells = line.splitn(3, '\t');
        let (added, removed, path) = (cells.next(), cells.next(), cells.next().ok_or(line)?);
        let row = change(path).ok_or(format!("no change row for {path}"))?;
        assert_eq!(
            (row.words("added"), row.words("removed")),
            (added, removed),
            "{path}"
        );
        assert_eq!(row.words("status"), named.split('\t').next(), "{path}");
        let patch = git(&at, &["diff", "--no-color", BASE, "HEAD", "--", path])?;
        assert_eq!(row.words("patch"), Some(patch.as_str()), "{path}");
    }
    assert_eq!(
        changes.len(),
        numstat.lines().count() + 1,
        "a row a file, and the repo row"
    );
    let repo = find(model, CHANGES, "repo").ok_or("no repo row")?;
    assert_eq!(repo.words("base"), Some(BASE));
    let wanted = Some(FeedStatus::Error(FAR.to_owned()));
    assert_eq!(
        model.tables.get(LSP).map(|t| t.status().clone()),
        wanted,
        "no far LSP"
    );
    Ok(())
}

/// Dies when a turn's end leaves Changes as it was before the turn, the agent's edits unseen.
#[test]
fn a_turns_end_asks_the_host_for_its_changes_again() -> Check {
    let at = project("turn")?;
    let (host, heard) = Host::recorded(&at, Some("studio"))?;
    let mut app = joined(host)?;
    until(&mut app, "the changes arrive", |model| {
        rows(model.tables.get(CHANGES)).len() > 1
    })?;
    let diffs = |heard: &Receiver<Value>| {
        heard
            .try_iter()
            .filter(|c| c["method"] == "_yi/branch_diff")
            .count()
    };
    assert_eq!(diffs(&heard), 1);
    for state in ["running", "idle"] {
        let update = serde_json::json!({"sessionUpdate": "state_update", "state": state});
        let params = serde_json::json!({"sessionId": SESSION, "update": update});
        let line =
            serde_json::json!({"jsonrpc": "2.0", "method": "session/update", "params": params});
        dispatch(&mut app.state, Msg::Wire(WireEvent::Line(line.to_string())));
        until(&mut app, state, |_| true)?;
    }
    let began = Instant::now();
    while diffs(&heard) == 0 {
        app.update(|_, _| {});
        app.frame(1.0 / 60.0);
        assert!(began.elapsed() < PATIENCE, "the turn's end asked nothing");
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

/// Dies when a phone joined to this machine's own daemon starts a far source: it keeps saying
/// the host must send the feed, as it did before there were far sources.
#[test]
fn a_local_link_starts_no_far_source() -> Check {
    let at = project("local")?;
    let (host, heard) = Host::recorded(&at, None)?;
    let mut app = joined(host)?;
    let refused = Some(FeedStatus::Error(FAR.to_owned()));
    until(&mut app, "files are refused", |model| {
        model.tables.get(FILES).map(|t| t.status().clone()) == refused
    })?;
    let hub = app.state.hub.try_borrow()?;
    assert_eq!(
        hub.model.tables.get(CHANGES).map(|t| t.status().clone()),
        refused
    );
    assert!(!heard.try_iter().any(|call| call["method"] == "_yi/read"));
    Ok(())
}
