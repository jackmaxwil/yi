//! A tool card's file: the whole path shown and, linked from where it is drawn, the same one.

use crate::common::{self, VT100Backend};
use crate::scratch::Scratch;
use std::error::Error;

use ratatui::buffer::{Buffer, Cell};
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
    for (tool, width) in [("write", 40), ("read", 40), ("read", 30)] {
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
    let mut app = app(&root.to_string_lossy(), 200);
    for (at, name) in ["x.terminal", "run.sh", "Evil.app", "gone.rs"]
        .iter()
        .enumerate()
    {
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
