//! What a person would notice of language help while they type, had it broken.

use rune::{Key, Mods, PhysicalInput};
use yd_core::address::uri::Address;
use yd_core::command::run::shown_path;
use yd_core::command::table::Target;
use yd_core::command::tools::lsp;
use yd_core::feed::{FILES, FeedEvent};
use yd_core::ids::CommandId;
use yd_core::kind::Kind;
use yd_core::msg::{Msg, step};
use yd_core::row::Row;
use yd_ui::code::edit::TEXT;
use yd_ui::pane::SCENE_PANE;
use yd_ui::theme::scale::{phone, wide, zoom};
use yd_ui::win::Hub;

use super::super::super::edit::tests::Desk;
use super::super::view::{CHIPS, MOST};
use super::{Check, FILE, LINE, WORD, press, span};

/// What a server offers after `bucket.`, each row put where the caret is on `line`.
fn offers(names: &[String], line: usize, col: usize) -> String {
    let at = span(line, (col, col));
    let rows = names.iter().map(|name| {
        let edit = format!(r#"{{"path":"{FILE}","at":{at},"put":"{name}"}}"#);
        format!(r#"{{"text":"{name}","kind":"method","detail":"fn()","edits":[{edit}]}}"#)
    });
    format!("[{}]", rows.collect::<Vec<_>>().join(","))
}

/// The length of line `n`, in characters, and the place after a dot typed at its end.
fn end_of(desk: &Desk, n: usize) -> usize {
    let line = desk.host.text.lines().nth(n - 1).unwrap_or_default();
    line.chars().count() + 2
}

/// A desk typed into at line 3, where a dot typed after `é` brings `names`.
fn offered(names: &[&str]) -> Result<Desk, Box<dyn std::error::Error>> {
    let mut desk = Desk::open(|_, host| host.find("diagnostics", "[]"))?;
    desk.press_line(3)?;
    let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    let col = end_of(&desk, 3) + 2;
    desk.host.find("completion", &offers(&names, 3, col));
    desk.typed(" é.");
    desk.pass(100)?;
    Ok(desk)
}

impl Desk {
    pub(super) fn runs(&mut self, command: CommandId) -> Check {
        self.rt.update(move |win, tx| {
            _ = super::super::carry(win, tx, command, &Target::App);
        });
        self.pass(300)
    }

    /// Scrolls the row over a phone's keyboard as far as `key`.
    fn key_in_reach(&mut self, key: &'static str) -> Check {
        self.rt
            .update(move |_, tx| tx.scroll_center_in("code-0.keys", key));
        self.pass(500)
    }

    fn line(&self, n: usize) -> &str {
        self.text().lines().nth(n - 1).unwrap_or_default()
    }

    /// Where the warned word is drawn while the file is typed into.
    fn over_word(&self) -> Result<(f32, f32), Box<dyn std::error::Error>> {
        let whole = self.text();
        let head: usize = whole
            .split_inclusive('\n')
            .take(LINE - 1)
            .map(str::len)
            .sum();
        let at = head
            + whole
                .get(head..)
                .and_then(|rest| rest.find(WORD))
                .ok_or("no word")?
            + 1;
        let [x, y, w, h] = self.rect("code-0.edit").ok_or("no text")?;
        let (mut down, mut across) = (y + 2.0, x + 2.0);
        while down < y + h {
            while across < x + w {
                let hit = self.rt.text_at_in("code-0.edit", across, down, false);
                if hit.is_some_and(|hit| hit.key() == Some(TEXT) && hit.offset() == at) {
                    return Ok((across, down + 4.0));
                }
                across += 3.0;
            }
            (down, across) = (down + 6.0, x + 2.0);
        }
        Err("the word is not drawn".into())
    }

    /// Whether what is keyed `key` lies clear of the line the help hangs from.
    fn clear(&self, key: &str) -> bool {
        let Some([_, y, _, h]) = self.rect(key) else {
            return false;
        };
        let Some([_, line, _, tall]) = self.rect("code-0.mark") else {
            return false;
        };
        y >= line + tall - 0.5 || y + h <= line + 0.5
    }
}

/// Dies with a list that takes Enter or Tab before anything is chosen, that covers the line being
/// typed, or that puts its words in the wrong place after a letter that is two bytes.
#[test]
fn enter_is_a_new_line_until_a_completion_is_chosen() -> Check {
    let mut desk = offered(&["take", "tally"])?;
    assert!(
        desk.rect("code-0.offer").is_some(),
        "{:?}",
        desk.host.code_asks
    );
    assert!(desk.clear("code-0.offer"));
    let lines = desk.text().lines().count();
    press(&mut desk.rt, Key::Enter, false);
    desk.pass(100)?;
    assert_eq!(
        desk.text().lines().count(),
        lines + 1,
        "Enter ends the line"
    );
    assert!(desk.line(3).ends_with(" é."), "{}", desk.line(3));
    assert!(desk.rect("code-0.offer").is_none(), "and closes the list");

    let mut desk = offered(&["take", "tally"])?;
    press(&mut desk.rt, Key::Tab, false);
    desk.pass(100)?;
    let line = desk.line(3);
    assert!(
        line.ends_with(' ') && line.trim_end().ends_with(" é."),
        "{line:?}"
    );

    for taken in [Key::Enter, Key::Tab] {
        let mut desk = offered(&["take", "tally"])?;
        desk.typed("t");
        press(&mut desk.rt, Key::Down, false);
        press(&mut desk.rt, Key::Down, false);
        press(&mut desk.rt, taken, false);
        // The next keys come before any frame, as a quick typist's do.
        desk.typed("()");
        press(&mut desk.rt, Key::Enter, false);
        desk.typed(";");
        desk.pass(100)?;
        assert!(desk.line(3).ends_with(" é.tally()"), "{}", desk.line(3));
        assert_eq!(desk.line(4).trim(), ";", "{}", desk.text());
        assert!(desk.rect("code-0.offer").is_none());
        desk.tap("code-0.undo")?;
        desk.tap("code-0.undo")?;
    }
    Ok(())
}

/// Dies with an Esc that shuts the file or its find bar while a list lies over it.
#[test]
fn escape_closes_the_list_and_nothing_else() -> Check {
    let mut desk = offered(&["take", "tally"])?;
    press(&mut desk.rt, Key::Escape, false);
    desk.pass(100)?;
    assert!(desk.rect("code-0.offer").is_none());
    desk.typed("x");
    assert!(
        desk.line(3).ends_with(" é.x"),
        "still typing: {}",
        desk.line(3)
    );
    Ok(())
}

/// Dies with rows left out in silence, at the limit and one past it.
#[test]
fn a_long_list_says_what_it_leaves_out() -> Check {
    for (n, said) in [(MOST, false), (MOST + 1, true)] {
        let names: Vec<String> = (0..n).map(|n| format!("take_{n}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let desk = offered(&names)?;
        let cut = format!("[…] {MOST} of {n} completions shown (limit {MOST}); type more");
        assert_eq!(desk.says(&cut), said, "{n}");
    }
    Ok(())
}

/// Dies with the call's parts over the line being typed, or the wrong part in bright.
#[test]
fn a_call_shows_its_parts_above_the_line() -> Check {
    let mut desk = Desk::open(|_, host| {
        host.find("diagnostics", "[]");
        host.find(
            "signature",
            r#"[{"text":"fn take(é: u32, n: u32)","mark":[16,22]}]"#,
        );
    })?;
    desk.press_line(9)?;
    desk.typed("take(1,");
    desk.pass(100)?;
    assert!(
        desk.says("fn take(é: u32, n: u32)"),
        "{:?}",
        desk.host.code_asks
    );
    let [_, y, _, h] = desk.rect("code-0.call").ok_or("no parts")?;
    let [_, line, ..] = desk.rect("code-0.mark").ok_or("no caret")?;
    assert!(
        y + h <= line + 0.5,
        "{y} and {h} high reach the line at {line}"
    );
    desk.typed(")");
    desk.pass(100)?;
    assert!(desk.rect("code-0.call").is_none());
    Ok(())
}

/// Dies with a rename that needs the old name typed again, or that cannot be taken back.
#[test]
fn a_rename_starts_from_the_name_and_is_one_step_to_undo() -> Check {
    let text = "// é\nlet é = 1; é\n";
    let mut desk = Desk::open(|hub, host| {
        let row = Row::new(format!("file:{FILE}")).text("text", text);
        step(&mut hub.model, Msg::Feed(FILES, FeedEvent::Upsert(row)));
        host.yi_writes(&mut hub.model, text);
        let edit = |at: (usize, usize)| {
            let at = span(2, at);
            format!(r#"{{"path":"{FILE}","at":{at},"put":"total"}}"#)
        };
        let edits = format!("{},{}", edit((5, 6)), edit((12, 13)));
        host.find("diagnostics", "[]");
        host.find(
            "rename",
            &format!(r#"[{{"text":"total","edits":[{edits}]}}]"#),
        );
    })?;
    desk.press_line(2)?;
    let was = desk.text().to_owned();
    desk.runs(lsp::RENAME)?;
    let field = super::super::filled(SCENE_PANE);
    let words = desk
        .rt
        .state
        .edits
        .get(&field)
        .map(|edit| edit.text.clone());
    assert_eq!(words.as_deref(), Some("é"), "{:?}", desk.host.code_asks);
    assert_eq!(desk.off("code-0.help.rename"), None);
    press(&mut desk.rt, Key::Backspace, false);
    desk.pass(50)?;
    let off = "Rename: Type a new name first";
    assert_eq!(desk.off("code-0.help.rename").as_deref(), Some(off));
    desk.typed("total");
    let words = desk.rt.state.edits.get(&field).map(|edit| &*edit.text);
    assert_eq!(
        words,
        Some("total"),
        "the old name goes as the new one is typed"
    );
    press(&mut desk.rt, Key::Enter, false);
    desk.pass(200)?;
    assert_eq!(desk.line(2), "let total = 1; total");
    assert!(desk.rect("code-0.help").is_none(), "the bar goes");
    desk.tap("code-0.undo")?;
    assert_eq!(desk.text(), was, "one step takes it back");
    Ok(())
}

/// Dies with a rename over two files made before it is seen, with a line left out that is sent
/// all the same, or with no way back once it is made.
#[test]
fn a_rename_over_two_files_is_seen_line_by_line_first() -> Check {
    let mut desk = Desk::open(|_, host| {
        let file = |path: &str, line: usize, at: usize| {
            format!(
                r#"{{"path":"{path}","hash":"h","hits":[{{"line":{line},"at":{at},"text":"let é = 1;","ranges":[{{"at":{},"cut":2,"put":"total"}}]}}]}}"#,
                at + 4
            )
        };
        let files = [file(FILE, 2, 0), file("src/menü.rs", 7, 90)].join(",");
        host.find("diagnostics", "[]");
        host.find(
            "rename",
            &format!(r#"[{{"text":"total","files":[{files}]}}]"#),
        );
        let made = |path: &str| format!(r#"{{"path":"{path}","state":"made","edits":1}}"#);
        let undo = r#"[{"path":"src/menü.rs","hash":"n","edits":[]}]"#;
        let made = made("src/menü.rs");
        host.find("edits", &format!(r#"{{"files":[{made}],"undo":{undo}}}"#));
    })?;
    let [x, y, _, h] = desk.rect("code-0.row.L3").ok_or("no line")?;
    let wide = rune::text::advance("m", yd_ui::theme::look::CODE_LINE);
    desk.press_at(x + wide * 8.2, y + h / 2.0)?;
    let was = desk.text().to_owned();
    desk.runs(lsp::RENAME)?;
    desk.typed("total");
    press(&mut desk.rt, Key::Enter, false);
    desk.pass(200)?;
    assert_eq!(desk.text(), was, "nothing is made unseen");
    assert!(desk.says("2 of 2 in 2 files · space leaves one out"));
    assert!(desk.says("src/menü.rs"));

    press(&mut desk.rt, Key::Down, false);
    press(&mut desk.rt, Key::Text(" ".into()), false);
    desk.pass(50)?;
    assert!(desk.says("1 of 2 in 1 file"));
    press(&mut desk.rt, Key::Enter, false);
    desk.pass(200)?;
    assert_eq!(
        desk.asked("edits src/menü.rs:94"),
        1,
        "{:?}",
        desk.host.code_asks
    );
    assert!(desk.says("Renamed 1 in 1 file"));
    assert!(desk.rect("code-0.found.make").is_none(), "it is made once");
    desk.tap("code-0.found.undo")?;
    desk.pass(100)?;
    assert_eq!(desk.asked("edits"), 2, "{:?}", desk.host.code_asks);
    press(&mut desk.rt, Key::Escape, false);
    desk.pass(50)?;
    assert!(!desk.says("Changes"));
    Ok(())
}

/// Dies with a fix over two files made by the Enter that chose it from the list being held.
#[test]
fn a_held_enter_in_the_fixes_does_not_make_the_change_it_opens() -> Check {
    let mut desk = super::warned()?;
    let file = |path: &str| {
        format!(
            r#"{{"path":"{path}","hash":"h","hits":[{{"line":2,"at":0,"text":"let é = 1;","ranges":[{{"at":4,"cut":2,"put":"total"}}]}}]}}"#
        )
    };
    let files = [file("src/a.rs"), file("src/menü.rs")].join(",");
    let fixes = format!(
        r#"[{{"text":"Rename é","files":[{files}]}},{{"text":"Rename ü","files":[{files}]}}]"#
    );
    desk.host.find("codeActions", &fixes);
    desk.press_line(u32::try_from(LINE)?)?;
    desk.runs(lsp::QUICK_FIX)?;
    desk.pass(200)?;
    assert!(desk.says("Rename é"), "{:?}", desk.host.code_asks);
    let down = |desk: &mut Desk, pressed: bool, repeat: bool| {
        let mods = Mods::default();
        let physical = PhysicalInput::Key {
            key: rune::PhysicalKeyCode::Enter,
            mods,
            pressed,
            repeat,
            text: None,
            consumed_mods: Mods::default(),
        };
        let key = rune::KeyEvent {
            key: Key::Enter,
            mods,
        };
        desk.rt.physical_key_input(physical, key, None);
    };
    down(&mut desk, true, false);
    for _ in 0..20 {
        desk.pass(50)?;
        down(&mut desk, true, true);
    }
    desk.pass(200)?;
    assert!(desk.says("2 of 2 in 2 files"));
    assert_eq!(desk.asked("edits"), 0, "{:?}", desk.host.code_asks);
    down(&mut desk, false, false);
    down(&mut desk, true, false);
    desk.pass(200)?;
    assert_eq!(desk.asked("edits"), 1, "a new press makes it");
    Ok(())
}

/// Dies with an outline whose keys do not go to the row, or that says no more of a cut list.
#[test]
fn the_outline_goes_to_a_row_with_the_keys() -> Check {
    let mut desk = Desk::open(|_, host| {
        let row = |name: &str, line: usize, depth: usize| {
            let at = span(line, (1, 4));
            format!(
                r#"{{"path":"{FILE}","at":{at},"text":"{name}","kind":"function","depth":{depth}}}"#
            )
        };
        let rows = format!("[{},{}]", row("Bucket", 5, 0), row("take", 12, 1));
        let whole = format!(r#"{{"items":{rows},"total":900}}"#);
        host.find("diagnostics", "[]");
        host.find("outline", &whole);
    })?;
    desk.press_line(3)?;
    desk.runs(lsp::OUTLINE)?;
    assert!(
        desk.says("Outline") && desk.says("Bucket"),
        "{:?}",
        desk.host.code_asks
    );
    assert!(desk.says("[…] 2 of 900 symbols shown (limit 2)"));
    press(&mut desk.rt, Key::Down, false);
    press(&mut desk.rt, Key::Enter, false);
    desk.pass(200)?;
    assert!(desk.rect("code-0.found").is_none(), "taken, so it goes");
    let edit = desk.rt.state.edits.get(&super::super::text_of(SCENE_PANE));
    let edit = edit.ok_or("no text")?;
    let before = edit.text.get(..edit.focus).unwrap_or_default();
    assert_eq!(before.matches('\n').count(), 11, "line 12");
    desk.typed("x");
    assert!(desk.line(12).starts_with('x'), "and it is typed into");
    Ok(())
}

/// Dies with a list that opens after its field was closed, or a symbol that opens no file.
#[test]
fn a_symbol_is_looked_for_as_its_name_is_typed() -> Check {
    let mut desk = Desk::open(|_, host| host.find("diagnostics", "[]"))?;
    desk.press_line(3)?;
    desk.runs(lsp::SYMBOLS)?;
    let place = span(9, (1, 4));
    let place = format!(r#"[{{"path":"src/routes/upload.rs","at":{place},"text":"upload"}}]"#);
    desk.host.find("symbols", &place);
    desk.typed("up");
    press(&mut desk.rt, Key::Escape, false);
    desk.pass(1_500)?;
    assert!(desk.rect("code-0.help").is_none());
    assert!(
        desk.rect("code-0.found").is_none(),
        "nobody waits for it now"
    );
    desk.runs(lsp::SYMBOLS)?;
    desk.typed("up");
    desk.pass(100)?;
    assert!(
        desk.says("src/routes/upload.rs:9"),
        "{:?}",
        desk.host.code_asks
    );
    press(&mut desk.rt, Key::Enter, false);
    desk.pass(200)?;
    let hub = desk.rt.state.hub.try_borrow()?;
    assert_eq!(
        shown_path(&hub.model, SCENE_PANE),
        Some("src/routes/upload.rs")
    );
    Ok(())
}

/// Dies with a question that comes back once it was answered, here or in another app.
#[test]
fn the_folder_is_asked_about_until_someone_answers() -> Check {
    let unasked = r#"{"items":[],"trust":"unasked"}"#;
    let mut desk = Desk::open(|_, host| host.find("diagnostics", unasked))?;
    assert!(desk.says(yd_core::reduce::langs::MAY_IT_RUN));
    desk.host
        .find("trust", r#"{"items":[],"trust":"restricted"}"#);
    desk.host.find("diagnostics", "[]");
    desk.tap("code-0.trust.no")?;
    desk.pass(300)?;
    assert_eq!(desk.asked("trust"), 1);
    assert!(desk.rect("code-0.trust").is_none());
    Ok(())
}

/// Dies with a card that goes away as the pointer reaches for its links while typing.
#[test]
fn the_card_waits_for_the_pointer_while_typing() -> Check {
    let mut desk = super::warned()?;
    desk.press_line(3)?;
    desk.runs(lsp::EXPLAIN)?;
    assert!(desk.says("The bucket itself."), "{:?}", desk.host.code_asks);
    assert!(desk.clear("code-0.hover"));
    desk.typed("x");
    desk.pass(100)?;
    assert!(desk.rect("code-0.hover").is_none(), "a key goes on");
    let (x, y) = desk.over_word()?;
    desk.rt.pointer_move(x, y);
    desk.pass(600)?;
    let [x, y, w, h] = desk.rect("code-0.hover").ok_or("no card at the pointer")?;
    assert!(desk.says("The bucket itself."), "{:?}", desk.host.code_asks);
    desk.rt.pointer_move(x + w / 2.0, y + h / 2.0);
    desk.pass(600)?;
    assert!(
        desk.rect("code-0.hover").is_some(),
        "it stays under the pointer"
    );
    desk.rt.pointer_move(1.0, 1.0);
    desk.pass(600)?;
    assert!(desk.rect("code-0.hover").is_none());
    Ok(())
}

/// Dies with ⌘ on a name adding a caret in place of going to it.
#[test]
fn a_command_click_goes_to_the_name_while_typing() -> Check {
    let mut desk = super::warned()?;
    desk.press_line(3)?;
    let (x, y) = desk.over_word()?;
    let cmd = Mods {
        cmd: true,
        logo: cfg!(target_os = "macos"),
        ctrl: !cfg!(target_os = "macos"),
        ..Mods::default()
    };
    desk.rt.physical_input(PhysicalInput::Modifiers(cmd));
    desk.press_at(x, y)?;
    desk.pass(300)?;
    let hub = desk.rt.state.hub.try_borrow()?;
    let shown = shown_path(&hub.model, SCENE_PANE);
    assert_eq!(
        shown,
        Some("src/routes/upload.rs"),
        "{:?}",
        desk.host.code_asks
    );
    Ok(())
}

/// Dies with a phone whose list hides the text, whose words cannot be put in with a finger, or
/// that leaves some out in silence.
#[test]
fn a_phone_offers_the_words_over_its_keyboard() -> Check {
    let theme = Hub::new(&[], Vec::new()).try_borrow()?.model.tokens.clone();
    let small = phone(theme.clone(), 1.0);
    let k = zoom(&small);
    for (tokens, k) in [(wide(theme, 1.0), 1.0), (small, k)] {
        for (n, said) in [(CHIPS, false), (CHIPS + 1, true)] {
            let tokens = tokens.clone();
            let size = (375.0 / k, 700.0 / k);
            let mut desk = Desk::sized(size, |hub, host| {
                hub.model.tokens = tokens;
                host.find("diagnostics", "[]");
            })?;
            desk.finger_line(1)?;
            desk.press_at(200.0 / k, 300.0 / k)?;
            assert!(desk.rect("code-0.keys.tab").is_some());
            let edit = desk.rt.state.edits.get(&super::super::text_of(SCENE_PANE));
            let head = edit.and_then(|edit| edit.text.get(..edit.focus));
            let head = head.unwrap_or_default();
            let (line, col) = (
                head.matches('\n').count() + 1,
                head.rsplit('\n').next().unwrap_or_default().chars().count() + 3,
            );
            let names: Vec<String> = (0..n).map(|n| format!("take_{n}")).collect();
            desk.host.find("completion", &offers(&names, line, col));
            desk.typed("é.");
            desk.pass(100)?;
            assert!(desk.rect("code-0.offer").is_none(), "nothing over the text");
            assert!(
                desk.rect("code-0.keys.tab").is_none(),
                "in place of the keys"
            );
            let cut = format!("[…] {CHIPS} of {n} completions shown (limit {CHIPS}); type more");
            assert_eq!(desk.says(&cut), said);
            let [_, _, _, h] = desk.rect("code-0.keys.offer-0").ok_or("no word")?;
            assert!(h * k >= 43.9, "{h} is short for a finger");
            desk.tap("code-0.keys.offer-0")?;
            assert!(desk.text().contains("é.take_0"), "{}", desk.line(line));
            assert!(desk.rect("code-0.keys.tab").is_some(), "the keys come back");
            desk.typed(".");
            desk.pass(100)?;
            desk.tap("code-0.keys.shut")?;
            assert!(desk.rect("code-0.keys.tab").is_some(), "closed by a finger");
            desk.key_in_reach("code-0.keys.complete")?;
            desk.tap("code-0.keys.complete")?;
            assert!(desk.rect("code-0.keys.offer-0").is_some(), "and asked for");
            desk.tap("code-0.keys.shut")?;
            desk.key_in_reach("code-0.keys.problems")?;
            desk.tap("code-0.keys.problems")?;
            assert!(desk.says("No problems in this file."));
        }
    }
    Ok(())
}

/// Dies with completions a person cannot ask for again once the list was closed.
#[test]
fn completions_come_back_when_asked_for() -> Check {
    let mut desk = offered(&["take"])?;
    press(&mut desk.rt, Key::Escape, false);
    desk.pass(100)?;
    assert!(desk.rect("code-0.offer").is_none());
    desk.runs(lsp::COMPLETE)?;
    assert!(desk.rect("code-0.offer").is_some());
    Ok(())
}

/// Dies with a completion put in at one caret of two, over the words of the other.
#[test]
fn two_carets_are_offered_no_completion() -> Check {
    let mut desk = offered(&["take", "tally"])?;
    let was = desk.text().to_owned();
    let edits = &mut desk.rt.state.edits;
    let edit = edits.get_mut(&super::super::text_of(SCENE_PANE));
    let edit = edit.ok_or("no text")?;
    let nine: usize = edit.text.split_inclusive('\n').take(8).map(str::len).sum();
    edit.add_caret(nine);
    desk.typed("t");
    press(&mut desk.rt, Key::Down, false);
    desk.pass(100)?;
    assert!(desk.rect("code-0.offer").is_none());
    desk.runs(lsp::COMPLETE)?;
    assert!(desk.rect("code-0.offer").is_none(), "nor by hand");
    let many = Some("There is more than one caret");
    assert_eq!(desk.why(lsp::COMPLETE, &Target::App)?, many);
    assert_eq!(desk.text().lines().count(), was.lines().count());
    assert!(desk.line(3).ends_with(" é.t"), "{}", desk.line(3));
    assert!(desk.line(9).starts_with('t'), "{}", desk.line(9));
    Ok(())
}

/// Dies with a row of language help that can be picked and does nothing.
#[test]
fn a_question_that_cannot_be_asked_now_says_why() -> Check {
    let mut desk = Desk::open(|_, host| host.find("diagnostics", "[]"))?;
    let of = |path: &str| -> Result<Target, Box<dyn std::error::Error>> {
        let line = Address::new(Kind::Lines, path)?.part("L3");
        Ok(Target::Thing(line))
    };
    for (command, target, says) in [
        (
            lsp::EXPLAIN,
            Target::App,
            Some("Put the caret in a line first"),
        ),
        (lsp::OUTLINE, Target::App, None),
        (lsp::EXPLAIN, of(FILE)?, Some("No name was pressed")),
        (lsp::OUTLINE, of(FILE)?, None),
        (
            lsp::OUTLINE,
            of("src/other.rs")?,
            Some("Open the file first"),
        ),
    ] {
        assert_eq!(desk.why(command, &target)?, says, "{command:?} {target:?}");
    }
    desk.press_line(3)?;
    assert_eq!(desk.why(lsp::EXPLAIN, &Target::App)?, None);
    Ok(())
}

/// Dies with a fix made at a place that moved while its row was still shown.
#[test]
fn a_list_of_fixes_goes_as_the_text_is_typed_into() -> Check {
    let mut desk = super::warned()?;
    desk.press_line(LINE.try_into()?)?;
    let (x, y) = desk.over_word()?;
    desk.press_at(x, y)?;
    desk.runs(lsp::QUICK_FIX)?;
    assert!(desk.rect("code-0.found.0").is_some());
    desk.host.finds.remove("codeActions");
    desk.press_at(x + 60.0, y)?;
    desk.typed("x");
    desk.pass(50)?;
    assert!(desk.rect("code-0.found").is_none());
    Ok(())
}

/// Dies with a card that runs past the pane, or whose links go out of reach under its words.
#[test]
fn a_long_card_scrolls_over_its_links() -> Check {
    let mut desk = Desk::open(|_, host| {
        let docs: Vec<String> = (0..150)
            .map(|n| format!("Paragraph {n} é of the docs."))
            .collect();
        host.find("diagnostics", "[]");
        host.find(
            "hover",
            &format!(r#"[{{"text":"{}"}}]"#, docs.join("\\n\\n")),
        );
    })?;
    desk.press_line(3)?;
    desk.runs(lsp::EXPLAIN)?;
    let [_, y, _, h] = desk.rect("code-0.hover").ok_or("no card")?;
    let [_, link, _, tall] = desk
        .rect("code-0.hover.link-definition")
        .ok_or("no links")?;
    assert!(h < 260.0, "{h} high");
    assert!(link > y && link + tall <= y + h, "the links stay");
    assert!(desk.says("Paragraph 149"), "nothing is cut");
    Ok(())
}

/// Dies with a chosen completion's notes cut after their first paragraph in silence.
#[test]
fn a_completions_notes_are_whole() -> Check {
    let mut desk = Desk::open(|_, host| {
        let item = r#"[{"text":"take","docs":"Takes one.\n\nNever more, é."}]"#;
        host.find("diagnostics", "[]");
        host.find("completion", item);
    })?;
    desk.press_line(3)?;
    desk.typed(" é.");
    desk.pass(100)?;
    press(&mut desk.rt, Key::Down, false);
    desk.pass(50)?;
    assert!(desk.says("Never more, é."), "{:?}", desk.host.code_asks);
    Ok(())
}

/// Dies with a file whose problems a person without the Problems panel can only find by reading.
#[test]
fn the_files_problems_are_a_list_to_go_through() -> Check {
    let mut desk = super::warned()?;
    desk.press_line(3)?;
    desk.runs(lsp::PROBLEMS)?;
    assert!(desk.says("Problems") && desk.says("this can panic"));
    press(&mut desk.rt, Key::Enter, false);
    desk.pass(200)?;
    desk.typed("x");
    assert!(desk.line(LINE).contains("xself"), "{}", desk.line(LINE));
    Ok(())
}

/// Dies with a file said to have no problems by a server that never answered about it.
#[test]
fn a_file_no_server_has_answered_about_is_still_being_checked() -> Check {
    let mut desk = Desk::open(|_, host| _ = host.finds.remove("diagnostics"))?;
    desk.press_line(3)?;
    desk.runs(lsp::PROBLEMS)?;
    assert!(desk.says("Still checking this file."));
    assert!(!desk.says("No problems in this file."));
    Ok(())
}

/// Dies with a trust question that does not say what this machine cannot hold back, or gives a
/// word on something else as such a limit.
#[test]
fn the_question_about_a_folder_says_what_the_machine_cannot_hold() -> Check {
    let says = r#"{"items":[],"trust":"unasked","lacks":"no sandbox","note":"still checking"}"#;
    let desk = Desk::open(|_, host| host.find("diagnostics", says))?;
    let all = desk.rt.elements();
    let [_, y, _, h] = desk.rect("code-0.trust").ok_or("no question")?;
    let under = |e: &&rune::ElementInfo| e.rect[1] >= y && e.rect[1] < y + h;
    let said: Vec<&str> = (all.iter().filter(under))
        .filter_map(|e| e.text.as_deref())
        .collect();
    assert!(said.contains(&"no sandbox"), "{said:?}");
    assert!(!said.contains(&"still checking"), "{said:?}");
    Ok(())
}
