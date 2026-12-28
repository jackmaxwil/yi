//! How typing begins in a file that is read, with a finger, a keyboard or both.

use yd_core::command::table::{OPEN_FILE, Route, Run};
use yd_core::reduce::drafts::DraftId;

use super::super::super::begin;
use super::*;

const OTHER: &str = "src/é.rs";

/// The scene's file, with a keyboard that nothing listens to but what is open.
fn read(finger: bool) -> Result<Desk, Box<dyn Error>> {
    let mut desk = Desk::sized((402.0, 780.0), |hub, _| {
        if finger {
            hub.model.tokens = wide(hub.model.tokens.clone(), 1.0);
        }
    })?;
    desk.rt.on_key = Some(begin::types);
    Ok(desk)
}

fn key(desk: &mut Desk, key: Key) -> Check {
    press(&mut desk.rt, key, false);
    desk.pass(32)
}

fn line(desk: &Desk, n: usize) -> &str {
    desk.text().lines().nth(n - 1).unwrap_or_default()
}

/// Shows [`OTHER`], a file of `lines` lines whose draft nobody has read yet.
fn other(desk: &mut Desk, lines: usize) -> Result<DraftId, Box<dyn Error>> {
    let file = Address::new(Kind::File, OTHER)?;
    let id = DraftId {
        path: format!("/work/atlas-api/{OTHER}"),
        ..shown_file()
    };
    let words = "let ñ = 1;\n".repeat(lines);
    let read = Row::new(format!("file:{OTHER}"));
    let read = read.text("path", OTHER).text("text", words);
    let model = &mut desk.rt.state.hub.try_borrow_mut()?.model;
    step(model, Msg::Feed(FILES, FeedEvent::Upsert(read)));
    let run = Run::new(OPEN_FILE).on(Target::Thing(file));
    step(model, Msg::Command(Route::Model, run));
    Ok(id)
}

/// Dies with a letter that goes into the file behind a menu the person is looking at, which has
/// no field and takes no keyboard.
#[test]
fn a_letter_typed_over_an_open_menu_changes_no_file() -> Check {
    for finger in [false, true] {
        let mut desk = read(finger)?;
        desk.tap("code-0.menu")?;
        desk.pass(300)?;
        assert!(desk.says("Copy path"), "the menu is open");
        desk.typed("é");
        desk.pass(500)?;
        assert_eq!(desk.text(), "", "finger: {finger}");
    }
    Ok(())
}

/// Dies with the words a find ended at replaced by the next letter: on a phone nothing shows that
/// they are still selected once the find is closed, whether the file has unsaved words or not.
#[test]
fn a_letter_after_a_find_goes_behind_what_was_found() -> Check {
    for unsaved in [false, true] {
        let mut desk = read(true)?;
        if unsaved {
            desk.typed("é");
            desk.pass(400)?;
            key(&mut desk, Key::Escape)?;
        }
        let was = desk.host.disk.clone();
        desk.rt
            .update(|win, tx| _ = super::super::carry(win, tx, FIND, &Target::App));
        desk.pass(200)?;
        desk.typed("LIMIT");
        desk.pass(200)?;
        desk.tap("code-0.find.close")?;
        desk.pass(200)?;
        desk.typed("ñ");
        desk.pass(500)?;
        let put = was.replacen("LIMIT", "LIMITñ", 1);
        let put = if unsaved { format!("é{put}") } else { put };
        assert_eq!(desk.text(), put, "unsaved: {unsaved}");
    }
    Ok(())
}

/// Dies with a letter that goes into the text under its history, or with a file that takes none
/// once its history is put away.
#[test]
fn a_letter_waits_for_the_text_under_a_history() -> Check {
    for finger in [false, true] {
        let mut desk = read(finger)?;
        desk.history()?;
        assert!(desk.rect("code-0.past.rows").is_some());
        desk.typed("é");
        desk.pass(500)?;
        assert_eq!(desk.text(), "", "over the history, finger: {finger}");
        assert!(desk.rect("code-0.past.rows").is_some(), "it stays");
        desk.tap("code-0.past-close")?;
        assert!(desk.rect("code-0.past.rows").is_none());
        desk.typed("é");
        desk.pass(500)?;
        assert_eq!(desk.text().matches('é').count(), 1, "finger: {finger}");
    }
    Ok(())
}

/// Dies with a key that is lost because it is no letter, or that overtakes the letters.
#[test]
fn keys_between_the_first_letters_do_what_they_say() -> Check {
    for finger in [false, true] {
        let mut desk = read(finger)?;
        let text = |words: &str| Key::Text(words.to_owned());
        let keys = [
            text("a"),
            text("b"),
            Key::Backspace,
            text("é"),
            Key::Enter,
            text("d"),
        ];
        for one in keys {
            key(&mut desk, one)?;
        }
        desk.pass(500)?;
        let was = desk.host.disk.clone();
        assert_eq!(desk.text(), format!("aé\nd{was}"), "finger: {finger}");
    }
    Ok(())
}

/// Dies with a second letter before a tap that goes in where the last typing ended.
#[test]
fn a_letter_waits_for_its_tap_every_time() -> Check {
    for saved in [false, true] {
        let mut desk = read(true)?;
        for n in [4_u32, 9, 6] {
            desk.typed("é");
            desk.pass(100)?;
            let [x, y, w, _] = desk.rect("code-0.code").ok_or("no text")?;
            let row = code_line(&desk.rt.state.hub.try_borrow()?.model.tokens).line_px();
            let (y, at) = (y + row * (n as f32 - 0.5), desk.rt.clock());
            for phase in [TouchPhase::Started, TouchPhase::Ended] {
                desk.rt.touch(1, phase, x + w - 5.0, y, at);
            }
            desk.pass(500)?;
            assert!(line(&desk, n as usize).ends_with('é'), "line {n}");
            key(&mut desk, Key::Escape)?;
            desk.pass(100)?;
            if saved {
                desk.tap("code-0.save")?;
            }
        }
        let put = desk.host.text.matches('é').count();
        assert_eq!(put, 3, "saved: {saved}");
    }
    Ok(())
}

/// Dies with letters typed over one file in the file that takes its place before they went in.
#[test]
fn letters_go_into_the_file_they_were_typed_over() -> Check {
    let mut desk = read(true)?;
    let was = desk.host.disk.clone();
    desk.typed("é");
    desk.pass(48)?;
    desk.late = true;
    let id = other(&mut desk, 9)?;
    desk.pass(500)?;
    let hub = desk.rt.state.hub.try_borrow()?;
    let drafts = &hub.model.wire.drafts;
    let first = drafts.get(&shown_file()).ok_or("no draft")?;
    assert_eq!(first.text, format!("é{was}"));
    assert!(!drafts.get(&id).is_some_and(|draft| draft.dirty()));
    Ok(())
}

/// Dies with a tap or a letter that is lost, with no word of it, because the host is still to
/// say how the file stands.
#[test]
fn typing_asked_for_before_the_host_answers_begins_when_it_does() -> Check {
    for tap in [false, true] {
        let mut desk = read(true)?;
        desk.late = true;
        let id = other(&mut desk, 9)?;
        desk.pass(100)?;
        if tap {
            desk.finger_line(3)?;
        }
        desk.typed("éx");
        key(&mut desk, Key::Backspace)?;
        desk.pass(600)?;
        assert_eq!(desk.text(), "", "nothing to type into yet");
        desk.host = Host::on(&id, OTHER, &"let ñ = 1;\n".repeat(9));
        desk.late = false;
        desk.pass(300)?;
        desk.typed("t");
        let (n, put) = if tap {
            (3, "let ñ = 1;ét")
        } else {
            (1, "étlet ñ = 1;")
        };
        assert_eq!(line(&desk, n), put, "tap: {tap}");
    }
    Ok(())
}

/// Dies with a tap or a letter over a file the host has not answered for that is held without a
/// word, one that flickers for an answer that is on its way, or one that stays once it has come.
#[test]
fn a_file_the_host_has_not_answered_for_says_so_when_it_is_typed_at() -> Check {
    let up = |on: bool| match on {
        true => Link::Up {
            server: "1".to_owned(),
            since: Millis(0),
            latency: None,
        },
        false => Link::Starting,
    };
    for (finger, link, tap) in [
        (true, true, true),
        (true, true, false),
        (true, false, true),
        (true, false, false),
        (false, true, false),
    ] {
        let at = format!("finger: {finger}, link: {link}, tap: {tap}");
        let mut desk = read(finger)?;
        desk.late = true;
        let id = other(&mut desk, 9)?;
        desk.rt.state.hub.try_borrow_mut()?.model.wire.link = up(link);
        desk.pass(500)?;
        assert!(!desk.says("Not open yet"), "{at}: nobody has asked");
        if tap {
            desk.finger_line(3)?;
        } else {
            desk.typed("é");
        }
        desk.pass(400)?;
        assert_eq!(desk.says("Not open yet: no connection"), !link, "{at}");
        assert_eq!(desk.says("Not open yet"), !link, "{at}: at once");
        desk.pass(1_200)?;
        assert!(desk.says("Not open yet"), "{at}: a slow answer");
        if tap {
            desk.finger_line(2)?;
        } else {
            desk.typed("ü");
        }
        desk.pass(100)?;
        assert!(desk.says("Not open yet"), "{at}: gone at the next one");
        desk.rt.state.hub.try_borrow_mut()?.model.wire.link = up(true);
        desk.host = Host::on(&id, OTHER, &"let ñ = 1;\n".repeat(9));
        desk.late = false;
        desk.pass(500)?;
        assert!(!desk.says("Not open yet"), "{at}: it is open");
        desk.typed("t");
        desk.pass(400)?;
        assert_eq!(desk.text().matches('t').count(), 10, "{at}");
    }
    Ok(())
}

/// Dies with a file that begins at its top because it had to be read again.
#[test]
fn a_file_read_again_shows_the_lines_it_was_left_at() -> Check {
    let mut desk = Desk::sized((402.0, 240.0), |_, _| {})?;
    desk.rt.wheel(200.0, 200.0, -100.0);
    desk.pass(500)?;
    let at = |desk: &Desk| Some(desk.rect("code-0.row.L8")?[1]);
    let was = at(&desk).ok_or("no line")?;
    other(&mut desk, 90)?;
    desk.pass(300)?;
    let hub = desk.rt.state.hub.clone();
    let row = |text: Option<&str>| {
        let row = Row::new(format!("file:{FILE}")).text("path", FILE);
        text.map_or(row.clone(), |text| row.text("text", text))
    };
    let disk = desk.host.disk.clone();
    {
        let model = &mut hub.try_borrow_mut()?.model;
        step(model, Msg::Feed(FILES, FeedEvent::Upsert(row(None))));
        let run = Run::new(OPEN_FILE).on(Target::Thing(Address::new(Kind::File, FILE)?));
        step(model, Msg::Command(Route::Model, run));
    }
    desk.pass(300)?;
    assert!(at(&desk).is_none(), "its text is gone");
    let read = Msg::Feed(FILES, FeedEvent::Upsert(row(Some(&disk))));
    step(&mut hub.try_borrow_mut()?.model, read);
    desk.pass(300)?;
    let now = at(&desk).ok_or("no line")?;
    assert!((now - was).abs() < 1.0, "left at {was}, back at {now}");
    Ok(())
}

/// Dies with a press in the empty room under a short file that does nothing, before typing has
/// begun in it or after.
#[test]
fn a_press_under_the_last_line_types_at_the_end_of_the_file() -> Check {
    for finger in [false, true] {
        let mut desk = read(finger)?;
        let was = desk.host.disk.clone();
        for typing in [false, true] {
            if typing {
                key(&mut desk, Key::Up)?;
            }
            let [x, y, w, h] = desk.rect("code-0.code").ok_or("no text")?;
            desk.press_at(x + w / 2.0, y + h - 6.0)?;
            desk.pass(300)?;
            desk.typed("é");
            desk.pass(500)?;
            let put = if typing { "éé" } else { "é" };
            assert_eq!(desk.text(), format!("{was}{put}"), "{finger}, {typing}");
        }
    }
    Ok(())
}

/// Dies with the find field left in the middle of a word, for a file that was pressed before its
/// host answered.
#[test]
fn a_late_answer_takes_nobody_out_of_the_find_field() -> Check {
    let mut desk = read(false)?;
    desk.late = true;
    let id = other(&mut desk, 9)?;
    desk.pass(100)?;
    let [x, y, _, tall] = desk.rect("code-0.L3").ok_or("no line")?;
    desk.press_at(x + 150.0, y + tall / 2.0)?;
    desk.pass(100)?;
    desk.rt
        .update(|win, tx| _ = super::super::carry(win, tx, FIND, &Target::App));
    desk.pass(100)?;
    desk.typed("hé");
    desk.host = Host::on(&id, OTHER, &"let ñ = 1;\n".repeat(9));
    desk.late = false;
    desk.pass(500)?;
    desk.typed("llo");
    desk.pass(100)?;
    let edits = &desk.rt.state.edits;
    let query = edits.get(&query_of(SCENE_PANE)).ok_or("no find")?;
    assert_eq!(query.text, "héllo");
    assert_eq!(desk.host.text, desk.host.disk);
    Ok(())
}
