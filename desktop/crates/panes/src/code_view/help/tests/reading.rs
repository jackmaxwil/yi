//! What a person would notice on a phone: a card with no way out of it, a row that leaves out the
//! word that matters, and boxes that correct the code typed into them.

use rune::{Autocapitalize, TouchPhase};
use yd_core::address::uri::Address;
use yd_core::command::table::Target;
use yd_core::command::tools::lsp;
use yd_core::ids::CommandId;
use yd_core::kind::Kind;
use yd_ui::theme::scale::{phone, zoom};

use super::super::super::edit::tests::Desk;
use super::{Check, FILE, LINE, WORD, cols, problem, span};

const DOCS: &str = "```rust\\npub const LIMIT: u32 = 20\\n```\\n\\n---\\n\\nWhat a caller may ask.";

/// A phone on the file, its server up, whose answers are all of `WORD` on line `LINE`.
fn held() -> Result<Desk, Box<dyn std::error::Error>> {
    tall(780.0)
}

/// The same, `high` points tall.
fn tall(high: f32) -> Result<Desk, Box<dyn std::error::Error>> {
    let k = zoom(&phone(yd_core::tokens::Tokens::default(), 1.0));
    let mut desk = Desk::sized((402.0 / k, high / k), |hub, host| {
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
        let server =
            r#"{"text":"rust-analyzer","detail":"Rust","kind":"failed","docs":"é it ended"}"#;
        host.find("servers", &format!("[{server}]"));
        let at = span(LINE, cols(&host.text, LINE, WORD).unwrap_or_default());
        let fix = format!(r#"{{"path":"{FILE}","at":{at},"put":"this"}}"#);
        let place = format!(r#"[{{"path":"{FILE}","at":{at},"text":"x"}}]"#);
        host.find("diagnostics", &problem(&at, "this can panic", "warning"));
        host.find("hints", "[]");
        host.find("hover", &format!(r#"[{{"text":"{DOCS}"}}]"#));
        host.find(
            "codeActions",
            &format!(r#"[{{"text":"Use this","edits":[{fix}]}}]"#),
        );
        host.find("outline", &place);
    })?;
    desk.pass(300)?;
    Ok(desk)
}

impl Desk {
    /// What a row of the menu over line `n` does where the file is only read.
    fn picks(&mut self, command: CommandId, n: usize) -> Check {
        self.picks_at(command, format!("L{n}"))
    }

    fn picks_at(&mut self, command: CommandId, part: String) -> Check {
        let line = Address::new(Kind::Lines, FILE)?.part(part);
        self.rt.update(move |win, tx| {
            _ = super::super::carry(win, tx, command, &Target::Thing(line));
        });
        self.pass(300)
    }

    fn finger(&mut self, phase: TouchPhase, x: f32, y: f32) -> Check {
        self.rt.touch(1, phase, x, y, 0.0);
        self.pass(50)
    }
}

/// Dies with a card for no line, or for another, where the line's address says more than its number.
#[test]
fn a_card_is_of_the_line_whatever_follows_its_number() -> Check {
    let mut desk = held()?;
    for (part, line) in [
        ("L3 src/limit.rs tests::refuses", "hover 3:"),
        ("L4:C36", "hover 4:"),
    ] {
        desk.picks_at(lsp::EXPLAIN, part.to_owned())?;
        assert_eq!(desk.asked(line), 1, "{part}: {:?}", desk.host.code_asks);
    }
    Ok(())
}

/// Dies with a card that stays over the code whatever is touched, or that a touch of the card's
/// own words closes.
#[test]
fn a_card_opened_from_the_menu_goes_with_a_touch_outside_it() -> Check {
    let mut desk = held()?;
    for ends in [TouchPhase::Ended, TouchPhase::Moved] {
        desk.picks(lsp::EXPLAIN, 3)?;
        let [x, y, w, h] = desk.rect("code-0.hover").ok_or("no card")?;
        assert!(desk.says("What a caller may ask."));
        desk.finger(TouchPhase::Started, x + 20.0, y + 12.0)?;
        desk.finger(TouchPhase::Ended, x + 20.0, y + 12.0)?;
        assert!(
            desk.rect("code-0.hover").is_some(),
            "its own words are touched"
        );
        let (x, y) = (x + w / 2.0, y + h + 150.0);
        desk.finger(TouchPhase::Started, x, y)?;
        desk.finger(ends, x, y - 60.0)?;
        assert!(desk.rect("code-0.hover").is_none(), "{ends:?}");
        desk.finger(TouchPhase::Ended, x, y - 60.0)?;
    }
    Ok(())
}

/// Incident: a swipe up a file too short to scroll opened the card of the name the finger left.
#[test]
fn a_drag_that_ends_on_a_name_opens_nothing() -> Check {
    for (high, typed) in [(780.0, false), (780.0, true), (300.0, false), (300.0, true)] {
        let mut desk = tall(high)?;
        let [x, y, _, h] = desk.rect("code-0.row.L3").ok_or("no line")?;
        if typed {
            desk.finger_line(1)?;
            desk.typed("é");
            desk.pass(300)?;
            desk.rt.update(|_, tx| tx.blur());
            desk.pass(300)?;
        }
        // Over `LIMIT`, and where the text goes along with the finger, over `tokens`.
        let x = x + 7.5 * rune::text::advance("m", yd_ui::theme::look::CODE_LINE);
        let from = y + 5.5 * h;
        desk.finger(TouchPhase::Started, x, from)?;
        for step in [0.3, 0.6, 1.0] {
            desk.finger(TouchPhase::Moved, x, from - 5.0 * h * step)?;
        }
        desk.finger(TouchPhase::Ended, x, y + h / 2.0)?;
        desk.pass(1500)?;
        let at = format!("{high}, typed into: {typed}");
        assert!(desk.rect("code-0.hover").is_none(), "a card, {at}");
        assert_eq!(desk.asked("hover"), 0, "{at}");
        assert_eq!(desk.rt.state.edits.is_empty(), !typed, "{at}");
    }
    Ok(())
}

/// Incident: with nothing to scroll no part of the page took the drag, so it selected lines, and
/// the tap after it neither let go of them nor began typing.
#[test]
fn a_drag_selects_nothing_in_a_file_that_fits_the_screen() -> Check {
    for (dx, dy) in [(0.0, -5.0), (0.0, 5.0), (60.0, 0.5), (-60.0, -3.0)] {
        let mut desk = tall(1400.0)?;
        let [x, y, _, h] = desk.rect("code-0.row.L9").ok_or("no line")?;
        let (x, y) = (x + 120.0, y + h / 2.0);
        desk.finger(TouchPhase::Started, x, y)?;
        for step in [0.3, 0.6, 1.0] {
            desk.finger(TouchPhase::Moved, x + dx * step, y + h * dy * step)?;
        }
        desk.finger(TouchPhase::Ended, x + dx, y + h * dy)?;
        desk.pass(500)?;
        let at = format!("{dx} {dy}");
        assert!(desk.rt.touch_selection_snapshot().is_none(), "{at}");
        assert!(desk.rt.state.edits.is_empty(), "{at}");
        desk.finger_line(4)?;
        assert!(!desk.rt.state.edits.is_empty(), "{at}: the tap types");
    }
    Ok(())
}

/// Incident: letters that came before the finger had lifted went in at the file's first letter.
#[test]
fn letters_that_come_with_a_tap_go_in_where_it_lands() -> Check {
    for (found, early) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut desk = tall(780.0)?;
        desk.rt.on_key = Some(super::super::super::begin::types);
        if found {
            desk.tap("code-0.finds")?;
            desk.typed("Bucket");
            desk.pass(100)?;
            desk.tap("code-0.find.close")?;
        }
        let [_, y, _, h] = desk.rect("code-0.row.L4").ok_or("no line")?;
        let [x, _, w, _] = desk.rect("code-0.code").ok_or("no text")?;
        let (x, y) = (x + w - 5.0, y + h / 2.0);
        if early {
            desk.typed("é");
        }
        desk.finger(TouchPhase::Started, x, y)?;
        if !early {
            desk.typed("é");
        }
        desk.finger(TouchPhase::Ended, x, y)?;
        desk.typed(" t");
        desk.pass(500)?;
        let line = desk.text().lines().nth(3).unwrap_or_default();
        let at = format!("after a find: {found}, before the tap: {early}");
        assert!(line.ends_with(";é t"), "{at}: {line}");
    }
    Ok(())
}

/// Dies with letters typed after a find that go to the file's start, or over the match it left.
#[test]
fn letters_after_a_find_go_in_behind_the_match_it_showed() -> Check {
    let mut desk = tall(780.0)?;
    desk.rt.on_key = Some(super::super::super::begin::types);
    desk.tap("code-0.finds")?;
    desk.typed("LIMIT");
    desk.pass(100)?;
    desk.tap("code-0.find.close")?;
    desk.pass(500)?;
    desk.typed("é");
    desk.pass(500)?;
    let line = desk.text().lines().nth(2).unwrap_or_default();
    assert!(line.contains("LIMITé"), "{line}");
    Ok(())
}

/// Dies with a list or a field opened from a menu over a file that is only read, with no way out.
#[test]
fn what_the_menu_opens_over_a_read_file_closes_again() -> Check {
    let mut desk = held()?;
    for (command, line, shown, close) in [
        (lsp::OUTLINE, 3, "code-0.found", "code-0.found.close"),
        (lsp::PROBLEMS, 3, "code-0.found", "code-0.found.close"),
        (lsp::QUICK_FIX, LINE, "code-0.found", "code-0.found.close"),
        (lsp::SYMBOLS, 3, "code-0.help", "code-0.help.close"),
        (lsp::RENAME, 3, "code-0.help", "code-0.help.close"),
    ] {
        desk.picks(command, line)?;
        assert!(desk.rect(shown).is_some(), "{command:?} shows");
        desk.tap(close)?;
        assert!(desk.rect(shown).is_none(), "{command:?} is closed");
    }
    Ok(())
}

/// Dies with the two blank gaps a server's rule under the signature made in the card.
#[test]
fn the_words_of_a_card_stand_right_under_its_signature() -> Check {
    let mut desk = held()?;
    desk.picks(lsp::EXPLAIN, 3)?;
    let all = desk.rt.elements();
    let place = |words: &str| {
        let e = all
            .iter()
            .find(|e| e.text.as_deref().is_some_and(|t| t.contains(words)));
        e.map(|e| (e.rect[1], e.rect[1] + e.rect[3]))
    };
    let (_, end) = place("pub const LIMIT").ok_or("no signature")?;
    let (docs, _) = place("What a caller may ask.").ok_or("no words")?;
    assert!((0.0..24.0).contains(&(docs - end)), "{end} to {docs}");
    Ok(())
}

/// Dies with a phone's row that says "Unsaved" beside the Save that says it.
#[test]
fn a_phones_row_has_only_the_path_and_save() -> Check {
    let mut desk = held()?;
    desk.finger_line(1)?;
    assert!(desk.rect("code-0.finds").is_some());
    desk.typed("é");
    desk.pass(500)?;
    assert!(desk.rect("code-0.finds").is_none(), "Save has its place");
    let [x, y, w, h] = desk.rect("code-0.breadcrumb").ok_or("no row")?;
    let all = desk.rt.elements();
    let within = all.iter().filter(|e| {
        let [ex, ey, ..] = e.rect;
        !e.exiting && ex >= x && ex < x + w && ey >= y && ey < y + h
    });
    let said: Vec<&str> = within.filter_map(|e| e.text.as_deref()).collect();
    assert_eq!(said, [FILE, "Save"]);
    assert!(!desk.says("Unsaved"));
    Ok(())
}

/// Dies with Undo standing on the file's name in a narrow pane.
#[test]
fn a_narrow_pane_keeps_undo_clear_of_the_files_name() -> Check {
    let mut desk = Desk::sized((320.0, 460.0), |_, _| ())?;
    let [_, y, _, h] = desk.rect("code-0.L3").ok_or("no line")?;
    desk.press_at(150.0, y + h / 2.0)?;
    desk.typed("é");
    desk.pass(500)?;
    let [x, _, w, _] = desk.rect("code-0.path").ok_or("no path")?;
    let [undo, _, _, _] = desk.rect("code-0.undo").ok_or("no Undo")?;
    assert!(
        undo >= x + w,
        "the name ends at {} and Undo is at {undo}",
        x + w
    );
    let [save, _, wide, _] = desk.rect("code-0.save").ok_or("no Save")?;
    assert!(save + wide <= 320.0, "Save ends at {}", save + wide);
    Ok(())
}

/// Dies with the two answers to one question far apart where they do not fit beside it.
#[test]
fn the_answers_about_a_folder_stay_together() -> Check {
    for (wide, under) in [(320.0, true), (402.0, true), (900.0, false)] {
        let theme = yd_core::tokens::Tokens::default();
        let k = zoom(&phone(theme, 1.0));
        let desk = Desk::sized((wide / k, 700.0 / k), |hub, host| {
            hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
            host.find("diagnostics", r#"{"items":[],"trust":"unasked"}"#);
        })?;
        let rect = |name: &str| desk.rect(&format!("code-0.trust{name}")).ok_or("no answer");
        let ([x, y, w, _], [next, level, _, _]) = (rect(".no")?, rect(".yes")?);
        assert!((y - level).abs() < 0.5 && next - (x + w) < 20.0, "{wide}");
        let [_, top, _, high] = rect("")?;
        assert_eq!(
            y > top + high / 3.0,
            under,
            "{wide}: {y} in {top} and {high}"
        );
    }
    Ok(())
}

/// Dies with a phone's keyboard making "Limit" of LIMIT in a box that holds code.
#[test]
fn a_new_name_is_typed_as_it_is() -> Check {
    let mut desk = held()?;
    desk.press_line(3)?;
    for command in [lsp::RENAME, lsp::SYMBOLS] {
        desk.runs(command)?;
        assert_eq!(desk.rt.core().focused_editable_autocorrect(), Some(false));
        let capitals = desk.rt.core().focused_editable_autocapitalize();
        assert_eq!(capitals, Some(Autocapitalize::None));
    }
    Ok(())
}
