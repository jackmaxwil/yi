//! What a person would notice on a phone: a card with no way out of it, a row that leaves out the
//! word that matters, and boxes that correct the code typed into them.

use rune::{Autocapitalize, TouchPhase};
use yd_core::address::uri::Address;
use yd_core::command::table::Target;
use yd_core::command::tools::lsp;
use yd_core::ids::CommandId;
use yd_core::kind::Kind;
use yd_ui::theme::look::META;
use yd_ui::theme::scale::{phone, zoom};

use super::super::super::edit::tests::Desk;
use super::{Check, FILE, LINE, WORD, cols, problem, span};

const DOCS: &str = "```rust\\npub const LIMIT: u32 = 20\\n```\\n\\n---\\n\\nWhat a caller may ask.";

/// A phone on the file, its server up, whose answers are all of `WORD` on line `LINE`.
fn held() -> Result<Desk, Box<dyn std::error::Error>> {
    let k = zoom(&phone(yd_core::tokens::Tokens::default(), 1.0));
    let mut desk = Desk::sized((402.0 / k, 780.0 / k), |hub, host| {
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

/// Dies with "Unsaved" cut off beside a server's name on a phone, or with the server's state
/// gone once the words are saved.
#[test]
fn a_phone_says_unsaved_in_full_beside_a_server() -> Check {
    let mut desk = held()?;
    assert!(desk.says("rust-analyzer"));
    desk.tap("code-0.begin")?;
    desk.typed("é");
    desk.pass(500)?;
    let all = desk.rt.elements();
    let said = all
        .iter()
        .find(|e| e.key.as_deref() == Some("code-0.standing"));
    let words = said.and_then(|e| e.text.as_deref()).ok_or("not said")?;
    let wide = desk.rect("code-0.standing").ok_or("not shown")?[2];
    assert!(words.starts_with("Unsaved · kept safe"), "{words}");
    assert!(
        wide + 0.5 >= rune::text::advance(words, META),
        "{words}: {wide}"
    );
    assert!(desk.rect("code-0.breadcrumb.server").is_some(), "its dot");
    desk.tap("code-0.save")?;
    desk.pass(500)?;
    assert!(desk.says("rust-analyzer"));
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
    let all = desk.rt.elements();
    let name = FILE.rsplit('/').next();
    let name = all.iter().find(|e| e.text.as_deref() == name);
    let [x, _, w, _] = name.ok_or("no name")?.rect;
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
        // All of the question is read before it is answered, and the file still shows under it.
        let all = desk.rt.elements();
        let asks = yd_core::reduce::langs::MAY_IT_RUN;
        let asks = all.iter().find(|e| e.text.as_deref() == Some(asks));
        let [_, _, broad, tall] = asks.ok_or("no question")?.rect;
        assert!(
            broad <= wide / k && tall <= high,
            "{wide}: {broad} by {tall}"
        );
        assert!(top + high < 350.0 / k, "{wide}: it ends at {}", top + high);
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
