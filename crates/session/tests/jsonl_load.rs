use std::error::Error;
use std::fs;
use std::path::PathBuf;

use yi_session::{
    CreateOptions, EntryQuery, ForkScope, JsonlRepo, LogOptions, SessionRepo, SessionStore,
    SharedSession, load_session, lock_session, session_directory_name,
};

#[path = "../../types/tests/support/scratch.rs"]
mod scratch;
use scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

fn golden_fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../types/tests/fixtures/v4-golden.jsonl")
}

#[test]
fn loads_a_pi_generated_v4_session_file() -> TestResult {
    let dir = Scratch::new("yi-session-jsonl")?;
    let path = dir.join("golden.jsonl");
    fs::copy(golden_fixture(), &path)?;
    let store = load_session(&path)?;

    assert_eq!(store.metadata().id, "fixture-a");
    let entries = store.find_entries(&EntryQuery::default())?;
    assert!(!entries.is_empty());
    let log = store.log(&LogOptions::default())?;
    assert_eq!(log.len(), 40);
    assert!(store.lanes().iter().any(|pointer| pointer.lane == "thread"));
    assert!(store.stats().message_count > 0);
    Ok(())
}

/// Dies with a writer deleting a line: a load leaves a torn tail as it is, and the next writer
/// closes it with a newline and saves after it, so the half line stays and loads skip it.
#[test]
fn a_torn_tail_is_closed_kept_and_skipped() -> TestResult {
    let dir = Scratch::new("yi-session-jsonl")?;
    let path = dir.join("torn.jsonl");
    let header = r#"{"kind":"header","version":4,"id":"torn","createdAt":1,"cwd":"/tmp"}"#;
    let entry = r#"{"kind":"entry","lane":"main","type":"custom","id":"e1","customType":"note","parentId":null,"seq":1,"timestamp":1}"#;
    let torn = format!("{header}\n{entry}\n{{\"kind\":\"ent");
    fs::write(&path, &torn)?;

    let mut store = load_session(&path)?;
    assert_eq!(store.find_entries(&EntryQuery::default())?.len(), 1);
    assert_eq!(
        fs::read_to_string(&path)?,
        torn,
        "a reader rewrote the file"
    );
    store.set_name(Some("after".to_owned()))?;
    let sealed = store
        .take_torn_lines()
        .ok_or("the closed line was not named")?;
    assert_eq!((sealed.count, sealed.first_line), (1, 3));
    let repaired = fs::read_to_string(&path)?;
    assert!(
        repaired.starts_with(&format!("{torn}\n{{\"kind\":\"fact\"")),
        "{repaired}"
    );
    let mut reloaded = load_session(&path)?;
    assert_eq!(reloaded.name().as_deref(), Some("after"));
    let skipped = (reloaded.take_torn_lines()).ok_or("the skipped line was not counted")?;
    let note = skipped.torn_note();
    assert!(note.contains("at line 3"), "{note}");
    Ok(())
}

/// Dies with a writer closing a line another writer is still writing: one that ends within the
/// wait is read whole, with no newline of this writer's inside it.
#[test]
fn a_writer_waits_for_a_line_another_is_finishing() -> TestResult {
    use std::io::Write;
    let dir = Scratch::new("yi-session-finishing")?;
    let path = dir.join("finishing.jsonl");
    let header = r#"{"kind":"header","version":4,"id":"finishing","createdAt":1,"cwd":"/tmp"}"#;
    let entry = r#"{"kind":"entry","lane":"main","type":"custom","id":"e1","customType":"note","parentId":null,"seq":1,"timestamp":1}"#;
    fs::write(&path, format!("{header}\n"))?;
    let mut store = load_session(&path)?;
    let (head, tail) = entry.split_at_checked(40).ok_or("not a boundary")?;
    let tail = format!("{tail}\n");
    let mut other = fs::OpenOptions::new().append(true).open(&path)?;
    other.write_all(head.as_bytes())?;
    let finisher = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(30));
        other.write_all(tail.as_bytes())
    });
    store.set_name(Some("after".to_owned()))?;
    finisher.join().map_err(|_| "the finisher panicked")??;
    assert_eq!(store.take_torn_lines(), None);
    let text = fs::read_to_string(&path)?;
    assert!(
        text.starts_with(&format!("{header}\n{entry}\n{{")),
        "{text}"
    );
    let reloaded = load_session(&path)?;
    assert_eq!(reloaded.find_entries(&EntryQuery::default())?.len(), 1);
    assert_eq!(reloaded.name().as_deref(), Some("after"));
    Ok(())
}

/// Dies with one shared staging name: two loads repairing the same torn file wrote one temp
/// file, and the rename that lost found it gone.
#[test]
fn loads_repairing_one_torn_file_at_once_all_succeed() -> TestResult {
    let dir = Scratch::new("yi-session-jsonl")?;
    let path = dir.join("golden-torn.jsonl");
    let mut torn = fs::read_to_string(golden_fixture())?;
    torn.push_str("{\"kind\":\"ent");
    fs::write(&path, &torn)?;
    let loads: Vec<_> = (0..8)
        .map(|_| {
            let path = path.clone();
            std::thread::spawn(move || load_session(&path).map(|store| store.metadata().id.clone()))
        })
        .collect();
    for load in loads {
        let id = load.join().map_err(|_| "a load panicked")??;
        assert_eq!(id, "fixture-a");
    }
    assert_eq!(
        fs::read_to_string(&path)?,
        torn,
        "a reader rewrote the file"
    );
    Ok(())
}

#[test]
fn reterminates_a_file_missing_its_trailing_newline() -> TestResult {
    let dir = Scratch::new("yi-session-jsonl")?;
    let path = dir.join("unterminated.jsonl");
    let header = r#"{"kind":"header","version":4,"id":"unterminated","createdAt":1,"cwd":"/tmp"}"#;
    let entry = r#"{"kind":"entry","lane":"main","type":"custom","id":"e1","customType":"note","parentId":null,"seq":1,"timestamp":1}"#;
    fs::write(&path, format!("{header}\n{entry}"))?;

    let mut store = load_session(&path)?;
    assert_eq!(store.find_entries(&EntryQuery::default())?.len(), 1);
    assert_eq!(fs::read_to_string(&path)?, format!("{header}\n{entry}"));
    store.set_name(Some("after".to_owned()))?;
    let repaired = fs::read_to_string(&path)?;
    assert!(
        repaired.starts_with(&format!("{header}\n{entry}\n{{")),
        "{repaired}"
    );
    let reloaded = load_session(&path)?;
    assert_eq!(reloaded.find_entries(&EntryQuery::default())?.len(), 1);
    assert_eq!(reloaded.name().as_deref(), Some("after"));
    Ok(())
}

#[test]
fn rejects_a_mid_file_corrupt_line() -> TestResult {
    let dir = Scratch::new("yi-session-jsonl")?;
    let path = dir.join("corrupt.jsonl");
    let header = r#"{"kind":"header","version":4,"id":"corrupt","createdAt":1,"cwd":"/tmp"}"#;
    let entry = r#"{"kind":"entry","lane":"main","type":"custom","id":"e1","customType":"note","parentId":null,"seq":1,"timestamp":1}"#;
    fs::write(&path, format!("{header}\nnot json\n{entry}\n"))?;

    match load_session(&path) {
        Ok(_) => Err("expected invalid_entry for mid-file corruption".into()),
        Err(error) => {
            assert_eq!(error.code(), "invalid_entry");
            Ok(())
        }
    }
}

/// A listing names a session from its first prompt, and a name fact written later wins.
#[test]
fn list_names_sessions_from_the_first_prompt_or_the_name_fact() -> TestResult {
    let dir = Scratch::new("yi-session-jsonl")?;
    let mut repo = JsonlRepo::new(dir.to_path_buf(), "/tmp/yi-named");
    let header = |id: &str, at: u64| {
        format!(
            r#"{{"kind":"header","version":4,"id":"{id}","createdAt":{at},"cwd":"/tmp/yi-named"}}"#
        )
    };
    let user = r#"{"kind":"entry","lane":"main","type":"message","id":"e1","message":{"role":"user","content":"  fix the login bug\nand the logout one","timestamp":0},"parentId":null,"seq":1,"timestamp":1}"#;
    let fact = r#"{"kind":"fact","seq":2,"fact":"name","name":"login work"}"#;
    let sessions = dir.join("--tmp-yi-named--");
    fs::create_dir_all(&sessions)?;
    fs::write(
        sessions.join("1_first.jsonl"),
        format!("{}\n{user}\n", header("first", 1)),
    )?;
    fs::write(
        sessions.join("2_named.jsonl"),
        format!("{}\n{user}\n{fact}\n", header("named", 2)),
    )?;
    fs::write(
        sessions.join("3_bare.jsonl"),
        format!("{}\n", header("bare", 3)),
    )?;
    let listed = repo.list()?;
    let names: Vec<(String, Option<String>)> = listed
        .iter()
        .map(|metadata| (metadata.id.clone(), metadata.name.clone()))
        .collect();
    assert_eq!(
        names,
        vec![
            ("bare".to_owned(), None),
            ("named".to_owned(), Some("login work".to_owned())),
            ("first".to_owned(), Some("fix the login bug".to_owned())),
        ]
    );
    Ok(())
}

/// A long file parses in parallel chunks yet replays in order, repairs a torn tail, and names
/// the true line of a corrupt one.
#[test]
fn a_long_session_loads_in_order_across_parse_chunks() -> TestResult {
    let dir = Scratch::new("yi-session-jsonl")?;
    let path = dir.join("long.jsonl");
    let mut body =
        r#"{"kind":"header","version":4,"id":"long","createdAt":1,"cwd":"/tmp"}"#.to_owned();
    let mut parent = "null".to_owned();
    for seq in 1..=3000 {
        body.push_str(&format!(
            "\n{{\"kind\":\"entry\",\"lane\":\"main\",\"type\":\"custom\",\"id\":\"e{seq}\",\"customType\":\"note\",\"parentId\":{parent},\"seq\":{seq},\"timestamp\":1}}"
        ));
        parent = format!("\"e{seq}\"");
    }
    fs::write(&path, format!("{body}\n{{\"kind\":\"ent"))?;
    let store = load_session(&path)?;
    let entries = store.find_entries(&EntryQuery {
        order: yi_session::EntryOrder::OldestFirst,
        ..EntryQuery::default()
    })?;
    let ids: Vec<String> = entries.iter().map(|entry| entry.id().to_owned()).collect();
    let expected: Vec<String> = (1..=3000).map(|seq| format!("e{seq}")).collect();
    assert_eq!(ids, expected);
    assert_eq!(
        fs::read_to_string(&path)?,
        format!("{body}\n{{\"kind\":\"ent")
    );

    let corrupt = body.replacen("\"id\":\"e2500\"", "\"id\":", 1);
    fs::write(&path, format!("{corrupt}\n"))?;
    let error = load_session(&path)
        .err()
        .ok_or("a corrupt line must fail")?;
    assert!(error.to_string().contains("line 2501"), "{error}");
    Ok(())
}

/// The list index reads only what changed: a grown file from its tail, a shrunk one whole, a
/// deleted one drops out, and a corrupt index is rebuilt from the files.
#[test]
fn the_list_index_follows_appends_shrinks_deletes_and_corruption() -> TestResult {
    let dir = Scratch::new("yi-session-jsonl")?;
    let mut repo = JsonlRepo::new(dir.to_path_buf(), "/tmp/yi-indexed");
    let sessions = dir.join("--tmp-yi-indexed--");
    fs::create_dir_all(&sessions)?;
    let header = |id: &str, at: u64| {
        format!(
            r#"{{"kind":"header","version":4,"id":"{id}","createdAt":{at},"cwd":"/tmp/yi-indexed"}}"#
        )
    };
    let user = |text: &str| {
        format!(
            r#"{{"kind":"entry","lane":"main","type":"message","id":"e1","message":{{"role":"user","content":"{text}","timestamp":0}},"parentId":null,"seq":1,"timestamp":1}}"#
        )
    };
    let fact = r#"{"kind":"fact","seq":2,"fact":"name","name":"renamed"}"#;
    let (first, second) = (sessions.join("1_a.jsonl"), sessions.join("2_b.jsonl"));
    fs::write(
        &first,
        format!("{}\n{}\n", header("a", 1), user("fix login")),
    )?;
    fs::write(&second, format!("{}\n", header("b", 2)))?;
    fs::write(sessions.join("notes.jsonl"), "{\"not\":\"a session\"}\n")?;
    type Names = Vec<(String, Option<String>)>;
    let mut names = || -> Result<Names, Box<dyn Error>> {
        Ok(repo
            .list()?
            .into_iter()
            .map(|metadata| (metadata.id, metadata.name))
            .collect())
    };
    let named = |pairs: &[(&str, Option<&str>)]| -> Names {
        pairs
            .iter()
            .map(|(id, name)| ((*id).to_owned(), name.map(str::to_owned)))
            .collect()
    };
    assert_eq!(names()?, named(&[("b", None), ("a", Some("fix login"))]));
    assert!(
        sessions.join(".index.json").exists(),
        "the first list writes the index"
    );

    let append = |path: &std::path::Path, line: &str| -> std::io::Result<()> {
        use std::io::Write;
        writeln!(fs::OpenOptions::new().append(true).open(path)?, "{line}")
    };
    append(&first, fact)?;
    append(&second, &user("second prompt"))?;
    assert_eq!(
        names()?,
        named(&[("b", Some("second prompt")), ("a", Some("renamed"))]),
        "grown files are read from their tails"
    );

    fs::write(
        &first,
        format!("{}\n{}\n", header("a", 1), user("fix login")),
    )?;
    fs::remove_file(&second)?;
    assert_eq!(
        names()?,
        named(&[("a", Some("fix login"))]),
        "a shrunk file is reread"
    );
    let index = fs::read_to_string(sessions.join(".index.json"))?;
    assert!(
        !index.contains("2_b.jsonl"),
        "a deleted file leaves the index"
    );

    fs::write(sessions.join(".index.json"), "not json")?;
    assert_eq!(
        names()?,
        named(&[("a", Some("fix login"))]),
        "a corrupt index is rebuilt"
    );
    Ok(())
}

/// Dies with `delete` removing only the file: the children a session spawned stay on disk
/// under `<file stem>/children/` with nothing left that points at them.
#[test]
fn deleting_a_session_deletes_the_children_it_holds() -> TestResult {
    let dir = Scratch::new("yi-session-children")?;
    let mut repo = JsonlRepo::new(dir.to_path_buf(), "/work");
    let session = repo.create(yi_session::CreateOptions {
        id: Some("root".to_owned()),
        ..Default::default()
    })?;
    let file = yi_session::lock_session(&session)
        .file_path()
        .cloned()
        .ok_or("no file")?;
    let children = file.with_extension("").join("children/sub-1a2b3c4d");
    fs::create_dir_all(&children)?;
    fs::write(children.join("child.jsonl"), "{}\n")?;
    let sibling = dir.join("other");
    fs::create_dir_all(&sibling)?;
    repo.delete("root")?;
    assert!(!file.exists());
    assert!(
        !file.with_extension("").exists(),
        "the children went with it"
    );
    assert!(sibling.exists(), "nothing beside it is touched");
    Ok(())
}

fn pi_unknown_fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../types/tests/fixtures/v4-pi-unknown.jsonl")
}

/// Dies with a session Pi or a newer Yi wrote refused whole as an invalid file: its unknown
/// lines are kept byte for byte, counted for the resume note, and a new turn appends after them.
#[test]
fn a_pi_session_with_entry_types_yi_lacks_loads_keeps_its_tree_and_its_bytes() -> TestResult {
    let dir = Scratch::new("yi-session-jsonl")?;
    let path = dir.join("pi-unknown.jsonl");
    fs::copy(pi_unknown_fixture(), &path)?;
    let before = fs::read_to_string(&path)?;
    let mut store = load_session(&path)?;

    let unread = store
        .take_unread_lines()
        .ok_or("the unknown lines were not counted")?;
    assert_eq!((unread.count, unread.first_line), (6, 4));
    assert!(unread.note().contains("6 lines"), "{}", unread.note());
    assert_eq!(store.leaf_id("main")?.as_deref(), Some("yi-after"));
    let message = yi_types::message::AgentMessage::User {
        content: yi_types::message::UserContent::Text("resumed".to_owned()),
        timestamp: 1,
        attribution: Default::default(),
    };
    store.append_message("main", message)?;

    let after = fs::read_to_string(&path)?;
    assert!(
        after.starts_with(&before),
        "a known build rewrote the lines it cannot read"
    );
    let mut reloaded = load_session(&path)?;
    assert_eq!(reloaded.take_unread_lines(), Some(unread));
    assert_eq!(reloaded.log(&LogOptions::default())?.len(), 10);
    let branch = reloaded.find_entries_on_branch(
        "main",
        &EntryQuery::default(),
        &yi_session::BranchBounds::default(),
    )?;
    let types: Vec<&str> = branch
        .iter()
        .map(yi_types::entry::Entry::type_name)
        .collect();
    assert_eq!(
        types,
        [
            "message", "message", "unknown", "unknown", "unknown", "unknown", "message", "message"
        ]
    );
    Ok(())
}

/// Dies with a session a newer build wrote refused whole as invalid: one content block or stop
/// reason this build lacks no longer costs the file, its bytes stay, and a new turn appends after.
#[test]
fn a_session_with_content_and_stop_reasons_yi_lacks_loads_and_keeps_its_bytes() -> TestResult {
    let dir = Scratch::new("yi-session-jsonl")?;
    let path = dir.join("unknown-content.jsonl");
    fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../types/tests/fixtures/v4-unknown-content.jsonl"),
        &path,
    )?;
    let before = fs::read_to_string(&path)?;
    let mut store = load_session(&path)?;
    assert_eq!(store.stats().message_count, 5);
    assert_eq!(store.leaf_id("main")?.as_deref(), Some("u2"));
    let message = yi_types::message::AgentMessage::User {
        content: yi_types::message::UserContent::Text("resumed".to_owned()),
        timestamp: 1,
        attribution: Default::default(),
    };
    store.append_message("main", message)?;
    let after = fs::read_to_string(&path)?;
    assert!(
        after.starts_with(&before),
        "a known build rewrote the blocks it cannot read"
    );
    assert_eq!(load_session(&path)?.stats().message_count, 6);
    Ok(())
}

struct FailsMidLine {
    file: fs::File,
    budget: usize,
}

impl std::io::Write for FailsMidLine {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.budget == 0 {
            return Err(std::io::Error::other("No space left on device"));
        }
        let take = bytes.len().min(self.budget);
        self.budget = self.budget.saturating_sub(take);
        self.file.write(bytes.get(..take).unwrap_or_default())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// Dies with the disk-full incident: a write that stops mid-line left half a line the next append
/// landed after, so the session failed to load. The failed append is cut back to where it began.
#[test]
fn a_short_write_leaves_the_file_as_it_was() -> TestResult {
    let dir = Scratch::new("yi-session-jsonl")?;
    let path = dir.join("short.jsonl");
    fs::copy(golden_fixture(), &path)?;
    let before = fs::read(&path)?;
    let file = fs::OpenOptions::new().append(true).open(&path)?;
    let cut = file.try_clone()?;
    let mut short = FailsMidLine { file, budget: 17 };
    let line = br#"{"kind":"entry","lane":"main","type":"custom","id":"late"}"#;
    let written = yi_session::append_line(&mut short, before.len() as u64, line, |len| {
        cut.set_len(len)
    });
    assert!(written.is_err(), "the short write must still fail");
    assert_eq!(fs::read(&path)?, before);
    load_session(&path)?;
    Ok(())
}

fn every_accessor(store: &mut SessionStore) -> Result<String, Box<dyn Error>> {
    let unread = store.take_unread_lines();
    let log = store.log(&LogOptions::default())?;
    let (meta, lanes, stats) = (store.metadata(), store.lanes(), store.stats());
    let (goal, name) = (store.goal(), store.name());
    Ok(format!(
        "{log:?}\n{meta:?}\n{lanes:?}\n{stats:?}\n{goal:?}\n{name:?}\n{unread:?}"
    ))
}

/// A fork builds its store from the mutations it wrote rather than reading them back, so the
/// store must be the one its file loads as: the session a later resume shows.
#[test]
fn a_forked_store_is_the_store_its_file_loads_as() -> TestResult {
    let dir = Scratch::new("yi-session-fork-reread")?;
    let sessions = dir.join(session_directory_name("/tmp/yi-fixture"));
    fs::create_dir_all(&sessions)?;
    fs::copy(
        golden_fixture(),
        sessions.join("1787544431469_fixture-a.jsonl"),
    )?;
    let mut repo = JsonlRepo::new(dir.to_path_buf(), "/tmp/yi-fixture");
    let branch = ForkScope::Branch {
        entry_id: Some("e8".to_owned()),
        position: None,
    };
    for (id, scope) in [("tree", ForkScope::Tree), ("branch", branch)] {
        let options = CreateOptions {
            id: Some(id.to_owned()),
            ..CreateOptions::default()
        };
        let fork = repo.fork("fixture-a", &scope, options)?;
        let mut fork = lock_session(&fork);
        let mut reread = load_session(fork.file_path().ok_or("a fork has a file")?)?;
        assert_eq!(
            every_accessor(&mut fork)?,
            every_accessor(&mut reread)?,
            "{id}"
        );
    }
    Ok(())
}

fn roles(store: &SessionStore) -> Result<Vec<String>, Box<dyn Error>> {
    let entries = store.find_entries(&EntryQuery::default())?;
    Ok((entries.iter())
        .filter_map(|entry| match entry {
            yi_types::entry::Entry::Message { message, .. } => serde_json::to_value(message)
                .ok()?["role"]
                .as_str()
                .map(str::to_owned),
            _ => None,
        })
        .collect())
}

fn damaged(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Dies with a file two writers appended to at once refused whole on the next load. Both
/// fixtures are that damage as the binary wrote it: a title landing through an evicted handle
/// (a title held back 600 ms at the model), and `yi ask --session` beside a live `yi acp` on
/// main before this change. Every message is kept, the bytes are not touched, and a new append
/// numbers past what was read.
#[test]
fn a_session_two_writers_appended_to_loads_whole_and_says_so() -> TestResult {
    for (name, counted, from, messages) in [
        ("v4-stale-title-duplicate-seq.jsonl", 5, 23, 6),
        ("v4-second-process-duplicate-seq.jsonl", 11, 12, 6),
    ] {
        let dir = Scratch::new("yi-session-two-writers")?;
        let path = dir.join(name);
        fs::copy(damaged(name), &path)?;
        let before = fs::read_to_string(&path)?;
        let mut store = load_session(&path)?;
        let lines =
            (store.take_resequenced_lines()).ok_or("the renumbered lines were not counted")?;
        assert_eq!((lines.count, lines.first_line), (counted, from), "{name}");
        let note = lines.resequenced_note();
        assert!(
            note.contains("Two writers appended") && note.contains(&format!("from line {from}")),
            "{note}"
        );
        for line in before.lines().skip(1) {
            let line: serde_json::Value = serde_json::from_str(line)?;
            if let Some(id) = line["id"].as_str().filter(|_| line["kind"] == "entry") {
                let read = store.entry(id).ok_or("an entry was not read")?;
                assert_eq!(read.parent_id(), line["parentId"].as_str(), "{name}: {id}");
            }
        }
        let mut held = roles(&store)?;
        held.sort();
        assert_eq!(held.len(), messages, "{name}: {held:?}");
        let message = yi_types::message::AgentMessage::User {
            content: yi_types::message::UserContent::Text("resumed".to_owned()),
            timestamp: 1,
            attribution: Default::default(),
        };
        store.append_message("main", message)?;
        assert_eq!(
            fs::read_to_string(&path)?
                .strip_prefix(&before)
                .map(|rest| rest.lines().count()),
            Some(1),
            "{name}"
        );
        let reloaded = load_session(&path)?;
        assert_eq!(roles(&reloaded)?.len(), messages + 1, "{name}");
        let log = reloaded.log(&LogOptions::default())?;
        let seqs: Vec<u64> = log
            .iter()
            .filter_map(yi_types::wire::Mutation::seq)
            .collect();
        assert!(
            seqs.windows(2).all(|pair| pair[0] < pair[1]),
            "{name}: {seqs:?}"
        );
    }
    Ok(())
}

/// Dies with a cursor naming a sequence number meaning another line on the next load of a
/// recovered file: the renumbering is the same each time, so a cursor taken from one load
/// returns the same later lines from another.
#[test]
fn a_cursor_into_a_recovered_file_names_the_same_lines_on_every_load() -> TestResult {
    let dir = Scratch::new("yi-session-cursor")?;
    let path = dir.join("two.jsonl");
    fs::copy(damaged("v4-second-process-duplicate-seq.jsonl"), &path)?;
    let after = |store: &SessionStore| -> Result<Vec<String>, Box<dyn Error>> {
        let options = LogOptions {
            after_seq: Some(11),
            ..LogOptions::default()
        };
        Ok((store.log(&options)?.iter())
            .map(|m| serde_json::to_string(m).unwrap_or_default())
            .collect())
    };
    let first = after(&load_session(&path)?)?;
    assert!(!first.is_empty());
    assert_eq!(after(&load_session(&path)?)?, first);
    Ok(())
}

/// Dies with recovery reading more than a second writer's damage: a line numbered 0 at line 3,
/// or a gap, is refused as before.
#[test]
fn a_line_far_out_of_sequence_is_still_refused() -> TestResult {
    let dir = Scratch::new("yi-session-out-of-place")?;
    let header = r#"{"kind":"header","version":4,"id":"odd","createdAt":1,"cwd":"/tmp"}"#;
    let entry = |id: &str, parent: &str, seq: u64| {
        format!(
            r#"{{"kind":"entry","lane":"main","type":"custom","id":"{id}","customType":"note","parentId":{parent},"seq":{seq},"timestamp":1}}"#
        )
    };
    for (name, second) in [
        ("zero", entry("e2", "\"e1\"", 0)),
        ("gap", entry("e2", "\"e1\"", 5)),
    ] {
        let path = dir.join(format!("{name}.jsonl"));
        fs::write(
            &path,
            format!("{header}\n{}\n{second}\n", entry("e1", "null", 1)),
        )?;
        let refused = load_session(&path)
            .err()
            .ok_or("an out-of-place line loaded")?;
        assert!(refused.to_string().contains("line 3"), "{name}: {refused}");
    }
    Ok(())
}

/// Dies with a fork of a recovered file writing an unknown line other than as read: every field
/// but the number the fork gives it comes out byte for byte, with none added.
#[test]
fn a_fork_of_a_recovered_file_re_emits_an_unknown_line_as_read() -> TestResult {
    let dir = Scratch::new("yi-session-fork-unknown")?;
    let mut repo = JsonlRepo::new(dir.join("sessions"), "/w");
    let made = repo.create(CreateOptions::default())?;
    let id = lock_session(&made).metadata().id.clone();
    let path = lock_session(&made).file_path().cloned().ok_or("no file")?;
    drop(made);
    let damage = fs::read_to_string(damaged("v4-stale-title-duplicate-seq.jsonl"))?;
    let body: Vec<&str> = damage.lines().skip(1).collect();
    let mut text = fs::read_to_string(&path)?;
    for line in &body {
        text.push_str(line);
        text.push('\n');
    }
    let leaf = load_session_text(&path, &text)?;
    let unknown = format!(
        r#"{{"kind":"entry","lane":"main","type":"future_note","id":"u1","parentId":"{leaf}","seq":{},"timestamp":7,"zeta":{{"b":1,"a":[2,3]}},"alpha":"kept"}}"#,
        body.len() + 1
    );
    text.push_str(&unknown);
    text.push('\n');
    fs::write(&path, &text)?;
    let message = yi_types::message::AgentMessage::User {
        content: yi_types::message::UserContent::Text("after".to_owned()),
        timestamp: 1,
        attribution: Default::default(),
    };
    load_session(&path)?.append_message("main", message)?;
    let fork = repo.fork(&id, &ForkScope::default(), CreateOptions::default())?;
    let forked = fs::read_to_string(lock_session(&fork).file_path().ok_or("no fork file")?)?;
    let line = (forked.lines())
        .find(|line| line.contains("\"u1\""))
        .ok_or("the unknown line was not forked")?;
    // The fork writes its own number and keeps the lane in its pointer, as main's forks do.
    let cut = |line: &str| -> String {
        let line = line.replacen(r#""lane":"main","#, "", 1);
        match line.split_once(r#""seq":"#) {
            Some((head, tail)) => format!(
                "{head}{}",
                tail.split_once(',').map_or("", |(_, rest)| rest)
            ),
            None => line,
        }
    };
    assert_eq!(cut(line), cut(&unknown));
    Ok(())
}

/// The lane leaf a file's text ends on, read as a load reads it.
fn load_session_text(path: &std::path::Path, text: &str) -> Result<String, Box<dyn Error>> {
    fs::write(path, text)?;
    let store = load_session(path)?;
    Ok(store.leaf_id("main")?.ok_or("no leaf")?)
}

/// Dies with two handles on one file numbering a line the other already wrote, or one of them
/// refused: each reads what the other appended before it writes, and a retired one writes nothing.
#[test]
fn two_handles_on_one_file_interleave_and_a_retired_one_writes_nothing() -> TestResult {
    let dir = Scratch::new("yi-session-handles")?;
    let mut repo = JsonlRepo::new(dir.join("sessions"), "/w");
    let one = repo.create(CreateOptions::default())?;
    let id = lock_session(&one).metadata().id.clone();
    let two = repo.open(&id)?;
    for turn in 0..3 {
        for (who, store) in [("one", &one), ("two", &two)] {
            let message = yi_types::message::AgentMessage::User {
                content: yi_types::message::UserContent::Text(format!("{who} {turn}")),
                timestamp: 1,
                attribution: Default::default(),
            };
            lock_session(store).append_message("main", message)?;
        }
    }
    let mut reread = load_session(lock_session(&one).file_path().ok_or("no file")?)?;
    assert_eq!(
        reread.take_resequenced_lines(),
        None,
        "two writers under the lock left damage"
    );
    assert_eq!(roles(&reread)?.len(), 6);
    lock_session(&one).retire();
    let retired = lock_session(&one).set_name(Some("after".to_owned()));
    assert!(
        matches!(retired, Err(yi_session::SessionError::Stale(_))),
        "{retired:?}"
    );
    lock_session(&two).set_name(Some("two".to_owned()))?;
    assert_eq!(
        lock_session(&repo.open(&id)?).name().as_deref(),
        Some("two")
    );
    Ok(())
}

/// Dies with a reader replacing a file a writer is mid-way through: a load that met a large line
/// not yet ended renamed a cut copy over the file, and the writer's line landed in a file
/// nobody reads. The reader leaves the file as it is, and the writer finishes and saves on.
#[test]
fn a_reader_during_a_half_written_line_leaves_the_file_and_the_writer_saves_on() -> TestResult {
    use std::io::Write;
    use std::os::unix::fs::MetadataExt;
    let dir = Scratch::new("yi-session-half-line")?;
    let mut repo = JsonlRepo::new(dir.join("sessions"), "/w");
    let writer = repo.create(CreateOptions::default())?;
    let path = lock_session(&writer)
        .file_path()
        .cloned()
        .ok_or("no file")?;
    let message = |text: &str| yi_types::message::AgentMessage::User {
        content: yi_types::message::UserContent::Text(text.to_owned()),
        timestamp: 1,
        attribution: Default::default(),
    };
    lock_session(&writer).append_message("main", message("first"))?;
    let inode = fs::metadata(&path)?.ino();
    let large = "x".repeat(256 * 1024);
    let line = {
        let mut probe = load_session(&path)?;
        probe.append_message("main", message(&large))?;
        let text = fs::read_to_string(&path)?;
        let last = text.lines().last().ok_or("no line")?.to_owned();
        let shorter = text
            .strip_suffix(&format!("{last}\n"))
            .ok_or("no tail")?
            .to_owned();
        fs::write(&path, shorter)?;
        last
    };
    let (head, tail) = line
        .split_at_checked(line.len() / 2)
        .ok_or("not a boundary")?;
    let file = fs::OpenOptions::new().append(true).open(&path)?;
    file.lock()?;
    (&file).write_all(head.as_bytes())?;
    let read = load_session(&path)?;
    assert_eq!(roles(&read)?.len(), 1, "the reader read the half line");
    assert_eq!(
        fs::metadata(&path)?.ino(),
        inode,
        "a reader replaced the file"
    );
    (&file).write_all(format!("{tail}\n").as_bytes())?;
    file.unlock()?;
    drop(file);
    lock_session(&writer).append_message("main", message("third"))?;
    let after = load_session(&path)?;
    assert_eq!(roles(&after)?.len(), 3);
    Ok(())
}

type Writers = (Scratch, JsonlRepo, String, [SharedSession; 2]);

/// Two handles on one new session, each a writer with its own context.
fn two_writers(tag: &str) -> Result<Writers, Box<dyn Error>> {
    let dir = Scratch::new(tag)?;
    let mut repo = JsonlRepo::new(dir.join("sessions"), "/w");
    let one = repo.create(CreateOptions::default())?;
    let id = lock_session(&one).metadata().id.clone();
    let two = repo.open(&id)?;
    Ok((dir, repo, id, [one, two]))
}

fn note(store: &SharedSession, text: &str) -> Result<String, Box<dyn Error>> {
    Ok(lock_session(store).append_custom("main", "note", Some(serde_json::json!(text)))?)
}

fn parent(store: &SessionStore, id: &str) -> Option<String> {
    store.entry(id)?.parent_id().map(str::to_owned)
}

fn branch(store: &SessionStore) -> Vec<String> {
    let mut ids = Vec::new();
    store.find_on_branch::<()>("main", |entry| {
        ids.push(entry.id().to_owned());
        None
    });
    ids.reverse();
    ids
}

/// Dies with one writer's tool result chained under the other's turn, splitting a call from its
/// result: each writer parents on its own last entry, and the other's turn sits on a branch.
#[test]
fn a_call_and_its_result_stay_paired_when_another_writer_lands_between() -> TestResult {
    let (_dir, _repo, _id, [one, two]) = two_writers("yi-session-paired")?;
    let call = note(&one, "call")?;
    let other = note(&two, "other")?;
    let result = note(&one, "result")?;
    let mut loaded = load_session(lock_session(&one).file_path().ok_or("no file")?)?;
    assert_eq!(parent(&loaded, &result), Some(call.clone()));
    assert_eq!(parent(&loaded, &other), None);
    assert_eq!(branch(&loaded), vec![call, result]);
    let split = loaded.take_branched().ok_or("the branch was not said")?;
    assert_eq!((split.from.as_deref(), split.line), (None, 3));
    assert!(
        split
            .note()
            .contains("from the same point, the start of the session")
    );
    Ok(())
}

/// Dies with a compaction another writer made swallowing this writer's turns: it sits on that
/// writer's branch, and this writer's next entry follows its own.
#[test]
fn another_writers_compaction_stays_on_its_branch() -> TestResult {
    let (_dir, _repo, _id, [one, two]) = two_writers("yi-session-compacts")?;
    let first = note(&one, "first")?;
    let summary = lock_session(&two).append_compaction("main", "s".into(), vec![], 9, None)?;
    let second = note(&one, "second")?;
    let loaded = load_session(lock_session(&one).file_path().ok_or("no file")?)?;
    assert_eq!(parent(&loaded, &summary), None);
    assert_eq!(branch(&loaded), vec![first, second]);
    Ok(())
}

/// Dies with another writer's undo rewinding this writer's turn: the lane move is kept, and
/// this writer's next entry follows its own last one and is the leaf a load continues from.
#[test]
fn another_writers_undo_does_not_rewind_this_writers_turn() -> TestResult {
    let (_dir, _repo, _id, [one, two]) = two_writers("yi-session-undo")?;
    let first = note(&one, "first")?;
    let second = note(&one, "second")?;
    lock_session(&two).move_lane("main", Some(&first))?;
    let third = note(&one, "third")?;
    let loaded = load_session(lock_session(&one).file_path().ok_or("no file")?)?;
    assert_eq!(branch(&loaded), vec![first.clone(), second, third]);
    let after = note(&two, "after undo")?;
    let reloaded = load_session(lock_session(&one).file_path().ok_or("no file")?)?;
    assert_eq!(parent(&reloaded, &after), Some(first));
    Ok(())
}

/// Dies with a fork refusing a file two writers branched: every entry and the active leaf come
/// across as the source loads them.
#[test]
fn a_fork_of_a_branched_file_keeps_both_branches() -> TestResult {
    let (_dir, mut repo, id, [one, two]) = two_writers("yi-session-fork-branch")?;
    note(&one, "a")?;
    note(&two, "b")?;
    note(&one, "c")?;
    let source = load_session(lock_session(&one).file_path().ok_or("no file")?)?;
    let fork = repo.fork(&id, &ForkScope::Tree, CreateOptions::default())?;
    let forked = load_session(lock_session(&fork).file_path().ok_or("no fork file")?)?;
    let texts = |store: &SessionStore| -> Vec<String> {
        let ids = branch(store);
        (ids.iter())
            .filter_map(|id| match store.entry(id)? {
                yi_types::entry::Entry::Custom { data, .. } => Some(data?.to_string()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(texts(&forked), texts(&source));
    assert_eq!(texts(&source), vec!["\"a\"", "\"c\""]);
    assert_eq!(
        forked.find_entries(&EntryQuery::default())?.len(),
        source.find_entries(&EntryQuery::default())?.len()
    );
    Ok(())
}

/// Dies with a failed catch-up leaving half of what it read applied: the next append then met
/// its own half (a duplicate id) and the store refused every save after. All or nothing.
#[test]
fn a_catch_up_that_fails_part_way_applies_none_of_it() -> TestResult {
    use std::io::Write;
    let (_dir, _repo, _id, [one, _two]) = two_writers("yi-session-catch-up")?;
    note(&one, "first")?;
    let path = lock_session(&one).file_path().cloned().ok_or("no file")?;
    let line = |id: &str, parent: &str, seq: u64| {
        format!(
            r#"{{"kind":"entry","lane":"main","type":"custom","id":"{id}","customType":"note","parentId":{parent},"seq":{seq},"timestamp":1}}"#
        )
    };
    let good = line("good", "null", 2);
    let bad = line("bad", "\"missing\"", 3);
    fs::OpenOptions::new()
        .append(true)
        .open(&path)?
        .write_all(format!("{good}\n{bad}\n").as_bytes())?;
    let before = lock_session(&one)
        .find_entries(&EntryQuery::default())?
        .len();
    let first = note(&one, "refused").err().ok_or("a bad line was read")?;
    assert_eq!(
        lock_session(&one)
            .find_entries(&EntryQuery::default())?
            .len(),
        before
    );
    let again = note(&one, "refused").err().ok_or("a bad line was read")?;
    assert_eq!(again.to_string(), first.to_string());
    assert!(first.to_string().contains("missing parent"), "{first}");
    Ok(())
}

/// Dies with a newline-ended half line refusing the file it sits in: it is skipped and named,
/// and the lines around it load.
#[test]
fn a_closed_half_line_mid_file_is_skipped_and_named() -> TestResult {
    let dir = Scratch::new("yi-session-mid-torn")?;
    let path = dir.join("mid.jsonl");
    let header = r#"{"kind":"header","version":4,"id":"mid","createdAt":1,"cwd":"/tmp"}"#;
    let entry = |id: &str, parent: &str, seq: u64| {
        format!(
            r#"{{"kind":"entry","lane":"main","type":"custom","id":"{id}","customType":"note","parentId":{parent},"seq":{seq},"timestamp":1}}"#
        )
    };
    let text = format!(
        "{header}\n{}\n{{\"kind\":\"entry\",\"la\n{}\n",
        entry("e1", "null", 1),
        entry("e2", "\"e1\"", 2)
    );
    fs::write(&path, &text)?;
    let mut store = load_session(&path)?;
    assert_eq!(store.find_entries(&EntryQuery::default())?.len(), 2);
    let torn = store
        .take_torn_lines()
        .ok_or("the half line was not named")?;
    assert_eq!((torn.count, torn.first_line), (1, 3));
    store.set_name(Some("after".to_owned()))?;
    assert!(fs::read_to_string(&path)?.starts_with(&text));
    Ok(())
}

/// Dies with a save that waits forever on a stuck writer's lock: past the bound it fails with
/// the reason, and once the lock is free the same store saves.
#[test]
fn a_save_behind_a_lock_held_too_long_fails_and_the_next_saves() -> TestResult {
    let (_dir, _repo, _id, [one, _two]) = two_writers("yi-session-lock-wait")?;
    let path = lock_session(&one).file_path().cloned().ok_or("no file")?;
    let holder = fs::OpenOptions::new().append(true).open(&path)?;
    holder.lock()?;
    let (sent, said) = std::sync::mpsc::channel();
    let writer = std::sync::Arc::clone(&one);
    std::thread::spawn(move || {
        let saved = note(&writer, "behind").map_err(|error| error.to_string());
        let _ = sent.send(saved);
    });
    let waited = said.recv_timeout(std::time::Duration::from_secs(10));
    holder.unlock()?;
    let refused = waited?.err().ok_or("a save landed under another's lock")?;
    assert!(
        refused.contains("held the file's lock past 3 s"),
        "{refused}"
    );
    note(&one, "after")?;
    Ok(())
}

/// Dies with a write landing ahead of one that failed before it, or a failed one lost: they wait
/// in order and the next write puts them down first; a compaction that fails is not kept.
#[test]
fn a_failed_write_waits_and_the_next_writes_it_first() -> TestResult {
    let (_dir, _repo, _id, [one, _two]) = two_writers("yi-session-held")?;
    note(&one, "first")?;
    let path = lock_session(&one).file_path().cloned().ok_or("no file")?;
    let aside = path.with_extension("aside");
    // A path swap, not a chmod: CI runs as root, and a directory refuses the append (EISDIR).
    fs::rename(&path, &aside)?;
    fs::create_dir(&path)?;
    let second = note(&one, "second");
    let third = note(&one, "third");
    let compacted = lock_session(&one).append_compaction("main", "s".into(), vec![], 9, None);
    let held = lock_session(&one).held();
    fs::remove_dir(&path)?;
    fs::rename(&aside, &path)?;
    assert!(second.is_err() && third.is_err() && compacted.is_err());
    assert_eq!(held, 2);
    note(&one, "fourth")?;
    assert_eq!(lock_session(&one).held(), 0);
    let loaded = load_session(&path)?;
    let texts: Vec<String> = (branch(&loaded).iter())
        .filter_map(|id| match loaded.entry(id)? {
            yi_types::entry::Entry::Custom { data, .. } => Some(data?.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        ["\"first\"", "\"second\"", "\"third\"", "\"fourth\""]
    );
    Ok(())
}
