//! The timeline in the code pane, over the server's recorded answers.

use yd_core::address::uri::Address;
use yd_core::command::by_kind::{TIMELINE, WHICH_TURN};
use yd_core::command::table::Target;
use yd_core::kind::Kind;
use yd_core::msg::{Msg, step};
use yd_core::reduce::drafts::GONE;
use yd_core::reduce::past::PastAct;
use yd_ui::theme::scale::{phone, zoom};

use super::*;
use crate::acts::{carry, why};
use crate::code_view::pane::scenes::FILE;
use crate::code_view::past::{WHO, carry as past};

const FIRST: &str = "fn limit() {\n    // 日本\n}\n";

fn at(size: (f32, f32), small: bool) -> Result<Desk, Box<dyn Error>> {
    Desk::sized(size, |hub, _| {
        if small {
            hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
        }
    })
}

pub(super) fn row(desk: &Desk, title: &str) -> Result<String, Box<dyn Error>> {
    let all = desk.rt.elements();
    let row = all.iter().find(|e| {
        !e.exiting
            && e.key
                .as_deref()
                .is_some_and(|key| key.starts_with("code-0.past.row."))
            && e.label.as_deref() == Some(title)
    });
    Ok(row
        .and_then(|row| row.key.clone())
        .ok_or(format!("no row {title}"))?)
}

/// Dies with the list and the change not beside each other in a wide pane, a pick that does not
/// show its change, or a restore that writes the file, or that one undo does not take back.
#[test]
fn a_version_goes_back_as_unsaved_words_and_one_undo_takes_it_out() -> Check {
    let mut desk = at((900.0, 460.0), false)?;
    let disk = desk.host.disk.clone();
    desk.history()?;
    assert!(desk.rect("code-0.past.rows").is_some() && desk.says("// mine"));
    let first = row(&desk, "Limit the rate")?;
    desk.tap(&first)?;
    assert!(desk.says("fn limit() {"), "its own change");
    assert!(
        desk.rect("code-0.past.rows").is_some(),
        "the list stays beside it"
    );
    desk.tap("code-0.past.restore")?;
    assert!(desk.rect("code-0.past").is_none(), "the text shows again");
    assert_eq!(desk.text(), FIRST);
    desk.pass(600)?;
    assert_eq!(
        desk.host.text, FIRST,
        "the server holds it as unsaved words"
    );
    assert_eq!(desk.host.disk, disk, "and the file is as it was");
    desk.tap("code-0.undo")?;
    desk.pass(600)?;
    assert_eq!(desk.text(), disk);
    Ok(())
}

/// Dies with the text before a change out of reach where no row holds it, or offered twice.
#[test]
fn the_text_before_a_change_is_offered_where_no_row_is_it() -> Check {
    let mut desk = at((900.0, 460.0), false)?;
    desk.history()?;
    let [save, step, edit, _] = rows(&desk)?;
    for (row, offered) in [(&save, false), (&step, false), (&edit, true)] {
        desk.tap(row)?;
        assert!(desk.rect("code-0.past.restore").is_some(), "{row}");
        assert_eq!(desk.rect("code-0.past.before").is_some(), offered, "{row}");
    }
    Ok(())
}

/// The keys of the four recorded changes, newest first.
fn rows(desk: &Desk) -> Result<[String; 4], Box<dyn Error>> {
    let all = desk.rt.elements();
    let keys = all.iter().filter(|e| !e.exiting);
    let keys = keys.filter_map(|e| e.key.clone());
    let keys = keys.filter(|key| key.starts_with("code-0.past.row."));
    let keys: Vec<String> = keys.collect();
    keys.try_into()
        .map_err(|keys: Vec<String>| format!("{keys:?}").into())
}

/// Dies with a phone's timeline showing two columns, no way back to the list, a press too small
/// for a thumb, or the keys for code under a list nobody can type in.
#[test]
fn a_phone_shows_the_list_then_the_change_and_goes_back() -> Check {
    let mut desk = at((402.0, 780.0), true)?;
    desk.finger_line(1)?;
    assert!(desk.rect("code-0.keys").is_some());
    desk.history()?;
    assert!(desk.rect("code-0.keys").is_none(), "over the list");
    assert!(desk.rect("code-0.past.title").is_none());
    let step = row(&desk, "Saved in an editor")?;
    let [_, _, w, h] = desk.rect(&step).ok_or("no row")?;
    let k = zoom(&desk.rt.state.hub.try_borrow()?.model.tokens);
    assert!(w > 380.0 && h * k > 43.5, "{w} by {h}");
    desk.tap(&step)?;
    assert!(desk.rect("code-0.past.rows").is_none());
    assert!(desk.rect("code-0.keys").is_none(), "over a version");
    let [_, y, _, h] = desk.rect("code-0.past.restore").ok_or("no press")?;
    assert!(h * k > 43.5 && y > 600.0, "{h} at {y}, under the thumb");
    desk.tap("code-0.past.list")?;
    assert!(desk.rect("code-0.past.rows").is_some());
    desk.history()?;
    assert!(desk.rect("code-0.past").is_none());
    Ok(())
}

/// Dies with a commit that renamed the file listed without the name it took it from, on a Mac or
/// a phone.
#[test]
fn a_change_that_renamed_the_file_names_what_it_was() -> Check {
    for small in [false, true] {
        let mut desk = at(
            if small {
                (402.0, 780.0)
            } else {
                (900.0, 460.0)
            },
            small,
        )?;
        let hub = desk.rt.state.hub.clone();
        let mut held = hub.try_borrow_mut()?;
        let asks = step(&mut held.model, Msg::Past(shown_file(), PastAct::Open));
        stand_in::answers_from(stand_in::RENAMED, &mut held.model, asks);
        drop(held);
        desk.pass(100)?;
        assert!(desk.says("Ada · renamed from src/limit rate.rs"), "listed");
        let newest = row(&desk, "Name it")?;
        desk.tap(&newest)?;
        assert!(desk.says("Ada · renamed from src/limit rate.rs"), "picked");
    }
    Ok(())
}

/// Dies with a deleted file's timeline out of reach, or its text not brought back to the editor.
#[test]
fn a_deleted_file_is_brought_back_unsaved() -> Check {
    let mut desk = at((900.0, 460.0), false)?;
    desk.host = Host::on(&shown_file(), FILE, "");
    desk.host.read_only = Some(GONE.to_owned());
    let hub = desk.rt.state.hub.clone();
    desk.host.yi_writes(&mut hub.try_borrow_mut()?.model, "");
    desk.pass(100)?;
    desk.history()?;
    let first = row(&desk, "Limit the rate")?;
    desk.tap(&first)?;
    desk.tap("code-0.past.restore")?;
    assert_eq!(desk.text(), FIRST);
    assert_eq!(desk.host.disk, "", "nothing is written until a save");
    Ok(())
}

/// Dies with "which turn wrote this" asked of another line than the one pressed or typed at, its
/// answer nowhere, or its change not the one the timeline opens on.
#[test]
fn a_line_names_what_wrote_it_and_leads_to_the_change() -> Check {
    let mut desk = at((900.0, 460.0), false)?;
    let lines = Address::new(Kind::Lines, FILE)?.part("L2");
    let off = |desk: &Desk, command, target: &Target| -> Result<_, Box<dyn Error>> {
        let win = &desk.rt.state;
        Ok(why(&*win.hub.try_borrow()?, win.window, command, target))
    };
    // No turn of this chat wrote the file, but something wrote the line.
    let on = Target::Thing(lines);
    assert_eq!(off(&desk, WHICH_TURN, &on)?, None);
    let nowhere = Some("Put the caret in a line first");
    assert_eq!(off(&desk, WHO, &Target::App)?, nowhere);
    desk.rt
        .update(move |win, tx| _ = carry(win, tx, WHICH_TURN, &on, |_, _, _| {}));
    desk.pass(100)?;
    assert!(desk.says("Yi · Take the limit as a number"));
    desk.tap("code-0.wrote.see")?;
    assert!(desk.rect("code-0.past.title").is_some());
    let on = desk.rt.elements();
    let title = on
        .iter()
        .find(|e| e.key.as_deref() == Some("code-0.past.title"));
    assert_eq!(
        title.and_then(|t| t.text.as_deref()),
        Some("write src/limit.rs")
    );
    desk.history()?;
    desk.press_line(2)?;
    desk.typed("x");
    desk.pass(100)?;
    assert_eq!(off(&desk, WHO, &Target::App)?, None);
    desk.rt
        .update(|win, tx| _ = past(win, tx, WHO, &Target::App));
    desk.pass(100)?;
    let wrote = "code-0.wrote";
    assert!(desk.says("You") && desk.rect(wrote).is_some());
    desk.typed("y");
    desk.pass(100)?;
    assert!(desk.rect(wrote).is_none(), "typing on puts it away");
    Ok(())
}

/// Dies with the file tree's row unable to open a file's timeline.
#[test]
fn the_file_menu_opens_its_timeline() -> Check {
    let mut desk = at((900.0, 460.0), false)?;
    let file = Address::new(Kind::File, FILE)?;
    desk.rt
        .update(move |win, tx| _ = past(win, tx, TIMELINE, &Target::Thing(file)));
    desk.pass(200)?;
    assert!(desk.rect("code-0.past.rows").is_some());
    Ok(())
}
