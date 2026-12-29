//! What a person settling clashes would notice if it broke.

use rune::Key;
use yd_core::grid::windows::{Pane, Scope};
use yd_core::ids::PaneId;
use yd_core::reduce::drafts::clashes::Whole;

use super::super::super::settle;
use super::*;
use crate::chat::composer;

/// The scene's file with a clash on line 3, one on line 20, and line 6 changed by Yi alone.
fn clashing(size: (f32, f32), touch: bool) -> Result<Desk, Box<dyn Error>> {
    let mut desk = Desk::sized(size, |hub, _| {
        if touch {
            hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
        }
    })?;
    let disk = desk.host.disk.clone();
    if touch {
        desk.finger_line(1)?;
    } else {
        desk.press_line(1)?;
    }
    let mine = disk.replacen("u32 = 20;", "u32 = 30; // 日本", 1);
    let mine = mine.replacen("refill_at - now", "refill_at.since(now)", 1);
    press(&mut desk.rt, Key::Command('a'), true);
    press(&mut desk.rt, Key::Text(mine), false);
    desk.pass(600)?;
    let theirs = disk.replacen("u32 = 20;", "u32 = 25;", 1);
    let theirs = theirs.replacen("refill_at - now", "refill_at.until(now)", 1);
    desk.yi_writes(&theirs.replacen("Twenty uploads", "Uploads", 1))?;
    desk.pass(500)?;
    Ok(desk)
}

fn key(desk: &mut Desk, typed: &str) -> Check {
    press(&mut desk.rt, Key::Text(typed.to_owned()), false);
    desk.pass(100)
}

/// Dies with a clash settled by the wrong side, a save let through with one open, keys that do
/// not reach the clashes, or Yi's own change lost.
#[test]
fn each_clash_is_settled_beside_the_result_and_then_saved() -> Check {
    let mut desk = clashing((700.0, 800.0), false)?;
    let theirs = desk.host.disk.clone();
    desk.tap("code-0.compare")?;
    assert!(desk.says("Yi’s change to line 6 did not clash, so it is already in."));
    assert!(desk.says("0 of 2 settled") && desk.says("Yi’s") && desk.says("just now"));
    assert!(desk.says("was") && desk.says("const LIMIT: u32 = 20;"));
    assert!(desk.says("pick a side above") && desk.says("not settled yet"));
    let off = |desk: &Desk| -> Result<_, Box<dyn Error>> {
        let win = &desk.rt.state;
        Ok(why(&*win.hub.try_borrow()?, win.window, SAVE))
    };
    assert_eq!(off(&desk)?, Some("Settle every clash first"));
    let shown = desk.off("code-0.save");
    assert_eq!(shown.as_deref(), Some("Save: Settle every clash first"));
    desk.rt.update(|win, tx| {
        _ = carry(win, tx, SAVE, &Target::App);
    });
    desk.pass(200)?;
    assert_eq!(desk.host.disk, theirs, "saved with two open");
    key(&mut desk, "1")?;
    assert!(desk.says("1 of 2 settled") && desk.says("yours kept"));
    desk.tap("code-0.settle.theirs-1.use")?;
    assert!(desk.says("all settled") && desk.says("Nothing left to settle"));
    assert_eq!(off(&desk)?, None);
    // Going back over one that is settled takes the other side of it.
    desk.tap("code-0.settle.theirs-0.use")?;
    desk.tap("code-0.settle.yours-0.use")?;
    desk.tap("code-0.save")?;
    desk.pass(200)?;
    let kept = theirs.replacen("u32 = 25;", "u32 = 30; // 日本", 1);
    assert_eq!(desk.host.disk, kept);
    assert_eq!(desk.text(), kept, "the text is back, as it was saved");
    assert!(desk.rect("code-0.settle").is_none());
    // Both answers took the words typed before them, so no undo takes an answer back.
    desk.rt.update(|win, tx| undo(win, SCENE_PANE, false, tx));
    desk.pass(500)?;
    assert_eq!((desk.text(), &*desk.host.text), (&*kept, &*kept));
    Ok(())
}

/// Dies with a person's own words for a clash lost, the way back missing, or a clash still
/// counted as open once they wrote it.
#[test]
fn a_persons_own_words_are_typed_into_the_result() -> Check {
    let mut desk = clashing((700.0, 800.0), false)?;
    desk.tap("code-0.compare")?;
    key(&mut desk, "e")?;
    desk.pass(300)?;
    assert!(desk.says("This is the result."));
    let before = desk.text().to_owned();
    desk.typed("/* own */ ");
    desk.pass(600)?;
    let mut steps = 0;
    while desk.text() != before && steps < 20 {
        desk.rt.update(|win, tx| undo(win, SCENE_PANE, false, tx));
        steps += 1;
    }
    desk.pass(600)?;
    assert_eq!(desk.host.text, before, "words typed into an answer");
    for _ in 0..steps {
        desk.rt.update(|win, tx| undo(win, SCENE_PANE, true, tx));
    }
    desk.pass(600)?;
    press(&mut desk.rt, Key::Escape, false);
    desk.pass(300)?;
    assert!(desk.says("1 of 2 settled") && desk.says("your own words"));
    assert!(
        desk.host.text.contains("/* own */ const LIMIT"),
        "{}",
        desk.host.text
    );
    // A press in the result types there too.
    let [x, y, _, h] = desk.rect("code-0.settle.line-0").ok_or("no result")?;
    desk.press_at(x + 60.0, y + h / 2.0)?;
    desk.pass(300)?;
    assert!(desk.says("This is the result."));
    desk.tap("code-0.settle-back")?;
    desk.pass(300)?;
    assert!(desk.says("1 of 2 settled"));
    Ok(())
}

/// Dies with the clashes gone when a person only wanted to see the text, every answer dropped
/// by one press, or Escape that leaves the file.
#[test]
fn the_clashes_are_put_away_and_begun_again() -> Check {
    let mut desk = clashing((700.0, 800.0), false)?;
    desk.tap("code-0.compare")?;
    key(&mut desk, "2")?;
    press(&mut desk.rt, Key::Escape, false);
    desk.pass(100)?;
    assert!(desk.rect("code-0.settle").is_none() && desk.rect("code-0.save").is_some());
    desk.rt.update(|win, tx| settle::open(win, SCENE_PANE, tx));
    desk.pass(100)?;
    assert!(desk.says("1 of 2 settled"), "the answer is still there");
    desk.tap("code-0.settle.again")?;
    assert!(desk.says("1 of 2 settled") && desk.says("Every answer for this file is dropped."));
    desk.tap("code-0.settle.again-yes")?;
    assert!(desk.says("0 of 2 settled"));
    Ok(())
}

/// Dies with an answer lost to a look at the file's timeline, or a version put over a clash that
/// is still open.
#[test]
fn the_timeline_shows_over_the_clashes_and_changes_none() -> Check {
    let mut desk = clashing((900.0, 800.0), false)?;
    desk.tap("code-0.compare")?;
    key(&mut desk, "1")?;
    let held = desk.host.text.clone();
    desk.history()?;
    assert!(desk.rect("code-0.past.rows").is_some() && desk.rect("code-0.settle").is_none());
    assert!(desk.rect("code-0.settle-close").is_none());
    let first = past::row(&desk, "Limit the rate")?;
    desk.tap(&first)?;
    desk.tap("code-0.past.restore")?;
    assert!(desk.says("Settle that first, then go back to a version."));
    desk.history()?;
    desk.pass(600)?;
    assert!(desk.says("1 of 2 settled") && desk.says("yours kept"));
    assert_eq!(desk.host.text, held);
    // The clashes asked for from elsewhere, as Changes does, come out from under it.
    desk.history()?;
    desk.rt.update(|win, tx| settle::open(win, SCENE_PANE, tx));
    desk.pass(100)?;
    assert!(desk.rect("code-0.past").is_none() && desk.rect("code-0.settle").is_some());
    Ok(())
}

fn words(desk: &Desk) -> Vec<String> {
    let all = desk.rt.elements();
    let live = all.into_iter().filter(|e| !e.exiting);
    live.filter_map(|e| e.text).collect()
}

/// Dies with a phone that shows every clash at once, a result shown before all are settled, or
/// no way back over them.
#[test]
fn a_phone_settles_one_clash_at_a_time() -> Check {
    let small = phone(yd_core::tokens::Tokens::default(), 1.0);
    let k = zoom(&small);
    let mut desk = clashing((375.0 / k, 700.0 / k), true)?;
    desk.tap("code-0.compare")?;
    assert!(desk.says("1 of 2") && desk.says("Line 3") && !desk.says("Line 20"));
    assert!(desk.rect("code-0.settle.line-0").is_none());
    for key in [
        "yours-0.use",
        "theirs-0.use",
        "both",
        "own",
        "neither",
        "ask-yi",
        "next",
    ] {
        let [x, _, w, h] = desk.rect(&format!("code-0.settle.{key}")).ok_or(key)?;
        assert!(x >= 0.0 && x + w <= 375.0 / k, "{key} ends at {}", x + w);
        let (w, h) = (w * k, h * k);
        assert!(w >= 43.9 && h >= 43.9, "{key} is {w} by {h} on the glass");
    }
    desk.tap("code-0.settle.next")?;
    assert!(desk.says("Line 20") && !desk.says("Line 3"));
    desk.tap("code-0.settle.before")?;
    desk.tap("code-0.settle.yours-0.use")?;
    assert!(desk.says("Line 20"), "the one still open");
    // The next clash moves in, and a press on it lands where it was drawn.
    desk.pass(500)?;
    desk.tap("code-0.settle.both")?;
    assert!(
        desk.says("Check the result, then save."),
        "{:?}",
        words(&desk)
    );
    assert!(desk.rect("code-0.settle.line-0").is_some());
    desk.pass(500)?;
    desk.tap("code-0.settle.over")?;
    desk.pass(500)?;
    assert!(desk.says("Line 3") && !desk.says("Nothing left to settle"));
    desk.tap("code-0.settle.see")?;
    desk.pass(500)?;
    desk.tap("code-0.save")?;
    desk.pass(200)?;
    let saved = &desk.host.disk;
    assert!(
        saved.contains("since(now)") && saved.contains("until(now)"),
        "{saved}"
    );
    Ok(())
}

/// Dies with words another app typed into an answer taken away by a press on the Mac or the phone
/// before they were on screen, or with the press said to be taken.
#[test]
fn a_press_over_words_not_yet_seen_shows_them_and_takes_none() -> Check {
    let k = zoom(&phone(yd_core::tokens::Tokens::default(), 1.0));
    for (size, touch) in [((700.0, 800.0), false), ((375.0 / k, 700.0 / k), true)] {
        let mut desk = clashing(size, touch)?;
        desk.tap("code-0.compare")?;
        desk.tap("code-0.settle.yours-0.use")?;
        desk.pass(500)?;
        if touch {
            desk.tap("code-0.settle.before")?;
            desk.pass(500)?;
        }
        let typed = desk.host.text.replace("// 日本", "// PRECIOUS");
        desk.host.types(&typed);
        desk.tap("code-0.settle.theirs-0.use")?;
        desk.pass(500)?;
        assert_eq!(desk.host.text, typed, "touch: {touch}");
        let shown = words(&desk).concat();
        assert!(shown.contains("changed since"), "{shown}");
        assert!(shown.contains("PRECIOUS"), "{shown}");
        desk.tap("code-0.settle.theirs-0.use")?;
        assert!(!desk.host.text.contains("PRECIOUS"), "once it is seen");
    }
    Ok(())
}

/// Dies with an older server's file that can no longer be saved, or a screen that never fills.
#[test]
fn an_older_server_still_gives_the_two_answers() -> Check {
    let mut desk = clashing((700.0, 460.0), false)?;
    desk.host.older = true;
    desk.tap("code-0.compare")?;
    assert!(desk.rect("code-0.settle").is_none());
    assert!(desk.says("is older than this app and cannot settle changes one at a time"));
    desk.tap("code-0.keep")?;
    desk.tap("code-0.save")?;
    desk.pass(500)?;
    assert!(desk.host.disk.contains("// 日本"));
    Ok(())
}

/// Dies with the three texts sent to Yi by a press, or not all in the chat for the person to send.
#[test]
fn asking_yi_leaves_the_question_in_the_composer() -> Check {
    let mut desk = clashing((700.0, 800.0), false)?;
    desk.tap("code-0.compare")?;
    let chat = PaneId(77);
    let closed = PaneId(78);
    let words = |desk: &Desk, pane: PaneId, text: &str| {
        let mut hub = desk.rt.state.hub.try_borrow_mut()?;
        let kept = hub.panes.get_mut::<composer::Draft>(Some(pane));
        *kept.ok_or("no box")? = composer::Draft(TextEdit::new(text));
        Ok::<_, Box<dyn Error>>(())
    };
    desk.rt
        .state
        .hub
        .try_borrow_mut()?
        .model
        .grid
        .panes
        .push(Pane {
            id: chat,
            kind: PaneKind::Chat,
            seated: false,
            scope: Scope::Window,
            thing: None,
            at: None,
            unseen: false,
        });
    words(&desk, closed, "in a pane closed since")?;
    words(&desk, chat, "half a 日本 thought")?;
    desk.tap("code-0.ask-yi")?;
    assert!(desk.says("The chat has words waiting already. Send or clear them, then ask again."));
    words(&desk, chat, "")?;
    desk.tap("code-0.ask-yi")?;
    assert!(desk.says("The three texts are in the chat. Send them to ask Yi."));
    let hub = desk.rt.state.hub.clone();
    let hub = hub.try_borrow()?;
    let thread = hub.model.wire.threads.values().next().ok_or("no thread")?;
    let asked = thread.prefill.clone().ok_or("nothing in the chat")?;
    for text in ["u32 = 20;", "u32 = 30; // 日本", "u32 = 25;"] {
        assert!(asked.contains(text), "{text}: {asked}");
    }
    Ok(())
}

/// Dies with a key that does nothing, and says nothing, where a file is settled whole.
#[test]
fn a_file_settled_whole_says_why_a_key_does_nothing() -> Check {
    let mut desk = clashing((700.0, 800.0), false)?;
    desk.host.whole = Some(Whole::default());
    desk.tap("code-0.compare")?;
    let why = "This file is not settled by line: keep yours or take the other.";
    for typed in ["3", "4", "e", "a"] {
        key(&mut desk, "n")?;
        assert!(!desk.says(why), "{typed}");
        key(&mut desk, typed)?;
        assert!(desk.says(why), "{typed}");
    }
    Ok(())
}
