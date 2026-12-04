use std::error::Error;
use std::fs;
use std::path::PathBuf;

use yi_session::{
    CreateOptions, EntryQuery, ForkScope, JsonlRepo, LogOptions, SessionRepo, SessionStore,
    load_session, lock_session, session_directory_name,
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

#[test]
fn repairs_a_torn_tail_by_dropping_the_partial_line() -> TestResult {
    let dir = Scratch::new("yi-session-jsonl")?;
    let path = dir.join("torn.jsonl");
    let header = r#"{"kind":"header","version":4,"id":"torn","createdAt":1,"cwd":"/tmp"}"#;
    let entry = r#"{"kind":"entry","lane":"main","type":"custom","id":"e1","customType":"note","parentId":null,"seq":1,"timestamp":1}"#;
    fs::write(&path, format!("{header}\n{entry}\n{{\"kind\":\"ent"))?;

    let store = load_session(&path)?;
    assert_eq!(store.find_entries(&EntryQuery::default())?.len(), 1);
    let repaired = fs::read_to_string(&path)?;
    assert_eq!(repaired, format!("{header}\n{entry}\n"));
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
        fs::read_to_string(golden_fixture())?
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

    let store = load_session(&path)?;
    assert_eq!(store.find_entries(&EntryQuery::default())?.len(), 1);
    let repaired = fs::read_to_string(&path)?;
    assert!(repaired.ends_with('\n'));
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
    assert_eq!(fs::read_to_string(&path)?, format!("{body}\n"));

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

/// Dies with a session a late title wrote into through a stale handle refused whole on the next
/// load. The fixture is that damage as `yi acp` wrote it (a title held back 600 ms at the model,
/// landing after the session was evicted and reloaded): seq 18 and 19 appear twice.
#[test]
fn a_session_a_stale_writer_appended_to_loads_whole_and_says_so() -> TestResult {
    let dir = Scratch::new("yi-session-stale")?;
    let path = dir.join("stale.jsonl");
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/v4-stale-title-duplicate-seq.jsonl");
    fs::copy(fixture, &path)?;
    let before = fs::read_to_string(&path)?;
    let mut store = load_session(&path)?;
    let lines = (store.take_resequenced_lines()).ok_or("the stale lines were not counted")?;
    assert_eq!((lines.count, lines.first_line), (2, 23));
    assert!(
        lines.resequenced_note().contains("2 lines"),
        "{}",
        lines.resequenced_note()
    );
    let roles = |store: &SessionStore| -> Result<Vec<String>, Box<dyn Error>> {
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
    };
    let mut held = roles(&store)?;
    held.sort();
    assert_eq!(held, [["assistant"; 3], ["user"; 3]].concat());
    assert_eq!(store.name().as_deref(), Some("ran"));
    let message = yi_types::message::AgentMessage::User {
        content: yi_types::message::UserContent::Text("resumed".to_owned()),
        timestamp: 1,
        attribution: Default::default(),
    };
    store.append_message("main", message)?;
    assert!(
        fs::read_to_string(&path)?.starts_with(&before),
        "the damaged lines were rewritten"
    );
    let reloaded = load_session(&path)?;
    assert_eq!(roles(&reloaded)?.len(), 7);
    Ok(())
}

/// Dies with two handles on one file both appending: the second's sequence numbers are taken,
/// so its write is refused, and a retired handle writes nothing at all.
#[test]
fn a_handle_behind_the_file_or_retired_writes_nothing() -> TestResult {
    let dir = Scratch::new("yi-session-handles")?;
    let mut repo = JsonlRepo::new(dir.join("sessions"), "/w");
    let owner = repo.create(CreateOptions::default())?;
    let id = lock_session(&owner).metadata().id.clone();
    let stale = repo.open(&id)?;
    lock_session(&owner).set_name(Some("owner".to_owned()))?;
    let refused = lock_session(&stale).set_name(Some("late".to_owned()));
    assert!(
        matches!(refused, Err(yi_session::SessionError::Stale(_))),
        "{refused:?}"
    );
    lock_session(&owner).retire();
    let retired = lock_session(&owner).set_name(Some("after".to_owned()));
    assert!(
        matches!(retired, Err(yi_session::SessionError::Stale(_))),
        "{retired:?}"
    );
    let current = repo.open(&id)?;
    assert_eq!(lock_session(&current).name().as_deref(), Some("owner"));
    lock_session(&current).set_name(Some("next".to_owned()))?;
    assert_eq!(
        lock_session(&repo.open(&id)?).name().as_deref(),
        Some("next")
    );
    Ok(())
}
