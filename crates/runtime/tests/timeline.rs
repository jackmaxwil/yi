//! One file's past, read back over real repositories, real snapshots and the session records
//! the runtime writes.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use yi_runtime::timeline::{Limits, Timeline, record_save};
use yi_session::{CreateOptions, JsonlRepo, SessionRepo as _, SharedSession, lock_session};
use yi_tools::Checkpoints;
use yi_types::checkpoint::{CheckpointAt, CheckpointData, TreeSnapshot};
use yi_types::draft::{DraftAsk, MAX_DRAFT, hash};
use yi_types::history::{HISTORY_PAGE, HistoryAsk, HistoryKind, HistoryResult, HistoryRow};
use yi_types::message::{AgentMessage, UserContent};

use crate::scratch::Scratch;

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

    fn compare(&self, row: &HistoryRow) -> Result<HistoryResult, String> {
        let (was, now) = (row.was.clone(), row.now.clone());
        self.ask(FILE, HistoryAsk::Compare { was, now })
    }

    fn save(&self, chat: &Chat, text: &str) -> TestResult {
        let was = std::fs::read(self.root.join(FILE)).ok();
        self.put(text)?;
        let (home, root) = (&self.home, &self.root);
        record_save(
            home,
            root,
            &chat.store,
            FILE,
            was.as_deref(),
            text.as_bytes(),
        )?;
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
            ("Write the first name", Some("src/first.rs")),
        ],
        "a rename alone changed no content"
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

    let within = |commits, chats| {
        let limits = Limits { commits, chats };
        let timeline = desk.timeline(FILE)?.within(limits);
        timeline.answer(HistoryAsk::List { after: None })
    };
    assert_eq!(within(51, 1)?.notes, Vec::<String>::new());
    let cut = within(50, 1)?;
    assert_eq!(cut.total, 50);
    let note = cut.notes.first().ok_or("a notice")?;
    assert!(
        note.starts_with("[… 50 commits read") && note.contains("git log --follow"),
        "{note}"
    );
    drop(desk.chat("aaaa", &desk.root)?);
    assert_eq!(within(51, 1)?.notes.len(), 0);
    drop(desk.chat("bbbb", &desk.root)?);
    let cut = within(51, 1)?.notes;
    let note = cut.first().ok_or("a notice")?;
    assert!(note.starts_with("[… 1 of 2 chats read"), "{note}");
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
    let wrote = |line| -> Result<Option<String>, String> {
        Ok(desk.timeline(FILE)?.wrote(line).map(|row| row.wrote()))
    };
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
    assert_eq!(desk.timeline(FILE)?.wrote(1).map(|row| row.id), None);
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
    let replaced = chat.shots.capture()?;
    desk.put("1\n")?;
    lock_session(&chat.store).append_custom_record(&CheckpointData {
        tree: replaced.as_str().to_owned(),
        at: CheckpointAt::Undo,
        after: Some(chat.shots.capture()?.as_str().to_owned()),
        leaf: None,
        root: Some(chat.root.clone()),
        steps_off: None,
    })?;
    let list = desk.list(FILE)?;
    let row = list.rows.first().ok_or("a row")?;
    assert_eq!((row.who(), &*row.title), ("You", "Put back by undo"));
    assert!(
        desk.compare(row)?
            .patch
            .is_some_and(|patch| patch.contains("+1"))
    );
    assert_eq!(list.rows.len(), 2);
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
    // A saved text answers by its own name, so only the gate minds the path beside it.
    desk.save(&desk.chat("one", &desk.root)?, "日本\n")?;
    let row = desk.list(FILE)?.rows.remove(0);
    let version = row.now.ok_or("an address")?;
    let (at, _) = version.rsplit_once("/src/").ok_or("a path")?;
    let beside = format!("{at}/src/other.rs");
    let text = desk.ask(FILE, HistoryAsk::Text { version: beside })?.text;
    assert_eq!(text.as_deref(), Some("日本\n"));
    for bad in [
        format!("{at}/.git/config"),
        "git://-x/a".into(),
        "https://a/b".into(),
    ] {
        assert!(desk.ask(FILE, HistoryAsk::Text { version: bad }).is_err());
    }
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
