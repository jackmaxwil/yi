//! What a person would notice in the code viewer if language help broke, with a stand-in for
//! Yi's server that answers the app's real asks.

use std::error::Error;

use rune::Key;
use yd_core::command::run::shown_path;
use yd_core::command::table::Target;
use yd_core::feed::{FILES, FeedEvent};
use yd_core::ids::CommandId;
use yd_core::msg::{Msg, step};
use yd_core::row::Row;
use yd_ui::code::doc::{Cols, LineNo};
use yd_ui::code::pointer::{CodeEvent, Token};
use yd_ui::pane::SCENE_PANE;

use super::super::edit::tests::Desk;
use super::super::refs;
use crate::test_support::press;

mod meanwhile;
mod panel;
mod reading;
mod typing;

type Check = Result<(), Box<dyn Error>>;

const FILE: &str = "src/middleware/rate_limit.rs";
/// The line of the warning, from 1, and what it is under.
const LINE: usize = 20;
const WORD: &str = "self";

fn span(line: usize, (col, end): (usize, usize)) -> String {
    format!(r#"{{"line":{line},"col":{col},"endLine":{line},"endCol":{end}}}"#)
}

/// A problem at `at`, as the server says it.
fn problem(at: &str, says: &str, kind: &str) -> String {
    format!(r#"[{{"at":{at},"text":"{says}","kind":"{kind}"}}]"#)
}

/// The columns of `word` in line `n` of `text`, from 1, in characters.
fn cols(text: &str, n: usize, word: &str) -> Option<(usize, usize)> {
    let (head, _) = text.lines().nth(n - 1)?.split_once(word)?;
    let from = head.chars().count() + 1;
    Some((from, from + word.chars().count()))
}

impl Desk {
    /// Rests the pointer on the character `col` of line `n`, both from 1.
    fn rest_on(&mut self, n: usize, col: usize) -> Check {
        let row = format!("code-0.row.L{n}");
        let [x, y, _, h] = self.rect(&row).ok_or("no line")?;
        let wide = rune::text::advance("m", yd_ui::theme::look::CODE_LINE);
        let nth = f32::from(u16::try_from(col)?);
        self.rt.pointer_move(x + wide * (nth - 0.5), y + h / 2.0);
        self.pass(900)
    }

    /// Why `command` is dim now.
    fn why(&self, command: CommandId, on: &Target) -> Result<Option<&'static str>, Box<dyn Error>> {
        let hub = self.rt.state.hub.try_borrow()?;
        Ok(super::why(&hub, self.rt.state.window, command, on))
    }

    fn asked(&self, what: &str) -> usize {
        let asks = self.host.code_asks.iter();
        asks.filter(|ask| ask.starts_with(what)).count()
    }
}

/// A desk whose server warns of a word on line 20 and can mend it.
fn warned() -> Result<Desk, Box<dyn Error>> {
    let mut desk = Desk::open(|_, host| {
        let at = span(LINE, cols(&host.text, LINE, WORD).unwrap_or_default());
        let edit = format!(r#"{{"path":"{FILE}","at":{at},"put":"this"}}"#);
        let mend = format!(r#"[{{"text":"Use this","edits":[{edit}]}}]"#);
        let place = span(9, (1, 4));
        let place = format!(r#"[{{"path":"src/routes/upload.rs","at":{place},"text":"x"}}]"#);
        host.find("diagnostics", &problem(&at, "this can panic", "warning"));
        host.find("hints", "[]");
        host.find("hover", r#"[{"text":"The bucket itself."}]"#);
        host.find("codeActions", &mend);
        host.find("definition", &place);
    })?;
    desk.pass(300)?;
    Ok(desk)
}

#[test]
fn a_rest_on_a_name_shows_its_card_and_fix_changes_the_words() -> Check {
    let mut desk = warned()?;
    let (col, _) = cols(&desk.host.text, LINE, WORD).ok_or("no word")?;
    assert!(desk.rect("code-0.fix-bar").is_none(), "none is asked for");
    desk.rest_on(LINE, col + 1)?;
    assert!(desk.says("The bucket itself."), "{:?}", desk.host.code_asks);
    assert!(desk.says("this can panic"));
    assert_eq!(desk.asked(&format!("hover {LINE}:{col}")), 1);
    desk.tap("code-0.fix-bar.apply")?;
    desk.pass(500)?;
    let line = desk.text().lines().nth(LINE - 1).unwrap_or_default();
    assert!(line.contains("this"), "{line}");
    assert!(desk.rect("code-0.save").is_some(), "it is theirs to save");
    desk.tap("code-0.undo")?;
    assert_eq!(desk.text(), desk.host.disk, "one step takes it back");
    Ok(())
}

#[test]
fn the_cards_link_opens_where_the_name_is_defined() -> Check {
    let mut desk = warned()?;
    let (col, _) = cols(&desk.host.text, LINE, WORD).ok_or("no word")?;
    desk.rest_on(LINE, col + 1)?;
    desk.tap("code-0.hover.link-definition")?;
    desk.pass(300)?;
    let hub = desk.rt.state.hub.try_borrow()?;
    let shown = shown_path(&hub.model, SCENE_PANE);
    assert_eq!(shown, Some("src/routes/upload.rs"));
    Ok(())
}

/// Dies with a wave under other words than the server meant once a line is typed above them.
#[test]
fn a_wave_follows_its_words_while_the_file_is_typed_into() -> Check {
    let mut desk = warned()?;
    desk.press_line(3)?;
    desk.host.finds.remove("diagnostics");
    desk.typed(" // ü 🦀");
    press(&mut desk.rt, Key::Enter, false);
    desk.pass(100)?;
    let hub = desk.rt.state.hub.try_borrow()?;
    let help = super::help_of(&hub, SCENE_PANE).ok_or("no help")?;
    let under = help.problems().iter();
    let under: Vec<_> = under.map(|(at, _)| help.text().get(at.clone())).collect();
    assert_eq!(under, [Some(WORD)]);
    assert_eq!(help.text(), desk.text());
    Ok(())
}

#[test]
fn a_file_changed_on_disk_shows_its_new_error_with_a_count_in_the_bar() -> Check {
    let mut desk = warned()?;
    assert!(desk.says("1 warning"));
    let error = problem(&span(1, (1, 3)), "mismatched types", "error");
    desk.host.find("diagnostics", &error);
    let theirs = format!("ab\n{}", desk.host.disk);
    desk.yi_writes(&theirs)?;
    desk.pass(600)?;
    assert!(desk.says("1 error"), "{:?}", desk.host.code_asks);
    assert!(!desk.says("1 warning"));
    Ok(())
}

#[test]
fn a_command_click_asks_for_the_name_by_its_character_column() -> Check {
    let text = "// héllo\nlet é = take(x);\n";
    let mut desk = Desk::open(|hub, host| {
        let row = Row::new(format!("file:{FILE}")).text("text", text);
        step(&mut hub.model, Msg::Feed(FILES, FeedEvent::Upsert(row)));
        host.yi_writes(&mut hub.model, text);
    })?;
    let token = Token {
        line: LineNo::from_index(1),
        cols: Cols::new(9, 13),
        follows: false,
    };
    desk.rt.update(move |win, tx| {
        refs::heard(win, tx, SCENE_PANE, CodeEvent::CommandPress(token));
    });
    desk.pass(50)?;
    assert_eq!(desk.asked("references 2:9"), 1, "é is two bytes");
    Ok(())
}
