//! One file's past, read back over real repositories, real snapshots and the session records
//! the runtime writes.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use yi_runtime::draft::bring_telling;
use yi_runtime::timeline::{Timeline, record_merge, record_save};
use yi_session::{CreateOptions, JsonlRepo, SessionRepo as _, SharedSession, lock_session};
use yi_tools::Checkpoints;
use yi_types::checkpoint::{CheckpointAt, CheckpointData, FileSaved, TreeSnapshot};
use yi_types::draft::{DraftAsk, MAX_DRAFT, hash};
use yi_types::history::{HISTORY_PAGE, HistoryAsk, HistoryKind, HistoryResult, HistoryRow};
use yi_types::message::{AgentMessage, UserContent};
use yi_types::settle::{BringAsk, Side};

use crate::scratch::Scratch;
use crate::settle;

type TestResult = Result<(), Box<dyn Error>>;

/// A name with everything an address must spell: a space, a percent, characters past ASCII.
const FILE: &str = "src/日 本%20.rs";

struct Desk {
    home: PathBuf,
    root: PathBuf,
    dir: Scratch,
}

fn git(cwd: &Path, args: &[&str]) -> TestResult {
    let who = ["-c", "user.name=Ada", "-c", "user.email=ada@example.com"];
    let done = yi_tools::command("git")
        .args(who)
        .args(args)
        .current_dir(cwd)
        .output()?;
    match done.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&done.stderr).into_owned().into()),
    }
}

impl Desk {
    fn new(in_git: bool) -> Result<Self, Box<dyn Error>> {
        let dir = Scratch::new("yi-timeline")?;
        let base = dir.canonicalize()?;
        let (home, root) = (base.join("home"), base.join("repo"));
        std::fs::create_dir_all(root.join("src"))?;
        std::fs::create_dir_all(&home)?;
        if in_git {
            git(&root, &["init", "-q", "-b", "main"])?;
        }
        Ok(Self { home, root, dir })
    }

    fn sessions(&self) -> PathBuf {
        self.home.join(".yi/sessions")
    }

    fn put(&self, text: &str) -> std::io::Result<()> {
        std::fs::write(self.root.join(FILE), text)
    }

    fn commit(&self, subject: &str) -> TestResult {
        git(&self.root, &["add", "-A"])?;
        git(&self.root, &["commit", "-q", "-m", subject])
    }

    fn chat(&self, id: &str, cwd: &Path) -> Result<Chat, Box<dyn Error>> {
        let mut repo = JsonlRepo::new(self.sessions(), cwd.display().to_string());
        let store = repo.create(CreateOptions {
            id: Some(id.to_owned()),
            ..CreateOptions::default()
        })?;
        let shots = Checkpoints::open(&self.home.join(".yi/checkpoints"), cwd)?;
        let root = cwd.display().to_string();
        Ok(Chat { store, shots, root })
    }

    fn timeline(&self, path: &str) -> Result<Timeline, String> {
        Timeline::new(&self.home, &self.sessions(), &self.root, path)
    }

    fn ask(&self, path: &str, ask: HistoryAsk) -> Result<HistoryResult, String> {
        self.timeline(path)?.answer(ask)
    }

    fn list(&self, path: &str) -> Result<HistoryResult, String> {
        self.ask(path, HistoryAsk::List { after: None })
    }

    /// What the model's own read tool answers under a wall over `deny`, or why it does not.
    fn read(&self, deny: Vec<PathBuf>, url: &str) -> Result<String, Box<dyn Error>> {
        self.read_from(&self.root, deny, url)
    }

    fn read_from(
        &self,
        cwd: &Path,
        deny: Vec<PathBuf>,
        url: &str,
    ) -> Result<String, Box<dyn Error>> {
        let wall = yi_runtime::wall::Wall {
            deny_read: deny,
            deny_url: vec!["history://".to_owned()],
            ..Default::default()
        };
        let show = yi_runtime::fetch::open_checkpoint_show(&self.home, cwd)?;
        let read = yi_runtime::fetch::Resolver::new(cwd.to_path_buf(), wall);
        let read = read.with_checkpoint_show(show);
        let read = read.with_session_stores(vec![self.sessions()]);
        Ok(match read.fetch(&url.parse()?) {
            Ok(told) => told.text,
            Err(error) => error.to_string(),
        })
    }

    fn compare(&self, row: &HistoryRow) -> Result<HistoryResult, String> {
        let (was, now) = (row.was.clone(), row.now.clone());
        self.ask(FILE, HistoryAsk::Compare { was, now })
    }

    /// Who wrote line `line` of the file on disk, or why that is not known.
    fn wrote(&self, line: u32) -> Result<Option<String>, String> {
        let written = self.timeline(FILE)?.written()?;
        Ok(written.by(line)?.map(HistoryRow::wrote))
    }

    fn save(&self, chat: &Chat, text: &str) -> TestResult {
        let was = std::fs::read(self.root.join(FILE)).ok();
        self.put(text)?;
        let (home, root) = (&self.home, &self.root);
        record_save(home, root, &chat.store, FILE, &saved(was.as_deref(), text))?;
        Ok(())
    }

    /// Ages all the store holds, as if every snapshot and save so far were `days` old.
    fn age(&self, days: u64) -> std::io::Result<()> {
        let mut stack = vec![self.home.join(".yi/checkpoints")];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir)?.flatten() {
                if entry.file_type()?.is_dir() {
                    stack.push(entry.path());
                } else {
                    std::fs::File::open(entry.path())?.set_modified(ago(days))?;
                }
            }
        }
        for store in std::fs::read_dir(self.home.join(".yi/checkpoints"))?.flatten() {
            std::fs::File::open(store.path())?.set_modified(ago(1))?;
        }
        Ok(())
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the sweep reads real ages, so the fixture sets real ones"
)]
fn ago(days: u64) -> std::time::SystemTime {
    std::time::SystemTime::now() - Duration::from_secs(days * 24 * 3600)
}

struct Chat {
    store: SharedSession,
    shots: Checkpoints,
    root: String,
}

impl Chat {
    fn mark(&self, at: CheckpointAt, steps_off: Option<u64>) -> TestResult {
        let tree = self.shots.capture()?;
        lock_session(&self.store).append_custom_record(&CheckpointData {
            tree: tree.as_str().to_owned(),
            at,
            after: None,
            leaf: None,
            root: Some(self.root.clone()),
            steps_off,
        })?;
        Ok(())
    }

    fn starts(&self, prompt: &str) -> TestResult {
        self.mark(CheckpointAt::TurnStart, None)?;
        let said = UserContent::Text(prompt.to_owned());
        lock_session(&self.store).append_message("main", AgentMessage::user_input(said, 0))?;
        Ok(())
    }

    fn ends(&self) -> TestResult {
        self.mark(CheckpointAt::TurnEnd, None)
    }

    fn step(&self, call: &str, tool: &str, args: serde_json::Value) -> TestResult {
        let asked = json!({"role": "assistant", "content": [
            {"type": "toolCall", "id": call, "name": tool, "arguments": args}],
            "api": "faux", "provider": "faux", "model": "faux-1", "stopReason": "toolUse",
            "timestamp": 0, "usage": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0,
            "totalTokens": 0, "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0,
            "total": 0}}});
        let asked: AgentMessage = serde_json::from_value(asked)?;
        lock_session(&self.store).append_message("main", asked)?;
        self.snapshot(Some(call))
    }

    /// The person's undo, or redo, that leaves `text` in the file.
    fn puts_back(&self, desk: &Desk, text: &str) -> TestResult {
        let replaced = self.shots.capture()?;
        desk.put(text)?;
        lock_session(&self.store).append_custom_record(&CheckpointData {
            tree: replaced.as_str().to_owned(),
            at: CheckpointAt::Undo,
            after: Some(self.shots.capture()?.as_str().to_owned()),
            leaf: None,
            root: Some(self.root.clone()),
            steps_off: None,
        })?;
        Ok(())
    }

    fn snapshot(&self, call: Option<&str>) -> TestResult {
        let tree = self.shots.capture()?;
        lock_session(&self.store).append_custom_record(&TreeSnapshot {
            tree: tree.as_str().to_owned(),
            call: call.map(str::to_owned),
            root: Some(self.root.clone()),
        })?;
        Ok(())
    }
}

/// A save written now, over `was`.
fn saved(was: Option<&[u8]>, now: &str) -> yi_runtime::draft::Saved {
    yi_runtime::draft::Saved {
        was: was.map(<[u8]>::to_vec),
        now: now.as_bytes().to_vec(),
        at: yi_session::now_ms(),
    }
}

fn told(list: &HistoryResult) -> Vec<(HistoryKind, &str)> {
    let rows = list.rows.iter();
    rows.map(|row| (row.kind.clone(), row.title.as_str()))
        .collect()
}

/// Dies with a change missing from the list, credited to another, or listed though the file was
/// not touched by it: a step, a save and a commit of one file, and a step on another file.
#[test]
fn a_files_steps_saves_and_commits_are_one_list_newest_first() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("one\n")?;
    desk.commit("Start the file")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("Make it two lines")?;
    desk.put("one\ntwo\n")?;
    chat.step("c1", "edit", json!({"path": FILE}))?;
    std::fs::write(desk.root.join("src/other.rs"), "x\n")?;
    chat.step("c2", "write", json!({"path": "src/other.rs"}))?;
    chat.ends()?;
    desk.save(&chat, "one\ntwo\nnaïve\n")?;

    let list = desk.list(FILE)?;
    assert_eq!(
        told(&list),
        [
            (HistoryKind::Save, "Saved in an editor"),
            (HistoryKind::Step, &*format!("edit {FILE}")),
            (HistoryKind::Commit, "Start the file"),
        ]
    );
    assert_eq!((list.total, &list.next), (3, &None));
    let [saved, step, commit] = list.rows.as_slice() else {
        return Err("three rows".into());
    };
    assert_eq!(step.turn.as_deref(), Some("Make it two lines"));
    assert_eq!(step.chat.as_deref(), Some("Make it two lines"));
    assert_eq!((step.added, step.removed), (Some(1), Some(0)));
    assert_eq!((saved.added, saved.removed), (Some(1), Some(0)));
    assert_eq!(commit.by.as_deref(), Some("Ada"));
    assert_eq!((commit.added, &commit.was), (Some(1), &None));

    // Every row's two versions are addresses, and the patch is between them.
    let patch = desk.compare(step)?.patch.ok_or("a patch")?;
    assert!(
        patch.contains("\n+two") && !patch.contains("naïve"),
        "{patch}"
    );
    let patch = desk.compare(commit)?.patch.ok_or("a patch")?;
    assert!(patch.contains("\n+one"), "{patch}");
    let ask = HistoryAsk::Compare {
        was: commit.now.clone(),
        now: Some(format!("local://{FILE}")),
    };
    let patch = desk.ask(FILE, ask)?.patch.ok_or("a patch")?;
    assert!(
        patch.contains("+two") && patch.contains("+naïve"),
        "{patch}"
    );
    for (row, text) in [(commit, "one\n"), (step, "one\ntwo\n")] {
        let version = row.now.clone().ok_or("an address")?;
        let held = desk.ask(FILE, HistoryAsk::Text { version })?;
        assert_eq!(held.text.as_deref(), Some(text));
    }
    Ok(())
}

/// Dies with a person's save read as the turn's work, or one edit listed for each chat that was
/// open in the folder at the time: every window here spans changes that are not its own.
#[test]
fn a_change_is_credited_once_to_whoever_made_it() -> TestResult {
    let desk = Desk::new(false)?;
    desk.put("1\n")?;
    let (one, two) = (
        desk.chat("aaaa", &desk.root)?,
        desk.chat("bbbb", &desk.root)?,
    );
    one.starts("First chat")?;
    two.starts("Second chat")?;
    desk.put("1\n2\n")?;
    one.step("c1", "edit", json!({"path": FILE}))?;
    desk.save(&two, "1\n2\n3\n")?;
    desk.put("1\n2\n3\n4\n")?;
    two.step("c2", "bash", json!({"command": "echo 4 >> file\n# more"}))?;
    two.ends()?;
    one.ends()?;
    let list = desk.list(FILE)?;
    assert_eq!(
        told(&list),
        [
            (HistoryKind::Step, "$ echo 4 >> file"),
            (HistoryKind::Save, "Saved in an editor"),
            (HistoryKind::Step, &*format!("edit {FILE}")),
        ]
    );
    let last = desk.compare(&list.rows[0])?.patch.ok_or("a patch")?;
    assert!(last.contains("+4") && !last.contains("+3"), "{last}");
    Ok(())
}

/// Dies with a commit made in Yi listed twice, or as the work of the turn it was made in, or with a
/// piece the person put back credited to that turn.
#[test]
fn a_commit_and_a_put_back_in_yi_are_the_persons() -> TestResult {
    let desk = Desk::new(true)?;
    let other = "src/other é.rs";
    let both = |text: &str| {
        desk.put(text)
            .and_then(|()| std::fs::write(desk.root.join(other), text))
    };
    git(&desk.root, &["config", "user.name", "Ada"])?;
    git(&desk.root, &["config", "user.email", "ada@example.com"])?;
    both("1\n")?;
    desk.commit("Start the file")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("Make it two lines")?;
    both("1\n2\n")?;
    chat.step("c1", "edit", json!({"path": FILE}))?;
    let shown = yi_runtime::commit::changes(&desk.home, &desk.root, &[], None).files;
    let pieces = shown.iter().map(|file| yi_types::commit::CommitPiece {
        path: file.path.clone(),
        id: file.id.clone(),
        hunks: Vec::new(),
    });
    let asked = yi_types::commit::CommitParams {
        message: "Two lines, by hand".to_owned(),
        pieces: pieces.collect(),
        ..Default::default()
    };
    let doing = yi_types::commit::Doing::Commit;
    let held = yi_runtime::commit::begin(&desk.home, &desk.root, doing, drop)?;
    let made = yi_runtime::commit::commit(&desk.root, &asked, &held.run);
    assert!(made.sha.is_some(), "{made:?}");
    drop(held);
    let edit = format!("edit {FILE}");
    // The step names one of the two files, so the other is the turn's.
    let step = (HistoryKind::Step, &*edit);
    let turn = (HistoryKind::Turn, "Make it two lines");
    for (path, wrote) in [(FILE, step), (other, turn)] {
        let list = desk.list(path)?;
        let commits = [(HistoryKind::Commit, "Two lines, by hand"), wrote];
        assert_eq!(told(&list)[..2], commits, "{path}");
        assert_eq!(list.rows.len(), 3, "{path}");
        assert_eq!(list.rows[0].by.as_deref(), Some("Ada"));
    }

    // Git stamps to the second: put back within the commit's own, this text would be listed before it.
    std::thread::sleep(Duration::from_secs(1));
    desk.put("1\n2\n3\n")?;
    chat.step("c2", "edit", json!({"path": FILE}))?;
    let shown = yi_runtime::commit::changes(&desk.home, &desk.root, &[], None).files;
    let file = shown.first().ok_or("nothing changed")?;
    let back = yi_runtime::commit::put_back(&desk.home, &desk.root, FILE, &file.id)?;
    let back = back.ok_or("nothing to record")?;
    back.record(&desk.home, &chat.store)?;
    chat.ends()?;
    let list = desk.list(FILE)?;
    let last: Vec<_> = list.rows.iter().take(2).map(HistoryRow::who).collect();
    assert_eq!(last, ["You", "Yi"], "{:?}", told(&list));
    assert_eq!(list.rows.len(), 5, "{:?}", told(&list));
    Ok(())
}

/// Dies with a renamed file starting its life at the rename, in git or before any commit.
#[test]
fn a_rename_is_followed_in_git_and_in_snapshots() -> TestResult {
    let desk = Desk::new(true)?;
    let body = "a long enough body\nto be told as a rename\nline three\nline four\n";
    std::fs::write(desk.root.join("src/first.rs"), body)?;
    desk.commit("Write the first name")?;
    git(&desk.root, &["mv", "src/first.rs", "src/second.rs"])?;
    desk.commit("Rename it")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("Edit, then rename")?;
    std::fs::write(desk.root.join("src/second.rs"), format!("{body}five\n"))?;
    chat.step("c1", "edit", json!({"path": "src/second.rs"}))?;
    std::fs::rename(desk.root.join("src/second.rs"), desk.root.join(FILE))?;
    chat.step("c2", "bash", json!({"command": "mv second third"}))?;
    chat.ends()?;
    let list = desk.list(FILE)?;
    let rows: Vec<_> = list
        .rows
        .iter()
        .map(|row| (&*row.title, row.path.as_deref()))
        .collect();
    assert_eq!(
        rows,
        [
            ("edit src/second.rs", Some("src/second.rs")),
            ("Rename it", Some("src/second.rs")),
            ("Write the first name", Some("src/first.rs")),
        ]
    );
    Ok(())
}

/// Dies with a deleted file that cannot be brought back, or brought back with other bytes: the
/// text goes through the draft and its save, the only way a restore writes.
#[test]
fn a_deleted_file_comes_back_through_its_draft_as_it_was() -> TestResult {
    let desk = Desk::new(true)?;
    let body = "naïve\r\nlines\r\n";
    desk.put(body)?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("Clean up")?;
    std::fs::remove_dir_all(desk.root.join("src"))?;
    chat.step("c1", "bash", json!({"command": "rm -r src"}))?;
    chat.ends()?;
    let list = desk.list(FILE)?;
    let [gone] = list.rows.as_slice() else {
        return Err(format!("{list:?}").into());
    };
    assert_eq!((&*gone.title, &gone.now), ("$ rm -r src", &None));
    let version = gone.was.clone().ok_or("what it was")?;
    let text = desk.ask(FILE, HistoryAsk::Text { version })?.text;
    let text = text.ok_or("the text")?;
    let edit = DraftAsk::Edit {
        at: 0,
        cut: 0,
        put: text.clone(),
        over: hash(b""),
        hash: hash(text.as_bytes()),
        was: Some(String::new()),
        base: None,
    };
    let draft = |ask| yi_runtime::draft::answer(&desk.home, &desk.root, FILE, ask);
    draft(edit)?;
    assert!(!desk.root.join(FILE).exists(), "a restore is only a draft");
    draft(DraftAsk::Save {
        hash: hash(text.as_bytes()),
    })?;
    assert_eq!(std::fs::read_to_string(desk.root.join(FILE))?, body);
    Ok(())
}

/// Dies with saved content kept for ever, or thrown out before a snapshot's would be, or an old
/// chat's changes missing with nothing said: the hourly sweep is the one that runs.
#[test]
fn saved_content_goes_when_snapshots_do_and_the_list_says_so() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("1\n")?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    desk.save(&chat, "1\n2\n")?;
    desk.age(29)?;
    yi_runtime::retention::sweep(&desk.home, false);
    assert_eq!(desk.list(FILE)?.rows.len(), 2, "29 days is within the 30");
    desk.age(31)?;
    desk.save(&chat, "1\n2\n3\n")?;
    let list = desk.list(FILE)?;
    assert_eq!((list.rows.len(), list.notes.len()), (3, 0));
    desk.age(31)?;
    desk.save(&chat, "1\n2\n3\n4\n")?;
    for store in std::fs::read_dir(desk.home.join(".yi/checkpoints"))?.flatten() {
        std::fs::File::open(store.path())?.set_modified(ago(1))?;
    }
    yi_runtime::retention::sweep(&desk.home, false);
    let list = desk.list(FILE)?;
    assert_eq!(
        told(&list),
        [
            (HistoryKind::Save, "Saved in an editor"),
            (HistoryKind::Commit, "Start"),
        ]
    );
    let [note] = list.notes.as_slice() else {
        return Err(format!("{:?}", list.notes).into());
    };
    assert!(
        note.starts_with("[… what Yi changed more than 30 days ago"),
        "{note}"
    );
    Ok(())
}

/// Dies with a file git never held, or a folder that is no repository, showing nothing.
#[test]
fn a_file_outside_git_still_has_what_yi_recorded() -> TestResult {
    let desk = Desk::new(false)?;
    desk.put("1\n")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("Add a line")?;
    desk.put("1\n2\n")?;
    chat.step("c1", "edit", json!({"path": FILE}))?;
    chat.ends()?;
    desk.save(&chat, "1\n2\n3\n")?;
    let list = desk.list(FILE)?;
    assert_eq!((list.rows.len(), list.notes.len()), (2, 0), "{list:?}");
    Ok(())
}

/// Dies with a file git ignores showing an empty list and no reason, or its saves left out.
#[test]
fn an_ignored_file_says_why_and_still_lists_its_saves() -> TestResult {
    let desk = Desk::new(true)?;
    std::fs::write(desk.root.join(".gitignore"), "*.rs\n")?;
    desk.commit("Ignore them")?;
    desk.put("1\n")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("Edit")?;
    desk.put("1\n2\n")?;
    chat.step("c1", "edit", json!({"path": FILE}))?;
    chat.ends()?;
    let list = desk.list(FILE)?;
    assert!(list.rows.is_empty());
    let note = list.notes.first().ok_or("a reason")?;
    assert!(note.contains("git ignores it"), "{note}");
    desk.save(&chat, "1\n2\n3\n")?;
    assert_eq!(desk.list(FILE)?.rows.len(), 1);
    Ok(())
}

/// Dies with a page that drops, repeats or hides a row at its edge, or a bound met in silence.
#[test]
fn a_list_is_paged_and_each_bound_is_said_past_it_and_not_at_it() -> TestResult {
    let desk = Desk::new(true)?;
    for n in 0..HISTORY_PAGE {
        desk.put(&format!("{n}\n"))?;
        desk.commit(&format!("Commit {n}"))?;
    }
    let list = desk.list(FILE)?;
    assert_eq!((list.rows.len(), &list.next), (HISTORY_PAGE, &None));
    desk.put("last\n")?;
    desk.commit("Commit last")?;
    let first = desk.list(FILE)?;
    let after = first.next.clone();
    assert_eq!((first.rows.len(), after.is_some()), (HISTORY_PAGE, true));
    let rest = desk.ask(FILE, HistoryAsk::List { after })?;
    assert_eq!(told(&rest), [(HistoryKind::Commit, "Commit 0")]);
    assert_eq!((rest.total, rest.next), (51, None));

    // The chats read, at their bound and one past it, each file only its header.
    let chat = desk.chat("aaaa", &desk.root)?;
    let file = lock_session(&chat.store).file_path().cloned();
    let file = file.ok_or("a session file")?;
    let header = std::fs::read_to_string(&file)?;
    for n in 1..2_000 {
        std::fs::write(
            file.with_file_name(format!("{n:013}_more{n}.jsonl")),
            &header,
        )?;
    }
    assert_eq!(desk.list(FILE)?.notes, Vec::<String>::new());
    std::fs::write(file.with_file_name("0000000002000_one-more.jsonl"), &header)?;
    let cut = desk.list(FILE)?.notes;
    let note = cut.first().ok_or("a notice")?;
    assert!(note.starts_with("[… 2000 of 2001 chats read"), "{note}");
    Ok(())
}

/// Dies with commits past the bound left out in silence, or said to be at it.
#[test]
fn a_thousand_commits_are_read_and_one_more_is_said() -> TestResult {
    let desk = Desk::new(true)?;
    let commits = |range: std::ops::Range<u32>, onto: &str| -> TestResult {
        let mut told = String::new();
        for n in range {
            let (text, onto) = (format!("{n}\n"), if n == 0 { "" } else { onto });
            told += &format!(
                "commit refs/heads/main\ncommitter Ada <ada@example.com> {} +0000\ndata 2\nC\n{}M 100644 inline {FILE}\ndata {}\n{text}",
                1_700_000_000 + n,
                if n % 1_000 == 0 { onto } else { "" },
                text.len()
            );
        }
        let mut import = yi_tools::command("git");
        import
            .args(["fast-import", "--quiet"])
            .current_dir(&desk.root);
        let mut import = import.stdin(std::process::Stdio::piped()).spawn()?;
        let mut stdin = import.stdin.take().ok_or("stdin")?;
        std::io::Write::write_all(&mut stdin, told.as_bytes())?;
        drop(stdin);
        assert!(import.wait()?.success());
        Ok(())
    };
    commits(0..1_000, "")?;
    let list = desk.list(FILE)?;
    assert_eq!((list.total, list.notes.len()), (1_000, 0));
    commits(1_000..1_001, "from refs/heads/main^0\n")?;
    let cut = desk.list(FILE)?;
    assert_eq!((cut.total, &*cut.rows[0].title), (1_000, "C"));
    let note = cut.notes.first().ok_or("a notice")?;
    assert!(
        note.starts_with("[… 1000 commits read") && note.contains("git log --follow"),
        "{note}"
    );
    Ok(())
}

/// Dies with a picture shown as a diff of nothing, or a version past the bound shown or restored.
#[test]
fn a_version_that_is_not_text_or_is_too_large_says_so() -> TestResult {
    let desk = Desk::new(true)?;
    std::fs::write(desk.root.join(FILE), b"\x89PNG\0\xff")?;
    desk.commit("Add a picture")?;
    let list = desk.list(FILE)?;
    let row = list.rows.first().ok_or("a row")?;
    assert_eq!((row.added, row.removed), (None, None));
    let shown = desk.compare(row)?;
    assert_eq!(shown.patch, None);
    assert_eq!(
        shown.notes,
        ["[… 0 lines shown: this is not text; it was 0 bytes and became 6 bytes]"]
    );
    let version = row.now.clone().ok_or("an address")?;
    let refused = desk.ask(FILE, HistoryAsk::Text { version });
    assert!(refused.is_err_and(|why| why.contains("not UTF-8 text")));

    std::fs::write(desk.root.join(FILE), vec![b'x'; MAX_DRAFT])?;
    desk.commit("At the bound")?;
    let version = desk.list(FILE)?.rows[0].now.clone().ok_or("an address")?;
    let held = desk.ask(FILE, HistoryAsk::Text { version })?;
    assert_eq!(held.text.map(|text| text.len()), Some(MAX_DRAFT));
    std::fs::write(desk.root.join(FILE), vec![b'x'; MAX_DRAFT + 1])?;
    desk.commit("Past it")?;
    let version = desk.list(FILE)?.rows[0].now.clone().ok_or("an address")?;
    let refused = desk.ask(FILE, HistoryAsk::Text { version });
    assert!(refused.is_err_and(|why| why.contains("MAX_DRAFT")));
    Ok(())
}

/// Dies with an uncommitted line credited to the newest change rather than the one that wrote it,
/// or credited at all when no chat and no save did.
#[test]
fn an_uncommitted_line_names_the_change_that_wrote_it() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("one\n")?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("Add two")?;
    desk.put("one\ntwo\n")?;
    chat.step("c1", "edit", json!({"path": FILE}))?;
    chat.ends()?;
    desk.save(&chat, "zero\none\ntwo\n")?;
    let wrote = |line| desk.wrote(line);
    let edited = format!("edit {FILE} · Yi · Add two");
    assert_eq!(wrote(3)?, Some(edited.clone()));
    assert_eq!(
        wrote(1)?.as_deref(),
        Some("Saved in an editor · You · in Add two")
    );
    assert_eq!(wrote(2)?, None, "the commit's line");
    desk.put("from outside\nzero\none\ntwo\n")?;
    assert_eq!(wrote(1)?, None, "no record holds it");
    assert_eq!(wrote(4)?, Some(edited), "and it moves the others down");
    Ok(())
}

/// Dies with steps that share a snapshot credited to one of them, or a slow project's turn rows
/// shown with nothing to say why its steps are missing.
#[test]
fn steps_that_cannot_be_told_apart_name_their_turn_and_say_why() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("1\n")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("Two at once")?;
    desk.put("2\n")?;
    chat.snapshot(None)?;
    chat.ends()?;
    chat.starts("A slow project")?;
    desk.put("3\n")?;
    chat.mark(CheckpointAt::TurnEnd, Some(1_200))?;
    let list = desk.list(FILE)?;
    let [slow, shared] = list.rows.as_slice() else {
        return Err(format!("{list:?}").into());
    };
    assert_eq!(
        (&slow.kind, &*slow.title),
        (&HistoryKind::Turn, "A slow project")
    );
    let note = slow.note.as_deref().unwrap_or_default();
    assert!(note.contains("took 1200 ms, past 500 ms"), "{note}");
    assert_eq!(
        (&shared.kind, &*shared.title),
        (&HistoryKind::Turn, "Two at once")
    );
    let note = shared.note.as_deref().unwrap_or_default();
    assert!(note.starts_with("[… several steps ran together"), "{note}");
    Ok(())
}

/// Dies with a chat's own copy of a file read as this one, or left out: its checkout is a
/// repository's top, though the project is a folder inside it.
#[test]
fn a_chat_in_its_own_copy_is_listed_and_said_to_be_elsewhere() -> TestResult {
    let mut desk = Desk::new(true)?;
    let top = desk.root.clone();
    desk.root = top.join("app");
    std::fs::create_dir_all(desk.root.join("src"))?;
    desk.put("1\n")?;
    git(&top, &["add", "-A"])?;
    git(&top, &["commit", "-q", "-m", "Start"])?;
    let copy = desk.dir.canonicalize()?.join("copy");
    git(
        &top,
        &["worktree", "add", "-q", &copy.display().to_string()],
    )?;
    let chat = desk.chat("aaaa", &copy)?;
    chat.starts("Work apart")?;
    std::fs::write(copy.join("app").join(FILE), "1\n2\n")?;
    chat.step("c1", "edit", json!({"path": format!("app/{FILE}")}))?;
    chat.ends()?;
    let list = desk.list(FILE)?;
    let [apart, commit] = list.rows.as_slice() else {
        return Err(format!("{list:?}").into());
    };
    assert_eq!((apart.elsewhere, &apart.kind), (true, &HistoryKind::Step));
    assert_eq!((commit.elsewhere, &commit.path), (false, &None));
    assert_eq!(desk.wrote(1)?, None);
    Ok(())
}

/// Dies with what a person put back by undo read as the turn's work, or left out.
#[test]
fn an_undo_is_the_persons_change() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("1\n")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("Write two")?;
    desk.put("2\n")?;
    chat.step("c1", "edit", json!({"path": FILE}))?;
    chat.ends()?;
    chat.puts_back(&desk, "1\n")?;
    let list = desk.list(FILE)?;
    let row = list.rows.first().ok_or("a row")?;
    assert_eq!((row.who(), &*row.title), ("You", "Put back by undo"));
    assert!(
        desk.compare(row)?
            .patch
            .is_some_and(|patch| patch.contains("+1"))
    );
    assert_eq!(list.rows.len(), 2);

    // Undone, redone and undone again: the same two texts each time, and each is a change.
    chat.puts_back(&desk, "2\n")?;
    chat.puts_back(&desk, "1\n")?;
    let undone = desk.list(FILE)?;
    assert_eq!(undone.rows.len(), 4, "{:?}", told(&undone));
    Ok(())
}

/// Dies with the timeline a way round the walls a read has: a guarded file, a path out of the
/// folder, or an address that names one of them.
#[test]
fn a_guarded_file_has_no_timeline_and_no_version() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("1\n")?;
    desk.commit("Start")?;
    for path in [".git/config", "../../etc/hosts"] {
        assert!(desk.list(path).is_err(), "{path}");
    }
    std::fs::write(desk.root.join("beside.txt"), "beside\n")?;
    desk.commit("Beside it")?;
    // Content answers only by the path it was recorded under, so the path is the one to judge.
    desk.save(&desk.chat("one", &desk.root)?, "日本\n")?;
    let row = desk.list(FILE)?.rows.remove(0);
    let version = row.now.ok_or("an address")?;
    let ask = |version: String| desk.ask(FILE, HistoryAsk::Text { version });
    assert_eq!(ask(version.clone())?.text.as_deref(), Some("日本\n"));
    let (at, _) = version.rsplit_once("/src/").ok_or("a path")?;
    let blob = yi_tools::command("git")
        .args(["rev-parse", "HEAD:beside.txt"])
        .current_dir(&desk.root)
        .output()?;
    let blob = String::from_utf8(blob.stdout)?;
    for bad in [
        format!("{at}/src/other.rs"),
        format!("{at}/.git/config"),
        format!("git://{}/no/such.rs", blob.trim()),
        "git://-x/a".into(),
        "https://a/b".into(),
    ] {
        let told = ask(bad.clone()).map(|told| told.text);
        assert!(told.is_err(), "{bad}: {told:?}");
    }
    Ok(())
}

/// Dies with the model's own read reaching a walled file's saved content, asked for under a name
/// no wall minds or from the folder below the walled one's.
#[test]
fn a_walled_files_saved_content_is_walled_from_the_read_tool() -> TestResult {
    let desk = Desk::new(true)?;
    let body = "KEY=1\n";
    let sub = desk.root.join("src");
    std::fs::write(sub.join("secret.env"), body)?;
    let chat = desk.chat("aaaa", &sub)?;
    record_save(
        &desk.home,
        &sub,
        &chat.store,
        "secret.env",
        &saved(None, body),
    )?;
    let past = Timeline::new(&desk.home, &desk.sessions(), &sub, "secret.env")?;
    let mut list = past.answer(HistoryAsk::List { after: None })?;
    let own = list.rows.remove(0).now.ok_or("an address")?;
    let (tree, _) = own.rsplit_once('/').ok_or("a path")?;
    let read = |deny, url: &str| desk.read(deny, url);
    assert_eq!(read(Vec::new(), &own)?, body, "with no wall it reads");
    for url in [own.clone(), format!("{tree}/README.md")] {
        let told = read(vec![sub.join("secret.env")], &url)?;
        assert!(!told.contains("KEY"), "{url}: {told}");
    }
    Ok(())
}

/// Dies with a walled folder's file read through a snapshot taken by a chat inside that folder,
/// or through the folder's own id in git: neither address names the folder.
#[test]
fn a_walled_folder_is_walled_from_inside_it_too() -> TestResult {
    let desk = Desk::new(true)?;
    let private = desk.root.join("private");
    std::fs::create_dir_all(&private)?;
    std::fs::write(private.join("plan.txt"), "walled words\n")?;
    std::fs::write(desk.root.join("src/open.txt"), "open\n")?;
    desk.commit("Start")?;
    let tree = desk.chat("aaaa", &private)?.shots.capture()?;
    let inside = format!("checkpoint://{}/plan.txt", tree.as_str());
    let tree = desk.chat("bbbb", &desk.root)?.shots.capture()?;
    let beside = format!("checkpoint://{}/src/open.txt", tree.as_str());
    let id = yi_tools::command("git")
        .args(["rev-parse", "HEAD:private"])
        .current_dir(&desk.root)
        .output()?;
    let id = String::from_utf8(id.stdout)?;
    let folder = format!("git://{}/plan.txt", id.trim());
    let open = desk.read(Vec::new(), &beside)?;
    assert_eq!(open, "open\n", "a wall over no file leaves snapshots alone");
    assert_eq!(desk.read(Vec::new(), &inside)?, "walled words\n");
    for url in [&inside, &beside, &folder] {
        let told = desk.read(vec![private.clone()], url)?;
        assert!(!told.contains("words") && told != open, "{url}: {told}");
        let why = "a snapshot's address does not say which folder it was taken in";
        assert_eq!(told.contains(why), url.starts_with("checkpoint"), "{told}");
    }
    let wall = |entry: &str| {
        let given = json!({ "deny_read": [entry] });
        let given = given.as_object().ok_or("an object")?;
        yi_runtime::wall::Wall::from_kwargs(given, &desk.root)
    };
    let set = wall("private")?.deny_read;
    std::fs::remove_dir_all(&private)?;
    for deny in [set, wall("private/")?.deny_read] {
        let told = desk.read(deny, &inside)?;
        assert!(!told.contains("words"), "since deleted: {told}");
    }
    Ok(())
}

/// Dies with a walled file read by a spelling git takes from the agent's own folder and the wall
/// from the repository's top.
#[test]
fn a_walled_file_is_walled_from_a_path_beside_the_agent() -> TestResult {
    let desk = Desk::new(true)?;
    let private = desk.root.join("private");
    std::fs::create_dir_all(&private)?;
    let file = private.join("plan.txt");
    std::fs::write(&file, "walled words\n")?;
    desk.commit("Start")?;
    let commit = desk.list("private/plan.txt")?.rows[0].id.clone();
    let tree = desk.chat("aaaa", &desk.root)?.shots.capture()?;
    let (src, at) = (desk.root.join("src"), format!("git://{commit}"));
    let plain = desk.read_from(&src, Vec::new(), &format!("{at}/private/plan.txt"))?;
    assert_eq!(plain, "walled words\n");
    for (cwd, url) in [
        (&src, format!("{at}/../private/plan.txt")),
        (&private, format!("{at}/./plan.txt")),
        (&src, format!("{at}/src/../private/plan.txt")),
        (&src, format!("{at}/private/plan.txt")),
        (
            &src,
            format!("checkpoint://{}/../private/plan.txt", tree.as_str()),
        ),
        (
            &src,
            format!("checkpoint://{}/./private/plan.txt", tree.as_str()),
        ),
    ] {
        let told = desk.read_from(cwd, vec![file.clone()], &url)?;
        assert!(!told.contains("words"), "{url}: {told}");
    }
    let told = desk.read_from(&src, Vec::new(), &format!("{at}/../src/a.rs"))?;
    assert!(told.contains("from the repository's top"), "{told}");
    Ok(())
}

/// Dies with a file whose name holds a `#` read as a fragment of another file's address.
#[test]
fn a_hash_in_a_name_is_part_of_its_address() -> TestResult {
    let desk = Desk::new(true)?;
    let name = "src/C#/a#L3.cs";
    std::fs::create_dir_all(desk.root.join("src/C#"))?;
    std::fs::write(desk.root.join(name), "1\n2\n")?;
    desk.commit("Start")?;
    let version = desk.list(name)?.rows[0].now.clone().ok_or("an address")?;
    let wall = yi_runtime::wall::Wall::default();
    let read = yi_runtime::fetch::Resolver::new(desk.root.clone(), wall);
    assert_eq!(read.fetch(&version.parse()?)?.text, "1\n2\n");
    let held = desk.ask(name, HistoryAsk::Text { version })?;
    assert_eq!(held.text.as_deref(), Some("1\n2\n"));
    Ok(())
}

/// Dies with a step that wrote another file named as the one that changed this one: a subagent's
/// own log says it was its edit, and with nothing to say so only the turn is known.
#[test]
fn a_step_on_another_file_is_never_credited_with_this_one() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("1\n")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("Delegate, then test")?;
    let file = lock_session(&chat.store).file_path().cloned();
    let dir = file.ok_or("a session file")?.with_extension("");
    let (dir, cwd) = (dir.join("children/sub-1"), desk.root.display().to_string());
    let child = Chat {
        store: yi_session::create_flat_session(dir, cwd, Some("aaaa".to_owned()))?,
        shots: Checkpoints::open(&desk.home.join(".yi/checkpoints"), &desk.root)?,
        root: desk.root.display().to_string(),
    };
    child.starts("Edit the file")?;
    desk.put("1\n2\n")?;
    child.step("k1", "edit", json!({"path": FILE}))?;
    child.ends()?;
    std::fs::write(desk.root.join("src/other.rs"), "x\n")?;
    chat.step("c1", "write", json!({"path": "src/other.rs"}))?;
    // From outside Yi, while the next step writes its own file.
    desk.put("1\n2\n3\n")?;
    std::fs::write(desk.root.join("src/other.rs"), "y\n")?;
    chat.step("c2", "write", json!({"path": "src/other.rs"}))?;
    chat.ends()?;
    let list = desk.list(FILE)?;
    assert_eq!(
        told(&list),
        [
            (HistoryKind::Turn, "Delegate, then test"),
            (HistoryKind::Step, &*format!("edit {FILE}")),
        ]
    );
    let note = list.rows[0].note.as_deref().unwrap_or_default();
    assert!(
        note.starts_with("[… 0 steps of this turn name this file"),
        "{note}"
    );
    let session = list.rows[1].session.as_deref();
    assert_eq!(session, Some("aaaa"), "a subagent's work is its chat's");
    Ok(())
}

/// Dies with one of two chats named for a change that either may have made.
#[test]
fn a_change_two_chats_may_have_made_names_neither() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("1\n")?;
    let (a, b) = (
        desk.chat("aaaa", &desk.root)?,
        desk.chat("bbbb", &desk.root)?,
    );
    a.starts("Work on other.rs")?;
    b.starts("Think about the file")?;
    std::fs::write(desk.root.join("src/other.rs"), "x\n")?;
    desk.put("1\n2\n")?;
    a.step("a1", "edit", json!({"path": "src/other.rs"}))?;
    b.ends()?;
    a.ends()?;
    let list = desk.list(FILE)?;
    assert_eq!(told(&list), [(HistoryKind::Turn, "A turn in this folder")]);
    let row = &list.rows[0];
    assert_eq!((&row.session, &row.chat, &row.turn), (&None, &None, &None));
    let note = row.note.as_deref().unwrap_or_default();
    assert!(note.starts_with("[… 0 of 2 chats named"), "{note}");
    Ok(())
}

/// Dies with a turn's own work placed after the save that came on top of it, which leaves the
/// person's line with nobody and the turn's with the person.
#[test]
fn a_save_during_a_turn_stands_after_what_the_turn_had_done() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("one\n")?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("A slow project")?;
    desk.put("one\nby yi\n")?;
    desk.save(&chat, "one\nby yi\nby me\n")?;
    desk.put("one\nby yi\nby me\nand yi\n")?;
    chat.mark(CheckpointAt::TurnEnd, Some(1_200))?;
    let list = desk.list(FILE)?;
    assert_eq!(
        told(&list),
        [
            (HistoryKind::Turn, "A slow project"),
            (HistoryKind::Save, "Saved in an editor"),
            (HistoryKind::Turn, "A slow project"),
            (HistoryKind::Commit, "Start"),
        ]
    );
    let ids: std::collections::HashSet<&str> = list.rows.iter().map(|row| &*row.id).collect();
    assert_eq!(ids.len(), 4, "each part is a row of its own");
    let mine = "Saved in an editor · You · A slow project";
    assert_eq!(desk.wrote(3)?.as_deref(), Some(mine));
    for line in [2, 4] {
        let wrote = desk.wrote(line)?.unwrap_or_default();
        assert!(wrote.starts_with("A slow project"), "{line}: {wrote}");
    }
    Ok(())
}

/// Dies with a fork, whose log opens with a copy of its parent's, named for its parent's work.
#[test]
fn a_forks_copied_records_stay_its_parents() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("1\n")?;
    let chat = desk.chat("parent", &desk.root)?;
    chat.starts("Write two")?;
    desk.put("2\n")?;
    chat.step("c1", "edit", json!({"path": FILE}))?;
    chat.ends()?;
    // A file is named for the millisecond it was made in.
    std::thread::sleep(Duration::from_millis(2));
    let fork = CreateOptions {
        id: Some("forked".to_owned()),
        ..CreateOptions::default()
    };
    let mut repo = JsonlRepo::new(desk.sessions(), desk.root.display().to_string());
    let fork = repo.fork("parent", &yi_session::ForkScope::Tree, fork)?;
    let said = UserContent::Text("go on".to_owned());
    lock_session(&fork).append_message("main", AgentMessage::user_input(said, 0))?;
    let list = desk.list(FILE)?;
    assert_eq!(list.rows.len(), 1);
    assert_eq!(list.rows[0].session.as_deref(), Some("parent"));
    Ok(())
}

/// Dies with another file's changes listed as this one's, because it took the name this one had.
#[test]
fn a_new_file_at_an_old_name_is_not_this_file() -> TestResult {
    let desk = Desk::new(true)?;
    let body = "a long enough body\nto be told as a rename\nline three\nline four\n";
    let old = desk.root.join("src/util.rs");
    std::fs::write(&old, body)?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("Rename")?;
    std::fs::rename(&old, desk.root.join(FILE))?;
    chat.step("c1", "bash", json!({"command": "mv"}))?;
    std::fs::write(&old, "unrelated\n")?;
    chat.step("c2", "write", json!({"path": "src/util.rs"}))?;
    let save = saved(Some(b"unrelated\n"), "unrelated, saved\n");
    std::fs::write(&old, &save.now)?;
    record_save(&desk.home, &desk.root, &chat.store, "src/util.rs", &save)?;
    assert_eq!(told(&desk.list(FILE)?), [], "its content never changed");
    std::fs::remove_file(desk.root.join(FILE))?;
    chat.step("c3", "bash", json!({"command": "rm it"}))?;
    chat.ends()?;
    let list = desk.list(FILE)?;
    assert_eq!(told(&list), [(HistoryKind::Step, "$ rm it")]);
    assert_eq!(
        list.rows[0].now, None,
        "it is gone, whatever the other file holds"
    );
    Ok(())
}

/// Dies with a line between two far edits credited to whoever made those, or counted as theirs.
#[test]
fn a_change_at_both_ends_does_not_take_the_lines_between() -> TestResult {
    let desk = Desk::new(true)?;
    let lines = |edits: &[(usize, &str)]| -> String {
        let line = |n: usize| edits.iter().find(|(at, _)| *at == n);
        (1..=2_600)
            .map(|n| line(n).map_or_else(|| format!("line {n}\n"), |(_, text)| format!("{text}\n")))
            .collect()
    };
    desk.put(&lines(&[]))?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    desk.save(&chat, &lines(&[(1_000, "typed by me")]))?;
    chat.starts("Touch both ends")?;
    desk.put(&lines(&[
        (5, "yi"),
        (1_000, "typed by me"),
        (2_500, "yi too"),
    ]))?;
    chat.step("c1", "edit", json!({"path": FILE}))?;
    chat.ends()?;
    let wrote = desk.wrote(1_000)?.unwrap_or_default();
    assert!(wrote.starts_with("Saved in an editor"), "{wrote}");
    let row = desk.list(FILE)?.rows.remove(0);
    assert_eq!((row.added, row.removed), (Some(2), Some(2)));
    Ok(())
}

/// Dies with a step titled by a later turn's call, where the provider counts its ids from the
/// start again each turn.
#[test]
fn a_call_id_used_again_names_the_call_just_before_it() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("1\n")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("One")?;
    desk.put("2\n")?;
    chat.step("write:0", "write", json!({"path": FILE}))?;
    chat.ends()?;
    chat.starts("Two")?;
    std::fs::write(desk.root.join("src/other.rs"), "x\n")?;
    chat.step("write:0", "write", json!({"path": "src/other.rs"}))?;
    chat.ends()?;
    let title = format!("write {FILE}");
    assert_eq!(told(&desk.list(FILE)?), [(HistoryKind::Step, &*title)]);
    Ok(())
}

/// Dies with a merge's own resolution missing, or a merge that only brought a commit in listed
/// beside it as a second change.
#[test]
fn a_merge_is_listed_where_its_text_is_its_own() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("a\nb\nc\n")?;
    desk.commit("Start")?;
    git(&desk.root, &["checkout", "-q", "-b", "side"])?;
    desk.put("a\nside\nc\n")?;
    desk.commit("Side")?;
    git(&desk.root, &["checkout", "-q", "main"])?;
    desk.put("a\nmain\nc\n")?;
    desk.commit("Main")?;
    assert!(
        git(&desk.root, &["merge", "-q", "side"]).is_err(),
        "a conflict"
    );
    desk.put("a\nresolved by hand\nc\n")?;
    desk.commit("Merge side, resolved")?;
    git(&desk.root, &["checkout", "-q", "-b", "plain"])?;
    desk.put("a\nresolved by hand\nc\nd\n")?;
    desk.commit("Plain")?;
    git(&desk.root, &["checkout", "-q", "main"])?;
    git(
        &desk.root,
        &["merge", "-q", "--no-ff", "-m", "Merge plain", "plain"],
    )?;
    let list = desk.list(FILE)?;
    let titles: Vec<&str> = list.rows.iter().map(|row| &*row.title).collect();
    assert_eq!(titles.len(), 5, "{titles:?}");
    assert!(!titles.contains(&"Merge plain"), "{titles:?}");
    let merge = list
        .rows
        .iter()
        .find(|row| row.title == "Merge side, resolved");
    let merge = merge.ok_or_else(|| format!("{titles:?}"))?;
    let patch = desk.compare(merge)?.patch.ok_or("a patch")?;
    assert!(
        patch.contains("-main") && patch.contains("+resolved"),
        "{patch}"
    );
    Ok(())
}

/// Dies with what a finished merge wrote listed twice, or credited to the turn that was open as
/// the person finished it: the file they settled, one only main had changed, and one the turn wrote.
#[test]
fn a_finished_merge_is_one_commit_a_file_and_no_turns_work() -> TestResult {
    let repo = settle::Repo::new()?;
    if !settle::brings(&repo)? {
        return Ok(());
    }
    let desk = Desk {
        home: repo.home.clone(),
        root: repo.lane.clone(),
        dir: Scratch::new("yi-timeline")?,
    };
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("Look around")?;
    repo.bring(BringAsk::Start)?;
    repo.all(settle::FILE, &Side::Both)?;
    let (done, landed) = bring_telling(&repo.home, &repo.lane, BringAsk::Finish)?;
    assert!(!done.active);
    record_merge(&chat.store, &landed.ok_or("nothing came in")?);
    std::fs::write(repo.lane.join("own.txt"), "Yi's\n")?;
    chat.ends()?;
    let titles = |path: &str| -> Result<Vec<(HistoryKind, String)>, String> {
        let list = desk.list(path)?;
        assert_eq!(list.notes, Vec::<String>::new(), "{path}");
        let rows = list.rows.into_iter();
        Ok(rows.map(|row| (row.kind, row.title)).collect())
    };
    let commit = |title: &str| (HistoryKind::Commit, title.to_owned());
    let mut settled = titles(settle::FILE)?;
    assert_eq!(
        settled.remove(0),
        commit("Merge branch 'main' into yi/0f3e")
    );
    settled.sort_by(|a, b| a.1.cmp(&b.1));
    let before = ["base", "main's work", "the session's work"].map(commit);
    assert_eq!(settled, before);
    assert_eq!(titles("calm.txt")?, [commit("main's work"), commit("base")]);
    let turn = (HistoryKind::Turn, "Look around".to_owned());
    assert_eq!(titles("own.txt")?, [turn]);
    Ok(())
}

/// Dies with a commit made between two pages, or two looks, missing from the second.
#[test]
fn a_commit_made_since_the_last_look_is_listed() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("1\n")?;
    desk.commit("One")?;
    assert_eq!(desk.list(FILE)?.rows.len(), 1);
    desk.put("2\n")?;
    desk.commit("Two")?;
    assert_eq!(desk.list(FILE)?.rows.len(), 2);
    Ok(())
}

/// Dies with a branch that renamed the file and went on editing it losing those edits once it is
/// merged, or with what the merge itself wrote under the new name.
#[test]
fn a_merged_branch_that_renamed_the_file_keeps_its_commits() -> TestResult {
    let desk = Desk::new(true)?;
    let text = |fifth: &str| {
        let line = |n| match n {
            5 => format!("{fifth}\n"),
            n => format!("line {n}\n"),
        };
        (1..=40).map(line).collect::<String>()
    };
    let old = desk.root.join("src/old.rs");
    std::fs::write(&old, text("start"))?;
    desk.commit("Start")?;
    let on = |branch: &[&str]| git(&desk.root, &[&["checkout", "-q"], branch].concat());
    on(&["-b", "side"])?;
    std::fs::rename(&old, desk.root.join(FILE))?;
    desk.commit("Rename it")?;
    desk.put(&text("side"))?;
    desk.commit("Edit it after the rename")?;
    on(&["-b", "ours", "main"])?;
    std::fs::write(desk.root.join("other"), "x")?;
    desk.commit("Something else")?;
    let merge = |subject| {
        git(
            &desk.root,
            &["merge", "-q", "--no-ff", "-m", subject, "side"],
        )
    };
    merge("Take side")?;
    let list = desk.list(FILE)?;
    assert_eq!(list.rows[0].title, "Edit it after the rename", "{list:?}");
    assert!(!told(&list).contains(&(HistoryKind::Commit, "Take side")));
    on(&["-b", "theirs", "main"])?;
    std::fs::write(&old, text("main"))?;
    desk.commit("Edit the old name")?;
    assert!(merge("Conflicts").is_err());
    desk.put(&text("both"))?;
    desk.commit("Settle it by hand")?;
    let list = desk.list(FILE)?;
    assert_eq!(list.rows[0].title, "Settle it by hand", "{list:?}");
    assert_eq!(list.rows[1].title, "Edit it after the rename", "{list:?}");
    let patch = desk.compare(&list.rows[0])?.patch.unwrap_or_default();
    assert!(patch.contains("-main\n+both\n"), "{patch}");
    Ok(())
}

/// Dies with a clone's history still short after the rest of it was fetched: no commit was made,
/// so the commit checked out is the same one.
#[test]
fn history_fetched_under_the_same_commit_is_listed() -> TestResult {
    let desk = Desk::new(true)?;
    for n in 0..3 {
        desk.put(&format!("{n}\n"))?;
        desk.commit(&format!("Change {n}"))?;
    }
    let clone = desk.root.with_file_name("clone");
    let from = format!("file://{}", desk.root.display());
    let to = clone.display().to_string();
    git(&desk.root, &["clone", "-q", "--depth", "1", &from, &to])?;
    let list = || {
        Timeline::new(&desk.home, &desk.sessions(), &clone, FILE)?
            .answer(HistoryAsk::List { after: None })
    };
    assert_eq!(list()?.rows.len(), 1);
    git(&clone, &["fetch", "-q", "--unshallow"])?;
    assert_eq!(list()?.rows.len(), 3);
    Ok(())
}

/// Dies with a file renamed more often than is followed showing no sign that older changes are
/// left out, in the list or in who wrote a line.
#[test]
fn renames_past_the_limit_are_named() -> TestResult {
    for renames in [8, 9] {
        let desk = Desk::new(false)?;
        let at = |n: u32| match n {
            0 => desk.root.join(FILE),
            n => desk.root.join(format!("src/n{n}.rs")),
        };
        let chat = desk.chat("aaaa", &desk.root)?;
        chat.starts("Go")?;
        std::fs::write(at(renames), "one\ntwo\nthree\n")?;
        let first = format!("src/n{renames}.rs");
        chat.step("w", "write", json!({"path": &first}))?;
        for n in (0..renames).rev() {
            std::fs::rename(at(n + 1), at(n))?;
            chat.step(&format!("m{n}"), "bash", json!({"command": "mv"}))?;
        }
        chat.ends()?;
        let (list, wrote) = (desk.list(FILE)?, desk.wrote(1));
        if renames == 8 {
            assert_eq!(list.notes, Vec::<String>::new());
            let wrote = wrote?.unwrap_or_default();
            assert!(wrote.contains(&first), "{wrote}");
        } else {
            let note = format!(
                "[… 8 renames followed back (RENAMES 8); older changes are not listed; `git log --follow -- {FILE}` has the committed ones]"
            );
            assert_eq!(list.notes, [note]);
            let why = wrote.err().unwrap_or_default();
            assert!(
                why.starts_with("Not known") && why.ends_with("(RENAMES 8)"),
                "{why}"
            );
        }
    }
    Ok(())
}

/// Dies with a command credited with another chat's edit and no word of doubt: both were at work
/// in the folder, and a command names no file.
#[test]
fn a_command_beside_another_chats_turn_says_so() -> TestResult {
    for beside in [false, true] {
        let desk = Desk::new(true)?;
        desk.put("1\n")?;
        let (a, b) = (
            desk.chat("aaaa", &desk.root)?,
            desk.chat("bbbb", &desk.root)?,
        );
        b.starts("Chat B works on the file")?;
        if !beside {
            b.ends()?;
        }
        a.starts("Chat A runs the tests")?;
        desk.put("1\n2\n")?;
        a.step("a1", "bash", json!({"command": "cargo test"}))?;
        a.ends()?;
        let list = desk.list(FILE)?;
        let [row] = list.rows.as_slice() else {
            return Err(format!("{list:?}").into());
        };
        assert_eq!(row.kind, HistoryKind::Step);
        let note = row.note.as_deref().unwrap_or_default();
        assert_eq!(
            note.contains("another chat's turn was open"),
            beside,
            "{note}"
        );
    }
    Ok(())
}

/// Dies with two editors' saves listed in the order their records were written, not the order the
/// file took them, which leaves the last line nobody's.
#[test]
fn two_saves_recorded_the_other_way_round_keep_their_order() -> TestResult {
    let desk = Desk::new(true)?;
    let chat = desk.chat("aaaa", &desk.root)?;
    let (first, second) = (
        saved(Some(b"a\n"), "a\n1\n"),
        saved(Some(b"a\n1\n"), "a\n1\n2\n"),
    );
    let second = yi_runtime::draft::Saved {
        at: first.at.saturating_add(5),
        ..second
    };
    desk.put("a\n1\n2\n")?;
    for save in [&second, &first] {
        record_save(&desk.home, &desk.root, &chat.store, FILE, save)?;
    }
    let list = desk.list(FILE)?;
    let patch = desk.compare(&list.rows[0])?.patch.unwrap_or_default();
    assert!(patch.contains("+2\n"), "the last one written: {patch}");
    assert!(desk.wrote(3)?.is_some());
    Ok(())
}

/// Dies with an accented name showing no change on a Mac, where a file answers to two spellings
/// and git keeps one: the name is asked for as a file system may hand it back.
#[test]
fn a_name_with_its_accent_apart_has_the_same_timeline() -> TestResult {
    let desk = Desk::new(true)?;
    let name = "src/cafe\u{301}.rs";
    let file = desk.root.join(name);
    std::fs::write(&file, "1\n")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.starts("One")?;
    std::fs::write(&file, "2\n")?;
    chat.step("c1", "edit", json!({"path": name}))?;
    chat.ends()?;
    record_save(
        &desk.home,
        &desk.root,
        &chat.store,
        name,
        &saved(Some(b"2\n"), "3\n"),
    )?;
    std::fs::write(&file, "3\n")?;
    desk.commit("Commit it")?;
    let list = desk.list(name)?;
    let kinds: Vec<_> = list.rows.iter().map(|row| (&row.kind, &row.path)).collect();
    let all = [HistoryKind::Commit, HistoryKind::Save, HistoryKind::Step];
    assert_eq!(
        kinds,
        all.iter().map(|kind| (kind, &None)).collect::<Vec<_>>()
    );
    Ok(())
}

/// Dies with a line past the look back's bound said to be nobody's, as if all had been read.
#[test]
fn a_line_past_the_look_back_is_not_known_and_says_which_bound() -> TestResult {
    let desk = Desk::new(false)?;
    desk.put("mine\n")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    desk.save(&chat, "mine\nfirst typed\n")?;
    let keep = |text: &str| -> Result<String, Box<dyn Error>> {
        Ok(chat.shots.keep(FILE, text.as_bytes())?.as_str().to_owned())
    };
    // One line comes and goes, all inside a few milliseconds, so the order recorded decides.
    let texts = ["mine\nfirst typed\n", "0\nmine\nfirst typed\n"];
    let kept = [keep(texts[0])?, keep(texts[1])?];
    for n in 0..199 {
        lock_session(&chat.store).append_custom_record(&FileSaved {
            root: chat.root.clone(),
            path: FILE.to_owned(),
            was: Some(kept[n % 2].clone()),
            now: kept[(n + 1) % 2].clone(),
            ..FileSaved::default()
        })?;
    }
    desk.put(texts[1])?;
    let first = desk.wrote(3)?.unwrap_or_default();
    assert!(
        first.starts_with("Saved in an editor"),
        "at the bound: {first}"
    );
    desk.save(&chat, "last\nmine\nfirst typed\n")?;
    assert_eq!(
        desk.wrote(3),
        Err("Not known: looked back 200 changes (WHY_ROWS 200)".to_owned())
    );
    assert!(desk.wrote(1)?.is_some(), "what was read is still known");
    Ok(())
}

/// Dies with one person's save holding up another's typing: the record of a save runs git, and
/// the drafts' one lock was held through it.
#[test]
fn typing_goes_on_while_a_save_is_recorded() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("1\n")?;
    let beside = desk.root.join("src/b.rs");
    std::fs::write(&beside, "1\n")?;
    let edit = DraftAsk::Edit {
        at: 0,
        cut: 0,
        put: "m".into(),
        over: hash(b"1\n"),
        hash: hash(b"m1\n"),
        was: None,
        base: None,
    };
    let mut typed = None;
    let mut wrote = |_: &yi_runtime::draft::Saved| {
        let (home, root, edit) = (desk.home.clone(), desk.root.clone(), edit.clone());
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _nobody_waits =
                tell.send(yi_runtime::draft::answer(&home, &root, "src/b.rs", edit));
        });
        typed = Some(told.recv_timeout(Duration::from_secs(20)));
    };
    let mut ask =
        |ask| yi_runtime::draft::answer_telling(&desk.home, &desk.root, FILE, ask, &mut wrote);
    ask(edit.clone())?;
    let hash = hash(b"m1\n");
    ask(DraftAsk::Save { hash: hash.clone() })?;
    let typed = typed.ok_or("the save was not told of")?;
    assert_eq!(typed??.hash, hash, "typed before the save was recorded");
    Ok(())
}

/// Dies with a snapshot store any other user of the machine can read: it holds the files a
/// project keeps to its owner and out of git.
#[test]
fn the_snapshot_store_is_its_owners_alone() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let desk = Desk::new(true)?;
    let store = desk.home.join(".yi/checkpoints");
    let mode = |dir: &Path| -> Result<u32, Box<dyn Error>> {
        Ok(std::fs::metadata(dir)?.permissions().mode() & 0o777)
    };
    drop(desk.chat("aaaa", &desk.root)?);
    assert_eq!(mode(&store)?, 0o700, "made so");
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o755))?;
    drop(desk.chat("bbbb", &desk.root)?);
    assert_eq!(
        mode(&store)?,
        0o700,
        "and closed where an older Yi left it open"
    );
    Ok(())
}

/// Dies with the kept scan of a chat read half written, or served after the chat moved on.
#[test]
fn many_readers_at_once_see_one_list_and_then_the_next_change() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("1\n")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    desk.save(&chat, "2\n")?;
    let counts = || {
        std::thread::scope(|scope| {
            let read = || desk.list(FILE).map(|list| list.rows.len());
            let readers: Vec<_> = (0..12).map(|_| scope.spawn(read)).collect();
            let read = readers.into_iter().filter_map(|reader| reader.join().ok());
            read.collect::<Vec<_>>()
        })
    };
    assert_eq!(counts(), vec![Ok(1); 12]);
    desk.save(&chat, "3\n")?;
    assert_eq!(counts(), vec![Ok(2); 12]);
    Ok(())
}

const BODY: &str = "a long enough body\nto be told as a rename\nline three\nline four\n";

impl Desk {
    fn write(&self, name: &str, text: &str) -> std::io::Result<()> {
        std::fs::write(self.root.join(name), text)
    }

    fn mv(&self, from: &str, to: &str) -> std::io::Result<()> {
        std::fs::rename(self.root.join(from), self.root.join(to))
    }

    /// Each row's title, and who made it from which name.
    fn rows(&self, path: &str) -> Result<Vec<(String, String)>, Box<dyn Error>> {
        let list = self.list(path)?;
        let from = |row: &HistoryRow| match row.renamed_from() {
            Some(from) => format!("{} from {from}", row.who()),
            None => row.who().to_owned(),
        };
        let rows = list.rows.iter();
        Ok(rows.map(|row| (row.title.clone(), from(row))).collect())
    }
}

impl Chat {
    /// One turn in which Yi leaves `text` in `name`.
    fn edits(&self, desk: &Desk, name: &str, text: &str) -> TestResult {
        self.starts("Edit it")?;
        desk.write(name, text)?;
        self.step(name, "edit", json!({"path": name}))?;
        self.ends()
    }
}

/// Git stamps to the second, and what was done under a name in the second of its rename could be
/// either file's, so it is left out.
fn next_second() {
    let second = yi_session::now_ms() / 1_000;
    while yi_session::now_ms() / 1_000 == second {
        std::thread::yield_now();
    }
}

fn pairs(rows: &[(String, String)]) -> Vec<(&str, &str)> {
    rows.iter().map(|(title, who)| (&**title, &**who)).collect()
}

/// Dies with Yi's edits, the saves, the commit that renamed the file, or who wrote a line of it
/// missing where the file was renamed by hand or in a commit, between turns.
#[test]
fn a_rename_outside_a_turn_keeps_who_did_what_before_it() -> TestResult {
    let desk = Desk::new(true)?;
    let old = "src/旧 é%.rs";
    desk.write(old, BODY)?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    let edited = format!("{BODY}five\n");
    chat.edits(&desk, old, &edited)?;
    let text = format!("{edited}six\n");
    desk.write(old, &text)?;
    let save = saved(Some(edited.as_bytes()), &text);
    record_save(&desk.home, &desk.root, &chat.store, old, &save)?;
    let edit = format!("edit {old}");
    let before = [
        ("Saved in an editor", "You"),
        (&*edit, "Yi"),
        ("Start", "Ada"),
    ];
    desk.mv(old, FILE)?;
    assert_eq!(pairs(&desk.rows(FILE)?), before, "not committed yet");
    assert!(desk.wrote(5)?.is_some_and(|by| by.contains("· Yi")));
    let next = format!("{text}seven\n");
    desk.put(&next)?;
    let save = saved(Some(text.as_bytes()), &next);
    record_save(&desk.home, &desk.root, &chat.store, FILE, &save)?;
    let with = |first: &[(&'static str, &'static str)]| [first, &before[..]].concat();
    let after = with(&[("Saved in an editor", "You")]);
    assert_eq!(pairs(&desk.rows(FILE)?), after, "saved under the new name");
    next_second();
    desk.commit("Move it")?;
    let list = desk.list(FILE)?;
    let moved = format!("Ada · renamed from {old}");
    assert_eq!(list.rows[0].under(), moved, "{list:?}");
    assert_eq!(list.notes, Vec::<String>::new());
    let from = format!("Ada from {old}");
    let after = [&[("Move it", &*from)], &after[..]].concat();
    assert_eq!(pairs(&desk.rows(FILE)?), after);
    desk.put("cut\n")?;
    chat.edits(&desk, FILE, "cut\nshort\n")?;
    let edit = format!("edit {FILE}");
    let after = [&[(&*edit, "Yi")], &after[..]].concat();
    assert_eq!(pairs(&desk.rows(FILE)?), after, "and in the turn after");
    Ok(())
}

/// Dies with a list that is empty and says nothing, or that stops at the commit that made the
/// file and does not say more may have gone before; or with those words under a file that is new.
#[test]
fn a_rename_git_cannot_see_is_said_to_begin_a_history() -> TestResult {
    let desk = Desk::new(true)?;
    desk.write("src/old.rs", BODY)?;
    desk.write("src/kept.rs", "kept\n")?;
    desk.commit("Start")?;
    assert_eq!(desk.list("src/kept.rs")?.notes, Vec::<String>::new());
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.edits(&desk, "src/old.rs", &format!("{BODY}five\n"))?;
    std::fs::remove_file(desk.root.join("src/old.rs"))?;
    desk.put("nothing\nof it\nis left\n")?;
    let begins = format!(
        "[… its history begins here: {FILE} is new under this name and no rename to it is known; what came before, if anything did, is under the old name]"
    );
    let list = desk.list(FILE)?;
    assert_eq!((told(&list), &list.notes), (vec![], &vec![begins.clone()]));
    desk.commit("Rewrite it under a new name")?;
    let list = desk.list(FILE)?;
    assert_eq!(told(&list).len(), 1, "{list:?}");
    assert_eq!(list.notes, [begins]);
    Ok(())
}

const A: &str = "src/a é.rs";
const B: &str = "src/b.rs";
const OURS: &str = "ours\na long enough body\nto be told as a rename\nline three\n";
const THEIRS: &str = "theirs\nshares\nno line\nwith it\n";
const START: (&str, &str) = ("Start", "Ada");
/// Yi's edit of each, as a row says it.
const OF_A: (&str, &str) = ("edit src/a é.rs", "Yi");
const OF_B: (&str, &str) = ("edit src/b.rs", "Yi");

/// Two unlike files, committed and then each edited by Yi.
fn two_files() -> Result<(Desk, Chat), Box<dyn Error>> {
    let desk = Desk::new(true)?;
    desk.write(
        A,
        "a long enough body\nto be told as a rename\nline three\n",
    )?;
    desk.write(B, "theirs\nshares\nno line\n")?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    chat.edits(&desk, A, OURS)?;
    chat.edits(&desk, B, THEIRS)?;
    Ok((desk, chat))
}

/// Dies with the past of one file listed as the other's where the two traded names, in one
/// commit, which git reads as each rewritten, or through a third name, which it can follow.
#[test]
fn files_that_traded_names_keep_their_own_past() -> TestResult {
    let (desk, _chat) = two_files()?;
    let trade = |commit: &dyn Fn(&str) -> TestResult| -> TestResult {
        for (from, to) in [(A, "src/c.rs"), (B, A), ("src/c.rs", B)] {
            desk.mv(from, to)?;
            commit(to)?;
        }
        Ok(())
    };
    trade(&|_| Ok(()))?;
    assert_eq!(pairs(&desk.rows(A)?), [OF_A, START], "not committed");
    assert_eq!(pairs(&desk.rows(B)?), [OF_B, START], "not committed");
    trade(&|_| Ok(()))?;
    desk.commit("Both")?;
    trade(&|to| desk.commit(to))?;
    let both = ("Both", "Ada");
    let from = format!("Ada from {B}");
    assert_eq!(pairs(&desk.rows(A)?), [(A, &*from), both, OF_B, START]);
    let from = format!("Ada from {A}");
    let moved = [(B, "Ada from src/c.rs"), ("src/c.rs", &from)];
    let wants = [&moved[..], &[both, OF_A, START]].concat();
    assert_eq!(pairs(&desk.rows(B)?), wants);
    Ok(())
}

/// Dies with a copy given the past of the file it was copied from, which lives on.
#[test]
fn a_copy_begins_its_own_past() -> TestResult {
    let (desk, _chat) = two_files()?;
    std::fs::copy(desk.root.join(A), desk.root.join(FILE))?;
    assert_eq!(pairs(&desk.rows(FILE)?), []);
    desk.commit("Copy it")?;
    assert_eq!(pairs(&desk.rows(FILE)?), [("Copy it", "Ada")]);
    Ok(())
}

/// Dies with what was done under the other name gone once a file has its first name back.
#[test]
fn a_file_renamed_back_keeps_what_was_done_between() -> TestResult {
    let (desk, chat) = two_files()?;
    desk.mv(A, FILE)?;
    desk.commit("Away")?;
    chat.edits(&desk, FILE, &format!("{OURS}away\n"))?;
    let edit = format!("edit {FILE}");
    let from = format!("Ada from {A}");
    let rest = [(&*edit, "Yi"), ("Away", &from), OF_A, START];
    desk.mv(FILE, A)?;
    assert_eq!(pairs(&desk.rows(A)?), rest, "not committed");
    desk.commit("Back")?;
    let from = format!("Ada from {FILE}");
    let back = [&[("Back", &*from)], &rest[..]].concat();
    assert_eq!(pairs(&desk.rows(A)?), back);
    Ok(())
}

/// Dies with one of two files with the same text given the other's past when their folder is
/// renamed, as git's own look at one file does.
#[test]
fn a_renamed_folders_files_of_one_text_are_told_apart() -> TestResult {
    let (desk, chat) = two_files()?;
    for name in ["one", "two"] {
        std::fs::create_dir_all(desk.root.join("src").join(name))?;
        let file = format!("src/{name}/mod.rs");
        chat.edits(&desk, &file, &format!("{BODY}{name}\n"))?;
        chat.edits(&desk, &file, BODY)?;
    }
    desk.commit("Two alike")?;
    desk.mv("src", "lib")?;
    for committed in [false, true] {
        if committed {
            desk.commit("Folder")?;
        }
        for name in ["one", "two"] {
            let edit = format!("edit src/{name}/mod.rs");
            let from = format!("Ada from src/{name}/mod.rs");
            let moved = [("Folder", &*from)];
            let rest = [("Two alike", "Ada"), (&*edit, "Yi"), (&edit, "Yi")];
            let moved = moved.iter().filter(|_| committed).copied();
            let wants: Vec<_> = moved.chain(rest).collect();
            let rows = desk.rows(&format!("lib/{name}/mod.rs"))?;
            assert_eq!(pairs(&rows), wants);
        }
    }
    Ok(())
}

/// Dies with a new file made where a renamed one was listed with the renamed one's past, or that
/// one with what was done to the new file.
#[test]
fn a_file_renamed_and_one_made_in_its_place_are_two() -> TestResult {
    for committed in [false, true] {
        let (desk, chat) = two_files()?;
        desk.mv(A, FILE)?;
        if committed {
            desk.commit("Away")?;
        }
        chat.edits(&desk, A, "new here\n")?;
        let text = "new here\nand saved\n";
        desk.write(A, text)?;
        let save = saved(Some(b"new here\n"), text);
        record_save(&desk.home, &desk.root, &chat.store, A, &save)?;
        let new = [("Saved in an editor", "You"), OF_A];
        assert_eq!(pairs(&desk.rows(A)?), new, "committed: {committed}");
        let from = format!("Ada from {A}");
        let old = [("Away", &*from), OF_A, START];
        let old = if committed { &old[..] } else { &old[1..] };
        assert_eq!(pairs(&desk.rows(FILE)?), old, "committed: {committed}");
        next_second();
        desk.commit("New at the old name")?;
        assert_eq!(pairs(&desk.rows(A)?).get(1..), Some(&new[..]));
    }
    Ok(())
}

/// Puts the piece `id` of `path` back from a chat in `folder` and lists it there, as the host does.
fn back(desk: &Desk, chat: &Chat, folder: &Path, path: &str, id: &str) -> Result<(), String> {
    let back = yi_runtime::commit::put_back(&desk.home, folder, path, id)?;
    let back = back.ok_or("nothing to record")?;
    back.record(&desk.home, &chat.store)
}

fn changed(desk: &Desk, path: &str) -> Result<yi_types::commit::ChangedFile, Box<dyn Error>> {
    let shown = yi_runtime::commit::changes(&desk.home, &desk.root, &[], None).files;
    let file = shown.into_iter().find(|file| file.path == path);
    Ok(file.ok_or_else(|| format!("{path} is not listed"))?)
}

/// What the newest save in a file's timeline says was there before it. A commit's time is in
/// whole seconds, so one made just before a save can be listed over it.
fn before(desk: &Desk, path: &str) -> Result<String, Box<dyn Error>> {
    let rows = desk.list(path)?.rows;
    let row = rows.iter().find(|row| row.kind == HistoryKind::Save);
    let row = row.ok_or("no save in its timeline")?;
    let version = row.was.clone().ok_or("nothing was there")?;
    let text = desk.ask(path, HistoryAsk::Text { version })?.text;
    Ok(text.ok_or("no text")?)
}

fn thirty() -> String {
    (1..=30).map(|n| format!("Zeile {n}\n")).collect()
}

/// Dies when a file put back from a chat in a subfolder, whose list covers the whole repository,
/// is put back with no copy of what it held.
#[test]
fn a_file_put_back_from_a_subfolders_chat_is_in_its_timeline() -> TestResult {
    let desk = Desk::new(true)?;
    let folder = desk.root.join("docs é");
    std::fs::create_dir_all(&folder)?;
    desk.put("eins\n")?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &folder)?;
    desk.put("größer\n")?;
    let file = changed(&desk, FILE)?;
    back(&desk, &chat, &folder, FILE, &file.id)?;
    assert_eq!(std::fs::read_to_string(desk.root.join(FILE))?, "eins\n");
    assert_eq!(before(&desk, FILE)?, "größer\n");
    // From the subfolder itself, a file in it has the same past.
    std::fs::write(folder.join("in é.txt"), "eins\n")?;
    desk.commit("One in the folder")?;
    std::fs::write(folder.join("in é.txt"), "größer\n")?;
    let file = changed(&desk, "docs é/in é.txt")?;
    back(&desk, &chat, &folder, "docs é/in é.txt", &file.id)?;
    let past = Timeline::new(&desk.home, &desk.sessions(), &folder, "in é.txt")?;
    let rows = past.answer(HistoryAsk::List { after: None })?.rows;
    assert!(rows.iter().any(|row| row.kind == HistoryKind::Save));
    Ok(())
}

/// Dies when what a renamed file held under its new name, which goes, is in no timeline.
#[test]
fn what_a_renamed_file_held_is_read_from_its_old_names_timeline() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put(&thirty())?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    git(&desk.root, &["mv", FILE, "neu 日本.rs"])?;
    let text = thirty().replace("Zeile 9\n", "größer\n");
    std::fs::write(desk.root.join("neu 日本.rs"), &text)?;
    let file = changed(&desk, "neu 日本.rs")?;
    back(&desk, &chat, &desk.root, "neu 日本.rs", &file.id)?;
    assert!(!desk.root.join("neu 日本.rs").exists());
    assert_eq!(std::fs::read_to_string(desk.root.join(FILE))?, thirty());
    assert_eq!(before(&desk, FILE)?, text);
    Ok(())
}

/// Dies when a piece is put back though what the file held could not be kept, or a refused one
/// moves the file, its new name or what is staged.
#[test]
fn nothing_is_put_back_whose_text_cannot_be_kept() -> TestResult {
    let desk = Desk::new(true)?;
    let other = desk.root.join("alt é.txt");
    desk.put(&thirty())?;
    std::fs::write(&other, thirty())?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    let text = thirty().replace("Zeile 2\n", "zwei\n");
    desk.put(&text.replace("Zeile 29\n", "größer\n"))?;
    git(&desk.root, &["mv", "alt é.txt", "neu é.txt"])?;
    std::fs::write(desk.root.join("neu é.txt"), &text)?;
    let stands = || -> Result<_, Box<dyn Error>> {
        let status = yi_tools::command("git")
            .args(["status", "--porcelain"])
            .current_dir(&desk.root)
            .output()?;
        let texts = [FILE, "neu é.txt"].map(|name| std::fs::read(desk.root.join(name)).ok());
        Ok((String::from_utf8(status.stdout)?, texts, other.exists()))
    };
    let was = stands()?;
    let store = desk.home.join(".yi/checkpoints");
    std::fs::rename(&store, desk.home.join("away"))?;
    std::fs::write(&store, "in the way")?;
    let (file, renamed) = (changed(&desk, FILE)?, changed(&desk, "neu é.txt")?);
    assert_eq!(file.hunks.len(), 2);
    for (path, id) in [
        (FILE, &file.hunks[0]),
        (FILE, &file.id),
        ("neu é.txt", &renamed.id),
    ] {
        let refused = back(&desk, &chat, &desk.root, path, id);
        let why = refused.err().ok_or("it was put back")?;
        assert_eq!(stands()?, was, "{path}: {why}");
        let said = "What it holds could not be kept, so nothing was put back: ";
        assert!(why.starts_with(said), "{why}");
    }
    Ok(())
}

/// Dies when a changed file too big for a patch cannot be put back, or leaves no copy.
#[test]
fn a_changed_file_past_the_limit_of_a_patch_goes_back_whole() -> TestResult {
    let desk = Desk::new(true)?;
    let big = "é\n".repeat(usize::try_from(yi_runtime::commit::FILE_CAP / 3)?);
    desk.put(&big)?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    let more = format!("{big}und mehr\n");
    desk.put(&more)?;
    let file = changed(&desk, FILE)?;
    assert_eq!((file.hunks.len(), file.patch.as_str()), (0, ""));
    back(&desk, &chat, &desk.root, FILE, &file.id)?;
    assert!(std::fs::read_to_string(desk.root.join(FILE))? == big);
    assert!(before(&desk, FILE)? == more);
    Ok(())
}

/// Dies when one piece goes back with no copy of the file as it stood, or takes its neighbour.
#[test]
fn a_piece_put_back_leaves_a_copy_of_the_file_as_it_stood() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put(&thirty())?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    let one = thirty().replace("Zeile 2\n", "zwei\n");
    let both = one.replace("Zeile 29\n", "größer\n");
    desk.put(&both)?;
    let file = changed(&desk, FILE)?;
    back(&desk, &chat, &desk.root, FILE, &file.hunks[1])?;
    assert_eq!(std::fs::read_to_string(desk.root.join(FILE))?, one);
    assert_eq!(before(&desk, FILE)?, both);
    Ok(())
}

/// Dies when text that is only staged goes with a removed file put back, or with a new name: no
/// disk has it.
#[test]
fn text_that_is_only_staged_stays_or_stops_the_put_back() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put(&thirty())?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    let staged = thirty().replace("Zeile 9\n", "nur vorgemerkt é\n");
    desk.put(&staged)?;
    git(&desk.root, &["add", "-A"])?;
    std::fs::remove_file(desk.root.join(FILE))?;
    back(&desk, &chat, &desk.root, FILE, &changed(&desk, FILE)?.id)?;
    assert_eq!(std::fs::read_to_string(desk.root.join(FILE))?, thirty());
    let index = yi_tools::command("git")
        .args(["show", &format!(":0:{FILE}")])
        .current_dir(&desk.root)
        .output()?;
    assert_eq!(String::from_utf8(index.stdout)?, staged);
    desk.put(&thirty())?;
    git(&desk.root, &["add", "-A"])?;

    git(&desk.root, &["mv", FILE, "neu.rs"])?;
    std::fs::write(desk.root.join("neu.rs"), &staged)?;
    git(&desk.root, &["add", "-A"])?;
    let disk = staged.replace("Zeile 20\n", "auf der Platte\n");
    std::fs::write(desk.root.join("neu.rs"), &disk)?;
    let id = changed(&desk, "neu.rs")?.id;
    let refused = back(&desk, &chat, &desk.root, "neu.rs", &id);
    let why = "neu.rs has other text staged than on disk, and only one of the two would be kept. Nothing was put back; `git add` or `git reset` it first.";
    assert_eq!(refused, Err(why.to_owned()));
    assert_eq!(std::fs::read_to_string(desk.root.join("neu.rs"))?, disk);
    let stays = git(&desk.root, &["diff", "--cached", "--quiet", "--", FILE]);
    assert!(stays.is_err(), "the new name is staged no more");
    // What only grew on disk since it was staged is all kept with it.
    std::fs::write(desk.root.join("neu.rs"), format!("{staged}mehr\n"))?;
    let id = changed(&desk, "neu.rs")?.id;
    back(&desk, &chat, &desk.root, "neu.rs", &id)?;
    assert_eq!(before(&desk, FILE)?, format!("{staged}mehr\n"));
    Ok(())
}

/// Dies when a put back whose record cannot be written says nothing, or names an address of the
/// old text that the read tool cannot open.
#[test]
fn a_put_back_no_timeline_lists_says_where_the_old_text_is() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("eins\n")?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    desk.put("größer\n")?;
    let id = changed(&desk, FILE)?.id;
    let file = lock_session(&chat.store)
        .file_path()
        .ok_or("no file")?
        .clone();
    std::fs::rename(&file, desk.home.join("away"))?;
    std::fs::create_dir(&file)?;
    let said = back(&desk, &chat, &desk.root, FILE, &id);
    let said = said.err().ok_or("it was listed nowhere")?;
    assert_eq!(std::fs::read_to_string(desk.root.join(FILE))?, "eins\n");
    let (why, at) = said.split_once(" What it held is at ").ok_or(&*said)?;
    let lost = "It was put back, but the timeline does not list it: ";
    assert!(why.starts_with(lost), "{why}");
    let at = at.strip_suffix('.').ok_or("no end")?;
    let read = desk.read(Vec::new(), at)?;
    assert!(read.contains("größer"), "{at}: {read}");
    Ok(())
}

/// Dies when a changed link cannot be put back for where it points, or the file it points to is
/// kept as what it held.
#[test]
fn a_link_put_back_is_kept_as_a_link() -> TestResult {
    let desk = Desk::new(true)?;
    let link = desk.root.join("Verweis é");
    std::os::unix::fs::symlink("src", &link)?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    for to in ["/etc/shells", "src/", "nirgends é"] {
        std::fs::remove_file(&link)?;
        std::os::unix::fs::symlink(to, &link)?;
        let file = changed(&desk, "Verweis é")?;
        back(&desk, &chat, &desk.root, "Verweis é", &file.id)
            .map_err(|why| format!("{to}: {why}"))?;
        assert_eq!(std::fs::read_link(&link)?, Path::new("src"));
        let kept = serde_json::to_value(lock_session(&chat.store).entries().last())?;
        assert_eq!(kept["data"]["path"], "Verweis é", "{kept}");
        let was = kept["data"]["was"].as_str().ok_or("nothing kept")?;
        let read = chat.shots.show(&yi_tools::TreeId::new(was), "Verweis é")?;
        assert_eq!(read, to);
    }
    Ok(())
}

/// Dies when the older put back, of a branch's piece as the phone asks for it, leaves no copy, or
/// goes on where none can be made.
#[test]
fn a_piece_of_a_branch_put_back_leaves_a_copy_too() -> TestResult {
    let desk = Desk::new(true)?;
    desk.put("eins\n")?;
    desk.commit("Start")?;
    let chat = desk.chat("aaaa", &desk.root)?;
    desk.put("größer\n")?;
    let (store, away) = (desk.home.join(".yi/checkpoints"), desk.home.join("away"));
    std::fs::rename(&store, &away)?;
    std::fs::write(&store, "in the way")?;
    let press = || {
        let shown = "-eins\n+größer";
        yi_runtime::environment::revert_hunk(&desk.home, &desk.root, FILE, shown)
    };
    let refused = press().err().ok_or("it was put back")?;
    assert!(refused.contains("could not be kept"), "{refused}");
    assert_eq!(std::fs::read_to_string(desk.root.join(FILE))?, "größer\n");
    std::fs::remove_file(&store)?;
    std::fs::rename(&away, &store)?;
    let back = press()?.ok_or("nothing to record")?;
    back.record(&desk.home, &chat.store)?;
    assert_eq!(std::fs::read_to_string(desk.root.join(FILE))?, "eins\n");
    assert_eq!(before(&desk, FILE)?, "größer\n");
    Ok(())
}
