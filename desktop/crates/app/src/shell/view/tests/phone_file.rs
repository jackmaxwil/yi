//! A file on a phone as a person holds it: whose chat it is, where the file is, and the way to
//! what the row over it has no room for.

use yd_core::feed::FeedEvent;
use yd_core::ids::RowId;
use yd_core::msg::Msg;
use yd_core::reduce::threads::Run as State;
use yd_core::row::Row;
use yd_panes::code_view::edit::scenes::LONG;
use yd_ui::win::dispatch;

use super::*;

const TALL: f32 = 874.0;

/// What a scene shows in a window `wide` across.
fn at(name: &str, wide: f32) -> Result<Runtime<Win>, Box<dyn Error>> {
    let mut runtime = unframed_at(name, (wide, TALL))?;
    rest(&mut runtime);
    Ok(runtime)
}

fn rect(runtime: &Runtime<Win>, key: &str) -> Result<[f32; 4], Box<dyn Error>> {
    let shown = runtime.elements();
    Ok(by_key(&shown, key).ok_or_else(|| format!("no {key}"))?.rect)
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

/// Dies with a file's folders cut from its path while there is a line to put them on.
#[test]
fn a_path_of_sixty_letters_is_whole_on_the_screen() -> Check {
    assert!(LONG.chars().count() >= 60, "{LONG}");
    let runtime = at("shell/narrow-file-long", 402.0)?;
    let key = part(&runtime, ".path")?;
    let [x, y, w, h] = rect(&runtime, &key)?;
    let shown = runtime.elements();
    let lines = shown.iter().filter(|e| {
        let [left, top, wide, high] = e.rect;
        !e.exiting && left >= x && left + wide <= x + w + 0.5 && top >= y && top + high <= y + h
    });
    let said: String = lines.filter_map(|e| e.text.as_deref()).collect();
    assert_eq!(said, LONG);
    assert!(
        x + w <= rect(&runtime, &part(&runtime, ".finds")?)?[0],
        "clear of the signs"
    );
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

/// Dies with a file pressed in the tree that leaves the tree in front, or whose back then goes to
/// the file it took the place of.
#[test]
fn a_file_pressed_in_the_tree_opens_and_the_tree_is_left() -> Check {
    let mut runtime = at("shell/narrow-file", 402.0)?;
    grown(&mut runtime, "src/middleware/rate_limit.rs");
    let sign = part(&runtime, ".tree")?;
    tap(&mut runtime, &sign)?;
    let shown = runtime.elements();
    let row = keys(&shown)
        .into_iter()
        .find(|key| key.ends_with(".row.é.rs"));
    let row = row.ok_or("no other file in view")?.to_owned();
    let name = row.split(".row.").nth(1).unwrap_or_default().to_owned();
    tap(&mut runtime, &row)?;
    let path = part(&runtime, ".path")?;
    let shown = runtime.elements();
    let label = by_key(&shown, &path).and_then(|e| e.label.clone());
    assert_eq!(label.as_deref(), Some(name.as_str()));
    assert!(!live(&runtime, "narrow.back"), "a tab's screen has no back");
    Ok(())
}

/// Dies with "All files" asking Search for other words, forgetting a switch, or with no way back
/// to the file and its find.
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
        assert_eq!(
            (asked.query.as_str(), asked.case, asked.word),
            ("Bucket", false, true)
        );
    }
    tap(&mut runtime, "narrow.back")?;
    assert!(
        live(&runtime, &part(&runtime, ".find")?),
        "the file as it was, its find open"
    );
    Ok(())
}
