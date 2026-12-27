//! Up, Down and Ctrl-R in a chat's composer walk and search the thread's own prompts, as the
//! terminal's composer does.

use super::*;

const BOX: &str = "chat-8.composer.input";
/// The mockup thread's two prompts, oldest first.
const FIRST: &str = "Rate-limit the upload endpoint";
const SECOND: &str = "Uploads can be hammered.";

fn ctrl() -> Mods {
    Mods {
        ctrl: true,
        cmd: !cfg!(target_os = "macos"),
        ..Mods::default()
    }
}

fn shown(runtime: &Runtime<Win>, key: &str) -> Option<String> {
    by_key(&runtime.elements(), key).and_then(|e| e.text.clone())
}

#[test]
fn up_in_an_empty_box_walks_back_through_the_prompts_and_down_comes_forward() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    tap(&mut runtime, BOX)?;
    assert_eq!(
        shown(&runtime, BOX).as_deref(),
        Some(""),
        "the box starts empty"
    );
    strike(&mut runtime, Key::Up, Mods::default());
    let newest = shown(&runtime, BOX).unwrap_or_default();
    assert!(
        newest.starts_with(SECOND),
        "Up shows the newest: {newest:?}"
    );
    strike(&mut runtime, Key::Up, Mods::default());
    assert_eq!(
        shown(&runtime, BOX).as_deref(),
        Some(FIRST),
        "again, the one before"
    );
    strike(&mut runtime, Key::Up, Mods::default());
    assert_eq!(
        shown(&runtime, BOX).as_deref(),
        Some(FIRST),
        "the oldest stays"
    );
    strike(&mut runtime, Key::Down, Mods::default());
    let back = shown(&runtime, BOX).unwrap_or_default();
    assert!(back.starts_with(SECOND), "Down comes forward: {back:?}");
    strike(&mut runtime, Key::Down, Mods::default());
    assert_eq!(
        shown(&runtime, BOX).as_deref(),
        Some(""),
        "past the newest, empty"
    );
    Ok(())
}

#[test]
fn ctrl_r_searches_the_prompts_esc_puts_the_draft_back_and_return_sends_nothing() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    let lines = sent(&runtime)?;
    tap(&mut runtime, BOX)?;
    strike(&mut runtime, Key::Text("draft".into()), Mods::default());
    strike(&mut runtime, Key::Text("r".into()), ctrl());
    let line = "chat-8.composer.search";
    assert_eq!(shown(&runtime, line).as_deref(), Some("reverse-i-search"));
    strike(&mut runtime, Key::Text("endpoint".into()), Mods::default());
    assert_eq!(
        shown(&runtime, BOX).as_deref(),
        Some(FIRST),
        "the match shows in the box"
    );
    assert_eq!(
        shown(&runtime, line).as_deref(),
        Some("reverse-i-search: endpoint")
    );
    strike(&mut runtime, Key::Escape, Mods::default());
    assert_eq!(
        shown(&runtime, BOX).as_deref(),
        Some("draft"),
        "Esc puts it back"
    );
    assert!(!live(&runtime, line), "and closes the search");
    strike(&mut runtime, Key::Text("r".into()), ctrl());
    strike(&mut runtime, Key::Text("zzz".into()), Mods::default());
    let failing = shown(&runtime, line);
    assert_eq!(failing.as_deref(), Some("failing reverse-i-search: zzz"));
    strike(&mut runtime, Key::Enter, Mods::default());
    strike(&mut runtime, Key::Backspace, Mods::default());
    strike(&mut runtime, Key::Backspace, Mods::default());
    strike(&mut runtime, Key::Backspace, Mods::default());
    strike(&mut runtime, Key::Text("upl".into()), Mods::default());
    let hit = shown(&runtime, BOX).unwrap_or_default();
    assert!(hit.starts_with(SECOND), "the newest match first: {hit:?}");
    strike(&mut runtime, Key::Text("r".into()), ctrl());
    assert_eq!(
        shown(&runtime, BOX).as_deref(),
        Some(FIRST),
        "Ctrl-R again, an older one"
    );
    strike(&mut runtime, Key::Enter, Mods::default());
    assert!(!live(&runtime, line), "Return takes the match");
    assert_eq!(shown(&runtime, BOX).as_deref(), Some(FIRST));
    let prompts = lines
        .borrow()
        .iter()
        .filter(|l| l.contains("session/prompt"))
        .count();
    assert_eq!(prompts, 0, "searching sends nothing");
    Ok(())
}
