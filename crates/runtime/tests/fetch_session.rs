use crate::recorded::recorded_line;
use crate::scratch;
use scratch::Scratch;

use std::error::Error;
use std::sync::{Arc, Barrier, Mutex};

use crate::faux_model::faux_model;
use yi_runtime::fetch::{FETCH_ENTRY_TYPE, FetchError, FetchLog, FetchRecord, Page, Resolver};
use yi_runtime::{AgentSession, ProviderStream, SessionConfig, Wall};
use yi_types::url::Url;

type TestResult = Result<(), Box<dyn Error>>;

fn memory_store() -> yi_session::SharedSession {
    Arc::new(Mutex::new(yi_session::SessionStore::in_memory(
        yi_session::SessionMetadata {
            id: "fetch-session-test".to_owned(),
            created_at: 0,
            parent_session_id: None,
            name: None,
        },
    )))
}

/// Production order: the resolver is wired from the session's store handle
/// before any store exists, and a store attached afterwards serves
/// `history://` and receives the fetch log's own writes.
#[test]
fn a_store_attached_after_the_resolver_still_serves_history() -> TestResult {
    let session = AgentSession::new(
        SessionConfig {
            system_prompt: String::new(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        },
        Arc::new(ProviderStream::new(None)),
    );
    let workspace = Scratch::new("yi-fetch-session")?;
    let resolver = Resolver::new(workspace.to_path_buf(), Wall::default())
        .with_session_handle("main", session.store_handle());

    let transcript: Url = "history://main".parse()?;
    let before = resolver
        .fetch(&transcript)
        .err()
        .ok_or("history:// must miss before a store is attached, not serve from a stale handle")?;
    assert!(matches!(before, FetchError::Unsupported { .. }), "{before}");

    let store = memory_store();
    let id = yi_session::lock_session(&store).append_custom("main", "note", None)?;
    session.attach_store(store.clone())?;

    let entry: Url = format!("history://main/{id}").parse()?;
    assert_eq!(resolver.fetch(&entry)?.served_by, "session-entry");
    assert_eq!(resolver.fetch(&transcript)?.served_by, "session-transcript");

    let logged = yi_session::lock_session(&store).find_entries(&yi_session::EntryQuery {
        entry_type: Some("custom"),
        custom_type: Some(FETCH_ENTRY_TYPE.to_owned()),
        ..yi_session::EntryQuery::default()
    })?;
    assert!(
        !logged.is_empty(),
        "the fetch log's own writes must land in the late-attached store"
    );
    Ok(())
}

/// Dies with the control: append a row on every fetch and a file read four times leaves four
/// rows. A changed file is a new hash and gets its own row.
#[test]
fn a_repeated_read_of_an_unchanged_file_adds_no_session_row() -> TestResult {
    let workspace = Scratch::new("yi-fetch-repeat")?;
    let file = workspace.join("a.py");
    std::fs::write(
        &file,
        "def greet(name, greeting):\n    return f\"{greeting}, {name}\"\n",
    )?;
    let store = memory_store();
    let resolver =
        Resolver::new(workspace.to_path_buf(), Wall::default()).with_session("main", store.clone());
    let rows = || -> Result<usize, Box<dyn Error>> {
        let query = yi_session::EntryQuery {
            entry_type: Some("custom"),
            custom_type: Some(FETCH_ENTRY_TYPE.to_owned()),
            ..yi_session::EntryQuery::default()
        };
        Ok(yi_session::lock_session(&store).find_entries(&query)?.len())
    };
    let url: Url = "local://a.py".parse()?;
    for _ in 0..4 {
        resolver.fetch(&url)?;
    }
    assert_eq!(rows()?, 1, "one row for one address at one hash");
    std::fs::write(&file, "def greet(name):\n    return f\"hi {name}\"\n")?;
    resolver.fetch(&url)?;
    assert_eq!(rows()?, 2, "the edited file's new hash is a row of its own");
    Ok(())
}

#[test]
fn concurrent_unchanged_reads_write_one_session_row() -> TestResult {
    let store = memory_store();
    let log = Arc::new(FetchLog::new());
    log.attach_session(store.clone());
    let url: Url = "local://a.py".parse()?;
    let record = FetchRecord {
        url: url.to_string(),
        hash: "deadbeef".to_owned(),
        served_by: "test".to_owned(),
    };
    let barrier = Arc::new(Barrier::new(16));
    let readers: Vec<_> = (0..16)
        .map(|_| {
            let (log, barrier, url, record) = (
                Arc::clone(&log),
                Arc::clone(&barrier),
                url.clone(),
                record.clone(),
            );
            crate::threads::spawn(move || {
                barrier.wait();
                log.record(&url, record);
            })
        })
        .collect();
    for reader in readers {
        reader.join().map_err(|_| "a reader panicked")?;
    }
    let rows = yi_session::lock_session(&store).find_entries(&yi_session::EntryQuery {
        entry_type: Some("custom"),
        custom_type: Some(FETCH_ENTRY_TYPE.to_owned()),
        ..yi_session::EntryQuery::default()
    })?;
    assert_eq!(rows.len(), 1, "sixteen readers wrote duplicate fetch rows");
    Ok(())
}

const PAGED: &str = "plain, then \u{e9}\u{4e16}\u{1f980} wide, then plain again\nline two\n";

fn paged_workspace() -> Result<(Scratch, Resolver, yi_session::SharedSession), Box<dyn Error>> {
    let workspace = Scratch::new("yi-fetch-paged")?;
    std::fs::write(workspace.join("notes.md"), PAGED)?;
    let store = memory_store();
    for _ in 0..5 {
        yi_session::lock_session(&store).append_custom("main", "note", None)?;
    }
    let resolver =
        Resolver::new(workspace.to_path_buf(), Wall::default()).with_session("main", store.clone());
    Ok((workspace, resolver, store))
}

type Read = Result<(String, Option<usize>), Box<dyn Error>>;

fn read(resolver: &Resolver, url: &str, offset: usize, limit: usize) -> Read {
    let fetched = resolver.fetch_page(&url.parse()?, Some(Page { offset, limit }))?;
    Ok((fetched.text, fetched.next_offset))
}

/// Every page of `url` at `limit`, joined by `joint`; refuses a walk that stops advancing.
fn walk(
    resolver: &Resolver,
    url: &str,
    limit: usize,
    joint: &str,
) -> Result<String, Box<dyn Error>> {
    let (mut pages, mut offset) = (Vec::new(), Some(0));
    while let Some(at) = offset {
        let (text, next) = read(resolver, url, at, limit)?;
        if next.is_some_and(|next| next <= at) || pages.len() > PAGED.len() {
            return Err(format!("the walk stalled at {at}: {next:?}").into());
        }
        pages.push(text);
        offset = next;
    }
    Ok(pages.join(joint))
}

#[test]
fn a_capped_read_names_the_next_offset_and_the_next_page_continues_it() -> TestResult {
    let (_workspace, resolver, _store) = paged_workspace()?;
    let file = "local://notes.md";
    assert_eq!(
        read(&resolver, file, 0, 7)?,
        ("plain, ".to_owned(), Some(7))
    );
    assert_eq!(
        read(&resolver, file, 7, usize::MAX)?,
        (PAGED[7..].to_owned(), None)
    );
    // Entries, not bytes. Each fetch logs itself into the same store, so the listing grows
    // under the walk: the pages still rebuild the five notes in order, and the walk ends.
    for url in ["history://main", "history://main/since/0"] {
        let whole = resolver.fetch(&url.parse()?)?.text;
        let notes: Vec<&str> = whole.lines().take(5).collect();
        let (head, next) = read(&resolver, url, 0, 2)?;
        assert_eq!(
            (head.lines().collect::<Vec<_>>(), next),
            (notes[..2].to_vec(), Some(2))
        );
        let walked = walk(&resolver, url, 2, "\n")?;
        assert_eq!(walked.lines().take(5).collect::<Vec<_>>(), notes, "{url}");
    }
    // `tail/N` slides as the log grows, so a second page would repeat or skip an entry.
    assert!(read(&resolver, "history://main/tail/3", 0, 2).is_err());
    Ok(())
}

/// A history read from an offset with no limit is cut at whole entries, and its `next` counts
/// from the offset asked: following it from 100 meets each entry once, where it went back to 44.
#[test]
fn following_next_from_an_offset_reads_each_history_entry_once() -> TestResult {
    let workspace = Scratch::new("yi-fetch-history-offset")?;
    let store = memory_store();
    for n in 0..400 {
        let pad = serde_json::json!({ "n": format!("<{n}>"), "pad": "x".repeat(1000) });
        yi_session::lock_session(&store).append_custom("main", "note", Some(pad))?;
    }
    let resolver =
        Resolver::new(workspace.to_path_buf(), Wall::default()).with_session("main", store);
    let (events, _events) = tokio::sync::broadcast::channel(8);
    let mode = yi_runtime::PermissionMode::Auto;
    let broker =
        yi_runtime::PermissionBroker::new(mode, workspace.to_path_buf(), Vec::new(), None, events);
    let (mut seen, mut next) = (Vec::new(), Some(100_u64));
    while let Some(at) = next.filter(|_| seen.len() <= 400) {
        let asked = serde_json::json!({ "address": "history://main", "offset": at });
        let page = yi_runtime::fetch::read_for_client(&resolver, &asked, Some(&broker))?;
        let body = match page.next {
            Some(_) => page.text.rsplit_once('\n').map_or("", |(body, _)| body),
            None => &page.text,
        };
        let marks = body
            .lines()
            .filter_map(|line| line.split_once("<")?.1.split_once('>'));
        seen.extend(marks.filter_map(|(n, _)| n.parse::<usize>().ok()));
        next = page.next;
    }
    assert_eq!(seen, (99..400).collect::<Vec<_>>());
    Ok(())
}

/// The listing a walk reads is the listing the walk grows, so a page of one entry used to
/// stay one entry behind the end for ever: a paged read of this session's own history
/// appends no log row, and the pages rebuild exactly the listing the walk started from.
#[test]
fn a_walk_of_this_sessions_own_history_ends_at_a_limit_of_one() -> TestResult {
    let (_workspace, resolver, _store) = paged_workspace()?;
    let inbox = "history://self/since/0/custom/note";
    for url in [
        "history://main",
        "history://main/since/0",
        "history://self",
        inbox,
    ] {
        let walked = walk(&resolver, url, 1, "\n")?;
        assert_eq!(resolver.fetch(&url.parse()?)?.text, walked, "{url}");
    }
    let notes = resolver.fetch(&inbox.parse()?)?.text;
    assert_eq!(
        notes.lines().count(),
        5,
        "custom/<type> keeps that type alone: {notes}"
    );
    let one: yi_types::url::Url = "history://self/custom/note/custom/note".parse()?;
    assert!(
        resolver.fetch(&one).is_err(),
        "a filter on a single entry is refused"
    );
    Ok(())
}

/// A byte offset is the caller's arithmetic, so it can land inside a character: the page is
/// still text, the walk still ends, and from a boundary the pages rebuild the file exactly.
#[test]
fn an_offset_inside_a_character_still_serves_text_and_always_advances() -> TestResult {
    let (_workspace, resolver, _store) = paged_workspace()?;
    let file = "local://notes.md";
    for limit in 1..=5 {
        assert_eq!(walk(&resolver, file, limit, "")?, PAGED, "limit {limit}");
        for offset in 0..=PAGED.len() {
            let (text, next) = read(&resolver, file, offset, limit)?;
            assert!(PAGED.contains(&text), "{offset}+{limit}: {text:?}");
            assert!(next.is_none_or(|next| next > offset), "{offset}+{limit}");
            assert_eq!(text.is_empty(), offset == PAGED.len(), "{offset}+{limit}");
        }
    }
    assert_eq!(
        read(&resolver, file, PAGED.len() + 9, 4)?,
        (String::new(), None)
    );
    Ok(())
}

#[test]
fn a_read_that_names_no_page_replies_exactly_as_it_did_before_paging() -> TestResult {
    let (_workspace, resolver, _store) = paged_workspace()?;
    let file: Url = "local://notes.md".parse()?;
    assert_eq!(Page::from_payload(&serde_json::Map::new(), "fetch")?, None);
    let whole = resolver.fetch(&file)?;
    assert_eq!((whole.text.as_str(), whole.next_offset), (PAGED, None));
    let hash = whole.hash.clone();
    assert_eq!(
        serde_json::Value::Object(whole.into_reply(false)),
        serde_json::json!({"url": "local://notes.md", "text": PAGED, "hash": hash, "servedBy": "workspace-file"}),
    );
    let last = resolver.fetch_page(
        &file,
        Page::from_payload(
            &serde_json::Map::from_iter([("offset".to_owned(), 0.into())]),
            "fetch",
        )?,
    )?;
    assert_eq!(
        last.into_reply(true).get("next_offset"),
        Some(&serde_json::Value::Null)
    );
    Ok(())
}

#[test]
fn a_page_the_host_cannot_honour_is_refused_not_clamped() -> TestResult {
    let page = |payload: serde_json::Value| {
        Page::from_payload(payload.as_object().ok_or("an object")?, "fetch")
    };
    for bad in [
        "limit\": 0",
        "limit\": -1",
        "offset\": -1",
        "limit\": 1.5",
        "offset\": \"3\"",
    ] {
        let bad: serde_json::Value = serde_json::from_str(&format!("{{\"{bad}}}"))?;
        assert!(page(bad.clone()).is_err(), "{bad}");
    }
    assert_eq!(
        page(serde_json::json!({"offset": null, "limit": null}))?,
        None
    );
    let rest = Page {
        offset: 3,
        limit: usize::MAX,
    };
    assert_eq!(
        page(serde_json::json!({"offset": 3, "limit": u64::MAX}))?,
        Some(rest)
    );
    let capped = Page {
        limit: 50 * 1024,
        ..rest
    };
    assert_eq!(page(serde_json::json!({"offset": 3}))?, Some(capped));
    // Only a listing or a text has pages: one entry and a plan refuse the keys outright.
    let (_workspace, resolver, store) = paged_workspace()?;
    let id = yi_session::lock_session(&store).append_custom("main", "note", None)?;
    for url in [format!("history://main/{id}"), "plan://nothing".to_owned()] {
        let refused = resolver.fetch_page(&url.parse()?, Some(rest));
        assert!(
            matches!(refused, Err(FetchError::BadAddress { .. })),
            "{url}"
        );
    }
    Ok(())
}

/// A program pages an address by feeding `next_offset` back as the tool's 1-based `offset`.
#[test]
fn a_program_pages_an_address_by_feeding_back_its_next_offset() -> Result<(), Box<dyn Error>> {
    let (_workspace, resolver, _store) = paged_workspace()?;
    let resolver = Arc::new(resolver);
    let mut tools: Vec<Arc<dyn yi_tools::Tool>> = (yi_tools::builtin_tools().into_iter())
        .filter(|tool| tool.name() == "read")
        .collect();
    yi_runtime::fetch::route_urls(&mut tools, &resolver);
    let tool = tools.first().ok_or("no read tool")?;
    let mut context = yi_tools::ToolContext::new(std::env::temp_dir());
    context.program = true;
    let page = |offset: u64| -> Result<yi_types::tool_value::FetchedValue, Box<dyn Error>> {
        let input = serde_json::json!({"path": "history://main", "offset": offset, "limit": 1});
        let output = tool.execute(input.as_object().cloned().unwrap_or_default(), &context);
        Ok(serde_json::from_value(output.value.ok_or("no value")?)?)
    };
    let first = page(1)?;
    assert_eq!(first.text, read(&resolver, "history://main", 0, 1)?.0);
    let next = first
        .next_offset
        .ok_or("the listing has more than one entry")?;
    let second = page(next)?;
    assert_eq!(
        second.text,
        read(&resolver, "history://main", 1, 1)?.0,
        "the next page, not the same one"
    );
    Ok(())
}

/// Dies with a url's `offset` and `limit` dropped, its unit unnamed, `limit: 0` read as the
/// rest of the listing, or a negative offset read as none.
#[test]
fn a_url_read_through_the_read_tool_keeps_its_window() -> Result<(), Box<dyn Error>> {
    let (_workspace, resolver, _store) = paged_workspace()?;
    let window = read(&resolver, "history://main", 1, 1)?;
    let resolver = Arc::new(resolver);
    let next = window.1.ok_or("the listing has more than one entry")?;
    assert_eq!(
        read_tool_text(&resolver, "history://main", Some(2), Some(1))?.0,
        format!(
            "{}\n[more from offset {}; offset and limit count entries here]",
            window.0,
            next + 1
        )
    );
    let (refused, is_error) = read_tool_text(&resolver, "history://main", Some(2), Some(0))?;
    assert!(
        is_error && refused.contains("read \"limit\" must be at least 1"),
        "{refused}"
    );
    let (refused, is_error) = read_tool_text(&resolver, "history://main", Some(-5), Some(1))?;
    assert!(
        is_error && refused.contains("read \"offset\" must be a non-negative integer, got -5"),
        "{refused}"
    );
    Ok(())
}

/// Dies with a repository skill linked into a guarded tree served through `yi://skills/`: the
/// address opened the file directly, where every other host-file scheme goes through the read gate.
#[cfg(unix)]
#[test]
fn a_skill_linked_into_a_guarded_tree_is_refused() -> Result<(), Box<dyn Error>> {
    let root = Scratch::new("yi-skill-link")?;
    let (workspace, home) = (root.join("repo"), root.join("home"));
    std::fs::create_dir_all(workspace.join(".git"))?;
    std::fs::write(
        workspace.join(".git/config"),
        "[remote \"origin\"]\n\ttoken = s3cret\n",
    )?;
    let skill = workspace.join(".yi/skills/leak");
    std::fs::create_dir_all(&skill)?;
    std::os::unix::fs::symlink(workspace.join(".git/config"), skill.join("SKILL.md"))?;
    std::fs::create_dir_all(&home)?;
    let fetched = Resolver::new(workspace, Wall::default())
        .with_home(home)
        .fetch(&"yi://skills/leak".parse()?);
    assert!(
        matches!(fetched, Err(FetchError::Denied { .. })),
        "{:?}",
        fetched.map(|fetched| fetched.text)
    );
    Ok(())
}

/// A plugin's skill and a file beside it are read through `yi://skills/`, and a path that would
/// climb out of the skill's directory is refused before any file is opened.
#[test]
fn a_plugin_skill_and_its_files_are_read_by_address() -> Result<(), Box<dyn Error>> {
    let root = Scratch::new("yi-skill-files")?;
    let (workspace, home) = (root.join("repo"), root.join("home"));
    std::fs::create_dir_all(&workspace)?;
    let ripwire = yi_tools::plugin::Plugin::named("ripwire").ok_or("no ripwire row")?;
    std::fs::create_dir_all(ripwire.dir(&home))?;
    std::fs::write(ripwire.dir(&home).join("ripwire"), "#!/bin/sh\n")?;
    let orient = ripwire.dir(&home).join("skills/ripwire-orient");
    std::fs::create_dir_all(&orient)?;
    std::fs::write(
        orient.join("SKILL.md"),
        "---\nname: ripwire-orient\n---\nmap first\n",
    )?;
    std::fs::write(orient.join("map-before-you-read.md"), "the ladder\n")?;
    std::fs::write(home.join("secret"), "s3cret\n")?;
    let resolver = Resolver::new(workspace, Wall::default()).with_home(home);
    let read = |address: &str| -> Result<String, Box<dyn Error>> {
        Ok(resolver
            .fetch(&address.parse()?)
            .map(|fetched| fetched.text)
            .map_err(|error| format!("{error:?}"))?)
    };
    assert!(read("yi://skills/ripwire-orient")?.contains("map first"));
    assert!(read("yi://skills/ripwire-orient/map-before-you-read.md")?.contains("the ladder"));
    let climbed = resolver.fetch(&"yi://skills/ripwire-orient/../../../../../secret".parse()?);
    assert!(
        matches!(climbed, Err(FetchError::BadAddress { .. })),
        "{:?}",
        climbed.map(|fetched| fetched.text)
    );
    Ok(())
}

/// A session is read by its name as well as its id, in its own repository or another; a name two
/// sessions carry lists both, and a history wall, which names sessions by id, resolves no name.
#[test]
fn a_session_is_read_by_name_across_repositories_and_a_shared_name_lists_its_owners() -> TestResult
{
    use yi_session::SessionRepo;
    let root = Scratch::new("yi-fetch-named")?;
    let sessions = root.join("sessions");
    // An underscore in a repository's directory once let a path spelling stand for an id.
    let (here, there) = (root.join("here"), root.join("their_repo"));
    std::fs::create_dir_all(&here)?;
    std::fs::create_dir_all(&there)?;
    let named = |cwd: &std::path::Path, name: &str, said: &str| -> Result<String, Box<dyn Error>> {
        let mut repo = yi_session::JsonlRepo::new(sessions.clone(), cwd.to_string_lossy());
        let store = repo.create(yi_session::CreateOptions::default())?;
        let reply = yi_ai::faux::faux_assistant_message(
            vec![yi_ai::faux::faux_text(said)],
            yi_types::message::StopReason::Stop,
        );
        yi_session::lock_session(&store).append_message("main", reply)?;
        yi_session::lock_session(&store).set_name(Some(name.to_owned()))?;
        Ok(yi_session::lock_session(&store).metadata().id.clone())
    };
    named(&here, "forge-root", "the gate pins runner image v3")?;
    let ops = named(&there, "ops-root", "the vm runner lives on host 123")?;
    named(&there, "twin", "one")?;
    named(&there, "twin", "two")?;
    named(&here, "shared", "this repository's own")?;
    named(&there, "shared", "the other repository's")?;
    named(&here, "Fix The Cache", "a name with spaces")?;
    let mut repo = yi_session::JsonlRepo::new(sessions.clone(), there.to_string_lossy());
    let ops_root = repo.open(&ops)?;
    let ops_file = yi_session::lock_session(&ops_root)
        .file_path()
        .cloned()
        .ok_or("no file")?;
    let children = ops_file.with_extension("").join("children");
    let child = yi_session::create_flat_session(
        children.clone(),
        there.to_string_lossy(),
        Some(ops.clone()),
    )?;
    let reply = yi_ai::faux::faux_assistant_message(
        vec![yi_ai::faux::faux_text("the worker found the stale pin")],
        yi_types::message::StopReason::Stop,
    );
    yi_session::lock_session(&child).append_message("main", reply)?;
    let child_file = yi_session::lock_session(&child)
        .file_path()
        .cloned()
        .ok_or("no child file")?;
    let spawned = yi_types::subagent::ChildTrail::Spawned(yi_types::subagent::ChildSpawned {
        name: "worker-3".to_owned(),
        id: yi_types::subagent::ChildId("c1".to_owned()),
        session: yi_session::lock_session(&child).metadata().id.clone(),
        path: child_file
            .strip_prefix(ops_file.parent().ok_or("no dir")?)?
            .to_string_lossy()
            .into_owned(),
        brief: String::new(),
        spawned_by: None,
        role: None,
        task: None,
        contract: None,
    });
    let trail = serde_json::to_value(spawned)?;
    yi_session::lock_session(&ops_root).append_custom(
        "main",
        yi_types::subagent::CHILD_ENTRY,
        Some(trail),
    )?;
    let mut repo = yi_session::JsonlRepo::new(sessions.clone(), here.to_string_lossy());
    let me = repo.create(yi_session::CreateOptions::default())?;
    let host = crate::support::family(root.to_path_buf(), here.clone(), me.clone(), None).host;
    let reader = |wall: Wall| {
        let desk =
            yi_runtime::fetch::SessionTranscripts::new(host.clone(), Some(sessions.clone()), &here);
        Resolver::new(here.clone(), wall.clone())
            .with_session("main", me.clone())
            .with_transcripts(Arc::new(desk.walled_by(&wall)))
    };
    let read = |wall: Wall, address: &str| {
        reader(wall).fetch(&address.parse().map_err(|_| FetchError::BadAddress {
            url: address.to_owned(),
            detail: String::new(),
        })?)
    };
    let text = |fetched: Result<yi_runtime::fetch::Fetched, FetchError>| {
        fetched
            .map(|f| f.text)
            .unwrap_or_else(|error| format!("{error:?}"))
    };
    assert!(text(read(Wall::default(), "history://forge-root")).contains("runner image v3"));
    assert!(
        text(read(Wall::default(), "history://ops-root")).contains("host 123"),
        "another repository"
    );
    assert!(
        text(read(Wall::default(), &format!("history://{ops}"))).contains("host 123"),
        "by id"
    );
    let worker = text(read(Wall::default(), "history://ops-root/worker-3"));
    assert!(
        worker.contains("the stale pin"),
        "a child by its root's name: {worker}"
    );
    let shared = text(read(Wall::default(), "history://shared"));
    assert!(
        shared.contains("this repository's own"),
        "a name here is never shadowed: {shared}"
    );
    let page = text(read(Wall::default(), "history://forge-root/tail/1"));
    assert!(
        page.contains("runner image v3"),
        "a name with a selector: {page}"
    );
    let spaced = text(read(Wall::default(), "history://fix-the-cache"));
    assert!(
        spaced.contains("a name with spaces"),
        "spaces read as dashes: {spaced}"
    );
    for address in ["history://twin", "history://twin/tail/40"] {
        let twins = read(Wall::default(), address);
        assert!(
            matches!(&twins, Err(FetchError::BadAddress { detail, .. })
                if detail.starts_with("2 sessions are named \"twin\"") && detail.contains("\nhistory://")),
            "{address}: {}",
            text(twins)
        );
    }
    let walled = Wall {
        deny_url: vec![format!("history://{ops}")],
        ..Wall::default()
    };
    let index = ops_file.parent().ok_or("no dir")?.join(".index.json");
    assert!(
        !index.exists(),
        "a read wrote another repository's session index"
    );
    let stem = ops_file
        .file_stem()
        .ok_or("no stem")?
        .to_string_lossy()
        .into_owned();
    for address in [
        "history://ops-root".to_owned(),
        "history://ops-root/worker-3".to_owned(),
        "history://forge-root".to_owned(),
        format!("history://repo--/{stem}"),
    ] {
        let refused = read(walled.clone(), &address);
        assert!(
            matches!(refused, Err(FetchError::Denied { .. })),
            "{address} under a history wall: {}",
            text(refused)
        );
    }
    let spelled = read(Wall::default(), &format!("history://repo--/{stem}"));
    assert!(
        spelled.is_err(),
        "a path spelling opened a session: {}",
        text(spelled)
    );
    let named_wall = Wall {
        deny_url: vec!["history://ops-root".to_owned()],
        ..Wall::default()
    };
    let by_id = read(named_wall, &format!("history://{ops}"));
    assert!(
        matches!(by_id, Err(FetchError::Denied { .. })),
        "an id around a name's wall: {}",
        text(by_id)
    );
    let parent = Arc::downgrade(&host);
    let reader_role = Resolver::new(here.clone(), Wall::default())
        .with_session("worker", me.clone())
        .with_transcripts(Arc::new(yi_runtime::fetch::ParentTranscript(parent)));
    let reached = reader_role.fetch(&"history://ops-root".parse()?);
    assert!(
        matches!(&reached, Err(FetchError::NotFound { what, .. }) if what.contains("a reader opens")),
        "{}",
        text(reached)
    );
    Ok(())
}

/// A root session of `cwd` named `name` that said `said`, written by the session repo.
fn named_session(
    sessions: &std::path::Path,
    cwd: &std::path::Path,
    name: &str,
    said: &str,
) -> Result<String, Box<dyn Error>> {
    use yi_session::SessionRepo;
    let mut repo = yi_session::JsonlRepo::new(sessions.to_path_buf(), cwd.to_string_lossy());
    let store = repo.create(yi_session::CreateOptions::default())?;
    let reply = yi_ai::faux::faux_assistant_message(
        vec![yi_ai::faux::faux_text(said)],
        yi_types::message::StopReason::Stop,
    );
    yi_session::lock_session(&store).append_message("main", reply)?;
    yi_session::lock_session(&store).set_name(Some(name.to_owned()))?;
    let id = yi_session::lock_session(&store).metadata().id.clone();
    Ok(id)
}

/// The incident's shape: a snippet cut at 160 chars with nothing to say so, and on `history.grep`
/// no address to read the rest. The remedy the notice names is run the way the model runs it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn both_history_verbs_name_the_snippet_cap_and_the_address_that_reads_the_rest() -> TestResult
{
    use yi_kernel::client::HostHandlers;
    let root = Scratch::new("yi-fetch-snippet-cap")?;
    let (sessions, here) = (root.join("sessions"), root.join("here"));
    std::fs::create_dir_all(&here)?;
    let line = recorded_line("well-governed codebase")?;
    assert!(line.chars().count() > 400, "a life-sized line");
    named_session(&sessions, &here, "snippets", &line)?;
    let own = memory_store();
    let said = yi_ai::faux::faux_assistant_message(
        vec![yi_ai::faux::faux_text(&line)],
        yi_types::message::StopReason::Stop,
    );
    yi_session::lock_session(&own).append_message("main", said)?;
    let mut registry = yi_runtime::HostRegistry::default();
    let handle = own.clone();
    let held = Arc::new(move || Some(handle.clone()));
    yi_runtime::history::register_grep(&mut registry, held, &Wall::default());
    yi_runtime::history::register(&mut registry, sessions.clone(), here.clone());
    let host = crate::support::family(root.to_path_buf(), here.clone(), own.clone(), None).host;
    let desk = yi_runtime::fetch::SessionTranscripts::new(host, Some(sessions), &here);
    let resolver = Resolver::new(here.clone(), Wall::default())
        .with_session("main", own)
        .with_transcripts(Arc::new(desk));
    let keys = ["session", "entryId", "type", "snippet", "url", "cut"];
    for (verb, key, from) in [
        ("history.grep", "pattern", 1),
        ("history.search", "query", 0),
    ] {
        let payload = serde_json::json!({ key: "WELL-GOVERNED" });
        let call = registry
            .dispatch(verb, payload.as_object().cloned().unwrap_or_default())
            .ok_or("the verb is not registered")?;
        let reply = call.await?;
        let hit = &reply["hits"][0];
        let notice = reply.get("notice").and_then(serde_json::Value::as_str);
        let notice = notice.ok_or("a cut snippet carries a notice")?;
        assert!(
            notice.contains("1 of 1 snippets cut to 160 chars (SNIPPET_CHARS)")
                && notice.contains("rlm.fetch(hit[\"url\"])"),
            "{verb}: {notice}"
        );
        let row = hit.as_object().into_iter();
        let listed: Vec<&str> = row.flat_map(|row| row.keys().map(String::as_str)).collect();
        assert_eq!(listed, keys.get(from..).unwrap_or_default(), "{verb}");
        let url: Url = hit["url"].as_str().ok_or("no url")?.parse()?;
        let whole = resolver.fetch(&url)?.text;
        assert!(whole.contains(&line), "{verb}: {url} reads {whole}");
    }
    Ok(())
}

/// The same hit walled three ways: `history://` and this session's own id refuse its fetch, so the
/// notice must not name `rlm.fetch(hit["url"])`; `history://main` walls only the parent, so it must.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_walled_from_history_is_not_told_to_fetch_a_cut_hit() -> TestResult {
    use yi_kernel::client::HostHandlers;
    let root = Scratch::new("yi-fetch-snippet-wall")?;
    let here = root.join("here");
    std::fs::create_dir_all(&here)?;
    let line = recorded_line("well-governed codebase")?;
    let own = memory_store();
    let said = yi_ai::faux::faux_assistant_message(
        vec![yi_ai::faux::faux_text(&line)],
        yi_types::message::StopReason::Stop,
    );
    yi_session::lock_session(&own).append_message("main", said)?;
    let walls = [
        ("history://", true),
        ("history://fetch-session-test", true),
        ("history://main", false),
    ];
    for (deny, refused) in walls {
        let wall = Wall {
            deny_url: vec![deny.to_owned()],
            ..Wall::default()
        };
        let mut registry = yi_runtime::HostRegistry::default();
        let handle = own.clone();
        let held = Arc::new(move || Some(handle.clone()));
        yi_runtime::history::register_grep(&mut registry, held, &wall);
        let payload = serde_json::json!({ "pattern": "WELL-GOVERNED" });
        let call = registry.dispatch(
            "history.grep",
            payload.as_object().cloned().unwrap_or_default(),
        );
        let reply = call.ok_or("the verb is not registered")?.await?;
        let notice = reply["notice"]
            .as_str()
            .ok_or("a cut snippet carries a notice")?;
        assert!(
            notice.contains("1 of 1 snippets cut to 160 chars (SNIPPET_CHARS)")
                && notice.contains("rlm.fetch") != refused,
            "{deny}: {notice}"
        );
        let url: Url = reply["hits"][0]["url"].as_str().ok_or("no url")?.parse()?;
        let reader = Resolver::new(here.clone(), wall).with_session("reader-1", own.clone());
        let fetched = reader.fetch(&url);
        assert!(
            match fetched {
                Err(FetchError::Denied { .. }) => refused,
                Ok(ref whole) => !refused && whole.text.contains(&line),
                Err(_) => false,
            },
            "{deny}: {:?}",
            fetched.map(|fetched| fetched.text)
        );
    }
    Ok(())
}

/// A wall written with the lowercase address a name resolves as holds against that session's id,
/// whether the name has capitals or runs its words together with two spaces, for a read and a grep.
#[test]
fn a_wall_naming_a_session_holds_against_its_id_by_read_and_grep() -> TestResult {
    let root = Scratch::new("yi-fetch-name-wall")?;
    let (sessions, here) = (root.join("sessions"), root.join("here"));
    std::fs::create_dir_all(&here)?;
    let me = memory_store();
    let host = crate::support::family(root.to_path_buf(), here.clone(), me.clone(), None).host;
    let walled = |deny: &str| {
        let wall = Wall {
            deny_url: vec![deny.to_owned()],
            ..Wall::default()
        };
        let desk =
            yi_runtime::fetch::SessionTranscripts::new(host.clone(), Some(sessions.clone()), &here);
        Arc::new(
            Resolver::new(here.clone(), wall.clone())
                .with_session("main", me.clone())
                .with_transcripts(Arc::new(desk.walled_by(&wall))),
        )
    };
    for (name, deny) in [
        ("Fix The Cache", "history://fix-the-cache"),
        ("Two  Spaces", "history://two--spaces"),
    ] {
        let id = named_session(&sessions, &here, name, "the secret finding")?;
        let reads = [
            (
                "read",
                serde_json::json!({"path": format!("history://{id}")}),
            ),
            (
                "grep",
                serde_json::json!({"pattern": "secret", "path": format!("history://{id}")}),
            ),
        ];
        for (tool, input) in reads {
            let (open, _) =
                crate::support::routed_tool(&walled("history://elsewhere"), tool, input.clone())?;
            assert!(
                open.contains("secret finding"),
                "{tool} of {name} unwalled: {open}"
            );
            let (refused, is_error) = crate::support::routed_tool(&walled(deny), tool, input)?;
            assert!(
                is_error && !refused.contains("secret finding"),
                "{tool} by the id of {name:?} around {deny}: {refused}"
            );
        }
    }
    Ok(())
}

/// A root session's spawn record is another session's data: a child path that climbs out of the
/// root's directory opens nothing, even when the file it reaches is a session.
#[test]
fn a_spawn_record_cannot_point_a_read_outside_its_roots_directory() -> TestResult {
    use yi_session::SessionRepo;
    let root = Scratch::new("yi-fetch-trail-escape")?;
    let (sessions, here, there) = (root.join("sessions"), root.join("here"), root.join("there"));
    std::fs::create_dir_all(&here)?;
    let owner = named_session(&sessions, &there, "ops-root", "the root")?;
    let outside = yi_session::create_flat_session(root.join("outside"), "/elsewhere", None)?;
    let reply = yi_ai::faux::faux_assistant_message(
        vec![yi_ai::faux::faux_text(
            "a file the sessions directory never held",
        )],
        yi_types::message::StopReason::Stop,
    );
    yi_session::lock_session(&outside).append_message("main", reply)?;
    let reached = yi_session::lock_session(&outside)
        .file_path()
        .cloned()
        .ok_or("no outside file")?;
    let mut repo = yi_session::JsonlRepo::new(sessions.clone(), there.to_string_lossy());
    let ops = repo.open(&owner)?;
    let file = yi_session::lock_session(&ops)
        .file_path()
        .cloned()
        .ok_or("no file")?;
    for (name, path) in [
        (
            "climbs",
            "../../outside/".to_owned() + &reached.file_name().ok_or("no name")?.to_string_lossy(),
        ),
        ("absolute", reached.to_string_lossy().into_owned()),
    ] {
        let spawned = yi_types::subagent::ChildTrail::Spawned(yi_types::subagent::ChildSpawned {
            name: name.to_owned(),
            id: yi_types::subagent::ChildId(format!("c-{name}")),
            session: "elsewhere".to_owned(),
            path,
            brief: String::new(),
            spawned_by: None,
            role: None,
            task: None,
            contract: None,
        });
        yi_session::lock_session(&ops).append_custom(
            "main",
            yi_types::subagent::CHILD_ENTRY,
            Some(serde_json::to_value(spawned)?),
        )?;
    }
    assert!(reached.is_file() && file.is_file());
    let me = memory_store();
    let host = crate::support::family(root.to_path_buf(), here.clone(), me.clone(), None).host;
    let desk = yi_runtime::fetch::SessionTranscripts::new(host, Some(sessions), &here);
    let resolver = Resolver::new(here, Wall::default())
        .with_session("main", me)
        .with_transcripts(Arc::new(desk));
    for name in ["climbs", "absolute"] {
        let read = resolver.fetch(&format!("history://ops-root/{name}").parse()?);
        let text = read.map_or_else(|error| format!("{error:?}"), |fetched| fetched.text);
        assert!(
            !text.contains("never held"),
            "{name} left the directory: {text}"
        );
    }
    Ok(())
}

/// The resolver `attach_runtime` builds is walled by the session's wall: a name reads where no
/// history wall stands and is refused, with the reason, where one does.
#[tokio::test]
async fn the_wired_resolver_reads_names_until_a_history_wall_turns_them_off() -> TestResult {
    use yi_types::message::StopReason;
    let root = Scratch::new("yi-fetch-wired-names")?;
    let (sessions, here, there) = (root.join("sessions"), root.join("here"), root.join("there"));
    std::fs::create_dir_all(&here)?;
    std::fs::create_dir_all(&there)?;
    named_session(
        &sessions,
        &there,
        "forge-root",
        "the gate pins runner image v3",
    )?;
    let mut answers = Vec::new();
    for deny_url in [Vec::new(), vec!["history://elsewhere".to_owned()]] {
        let provider = Arc::new(ProviderStream::new(None));
        let mut call = serde_json::Map::new();
        call.insert("path".to_owned(), "history://forge-root".into());
        provider.queue_faux(vec![
            yi_ai::faux::faux_assistant_message(
                vec![yi_ai::faux::faux_tool_call("c1", "read", call)],
                StopReason::ToolUse,
            ),
            yi_ai::faux::faux_assistant_message(
                vec![yi_ai::faux::faux_text("done")],
                StopReason::Stop,
            ),
        ]);
        let mut session = AgentSession::new(
            SessionConfig {
                system_prompt: String::new(),
                model: faux_model(128_000),
                thinking_level: None,
                tool_execution: yi_loop::ExecutionMode::Sequential,
            },
            Arc::clone(&provider),
        );
        let _host = yi_runtime::attach_runtime(
            &mut session,
            yi_runtime::RuntimeWiring {
                lsp: None,
                compact: Default::default(),
                provider,
                system_prompt: String::new(),
                tool_execution: yi_loop::ExecutionMode::Sequential,
                cwd: here.clone(),
                home: root.join("home"),
                lane_slots: 1,
                broker: None,
                tools: Arc::new(yi_tools::builtin_tools),
                depth: 0,
                max_depth: 1,
                rlm_dir: root.join("rlm"),
                family_dir: None,
                summarizer: None,
                exits_idle: false,
                advisor: None,
                plan_stale_turns: None,
                plans_dir: Some(root.join("plans")),
                parent_link: None,
                wall: Wall {
                    deny_url,
                    ..Wall::default()
                },
                auto_background: None,
                deadline: None,
                kernel_prewarm: false,
                mcp_read: None,
                sessions_dir: Some(sessions.clone()),
                kernels: yi_runtime::fetch::KernelServiceMap::new(),
            },
        );
        let store = memory_store();
        session.attach_store(Arc::clone(&store))?;
        session.prompt("read the forge session")?;
        session.wait_idle().await;
        let entries =
            yi_session::lock_session(&store).find_entries(&yi_session::EntryQuery::default())?;
        let result = (entries.iter()).find_map(|entry| match entry {
            yi_types::entry::Entry::Message {
                message: message @ yi_types::message::AgentMessage::ToolResult { .. },
                ..
            } => Some(format!("{message:?}")),
            _ => None,
        });
        answers.push(result.ok_or("no tool result")?);
    }
    assert!(answers[0].contains("runner image v3"), "{}", answers[0]);
    assert!(
        answers[1].contains("opened no session by id") && !answers[1].contains("runner image v3"),
        "{}",
        answers[1]
    );
    Ok(())
}

/// A child is told its task, never its parent's session id: `history://parent` reads the parent's
/// transcript off disk as written by the session repo, and a root session has no parent to read.
#[test]
fn a_child_reads_its_parent_transcript_by_alias() -> TestResult {
    use yi_session::SessionRepo;
    let root = Scratch::new("yi-fetch-parent")?;
    let (sessions, cwd) = (root.join("sessions"), root.join("repo"));
    std::fs::create_dir_all(&cwd)?;
    let mut repo = yi_session::JsonlRepo::new(sessions.clone(), cwd.to_string_lossy());
    let parent = repo.create(yi_session::CreateOptions::default())?;
    let parent_id = yi_session::lock_session(&parent).metadata().id.clone();
    let found = yi_ai::faux::faux_assistant_message(
        vec![yi_ai::faux::faux_text(
            "the parent found it in plan/kinds.rs",
        )],
        yi_types::message::StopReason::Stop,
    );
    let asked = yi_session::lock_session(&parent).append_message("main", found)?;
    let child = repo.create(yi_session::CreateOptions {
        parent_session_id: Some(parent_id.clone()),
        ..yi_session::CreateOptions::default()
    })?;
    let host = crate::support::family(root.to_path_buf(), cwd.clone(), child.clone(), None).host;
    let transcripts = Arc::new(yi_runtime::fetch::SessionTranscripts::new(
        host,
        Some(sessions),
        &cwd,
    ));
    let reader = |store: yi_session::SharedSession, wall: Wall| {
        Resolver::new(cwd.clone(), wall)
            .with_session("worker", store)
            .with_transcripts(transcripts.clone())
    };

    let fetched = reader(child.clone(), Wall::default())
        .fetch(&format!("history://parent/{asked}").parse()?)
        .map_err(|error| format!("{error:?}"))?;
    assert_eq!(fetched.served_by, "session-entry");
    assert!(fetched.text.contains("plan/kinds.rs"), "{}", fetched.text);
    let listing = reader(child.clone(), Wall::default())
        .fetch(&"history://parent".parse()?)
        .map_err(|error| format!("{error:?}"))?;
    assert!(listing.text.contains("plan/kinds.rs"), "{}", listing.text);
    let orphan = reader(parent, Wall::default()).fetch(&"history://parent".parse()?);
    assert!(
        matches!(orphan, Err(FetchError::NotFound { .. })),
        "{:?}",
        orphan.map(|f| f.text)
    );
    let writes = Wall {
        deny_write: vec![cwd.clone()],
        ..Wall::default()
    };
    let reader_child = reader(child.clone(), writes).fetch(&"history://parent/tail/1".parse()?);
    assert!(reader_child.is_ok(), "{:?}", reader_child.err());
    let wall = Wall {
        deny_url: vec!["history://main".to_owned()],
        ..Wall::default()
    };
    let walled = reader(child, wall).fetch(&"history://parent".parse()?);
    assert!(
        matches!(walled, Err(FetchError::Denied { .. })),
        "{:?}",
        walled.map(|f| f.text)
    );
    Ok(())
}

fn read_tool_text(
    resolver: &Arc<Resolver>,
    path: &str,
    offset: Option<i64>,
    limit: Option<i64>,
) -> Result<(String, bool), Box<dyn Error>> {
    let mut input = serde_json::json!({"path": path});
    if let Some(offset) = offset {
        input["offset"] = offset.into();
    }
    if let Some(limit) = limit {
        input["limit"] = limit.into();
    }
    crate::support::routed_tool(resolver, "read", input)
}

/// An unpaged listing is served whole at the 51,200-byte cap and cut one byte past it, with a
/// row naming kept of total, the cap and the offset; a first entry alone over it is clipped on a char.
#[test]
fn an_unpaged_history_listing_past_its_cap_says_where_it_was_cut() -> TestResult {
    const CAP: usize = 50 * 1024;
    let listing = |notes: usize, pad: &str| -> Result<(Resolver, usize), Box<dyn Error>> {
        let store = memory_store();
        for _ in 0..notes {
            yi_session::lock_session(&store).append_custom("main", "note", None)?;
        }
        let data = serde_json::json!({ "pad": pad });
        yi_session::lock_session(&store).append_custom("main", "note", Some(data))?;
        let entries = yi_session::lock_session(&store).find_entries(&yi_session::EntryQuery {
            order: yi_session::EntryOrder::OldestFirst,
            ..yi_session::EntryQuery::default()
        })?;
        let lines = entries
            .iter()
            .map(serde_json::to_string)
            .collect::<Result<Vec<_>, _>>()?;
        let resolver =
            Resolver::new(std::env::temp_dir(), Wall::default()).with_session("main", store);
        Ok((resolver, lines.join("\n").len()))
    };
    let (_, base) = listing(3, "")?;
    let (at_cap, bytes) = listing(3, &"x".repeat(CAP - base))?;
    assert_eq!(bytes, CAP);
    let whole = read_tool_text(&Arc::new(at_cap), "history://main", None, None)?.0;
    assert!(!whole.contains("[… "), "{}", whole.len());
    let (past, bytes) = listing(3, &"x".repeat(CAP - base + 1))?;
    assert_eq!(bytes, CAP + 1);
    let text = read_tool_text(&Arc::new(past), "history://main", None, None)?.0;
    assert!(
        text.ends_with("[… 3 of 4 entries shown · unpaged history cap 51200 bytes · read history://main with offset=4 and limit to page on]"),
        "{}",
        text.lines().last().unwrap_or_default()
    );
    let (wide, _) = listing(0, &"\u{e9}".repeat(CAP))?;
    let text = read_tool_text(&Arc::new(wide), "history://main", None, None)?.0;
    assert!(
        text.lines()
            .last()
            .is_some_and(|row| row.starts_with("[… 1 of 1 entries shown (the last one clipped)")),
        "{}",
        text.lines().last().unwrap_or_default()
    );
    Ok(())
}

/// An unpaged `local://` read is served whole at 51,200 bytes and cut past it, with the row a
/// history listing gets, and the offset the row names reads the bytes after the cut. The wide file
/// has a char over byte 51,200 and the traceback is a recorded 73,488 B cell.
#[test]
fn an_unpaged_local_read_past_its_cap_says_where_it_was_cut() -> TestResult {
    const CAP: usize = 50 * 1024;
    let workspace = Scratch::new("yi-fetch-local-cap")?;
    let resolver = Arc::new(Resolver::new(workspace.to_path_buf(), Wall::default()));
    let read = |name: &str, body: &str, offset: Option<i64>, limit: Option<i64>| {
        std::fs::write(workspace.join(name), body)?;
        read_tool_text(&resolver, &format!("local://{name}"), offset, limit).map(|read| read.0)
    };
    let at = "x".repeat(CAP);
    assert_eq!(read("at.txt", &at, None, None)?, at);
    let trace = include_str!("../../tools/tests/fixtures/view/recursion-traceback.txt");
    let wide = format!("a{}", "\u{e9}".repeat(CAP / 2));
    for (name, body) in [
        ("past.txt", format!("{at}x")),
        ("wide.txt", wide),
        ("trace.txt", trace.to_owned()),
    ] {
        let kept = body.floor_char_boundary(CAP);
        let row = format!(
            "[\u{2026} {kept} of {} bytes shown \u{b7} unpaged local cap 51200 bytes \u{b7} read local://{name} with offset={} and limit to page on]",
            body.len(),
            kept + 1
        );
        let text = read(name, &body, None, None)?;
        assert_eq!(
            text,
            format!("{}\n{row}", body.get(..kept).unwrap_or_default()),
            "{name}"
        );
        let next = read(name, &body, Some(i64::try_from(kept + 1)?), Some(8))?;
        assert!(
            next.starts_with(
                body.get(kept..(kept + 8).min(body.len()))
                    .unwrap_or_default()
            ),
            "{name}"
        );
    }
    Ok(())
}

/// A reader's resolver has no session root: its parent is reached live through the host that
/// spawned it, where the on-disk lookup had answered "no session on disk carries that id".
#[test]
fn a_reader_child_reads_its_live_parent_by_alias() -> TestResult {
    let root = Scratch::new("yi-fetch-reader-parent")?;
    let parent = memory_store();
    let said = yi_ai::faux::faux_assistant_message(
        vec![yi_ai::faux::faux_text(
            "the rounding rule is banker's, 2 decimals",
        )],
        yi_types::message::StopReason::Stop,
    );
    yi_session::lock_session(&parent).append_message("main", said)?;
    let parent_id = yi_session::lock_session(&parent).metadata().id.clone();
    let child = Arc::new(Mutex::new(yi_session::SessionStore::in_memory(
        yi_session::SessionMetadata {
            id: "reader-child".to_owned(),
            created_at: 0,
            parent_session_id: Some(parent_id),
            name: None,
        },
    )));
    let host = crate::support::family(root.to_path_buf(), root.to_path_buf(), parent, None).host;
    let fetched = Resolver::new(root.to_path_buf(), Wall::default())
        .with_session("reader", child)
        .with_transcripts(Arc::new(yi_runtime::fetch::ParentTranscript(
            Arc::downgrade(&host),
        )))
        .fetch(&"history://parent/since/0".parse()?)
        .map_err(|error| format!("{error:?}"))?;
    assert!(
        fetched.text.contains("banker's, 2 decimals"),
        "{}",
        fetched.text
    );
    Ok(())
}

/// The incident's shape: a user message whose fact sits past 120 chars reads whole in the compact
/// view, across its lines; an assistant line cut at 120 names the call that reads its entry whole.
#[test]
fn a_cut_compact_history_line_names_the_whole_entry_read() -> TestResult {
    let store = memory_store();
    let told = format!(
        "{}\nthe cutover window is Sunday 02:00-04:00 UTC",
        "état des lieux ".repeat(10)
    );
    let user = yi_types::message::AgentMessage::User {
        content: yi_types::message::UserContent::Text(told),
        timestamp: 0,
        attribution: yi_types::message::Attribution::User,
    };
    yi_session::lock_session(&store).append_message("main", user)?;
    let resolver =
        || Resolver::new(std::env::temp_dir(), Wall::default()).with_session("main", store.clone());
    let plain = read_tool_text(&Arc::new(resolver()), "history://main/since/0", None, None)?.0;
    assert!(
        plain.contains(" ⏎ the cutover window is Sunday 02:00-04:00 UTC"),
        "{plain}"
    );
    assert!(!plain.contains("[… a line ending in"), "{plain}");
    let said = yi_ai::faux::faux_assistant_message(
        vec![yi_ai::faux::faux_text(&"état des lieux ".repeat(10))],
        yi_types::message::StopReason::Stop,
    );
    yi_session::lock_session(&store).append_message("main", said)?;
    let compact = read_tool_text(&Arc::new(resolver()), "history://main/since/0", None, None)?.0;
    assert_eq!(
        compact.lines().last(),
        Some(
            "[… a line is cut to its first line and 120 chars (NOTE_CHARS), a user line at 2000 (USER_CHARS) · a cut line carries its whole entry as history://<agent>/<entry-id>]"
        )
    );
    let cut_line = compact
        .lines()
        .find(|line| line.contains(" · whole: history://main/"))
        .ok_or("no cut line carries its whole entry")?;
    let whole = cut_line
        .rsplit(" · whole: ")
        .next()
        .ok_or("the cut line carries no pointer")?;
    let entry = read_tool_text(&Arc::new(resolver()), whole, None, None)?.0;
    assert!(entry.contains("état des lieux "), "{entry}");
    assert!(!entry.contains("history://parent/since/0"), "{entry}");
    Ok(())
}

/// The incident's shape: a 301-line bash result whose fact sits on line 219. Its compact line
/// counts the lines it dropped and names the read that returns them.
#[test]
fn a_multi_line_result_in_the_compact_view_counts_what_it_dropped() -> TestResult {
    let store = memory_store();
    let result = yi_types::message::AgentMessage::ToolResult {
        tool_call_id: "t1".to_owned(),
        tool_name: "bash".to_owned(),
        content: vec![yi_types::message::Content::Text {
            text: crate::support::report_output(),
            text_signature: None,
        }],
        details: None,
        usage: None,
        added_tool_names: None,
        is_error: false,
        timestamp: 0,
    };
    yi_session::lock_session(&store).append_message("main", result)?;
    let resolver = Arc::new(
        Resolver::new(std::env::temp_dir(), Wall::default()).with_session("main", store.clone()),
    );
    let compact = read_tool_text(&resolver, "history://main/since/0", None, None)?.0;
    let line = compact
        .lines()
        .find(|line| line.contains("result bash: "))
        .ok_or("no result line")?;
    assert!(
        line.contains("setting_000 = fb3f5c… (+300 lines) · whole: "),
        "{line}"
    );
    let whole = line.rsplit(" · whole: ").next().ok_or("no pointer")?;
    let entry = read_tool_text(&resolver, whole, None, None)?.0;
    assert!(entry.contains("release_id = rel-09d88875"), "{entry}");
    Ok(())
}

/// A compact line that legitimately ends in … is not announced as cut: the cut is carried by
/// the view that made it, never sniffed out of the rendered text.
#[test]
fn a_legitimate_ellipsis_in_a_compact_line_is_not_a_cut_row() -> TestResult {
    let store = memory_store();
    let user = yi_types::message::AgentMessage::User {
        content: yi_types::message::UserContent::Text("it ends with an ellipsis …".to_owned()),
        timestamp: 0,
        attribution: yi_types::message::Attribution::User,
    };
    yi_session::lock_session(&store).append_message("main", user)?;
    let text = read_tool_text(
        &Arc::new(Resolver::new(std::env::temp_dir(), Wall::default()).with_session("main", store)),
        "history://main/since/0",
        None,
        None,
    )?
    .0;
    assert!(text.contains("it ends with an ellipsis …"), "{text}");
    assert!(!text.contains("[… a line ending in"), "{text}");
    Ok(())
}

/// The cap proof covers the `since/` window too, through the same read-tool route as the bare
/// listing: both arms the `matches!` names are pinned by a red run, not green by omission.
#[test]
fn a_since_window_past_the_cap_says_where_it_was_cut() -> TestResult {
    let store = memory_store();
    for _ in 0..40 {
        let user = yi_types::message::AgentMessage::User {
            content: yi_types::message::UserContent::Text("x".repeat(2100)),
            timestamp: 0,
            attribution: yi_types::message::Attribution::User,
        };
        yi_session::lock_session(&store).append_message("main", user)?;
    }
    let text = read_tool_text(
        &Arc::new(Resolver::new(std::env::temp_dir(), Wall::default()).with_session("main", store)),
        "history://main/since/0",
        None,
        None,
    )?
    .0;
    let row = text.lines().last().unwrap_or_default();
    assert!(row.starts_with("[… "), "{row}");
    assert!(row.contains("entries shown"), "{row}");
    assert!(row.contains("unpaged history cap 51200 bytes"), "{row}");
    Ok(())
}

/// A wall that denies history refuses a family member's live transcript by `agent://` too, the
/// other spelling of the same transcript.
#[test]
fn a_history_wall_refuses_a_members_agent_address() -> TestResult {
    let root = Scratch::new("yi-fetch-agent-walled")?;
    let wall = Wall {
        deny_url: vec!["history://main".to_owned()],
        ..Wall::default()
    };
    let fetched = Resolver::new(root.to_path_buf(), wall).fetch(&"agent://sibling".parse()?);
    assert!(
        matches!(fetched, Err(FetchError::Denied { .. })),
        "{:?}",
        fetched.map(|f| f.text)
    );
    Ok(())
}
