//! A file on a phone as a person holds it: whose chat it is, where the file is, and the way to
//! what the row over it has no room for.

use yd_core::reduce::threads::Run as State;
use yd_panes::code_view::edit::scenes::LONG;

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
