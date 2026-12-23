//! A tool card's file: the whole path shown and, linked from where it is drawn, the same one.

use crate::common::{self, VT100Backend};
use crate::scratch::Scratch;
use crate::tui_e2e::faux_model::faux_model;
use std::error::Error;

use ratatui::buffer::{Buffer, Cell};
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::widgets::Widget;
use serde_json::{Value, json};
use yi_tui::app::{App, TuiOptions};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::keymap::default_keymap;
use yi_types::event::AgentEvent;

type TestResult = Result<(), Box<dyn Error>>;

/// Each card row's text, and each link drawn as (address, the text carrying it).
type Drawn = (Vec<String>, Vec<(String, String)>);

fn app(cwd: &str, width: u16) -> App {
    yi_tui::links::enable();
    unlinked(cwd, width)
}

/// An app on a thread nothing has turned links on for.
fn unlinked(cwd: &str, width: u16) -> App {
    let options = TuiOptions {
        cwd: cwd.to_owned(),
        ..common::options()
    };
    let theme = Theme::new(ColorTier::TrueColor, true);
    App::new(options, theme, default_keymap(), usize::from(width))
}

fn call(app: &mut App, id: &str, tool: &str, args: Value) {
    app.reduce_agent(AgentEvent::ToolExecutionStart {
        tool_call_id: id.to_owned(),
        tool_name: tool.to_owned(),
        args,
    });
    common::tool_ended(app, (id, tool), "ok", false, Value::Null);
}

fn drawn(app: &mut App, width: u16) -> Drawn {
    // A run of reads commits when the turn ends.
    app.reduce_agent(AgentEvent::AgentEnd {
        messages: Vec::new(),
        reason: None,
    });
    let lines = app.reflowed(1000);
    let area = Rect::new(0, 0, width, u16::try_from(lines.len()).unwrap_or(u16::MAX));
    let mut buffer = Buffer::empty(area);
    ratatui::widgets::Paragraph::new(lines).render(area, &mut buffer);
    let mut rows = Vec::new();
    let mut links: Vec<(String, String)> = Vec::new();
    for row in buffer.content.chunks(usize::from(width.max(1))) {
        rows.push(
            row.iter()
                .map(Cell::symbol)
                .collect::<String>()
                .trim_end()
                .to_owned(),
        );
        let mut open: Option<String> = None;
        for cell in row {
            let target = yi_tui::links::target_of(cell);
            if let Some(uri) = &target {
                match links.last_mut().filter(|_| open.as_ref() == Some(uri)) {
                    Some((_, shown)) => shown.push_str(cell.symbol()),
                    None => links.push((uri.clone(), cell.symbol().to_owned())),
                }
            }
            open = target;
        }
    }
    // A wide glyph's second cell is never drawn, so it does not end a link.
    links.dedup_by(|next, held| {
        next.0 == held.0 && {
            held.1.push_str(&next.1);
            true
        }
    });
    (rows, links)
}

fn file(root: &Scratch, name: &str) -> Result<String, Box<dyn Error>> {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().ok_or("no parent")?)?;
    std::fs::write(&path, "x")?;
    Ok(path.to_string_lossy().into_owned())
}

/// Dies if a card shows a path shortened, links another file than it shows, or the backend
/// loses the glyphs behind the escape.
#[test]
fn a_card_shows_the_whole_path_and_the_terminal_gets_its_link() -> TestResult {
    let root = Scratch::new("yi-link")?;
    let path = file(&root, "src/b.rs")?;
    let mut app = app(&root.to_string_lossy(), 200);
    call(&mut app, "r1", "read", json!({ "path": "src/b.rs" }));
    let (rows, links) = drawn(&mut app, 200);
    assert_eq!(
        links,
        [(format!("file://{path}"), path.clone())],
        "{rows:#?}"
    );

    let backend = yi_tui::term::ControlPictures(VT100Backend::with_scrollback(200, 6, 50));
    let mut screen = yi_tui::terminal::Terminal::new(backend, 2)?;
    let lines = app.reflowed(1000);
    screen.insert_before(1, |buf| {
        ratatui::widgets::Paragraph::new(lines).render(buf.area, buf);
    })?;
    let linked = &screen.backend().0.linked;
    let first = format!("\x1b]8;;file://{path}\x07/\x1b]8;;\x07");
    assert_eq!(linked.first(), Some(&first));
    assert_eq!(linked.len(), path.chars().count());
    Ok(())
}

/// Dies if a web address or a pattern is taken for a file: only a named target is one.
#[test]
fn a_web_address_and_a_grep_pattern_stay_as_written() -> TestResult {
    let root = Scratch::new("yi-link-web")?;
    file(&root, "foo/wbar")?;
    let mut app = app(&root.to_string_lossy(), 120);
    call(
        &mut app,
        "r1",
        "read",
        json!({ "path": "https://github.com/a/b" }),
    );
    call(
        &mut app,
        "g1",
        "grep",
        json!({ "pattern": "foo.bar", "path": "." }),
    );
    let (rows, links) = drawn(&mut app, 120);
    let screen = rows.join("\n");
    assert!(screen.contains("https://github.com/a/b"), "{screen}");
    assert!(screen.contains("✱ foo.bar"), "{screen}");
    assert_eq!(links, []);
    Ok(())
}

/// Dies if a second target whose name ends the first one rewrites it or takes its link.
#[test]
fn a_target_that_ends_another_keeps_both_whole() -> TestResult {
    let root = Scratch::new("yi-link-two")?;
    let first = file(&root, "crates/x/Cargo.toml")?;
    file(&root, "Cargo.toml")?;
    let mut app = app(&root.to_string_lossy(), 200);
    let patch = "[crates/x/Cargo.toml#1A2B]\n+a\n[Cargo.toml#3C4D]\n+b";
    call(&mut app, "e1", "edit", json!({ "patch": patch }));
    let (rows, links) = drawn(&mut app, 200);
    let head = rows
        .iter()
        .find(|row| row.contains("Edit"))
        .ok_or("no head")?;
    assert!(head.contains(&format!("Edit {first} +1 more")), "{head}");
    assert_eq!(links, [(format!("file://{first}"), first)]);
    Ok(())
}

/// Dies if a row too narrow for the path cuts its end, losing the file name.
#[test]
fn a_narrow_row_cuts_the_front_and_links_the_whole_path() -> TestResult {
    let root = Scratch::new("yi-link-narrow")?;
    let name = "a-long-directory-name/another-long-directory-name/rewrite.rs";
    let path = file(&root, name)?;
    for (tool, width) in [("write", 40), ("read", 40), ("read", 34)] {
        let mut app = app(&root.to_string_lossy(), width);
        call(&mut app, "w1", tool, json!({ "path": name }));
        let (rows, links) = drawn(&mut app, width);
        let [(uri, shown)] = links.as_slice() else {
            return Err(format!("{tool} {width}: {links:?} in {rows:#?}").into());
        };
        assert_eq!(*uri, format!("file://{path}"));
        assert!(
            shown.starts_with('…') && shown.ends_with("rewrite.rs"),
            "{tool} {width}: {rows:#?}"
        );
    }
    Ok(())
}

/// Dies if a wide or combining character cuts the link short of the file shown.
#[test]
fn a_non_ascii_path_links_whole() -> TestResult {
    let root = Scratch::new("yi-link-utf")?;
    let path = file(&root, "日本/cafe\u{301} x.rs")?;
    let mut app = app(&root.to_string_lossy(), 200);
    call(&mut app, "r1", "read", json!({ "path": path }));
    let (rows, links) = drawn(&mut app, 200);
    let uri = format!(
        "file://{}/%E6%97%A5%E6%9C%AC/cafe%CC%81%20x.rs",
        root.to_string_lossy()
    );
    assert_eq!(
        links.iter().map(|(uri, _)| uri).collect::<Vec<_>>(),
        [&uri],
        "{rows:#?}"
    );
    Ok(())
}

/// Dies if a click could run what it opens, or opens a file that is not there.
#[test]
fn a_launchable_or_missing_file_is_shown_but_never_linked() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let root = Scratch::new("yi-link-run")?;
    file(&root, "x.terminal")?;
    let script = file(&root, "run.sh")?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
    std::fs::create_dir_all(root.join("Evil.app"))?;
    std::os::unix::fs::symlink(root.join("x.terminal"), root.join("innocent.rs"))?;
    let types = [
        "dmg",
        "mpkg",
        "mobileconfig",
        "vncloc",
        "afploc",
        "ftploc",
        "applescript",
    ];
    let mut names = vec!["x.terminal", "run.sh", "Evil.app", "gone.rs", "innocent.rs"]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    for kind in types {
        file(&root, &format!("x.{kind}"))?;
        names.push(format!("x.{kind}"));
    }
    names.push("~/no-such-file.rs".to_owned());
    let mut app = app(&root.to_string_lossy(), 200);
    for (at, name) in names.iter().enumerate() {
        call(
            &mut app,
            &format!("w{at}"),
            "write",
            json!({ "path": name }),
        );
    }
    let (rows, links) = drawn(&mut app, 200);
    let screen = rows.join("\n");
    assert!(
        screen.contains(&format!("{}/x.terminal", root.to_string_lossy())),
        "{screen}"
    );
    let home = std::env::var("HOME")?;
    let expanded = format!("{home}/no-such-file.rs");
    assert!(screen.contains(&expanded), "{screen}");
    assert_eq!(links, []);
    Ok(())
}

/// Dies if a worker's card is joined to this session's folder: two workers on `b.rs` would
/// each link the parent's copy, which neither touched.
#[test]
fn a_workers_card_links_nothing() -> TestResult {
    let root = Scratch::new("yi-link-worker")?;
    file(&root, "src/b.rs")?;
    let cwd = root.to_string_lossy().into_owned();
    let entries: Vec<yi_types::entry::Entry> = serde_json::from_value(json!([
        {"kind": "entry", "type": "message", "id": "a1", "parentId": null, "seq": 1, "timestamp": 0,
         "message": {"role": "assistant", "content": [{"type": "toolCall", "id": "c1", "name": "read",
           "arguments": {"path": "src/b.rs"}}], "api": "faux", "provider": "faux", "model": "faux-1",
           "usage": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0,
           "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}},
           "stopReason": "toolUse", "timestamp": 0}},
        {"kind": "entry", "type": "message", "id": "t1", "parentId": "a1", "seq": 2, "timestamp": 0,
         "message": {"role": "toolResult", "toolCallId": "c1", "toolName": "read",
           "content": [{"type": "text", "text": "ok"}], "isError": false, "timestamp": 0}},
    ]))?;
    let mut own = app(&cwd, 200);
    own.apply(yi_tui::port::Reply::History(entries.clone()));
    let (rows, links) = drawn(&mut own, 200);
    let path = format!("{cwd}/src/b.rs");
    assert_eq!(links, [(format!("file://{path}"), path)], "{rows:#?}");

    // A console chat is built in the project folder; its checkout is told later.
    let mut pane = app(&cwd, 200);
    pane.set_pane();
    pane.apply(yi_tui::port::Reply::History(entries.clone()));
    let (rows, links) = drawn(&mut pane, 200);
    assert!(rows.iter().any(|row| row.contains("src/b.rs")), "{rows:#?}");
    assert!(!rows.iter().any(|row| row.contains(&cwd)), "{rows:#?}");
    assert_eq!(links, [], "{rows:#?}");

    for child in ["one", "two"] {
        let mut app = app(&cwd, 200);
        app.bind_child(child, child, 1, 2);
        app.apply(yi_tui::port::Reply::ChildHistory {
            child_id: child.to_owned(),
            entries: entries.clone(),
        });
        let (rows, links) = drawn(&mut app, 200);
        assert!(rows.iter().any(|row| row.contains("src/b.rs")), "{rows:#?}");
        assert_eq!(links, [], "{rows:#?}");
    }
    Ok(())
}

/// Dies if focusing a worker replays its cards as this session's own.
#[test]
fn a_focused_workers_replay_links_nothing() -> TestResult {
    use yi_runtime::faux::{faux_assistant_message, faux_text, faux_tool_call};
    use yi_types::message::StopReason;
    let root = Scratch::new("yi-link-focus")?;
    file(&root, "src/b.rs")?;
    let provider = std::sync::Arc::new(yi_runtime::ProviderStream::new(None));
    let args = serde_json::Map::from_iter([("path".to_owned(), json!("src/b.rs"))]);
    provider.queue_faux(vec![
        faux_assistant_message(
            vec![faux_tool_call("c1", "read", args)],
            StopReason::ToolUse,
        ),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let session = std::sync::Arc::new(yi_runtime::AgentSession::new(
        yi_runtime::SessionConfig {
            system_prompt: String::new(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: yi_runtime::ExecutionMode::Sequential,
        },
        provider,
    ));
    let store = yi_runtime::session_store::SessionStore::in_memory(
        yi_runtime::session_store::SessionMetadata {
            id: "worker".to_owned(),
            created_at: 0,
            parent_session_id: None,
            name: None,
        },
    );
    session.attach_store(std::sync::Arc::new(std::sync::Mutex::new(store)))?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            session.prompt("go").map_err(|e| e.to_string())?;
            session.wait_idle().await;
            Ok::<(), String>(())
        })?;
    let mut app = app(&root.to_string_lossy(), 200);
    let update = yi_runtime::ChildUpdate {
        id: yi_types::subagent::ChildId("sub-w".to_owned()),
        name: "worker".to_owned(),
        status: yi_runtime::ChildStatus::Running,
        activity: yi_types::subagent::ChildActivity::Executing,
        tool_use_count: 1,
        token_count: 1,
        cost: None,
        answer_preview: None,
        error: None,
        exit: None,
        flag: None,
        session: None,
        role: None,
        task: None,
        elapsed_ms: None,
    };
    app.adopt(&update, Some(yi_runtime::ChildFeed::of(session)), None);
    app.set_focus(Some("sub-w".to_owned()));
    let (rows, links) = drawn(&mut app, 200);
    assert!(rows.iter().any(|row| row.contains("src/b.rs")), "{rows:#?}");
    assert_eq!(links, [], "{rows:#?}");
    Ok(())
}

/// Dies if the screen's own backend leaves links off, or lets the colour that carries a link
/// reach the terminal, where it would curl an underline under the path.
#[test]
fn the_screen_backend_writes_the_address_and_no_underline_colour() -> TestResult {
    use ratatui::backend::Backend;
    #[derive(Clone, Default)]
    struct Bytes(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Bytes {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            if let Ok(mut held) = self.0.lock() {
                held.extend_from_slice(data);
            }
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let root = Scratch::new("yi-link-bytes")?;
    let path = file(&root, "src/b.rs")?;
    let written = Bytes::default();
    let mut backend = yi_tui::term::backend(Box::new(written.clone()), ColorTier::TrueColor);
    let mut app = unlinked(&root.to_string_lossy(), 200);
    call(&mut app, "w1", "write", json!({ "path": "src/b.rs" }));
    let lines = app.reflowed(1000);
    let area = Rect::new(0, 0, 200, u16::try_from(lines.len())?);
    let mut buffer = Buffer::empty(area);
    ratatui::widgets::Paragraph::new(lines).render(area, &mut buffer);
    backend.draw(Buffer::empty(area).diff(&buffer).into_iter())?;
    Backend::flush(&mut backend)?;
    let out = String::from_utf8(written.0.lock().map_err(|e| e.to_string())?.clone())?;
    assert!(
        out.contains(&format!("\x1b]8;;file://{path}\x07")),
        "{out:?}"
    );
    assert!(!out.contains("58:2") && !out.contains("58;2"), "{out:?}");

    // A misspelled word is underlined in a colour of its own, and links nothing.
    let mut marked = buffer
        .content
        .iter()
        .find(|cell| yi_tui::links::target_of(cell).is_some())
        .ok_or("no linked cell")?
        .clone();
    marked.modifier |= ratatui::style::Modifier::UNDERLINED;
    assert_eq!(yi_tui::links::target_of(&marked), None);
    Ok(())
}

/// Dies if the one-row grouping of reads drops to a cut where the name as called still fits.
#[test]
fn grouped_reads_keep_the_short_names_when_the_whole_paths_do_not_fit() -> TestResult {
    let root = Scratch::new("yi-link-group")?;
    let (one, two) = (file(&root, "src/one.rs")?, file(&root, "src/two.rs")?);
    let mut app = app(&root.to_string_lossy(), 40);
    call(&mut app, "r1", "read", json!({ "path": "src/one.rs" }));
    call(&mut app, "r2", "read", json!({ "path": "src/two.rs" }));
    let (rows, links) = drawn(&mut app, 40);
    let shown: Vec<_> = links
        .iter()
        .map(|(uri, shown)| (uri.clone(), shown.as_str()))
        .collect();
    let want = [
        (format!("file://{one}"), "src/one.rs"),
        (format!("file://{two}"), "src/two.rs"),
    ];
    assert_eq!(shown, want, "{rows:#?}");
    Ok(())
}

/// Dies if a later read on a full row is cut to fit instead of counted: `….rs` names nothing.
#[test]
fn a_read_that_does_not_fit_is_counted_not_cut() -> TestResult {
    let root = Scratch::new("yi-link-count")?;
    let names = ["src/one.rs", "src/two.rs", "src/three.rs", "src/four.rs"];
    let mut app = app(&root.to_string_lossy(), 40);
    for (at, name) in names.iter().enumerate() {
        file(&root, name)?;
        call(&mut app, &format!("r{at}"), "read", json!({ "path": name }));
    }
    let (rows, links) = drawn(&mut app, 40);
    let shown: Vec<&str> = links.iter().map(|(_, shown)| shown.as_str()).collect();
    assert_eq!(shown, names.get(..2).unwrap_or_default(), "{rows:#?}");
    assert!(rows.iter().any(|row| row.contains("+2")), "{rows:#?}");
    Ok(())
}

/// Dies if the first read takes the room a later one needed to be named at all.
#[test]
fn the_first_read_stays_as_called_where_its_whole_path_would_push_one_out() -> TestResult {
    let root = Scratch::new("yi-link-first")?;
    let path = file(&root, "src/one.rs")?;
    file(&root, "src/two.rs")?;
    let width = u16::try_from(path.len() + 14)?;
    let mut app = app(&root.to_string_lossy(), width);
    call(&mut app, "r1", "read", json!({ "path": "src/one.rs" }));
    call(&mut app, "r2", "read", json!({ "path": "src/two.rs" }));
    let (rows, links) = drawn(&mut app, width);
    let shown: Vec<&str> = links.iter().map(|(_, shown)| shown.as_str()).collect();
    assert_eq!(shown, ["src/one.rs", "src/two.rs"], "{rows:#?}");
    Ok(())
}

/// Dies if a card asks the disk about its file on every frame it runs: only a settled row is cached.
#[test]
fn a_running_card_is_not_linked_until_it_settles() -> TestResult {
    let root = Scratch::new("yi-link-running")?;
    let path = file(&root, "src/a.rs")?;
    let mut app = app(&root.to_string_lossy(), 200);
    app.reduce_agent(AgentEvent::ToolExecutionStart {
        tool_call_id: "w1".to_owned(),
        tool_name: "write".to_owned(),
        args: json!({ "path": "src/a.rs" }),
    });
    let mut screen = VT100Backend::with_scrollback(200, 24, 50);
    std::io::Write::write_all(&mut screen, b"\n\n\n\n")?;
    let mut live = yi_tui::terminal::Terminal::new(screen, 3)?;
    yi_tui::render::draw(&mut app, &mut live, None);
    let screen = live.backend();
    let row = (0..24)
        .map(|row| screen.row_text(row))
        .find(|row| row.contains(&path));
    assert!(row.is_some(), "the running card shows its whole path");
    assert_eq!(screen.linked, Vec::<String>::new());
    common::tool_ended(&mut app, ("w1", "write"), "ok", false, Value::Null);
    let (rows, links) = drawn(&mut app, 200);
    assert_eq!(links.len(), 1, "{rows:#?}");
    Ok(())
}

/// Dies if verbose mode cuts a path too: then no view of a narrow terminal shows it whole.
#[test]
fn an_expanded_card_shows_the_whole_path_on_a_narrow_row() -> TestResult {
    let root = Scratch::new("yi-link-open")?;
    let name = "a-long-directory-name/another-long-directory-name/rewrite.rs";
    let path = file(&root, name)?;
    let mut app = app(&root.to_string_lossy(), 40);
    let (tx, _commands) = tokio::sync::mpsc::unbounded_channel();
    for _ in 0..3 {
        if app.mode() == yi_tui::cell::TranscriptMode::Verbose {
            break;
        }
        let key = KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL);
        yi_tui::input::handle_terminal_event(&mut app, &tx, Event::Key(key));
    }
    // One card, then a group of two reads: they are drawn by different code.
    call(&mut app, "w1", "write", json!({ "path": name }));
    call(&mut app, "r1", "read", json!({ "path": name }));
    call(&mut app, "r2", "read", json!({ "path": name }));
    let (rows, links) = drawn(&mut app, 40);
    let shown: String = links.iter().map(|(_, shown)| shown.as_str()).collect();
    assert_eq!(shown.replace(' ', ""), path.repeat(3), "{rows:#?}");
    Ok(())
}
