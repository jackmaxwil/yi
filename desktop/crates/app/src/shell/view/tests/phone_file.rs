//! A file on a phone as a person holds it: whose chat it is, where the file is, and the way to
//! what the row over it has no room for.

use rune::TouchPhase;
use yd_core::address::uri::Address;
use yd_core::command::tools::debug;
use yd_core::feed::FeedEvent;
use yd_core::ids::{RowId, ThreadId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::benches::stand_in::Host as Bench;
use yd_core::reduce::benches::{AcpTestsChanged, Test, TestFile, TestState};
use yd_core::reduce::drafts::{DraftAct, DraftMsg};
use yd_core::reduce::searches::Query;
use yd_core::reduce::threads::Run as State;
use yd_core::row::Row;
use yd_core::tokens::Tokens;
use yd_panes::code_view::edit::scenes::LONG;
use yd_ui::grid_view::picker;
use yd_ui::grid_view::view::{narrow, open_here};
use yd_ui::menu::command_box;
use yd_ui::theme::scale::{code_line, phone};
use yd_ui::win::dispatch;

use super::*;

const TALL: f32 = 874.0;

/// What a scene shows in a window `wide` across.
fn at(name: &str, wide: f32) -> Result<Runtime<Win>, Box<dyn Error>> {
    let mut runtime = unframed_at(name, (wide, TALL))?;
    rest(&mut runtime);
    Ok(runtime)
}

/// The key of the code pane's own part `part`.
fn part(runtime: &Runtime<Win>, part: &str) -> Result<String, Box<dyn Error>> {
    let shown = runtime.elements();
    let own = |key: &&str| key.starts_with("code-") && key.ends_with(part);
    Ok(keys(&shown)
        .into_iter()
        .find(own)
        .ok_or_else(|| format!("no {part}"))?
        .to_owned())
}

/// Dies with the name of the chat off the middle: pushed by the back sign, by its state's
/// words, or by a name too long for the room, which then lies under a sign.
#[test]
fn the_chats_name_stands_in_the_middle_of_the_screen() -> Check {
    let long = "Rate-limit the upload endpoint for every signed-in person, día y noche";
    for wide in [320.0, 375.0, 402.0, 430.0] {
        for name in ["é", "Rate-limit uploads", long] {
            for state in [State::Running, State::NeedsYou, State::Idle { stop: None }] {
                let mut runtime = at("shell/narrow-approval", wide)?;
                runtime.update(|win, _| {
                    if let Ok(mut hub) = win.hub.try_borrow_mut() {
                        hub.model.wire.asks.clear();
                        for thread in hub.model.wire.threads.values_mut() {
                            thread.title = Some(name.to_owned());
                            thread.state = state.clone();
                        }
                    }
                });
                rest(&mut runtime);
                let at = |key| rect(&runtime, key);
                let [row, _, whole, _] = at("narrow.top")?;
                let [x, _, w, _] = at("narrow.title")?;
                let off = (x + w / 2.0) - (row + whole / 2.0);
                assert!(
                    off.abs() <= 0.75,
                    "{name} is {off} off in {wide}, {state:?}"
                );
                let [back, _, side, _] = at("narrow.back")?;
                assert!(x >= back + side, "{name} starts at {x} in {wide}");
                if let Ok([said, ..]) = at("narrow.said") {
                    assert!(
                        said >= x + w,
                        "{name}: its state starts at {said} in {wide}"
                    );
                }
            }
        }
    }
    Ok(())
}

/// The scene of a file with `said` as its words, in a window that takes the host's keyboard.
fn holding(said: String) -> Result<Runtime<Win>, Box<dyn Error>> {
    let mut runtime = at("shell/narrow-file", 402.0)?;
    runtime.update(move |win, _| {
        let id = win.hub.try_borrow_mut().ok().and_then(|mut hub| {
            narrow::edit(&mut hub, root::MAIN, |one| one.insets = None);
            let path = narrow::here(&hub, root::MAIN)?.file?;
            yd_ui::menu::file::named(&hub, root::MAIN, &path)
        });
        if let Some(id) = id {
            dispatch(win, Msg::Draft(DraftMsg::Act(id, DraftAct::Type(said))));
        }
    });
    rest(&mut runtime);
    Ok(runtime)
}

/// Dies with a file's folders cut from its path where there is room for them, or with a path so
/// long, or text so large, that a small phone's file has no whole line over the keyboard.
#[test]
fn a_path_of_sixty_letters_is_whole_on_the_screen() -> Check {
    assert!(LONG.chars().count() >= 60, "{LONG}");
    let deep = "deep_folder_é/".repeat(10) + "mod.rs";
    for (wide, tall, size, path, whole) in [
        (402.0, TALL, 1.0, LONG, true),
        (402.0, TALL, 1.12, LONG, true),
        (320.0, 315.0, 1.0, LONG, true),
        (320.0, 315.0, 1.24, LONG, false),
        (320.0, 315.0, 1.0, deep.as_str(), false),
        (320.0, 315.0, 1.15, deep.as_str(), false),
        (320.0, 315.0, 1.2, deep.as_str(), false),
    ] {
        let mut runtime = unframed_at("shell/narrow-file-long", (wide, tall))?;
        let file = Address::new(Kind::File, path)?;
        let row = Row::new(format!("file:{path}")).text("path", path);
        let row = row.text("text", "let é = 1;\n".repeat(40));
        runtime.update(move |win, tx| {
            if let Ok(mut hub) = win.hub.try_borrow_mut() {
                hub.model.tokens = phone(Tokens::default(), size);
            }
            let row = FeedEvent::Upsert(row);
            dispatch(win, Msg::Feed(yd_core::feed::FILES, row));
            open_here(win, tx, file);
        });
        rest(&mut runtime);
        let key = part(&runtime, ".path")?;
        let [x, y, w, h] = rect(&runtime, &key)?;
        let shown = runtime.elements();
        let lines = shown.iter().filter(|e| {
            let [left, top, wide, high] = e.rect;
            !e.exiting && left >= x && left + wide <= x + w + 0.5 && top >= y && top + high <= y + h
        });
        let said: String = lines.filter_map(|e| e.text.as_deref()).collect();
        assert_eq!(said == path, whole, "{wide}, {size}: {said}");
        let [.., room] = rect(&runtime, &part(&runtime, ".code")?)?;
        assert!(room >= text_at(&runtime)?[1], "{size}: {room} of the file");
        assert!(
            x + w <= rect(&runtime, &part(&runtime, ".finds")?)?[0],
            "clear of the signs"
        );
    }
    Ok(())
}

/// A tree with sixty folders over the one that is open, deep in folders nobody has touched.
fn grown(runtime: &mut Runtime<Win>, path: &'static str) {
    runtime.update(move |win, _| {
        let file = |id: &str, kind: &str| {
            let name = id.rsplit('/').next().unwrap_or(id);
            let row = Row::new(id).text("kind", kind).text("name", name);
            Row {
                parent: id.rsplit_once('/').map(|(over, _)| RowId::new(over)),
                ..row
            }
        };
        let folders = path.match_indices('/').filter_map(|(at, _)| path.get(..at));
        let mut rows: Vec<Row> = folders.map(|over| file(over, "folder")).collect();
        rows.push(file(path, "file"));
        // The text of the open file is a row of this table too.
        let read = win.hub.try_borrow().ok().and_then(|hub| {
            let files = hub.model.tables.get(yd_core::feed::FILES)?;
            files.find(&RowId::new(format!("file:{path}"))).cloned()
        });
        rows.extend(read);
        rows.extend((0..60).map(|n| file(&format!("a{n:02}"), "folder")));
        rows.push(file("é.rs", "file"));
        let long = "let café = 1;\n".repeat(90);
        rows.push(Row::new("file:é.rs").text("text", long));
        dispatch(win, Msg::Feed(yd_core::feed::FILES, FeedEvent::Reset(rows)));
        dispatch(
            win,
            Msg::Feed(yd_core::feed::CHANGES, FeedEvent::Reset(Vec::new())),
        );
    });
    rest(runtime);
}

/// Dies with a tree that opens at its top and leaves the file to be hunted for, a back that goes
/// to the page of every panel, or a way there and back that loses the place or the words.
#[test]
fn the_tree_opens_on_the_file_and_back_returns_to_its_place_and_words() -> Check {
    const FILE: &str = "src/middleware/rate_limit.rs";
    // The first scene holds its keyboard up over the tree too.
    let keyboard = crate::shell::view::scenes::KEYBOARD;
    for (scene, tall, text, under) in [
        ("shell/narrow-file-typed", 700.0, ".edit", keyboard),
        ("shell/narrow-file", 420.0, ".L2", 0.0),
    ] {
        let mut runtime = unframed_at(scene, (402.0, tall))?;
        rest(&mut runtime);
        grown(&mut runtime, FILE);
        let text = part(&runtime, text)?;
        let first = rect(&runtime, &text)?[1];
        runtime.wheel(200.0, first + 30.0, -70.0);
        rest(&mut runtime);
        let was = rect(&runtime, &text)?[1];
        assert!(was < first - 20.0, "{scene}: the text scrolled");

        let sign = part(&runtime, ".tree")?;
        tap(&mut runtime, &sign)?;
        let shown = runtime.elements();
        let row = keys(&shown)
            .into_iter()
            .find(|key| key.ends_with(&format!(".row.{FILE}")));
        let row = row.ok_or("the tree does not show the file")?.to_owned();
        let [_, y, _, h] = rect(&runtime, &row)?;
        let floor = tall - under;
        assert!(
            y > rect(&runtime, "narrow.top")?[1] + 44.0 && y + h < floor,
            "{scene}: {y} is in view"
        );

        tap(&mut runtime, "narrow.back")?;
        let now = rect(&runtime, &text)?[1];
        assert!((now - was).abs() < 1.0, "{scene}: from {was} to {now}");
        assert_eq!(part(&runtime, ".save").is_ok(), under > 0.0, "its words");
    }
    Ok(())
}

/// Presses the row of `path` in the file tree.
fn pressed(runtime: &mut Runtime<Win>, path: &str) -> Check {
    let shown = runtime.elements();
    let tree = keys(&shown).into_iter().find_map(|key| {
        let (tree, _) = key.split_once(".row.")?;
        tree.starts_with("files-").then(|| tree.to_owned())
    });
    let row = format!("{}.row.{path}", tree.ok_or("no tree shows")?);
    let to = row.clone();
    runtime.update(move |_, tx| tx.scroll_into_view(to));
    rest(runtime);
    tap(runtime, &row)
}

/// Dies with a file pressed in the tree that leaves the tree in front, or with a way to the tree
/// from a file that is not in it.
#[test]
fn a_file_pressed_in_the_tree_opens_and_the_tree_is_left() -> Check {
    let mut runtime = at("shell/narrow-file", 402.0)?;
    grown(&mut runtime, "src/middleware/rate_limit.rs");
    let sign = part(&runtime, ".tree")?;
    tap(&mut runtime, &sign)?;
    pressed(&mut runtime, "é.rs")?;
    assert_eq!(named(&runtime)?, "é.rs");

    for path in ["/etc/é.rs", "../other/é.rs", "./src/é.rs"] {
        let outside = Address::new(Kind::File, path)?;
        runtime.update(move |win, tx| open_here(win, tx, outside));
        rest(&mut runtime);
        assert_eq!(named(&runtime)?, path);
        assert!(
            part(&runtime, ".tree").is_err(),
            "the tree has no such file: {path}"
        );
    }
    Ok(())
}

/// The whole path the file's row says.
fn named(runtime: &Runtime<Win>) -> Result<String, Box<dyn Error>> {
    let path = part(runtime, ".path")?;
    let shown = runtime.elements();
    let label = by_key(&shown, &path).and_then(|e| e.label.clone());
    Ok(label.ok_or("the row has no path")?)
}

/// Dies with a back that skips the file the tree was opened over, or loses its place; with a file
/// that opens at the place another was read to; and with two files that are each other's back.
#[test]
fn back_goes_a_file_at_a_time_and_never_in_a_circle() -> Check {
    const FIRST: &str = "src/middleware/rate_limit.rs";
    let mut runtime = unframed_at("shell/narrow-file", (402.0, 420.0))?;
    rest(&mut runtime);
    grown(&mut runtime, FIRST);
    let by_tree = |runtime: &mut Runtime<Win>, path: &str| -> Check {
        let sign = part(runtime, ".tree")?;
        tap(runtime, &sign)?;
        pressed(runtime, path)
    };
    let text = part(&runtime, ".L2")?;
    let top = rect(&runtime, &text)?[1];
    runtime.wheel(200.0, top + 30.0, -70.0);
    rest(&mut runtime);
    let was = rect(&runtime, &text)?[1];
    assert!(was < top - 20.0, "the text scrolled");

    let other = Address::new(Kind::File, "é.rs")?;
    for tree in [true, false] {
        if tree {
            by_tree(&mut runtime, "é.rs")?;
        } else {
            // As a definition in another file does, with nothing between the two.
            let other = other.clone();
            runtime.update(move |win, tx| open_here(win, tx, other));
            rest(&mut runtime);
        }
        assert_eq!(named(&runtime)?, "é.rs");
        let now = rect(&runtime, &text)?[1];
        let at = format!("by the tree: {tree}");
        assert!((now - top).abs() < 1.0, "{at}: begins at {now}, not {top}");
        tap(&mut runtime, "narrow.back")?;
        assert_eq!(named(&runtime)?, FIRST);
        let now = rect(&runtime, &text)?[1];
        assert!((now - was).abs() < 1.0, "{at}: from {was} to {now}");
        assert!(!live(&runtime, "narrow.back"), "nothing opened it");
    }

    by_tree(&mut runtime, "é.rs")?;
    by_tree(&mut runtime, FIRST)?;
    assert!(!live(&runtime, "narrow.back"), "it is not its own back");

    tap(&mut runtime, "narrow.bar.all")?;
    tap(&mut runtime, "narrow.all.files")?;
    pressed(&mut runtime, FIRST)?;
    by_tree(&mut runtime, "é.rs")?;
    tap(&mut runtime, "narrow.back")?;
    assert_eq!(named(&runtime)?, FIRST);
    tap(&mut runtime, "narrow.back")?;
    assert!(part(&runtime, ".path").is_err(), "it was opened from Files");
    tap(&mut runtime, "narrow.back")?;
    assert!(live(&runtime, "narrow.all.files"), "and Files from All");
    Ok(())
}

/// Dies with "All files" asking Search for other words, forgetting a switch or keeping one Search
/// was left with, or with no way back to the file and its find.
#[test]
fn all_files_asks_search_for_the_same_words_and_back_returns() -> Check {
    let mut runtime = at("shell/narrow-file", 402.0)?;
    let sign = part(&runtime, ".finds")?;
    tap(&mut runtime, &sign)?;
    strike(
        &mut runtime,
        Key::Text("Bucket".to_owned()),
        Mods::default(),
    );
    rest(&mut runtime);
    let count = part(&runtime, ".find.count")?;
    assert!(
        row_text(&runtime.elements(), &count)?.contains(" of "),
        "it counts while reading"
    );
    let word = part(&runtime, ".find.Word")?;
    tap(&mut runtime, &word)?;
    let all = part(&runtime, ".find.everywhere")?;
    tap(&mut runtime, &all)?;
    // Search is left looking another way in other files, and asked again.
    let shown = runtime.elements();
    let regex = keys(&shown).into_iter().find(|k| k.ends_with(".switch..*"));
    let regex = regex.ok_or("no Search")?.to_owned();
    let search = regex.trim_end_matches(".switch..*");
    tap(&mut runtime, &regex)?;
    tap(&mut runtime, &format!("{search}.more"))?;
    for (name, words) in [("in", "é/*.md"), ("skip", "*.rs")] {
        tap(&mut runtime, &format!("{search}.{name}"))?;
        strike(&mut runtime, Key::Text(words.to_owned()), Mods::default());
    }
    tap(&mut runtime, "narrow.back")?;
    tap(&mut runtime, &all)?;
    {
        let hub = runtime.state.hub.try_borrow()?;
        let thread = yd_ui::shown::thread(&hub, root::MAIN)
            .ok_or("no chat")?
            .id
            .clone();
        let asked = hub
            .model
            .wire
            .searches
            .get(&thread)
            .ok_or("no search")?
            .query();
        let wanted = Query {
            query: "Bucket".to_owned(),
            word: true,
            ..Query::default()
        };
        assert_eq!(*asked, wanted);
    }
    tap(&mut runtime, "narrow.back")?;
    assert!(
        live(&runtime, &part(&runtime, ".find")?),
        "the file as it was, its find open"
    );
    Ok(())
}

/// Where the text's first line is drawn, scrolled or not, and how tall a line is.
fn text_at(runtime: &Runtime<Win>) -> Result<[f32; 2], Box<dyn Error>> {
    if let Ok(edit) = part(runtime, ".edit") {
        let line = code_line(&runtime.state.hub.try_borrow()?.model.tokens);
        return Ok([rect(runtime, &edit)?[1], line.line_px()]);
    }
    let shown = runtime.elements();
    let mut lines = shown.iter().filter(|e| !e.exiting).filter_map(|e| {
        let n = e.key.as_deref()?.rsplit_once(".L")?.1.parse::<u8>().ok()?;
        Some(e.rect[1] - f32::from(n.saturating_sub(1)) * e.rect[3]).zip(Some(e.rect[3]))
    });
    let (top, tall) = lines.next_back().ok_or("no line is drawn")?;
    Ok([top, tall])
}

fn touch(runtime: &mut Runtime<Win>, x: f32, y: f32) {
    let at = runtime.clock();
    runtime.touch(1, TouchPhase::Started, x, y, at);
    runtime.frame(1.0 / 60.0);
    runtime.touch(1, TouchPhase::Ended, x, y, at + 0.02);
    runtime.frame(1.0 / 60.0);
}

/// The line the caret is on in the file typed into, and its words.
fn caret(runtime: &Runtime<Win>) -> Result<(usize, String), Box<dyn Error>> {
    let edits = &runtime.state.edits;
    let edit = edits.iter().find(|(field, _)| field.1 == "code");
    let edit = edit.ok_or("nothing is typed into")?.1;
    let before = edit.text.get(..edit.range().0).unwrap_or_default();
    let line = before.matches('\n').count();
    Ok((line, edit.text.lines().nth(line).unwrap_or_default().into()))
}

/// Incident: with a tap at once after Close the words went to another line than the one tapped:
/// the text slid as the find bar left, and went along with the keyboard on its way down.
#[test]
fn a_tap_at_once_after_find_opens_or_closes_types_in_the_line_under_it() -> Check {
    // The file fits the first window and is scrolled in the second.
    for (tall, keyboard) in [(640.0, 336.0), (340.0, 100.0)] {
        for (closes, next, wait) in [
            (true, 0, 0_u8),
            (true, 0, 4),
            (true, 3, 0),
            (true, 3, 6),
            (false, 0, 0),
            (false, 0, 5),
        ] {
            let mut runtime = unframed_at("shell/narrow-file", (402.0, tall))?;
            rest(&mut runtime);
            runtime.update(|win, _| {
                if let Ok(mut hub) = win.hub.try_borrow_mut() {
                    narrow::edit(&mut hub, root::MAIN, |one| one.insets = None);
                }
            });
            rest(&mut runtime);
            let sign = part(&runtime, ".finds")?;
            let (x, y) = centre(&runtime, &sign)?;
            touch(&mut runtime, x, y);
            if closes {
                runtime.set_keyboard_inset(keyboard);
                rest(&mut runtime);
                // One match is still on its way into view as the bar closes.
                let query = if next == 0 { "m" } else { "}" };
                runtime.key(KeyEvent {
                    key: Key::Text(query.to_owned()),
                    mods: Mods::default(),
                });
                for _ in 0..next {
                    let sign = part(&runtime, ".find.next")?;
                    let (x, y) = centre(&runtime, &sign)?;
                    touch(&mut runtime, x, y);
                }
                runtime.frame(1.0 / 60.0);
                let sign = part(&runtime, ".find.close")?;
                let (x, y) = centre(&runtime, &sign)?;
                touch(&mut runtime, x, y);
            }
            let mut tops = Vec::new();
            for step in 0..=wait {
                let up = f32::from(step).min(15.0) / 15.0;
                let up = if closes { 1.0 - up } else { up };
                runtime.set_keyboard_inset(keyboard * up);
                runtime.frame(1.0 / 60.0);
                tops.push(text_at(&runtime)?[0]);
            }
            let at = format!("{tall} closes {closes} next {next} after {wait}");
            let still = tops.windows(2).all(|two| two[0] == two[1]);
            assert!(still || !closes, "{at}: the text moves, {tops:?}");
            let [top, line] = text_at(&runtime)?;
            let view = rect(&runtime, &part(&runtime, ".code")?)?;
            let y = view[1] + 2.5 * line;
            touch(&mut runtime, 150.0, y);
            let edits = &runtime.state.edits;
            let edit = edits.iter().find(|(field, _)| field.1 == "code");
            let edit = edit
                .ok_or_else(|| format!("{at}: nothing is typed into"))?
                .1;
            let before = edit.text.get(..edit.range().0).unwrap_or_default();
            let caret = before.matches('\n').count();
            let under = ((y - top) / line).floor();
            assert_eq!(caret as f32, under, "{at}: the line tapped");
            if closes {
                runtime.set_keyboard_inset(0.0);
                rest(&mut runtime);
                let now = text_at(&runtime)?[0];
                assert!((now - top).abs() < 1.0, "{at}: from {top} to {now}");
            }
        }
    }
    Ok(())
}

/// Incident: with no key pressed yet, the keyboard a first tap brings rises over the line that
/// was tapped, and the text goes up under a finger that taps again.
#[test]
fn taps_as_the_keyboard_rises_type_in_the_line_under_each() -> Check {
    let letter = |runtime: &mut Runtime<Win>| {
        runtime.key(KeyEvent {
            key: Key::Text("é".to_owned()),
            mods: Mods::default(),
        });
    };
    for (lines, again) in [(37_u8, 1_u8), (37, 6), (37, 11), (90, 6)] {
        let at = format!("{lines} lines, again after {again}");
        let mut runtime = holding("let a = 1;\n".repeat(lines.into()))?;
        let [top, line] = text_at(&runtime)?;
        let low = 34.5_f32.mul_add(line, top);
        touch(&mut runtime, 150.0, low);
        letter(&mut runtime);
        let mut up = 0_u8;
        let mut rise = |runtime: &mut Runtime<Win>, to: u8| {
            while up < to {
                up += 1;
                runtime.set_keyboard_inset(336.0 * f32::from(up) / 15.0);
                runtime.frame(1.0 / 60.0);
            }
        };
        rise(&mut runtime, again);
        let (first, said) = caret(&runtime)?;
        assert_eq!(first, 34, "{at}: the line tapped");
        assert!(said.contains('é'), "{at}: {said}");
        let [top, line] = text_at(&runtime)?;
        let [_, over, _, high] = rect(&runtime, &part(&runtime, ".code")?)?;
        // On the lowest line drawn whole.
        let y = 1.5_f32
            .mul_add(-line, over + high)
            .min(35.5_f32.mul_add(line, top));
        touch(&mut runtime, 150.0, y);
        letter(&mut runtime);
        rise(&mut runtime, 15);
        rest(&mut runtime);
        let (second, said) = caret(&runtime)?;
        assert_eq!(
            second as f32,
            ((y - top) / line).floor(),
            "{at}: tapped again"
        );
        assert!(said.contains('é'), "{at}: {said}");
        let [top, line] = text_at(&runtime)?;
        let [_, over, _, high] = rect(&runtime, &part(&runtime, ".code")?)?;
        let caret = (second as f32).mul_add(line, top);
        assert!(
            caret >= over && caret + line <= over + high,
            "{at}: the caret is at {caret}, seen from {over} to {}",
            over + high
        );
    }
    Ok(())
}

/// Dies with the row of code keys over a text that nobody types into: the tree took the
/// keyboard away, and Back brought the file and not the keyboard.
#[test]
fn back_from_the_tree_brings_no_keys_without_the_keyboard() -> Check {
    let mut runtime = holding("let a = 1;\n".repeat(37))?;
    grown(&mut runtime, "src/middleware/rate_limit.rs");
    let [top, line] = text_at(&runtime)?;
    touch(&mut runtime, 150.0, 4.5_f32.mul_add(line, top));
    runtime.set_keyboard_inset(336.0);
    rest(&mut runtime);
    assert!(part(&runtime, ".keys").is_ok(), "typing");
    let sign = part(&runtime, ".tree")?;
    tap(&mut runtime, &sign)?;
    runtime.set_keyboard_inset(0.0);
    rest(&mut runtime);
    tap(&mut runtime, "narrow.back")?;
    rest(&mut runtime);
    assert!(part(&runtime, ".edit").is_ok(), "the file is back");
    assert!(part(&runtime, ".keys").is_err(), "nothing takes their keys");
    Ok(())
}

/// Dies with a Back that offers, in the chat just picked, the file another chat was left at.
#[test]
fn a_chat_picked_leaves_the_other_chats_way_back_behind() -> Check {
    let mut runtime = at("shell/narrow-file", 402.0)?;
    let other = Address::new(Kind::File, "é.rs")?;
    runtime.update(move |win, tx| open_here(win, tx, other));
    rest(&mut runtime);
    assert!(live(&runtime, "narrow.back"));
    runtime.update(|win, _| {
        let id = ThreadId::new("another");
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            let mut threads = hub.model.wire.threads.values().cloned();
            if let Some(mut other) = threads.next() {
                other.id = id.clone();
                hub.model.wire.threads.insert(id.clone(), other);
            }
        }
        yd_ui::shown::show(win, id);
    });
    rest(&mut runtime);
    let hub = runtime.state.hub.try_borrow()?;
    let one = narrow::of(&hub, root::MAIN).ok_or("no phone")?;
    assert!(one.trail.is_empty(), "{:?}", one.trail);
    Ok(())
}

/// The kind of the panel that fills the phone.
fn front(runtime: &Runtime<Win>) -> Result<Option<PaneKind>, Box<dyn Error>> {
    let hub = runtime.state.hub.try_borrow()?;
    let grid = &hub.model.grid;
    Ok(grid.fills(root::MAIN).and_then(|pane| grid.kind(pane)))
}

/// Runs `command` as its row in the command list does.
fn ran(runtime: &mut Runtime<Win>, command: CommandId, on: Target) {
    let run = Run::new(command).on(on);
    runtime.update(move |win, tx| _ = command_box::run(win, tx, run));
    rest(runtime);
}

/// The tests of the session shown, one failed, answered by a stand-in for the host: the page of
/// them is open once this returns, over what the phone showed.
fn tests_page(runtime: &mut Runtime<Win>) -> Result<Rc<RefCell<Asked>>, Box<dyn Error>> {
    let hub = runtime.state.hub.clone();
    let asked = Rc::new(RefCell::new(Asked::default()));
    {
        let mut hub = hub.try_borrow_mut()?;
        let thread = yd_ui::shown::thread(&hub, root::MAIN).ok_or("no chat")?;
        let test = Test {
            name: "tests::é".to_owned(),
            line: 1,
            state: TestState::Failed,
            run: 1,
            ..Test::default()
        };
        let file = TestFile {
            path: "src/é.rs".to_owned(),
            tests: vec![test],
            ..TestFile::default()
        };
        let list = AcpTestsChanged {
            files: vec![file],
            ..AcpTestsChanged::default()
        };
        let host = Bench::on(thread.id.clone(), list);
        asked.borrow_mut().host = Some(host);
        // The file open already asked for its tests, with nothing there to answer.
        hub.model.wire.benches = Default::default();
        let sink = Rc::clone(&asked);
        hub.set_sink(move |effect| sink.borrow_mut().owed.push(effect));
    }
    ran(
        runtime,
        picker::show(PaneKind::Tests).ok_or("no command")?,
        Target::App,
    );
    answered(runtime, &asked)?;
    Ok(asked)
}

/// What the app asked, and the host's side of it.
#[derive(Default)]
struct Asked {
    host: Option<Bench>,
    owed: Vec<Effect>,
}

/// Answers what the page of tests asked, until it asks no more.
fn answered(runtime: &mut Runtime<Win>, asked: &Rc<RefCell<Asked>>) -> Check {
    for _ in 0..4 {
        let owed = std::mem::take(&mut asked.borrow_mut().owed);
        let host = asked.borrow_mut().host.take();
        let mut host = host.ok_or("no host")?;
        let hub = runtime.state.hub.clone();
        host.answer(&mut hub.try_borrow_mut()?.model, owed);
        asked.borrow_mut().host = Some(host);
        // A frame of the host's wakes the window, as the app's poll does.
        runtime.update(|_, _| {});
        rest(runtime);
    }
    Ok(())
}

/// Dies with a page opened from another that has no way back to it, or one to a third: from a
/// file, from the page of tests, from a chat and from the page of every panel.
#[test]
fn a_page_opened_from_another_has_that_one_as_its_back() -> Check {
    const FILE: &str = "src/middleware/rate_limit.rs";
    let debugger = picker::show(PaneKind::Debugger).ok_or("no command")?;
    let mut runtime = at("shell/narrow-file", 402.0)?;
    let back = |runtime: &mut Runtime<Win>, to: PaneKind, at: &str| -> Check {
        tap(runtime, "narrow.back").map_err(|error| format!("{at}: {error}"))?;
        assert_eq!(front(runtime)?, Some(to), "{at}");
        Ok(())
    };
    // From a file: by the command that shows the page, and by the ones that begin in it.
    for command in [debugger, debug::LAUNCH, debug::ATTACH] {
        ran(&mut runtime, command, Target::App);
        assert_eq!(front(&runtime)?, Some(PaneKind::Debugger), "{command:?}");
        back(&mut runtime, PaneKind::Code, command.0)?;
        assert_eq!(named(&runtime)?, FILE);
    }

    // Asked for twice, it is no way back to itself.
    ran(&mut runtime, debugger, Target::App);
    ran(&mut runtime, debugger, Target::App);
    back(&mut runtime, PaneKind::Code, "twice")?;

    // From the page of tests, once the debugger has the test: a step at a time to the file.
    let asked = tests_page(&mut runtime)?;
    assert_eq!(front(&runtime)?, Some(PaneKind::Tests));
    let end = |runtime: &Runtime<Win>, end: &str| -> Result<String, Box<dyn Error>> {
        let shown = runtime.elements();
        let found = keys(&shown).into_iter().find(|key| key.ends_with(end));
        Ok(found.ok_or_else(|| format!("no {end}"))?.to_owned())
    };
    let row = end(&runtime, "tests::é")?;
    tap(&mut runtime, &row)?;
    let press = end(&runtime, ".debug")?;
    tap(&mut runtime, &press)?;
    answered(&mut runtime, &asked)?;
    assert_eq!(front(&runtime)?, Some(PaneKind::Debugger));
    back(&mut runtime, PaneKind::Tests, "Debug test")?;
    // The two shown in turn are a step each, and then the file: never a circle.
    let tests = picker::show(PaneKind::Tests).ok_or("no command")?;
    ran(&mut runtime, debugger, Target::App);
    ran(&mut runtime, tests, Target::App);
    back(&mut runtime, PaneKind::Debugger, "in turn")?;
    back(&mut runtime, PaneKind::Tests, "in turn")?;
    back(&mut runtime, PaneKind::Code, "Tests")?;
    assert_eq!(named(&runtime)?, FILE);

    tap(&mut runtime, "narrow.bar.chat")?;
    ran(&mut runtime, debugger, Target::App);
    back(&mut runtime, PaneKind::Chat, "from a chat")?;

    tap(&mut runtime, "narrow.bar.all")?;
    ran(&mut runtime, debugger, Target::App);
    assert_eq!(front(&runtime)?, Some(PaneKind::Debugger));
    tap(&mut runtime, "narrow.back")?;
    assert!(live(&runtime, "narrow.all.debugger"), "from every panel");

    // The bar's own are no page of another's, whatever was opened before.
    tap(&mut runtime, "narrow.bar.changes")?;
    assert!(!live(&runtime, "narrow.back"));
    Ok(())
}
