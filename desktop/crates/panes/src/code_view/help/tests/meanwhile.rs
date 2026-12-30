//! What a person would notice when something else happened in the file, or under the pointer,
//! between a question and its answer.

use rune::{Ime, Key};
use yd_core::address::uri::Address;
use yd_core::command::table::Target;
use yd_core::command::tools::lsp;
use yd_core::feed::{FILES, FeedEvent, LSP};
use yd_core::ids::{Millis, ThreadId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::{Msg, step};
use yd_core::reduce::threads::Thread;
use yd_core::row::{Dot, Row, Value};
use yd_core::wire::event::WireEvent;
use yd_ui::grid_view::view::open_here;
use yd_ui::pane::SCENE_PANE;
use yd_ui::shown;
use yd_ui::theme::scale::{phone, wide, zoom};
use yd_ui::win::{Hub, dispatch};

use super::super::super::edit::tests::Desk;
use super::super::super::edit::{CARET, FIND, carry, undo};
use super::super::super::find::{query_of, swap_of};
use super::{Check, FILE, LINE, WORD, cols, press, span, warned};

/// A desk on `text`, whose server has nothing against it.
fn on(text: &str, hints: &str) -> Result<Desk, Box<dyn std::error::Error>> {
    Desk::open(|hub, host| {
        let row = Row::new(format!("file:{FILE}")).text("text", text);
        step(&mut hub.model, Msg::Feed(FILES, FeedEvent::Upsert(row)));
        host.yi_writes(&mut hub.model, text);
        host.find("diagnostics", "[]");
        host.find("hints", hints);
    })
}

impl Desk {
    /// A finger's tap, which leaves an input method's letters as they are.
    fn touch(&mut self, key: &str) -> Check {
        let [x, y, w, h] = self.rect(key).ok_or("no such key")?;
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        self.rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
        self.rt.touch(1, rune::TouchPhase::Ended, x, y, 0.05);
        self.pass(100)
    }

    /// Another app types: the draft moves and the file on disk does not.
    fn elsewhere(&mut self, text: &str) -> Check {
        text.clone_into(&mut self.host.text);
        let disk = self.host.disk.clone();
        self.yi_writes(&disk)
    }

    /// The window shows another chat, of the folder `cwd`.
    fn next_chat(&mut self, cwd: &str) -> Check {
        let id = ThreadId::new("другой");
        let hub = self.rt.state.hub.clone();
        let mut hub = hub.try_borrow_mut()?;
        let mut thread = Thread::new(id.clone());
        cwd.clone_into(&mut thread.cwd);
        hub.model.wire.threads.insert(id.clone(), thread);
        shown::pick(&mut hub, WindowId(0), id);
        drop(hub);
        self.pass(700)
    }

    fn opens(&mut self, path: &'static str) -> Check {
        self.rt.update(move |win, tx| {
            if let Ok(file) = Address::new(Kind::Lines, path) {
                open_here(win, tx, file.part("L1".to_owned()));
            }
        });
        self.pass(700)
    }

    fn before_the_caret(&self) -> &str {
        let edit = self.rt.state.edits.get(&super::super::text_of(SCENE_PANE));
        let head = edit.and_then(|edit| edit.text.get(..edit.focus));
        head.unwrap_or_default()
            .rsplit('\n')
            .next()
            .unwrap_or_default()
    }

    /// Moves the pointer to the middle of `key` as a hand does, never leaping.
    fn reaches(
        &mut self,
        from: (f32, f32),
        key: &str,
    ) -> Result<(f32, f32), Box<dyn std::error::Error>> {
        let [x, y, w, h] = self.rect(key).ok_or("nothing to reach")?;
        let to = (x + w / 2.0, y + h / 2.0);
        for n in 1..=30_u8 {
            let part = f32::from(n) / 30.0;
            let at = |from: f32, to: f32| from + (to - from) * part;
            self.rt.pointer_move(at(from.0, to.0), at(from.1, to.1));
            self.pass(16)?;
        }
        self.pass(600)?;
        Ok(to)
    }
}

const TWO: &str = "fn a() {\n    let one = 1;\n    let two = é;\n}\n";

/// Dies with the name on the line above renamed, once another app added a line while the new name
/// was typed, or with a word renamed that is no longer the one asked about.
#[test]
fn a_rename_keeps_to_its_word_while_another_app_types() -> Check {
    for (theirs, asked) in [
        (
            TWO.replace("{\n", "{\n    let zero = 0;\n"),
            Some("rename 4:9"),
        ),
        (TWO.replace("two", "other"), None),
    ] {
        let mut desk = on(TWO, "[]")?;
        let [x, y, _, h] = desk.rect("code-0.row.L3").ok_or("no line")?;
        let wide = rune::text::advance("m", yd_ui::theme::look::CODE_LINE);
        desk.press_at(x + wide * 9.2, y + h / 2.0)?;
        desk.runs(lsp::RENAME)?;
        desk.elsewhere(&theirs)?;
        desk.typed("total");
        press(&mut desk.rt, Key::Enter, false);
        desk.pass(100)?;
        assert_eq!(
            desk.asked("rename"),
            usize::from(asked.is_some()),
            "{:?}",
            desk.host.code_asks
        );
        if let Some(asked) = asked {
            assert_eq!(desk.asked(asked), 1, "{:?}", desk.host.code_asks);
        }
        let said = desk.says("The text changed meanwhile. Ask again.");
        assert_eq!(said, asked.is_none());
        assert_eq!(desk.text(), theirs);
    }
    Ok(())
}

/// Dies with a field for a new name opened where no name is, whose Enter renames the word a rename
/// was given up on.
#[test]
fn a_rename_where_no_name_is_opens_nothing_and_says_so() -> Check {
    let mut desk = on(TWO, "[]")?;
    let wide = rune::text::advance("m", yd_ui::theme::look::CODE_LINE);
    let [x, y, _, h] = desk.rect("code-0.row.L3").ok_or("no line")?;
    desk.press_at(x + wide * 9.2, y + h / 2.0)?;
    desk.runs(lsp::RENAME)?;
    assert!(desk.rect("code-0.help.field").is_some());
    press(&mut desk.rt, Key::Escape, false);
    desk.pass(100)?;
    assert!(desk.rect("code-0.help.field").is_none(), "Escape");
    // Home stands before `let`, and one step on there are blanks on both sides.
    press(&mut desk.rt, Key::Home, false);
    press(&mut desk.rt, Key::Left, false);
    desk.pass(50)?;
    desk.runs(lsp::RENAME)?;
    assert!(desk.rect("code-0.help.field").is_none());
    assert!(desk.says("Put the cursor on a name to rename it."));
    press(&mut desk.rt, Key::Left, false);
    desk.pass(100)?;
    assert!(!desk.says("Put the cursor on a name to rename it."));
    assert_eq!(desk.asked("rename"), 0, "{:?}", desk.host.code_asks);
    Ok(())
}

/// Dies with another app's line taken out of the draft by a format that came while a different
/// file showed.
#[test]
fn a_format_answered_away_never_goes_over_newer_words() -> Check {
    let mut desk = Desk::open(|_, host| {
        host.find("diagnostics", "[]");
        let at = span(1, (1, 1));
        let edit = format!(r#"{{"path":"{FILE}","at":{at},"put":"// neat\n"}}"#);
        host.find("format", &format!(r#"[{{"text":"","edits":[{edit}]}}]"#));
    })?;
    desk.press_line(3)?;
    desk.typed(" ");
    desk.pass(700)?;
    desk.rt.update(|win, tx| {
        _ = super::super::carry(win, tx, lsp::FORMAT, &Target::App);
    });
    desk.opens("src/routes/upload.rs")?;
    assert!(desk.host.text.starts_with("// neat\n"), "it is made there");
    let theirs = format!("// é theirs\n{}", desk.host.text);
    desk.elsewhere(&theirs)?;
    desk.pass(500)?;
    desk.opens(FILE)?;
    desk.pass(700)?;
    assert_eq!(desk.host.text, theirs);
    assert_eq!(desk.text(), theirs);
    Ok(())
}

const MAIN: &str = "fn main() {}\n// é\nmain();\n";

impl Desk {
    /// The answer of the server to what was asked last: the name on the first line.
    fn late(&mut self) -> Check {
        let at = r#"{"line": 1, "col": 4, "endLine": 1, "endCol": 8}"#;
        let place = format!(r#"[{{"path": "{FILE}", "at": {at}, "text": "fn main() {{}}"}}]"#);
        let hub = self.rt.state.hub.clone();
        self.host.late(&mut hub.try_borrow_mut()?.model, &place);
        self.pass(300)
    }

    fn edit(&mut self) -> Result<&mut rune::TextEdit, Box<dyn std::error::Error>> {
        let edit = self
            .rt
            .state
            .edits
            .get_mut(&super::super::text_of(SCENE_PANE));
        Ok(edit.ok_or("no editor")?)
    }
}

/// Dies with an answer that moves the caret, or takes the keys, of a person who went on typing,
/// pressed Escape or went to another field since: `fn ZZmain() {`.
#[test]
fn an_answer_that_comes_late_takes_neither_the_caret_nor_the_keys() -> Check {
    for command in [
        lsp::DEFINITION,
        lsp::REFERENCES,
        lsp::OUTLINE,
        lsp::QUICK_FIX,
    ] {
        for (typed, then) in [(" // typing", None), ("", Some(Key::Escape))] {
            let mut desk = on(MAIN, "[]")?;
            desk.press_line(3)?;
            desk.runs(command)?;
            desk.typed(typed);
            if let Some(key) = then {
                press(&mut desk.rt, key, false);
            }
            desk.pass(100)?;
            desk.late()?;
            assert!(desk.rect("code-0.found").is_none(), "{command:?} {typed}");
            desk.typed("ZZ");
            assert_eq!(
                desk.text(),
                MAIN.replace("();\n", &format!("();{typed}ZZ\n"))
            );
        }
        // The keys are in another field when it comes.
        let mut desk = on(MAIN, "[]")?;
        desk.press_line(3)?;
        desk.runs(command)?;
        desk.rt
            .update(|win, tx| _ = carry(win, tx, FIND, &Target::App));
        desk.pass(200)?;
        desk.late()?;
        desk.typed("QQ");
        let words = desk.rt.state.edits.get(&query_of(SCENE_PANE));
        assert_eq!(
            words.map(|edit| edit.text.as_str()),
            Some("QQ"),
            "{command:?}"
        );
        assert!(desk.rect("code-0.found").is_none(), "{command:?}");
        assert_eq!(desk.text(), MAIN);
    }
    Ok(())
}

/// Dies with a list that opens over a file long after it was asked for, as the person comes back
/// to it from another.
#[test]
fn what_was_found_while_another_file_showed_does_not_open_later() -> Check {
    let mut desk = on(MAIN, "[]")?;
    desk.press_line(3)?;
    desk.runs(lsp::REFERENCES)?;
    desk.opens("src/routes/upload.rs")?;
    desk.late()?;
    desk.opens(FILE)?;
    desk.pass(700)?;
    assert!(desk.rect("code-0.found").is_none());
    Ok(())
}

/// Dies with an answer that never comes: the caret put down with the question was told after it,
/// another app typed, or the menu it was picked from had the keyboard.
#[test]
fn a_question_outlives_its_own_press_and_what_others_type() -> Check {
    let shows = |desk: &mut Desk| -> Check {
        desk.late()?;
        desk.typed("ZZ");
        assert!(desk.text().contains("fn ZZmain"), "{}", desk.text());
        Ok(())
    };
    // ⌘ on a name of a line the caret is not on.
    let mut desk = on(MAIN, "[]")?;
    desk.host.find("hover", "[]");
    desk.press_line(1)?;
    let at = desk.over(MAIN.rfind("ain").ok_or("no name")?)?;
    let held = rune::Mods {
        cmd: true,
        logo: cfg!(target_os = "macos"),
        ctrl: !cfg!(target_os = "macos"),
        ..rune::Mods::default()
    };
    desk.rt.physical_input(rune::PhysicalInput::Modifiers(held));
    desk.press_at(at.0, at.1)?;
    desk.pass(300)?;
    desk.rt
        .physical_input(rune::PhysicalInput::Modifiers(rune::Mods::default()));
    assert_eq!(desk.asked("definition 3:"), 1, "{:?}", desk.host.code_asks);
    shows(&mut desk)?;
    // Another app types above, and in the very place.
    for theirs in [format!("// ñ\n{MAIN}"), MAIN.replace("();", "(1);")] {
        let mut desk = on(MAIN, "[]")?;
        desk.press_line(3)?;
        desk.runs(lsp::DEFINITION)?;
        desk.elsewhere(&theirs)?;
        desk.late()?;
        assert_eq!(desk.before_the_caret(), "fn ", "{theirs}");
    }
    Ok(())
}

/// Dies with a definition asked for on a phone that goes nowhere, since the menu had the keyboard
/// by then, or the finger that opened it put the caret down.
#[test]
fn a_definition_asked_for_with_a_finger_is_gone_to() -> Check {
    let theme = Hub::new(&[], Vec::new()).try_borrow()?.model.tokens.clone();
    let small = phone(theme, 1.0);
    let k = zoom(&small);
    let name = MAIN.rfind("main").ok_or("no name")?;
    for from_menu in [true, false] {
        let tokens = small.clone();
        let mut desk = Desk::sized((375.0 / k, 700.0 / k), |hub, host| {
            hub.model.tokens = tokens;
            let row = Row::new(format!("file:{FILE}")).text("text", MAIN);
            step(&mut hub.model, Msg::Feed(FILES, FeedEvent::Upsert(row)));
            host.yi_writes(&mut hub.model, MAIN);
            host.find("diagnostics", "[]");
            host.find("hints", "[]");
            host.find("hover", "[]");
        })?;
        desk.finger_line(1)?;
        let (x, y) = desk.over(1)?;
        desk.press_at(x, y)?;
        if from_menu {
            let edit = desk.edit()?;
            edit.set_caret(name + 1);
            edit.focused = false;
            desk.rt.update(move |win, tx| {
                super::super::pick(win, SCENE_PANE, lsp::DEFINITION.0, name + 1, tx);
            });
            // The menu is gone.
            desk.edit()?.focused = true;
        } else {
            let (x, y) = desk.over(name + 1)?;
            desk.press_at(x, y)?;
            desk.key_in_reach("code-0.keys.define")?;
            desk.touch("code-0.keys.define")?;
        }
        desk.pass(500)?;
        assert_eq!(desk.asked("definition 3:"), 1, "{:?}", desk.host.code_asks);
        desk.late()?;
        assert_eq!(desk.edit()?.focus, 3, "{from_menu}");
    }
    Ok(())
}

/// Dies with a completion that loses the letters being composed: undo could not bring them back.
#[test]
fn a_completion_replaces_the_letters_still_being_composed() -> Check {
    let theme = Hub::new(&[], Vec::new()).try_borrow()?.model.tokens.clone();
    let small = phone(theme.clone(), 1.0);
    for (tokens, key) in [
        (wide(theme.clone(), 1.0), "code-0.keys.offer-0"),
        (small, "code-0.keys.offer-0"),
        (theme, "code-0.offer.0"),
    ] {
        let k = zoom(&tokens);
        let touched = key.contains("keys");
        let mut desk = Desk::sized((700.0 / k, 700.0 / k), |hub, host| {
            hub.model.tokens = tokens;
            host.find("diagnostics", "[]");
        })?;
        if touched {
            desk.finger_line(1)?;
        }
        desk.press_at(200.0 / k, 300.0 / k)?;
        desk.typed("é.");
        let line = desk.before_the_caret().to_owned();
        let edit = desk.rt.state.edits.get(&super::super::text_of(SCENE_PANE));
        let head = edit.and_then(|edit| edit.text.get(..edit.focus));
        let nth = head.unwrap_or_default().matches('\n').count() + 1;
        let at = span(nth, (line.chars().count() + 1, line.chars().count() + 1));
        let edit = format!(r#"{{"path":"{FILE}","at":{at},"put":"take"}}"#);
        desk.host.find(
            "completion",
            &format!(r#"[{{"text":"take","edits":[{edit}]}}]"#),
        );
        desk.pass(100)?;
        desk.rt
            .ime(Ime::Preedit("ta".into(), Some((2, 2)), Vec::new()));
        desk.pass(100)?;
        if touched {
            desk.touch(key)?;
        } else {
            desk.tap(key)?;
        }
        assert_eq!(desk.before_the_caret(), format!("{line}take"));
        desk.rt.update(|win, tx| undo(win, SCENE_PANE, false, tx));
        assert_eq!(desk.before_the_caret(), format!("{line}ta"));
        desk.rt.update(|win, tx| undo(win, SCENE_PANE, true, tx));
        desk.typed("z");
        desk.pass(600)?;
        assert_eq!(desk.before_the_caret(), format!("{line}takez"));
        assert_eq!(desk.host.text, desk.text());
    }
    Ok(())
}

/// Dies with a press on the words a server wrote into a line taking the caret to the line's end.
#[test]
fn a_press_on_a_hint_begins_where_the_hint_stands() -> Check {
    let hint = format!(r#"[{{"text":": char","at":{}}}]"#, span(3, (12, 12)));
    let mut desk = on(TWO, &hint)?;
    desk.pass(500)?;
    let [x, y, _, h] = desk.rect("code-0.row.L3").ok_or("no line")?;
    assert!(
        desk.says("let two : char  = é;"),
        "{:?}",
        desk.host.code_asks
    );
    let wide = rune::text::advance("m", yd_ui::theme::look::CODE_LINE);
    desk.press_at(x + wide * 14.5, y + h / 2.0)?;
    assert_eq!(desk.before_the_caret(), "    let two");
    Ok(())
}

/// Dies with a list that leaves no room for the file it is about in a low pane.
#[test]
fn an_outline_leaves_most_of_a_low_pane_to_the_file() -> Check {
    for high in [260.0, 700.0] {
        let mut desk = Desk::sized((700.0, high), |_, host| {
            let row = |n: usize| {
                format!(
                    r#"{{"path":"{FILE}","at":{},"text":"é{n}"}}"#,
                    span(n, (1, 4))
                )
            };
            let rows: Vec<String> = (1..60).map(row).collect();
            host.find("diagnostics", "[]");
            host.find("outline", &format!("[{}]", rows.join(",")));
        })?;
        desk.press_line(3)?;
        desk.runs(lsp::OUTLINE)?;
        let [.., list] = desk.rect("code-0.found.rows").ok_or("no list")?;
        assert!(list > high * 0.3 && list <= high * 0.4, "{list} of {high}");
        let [_, text, ..] = desk.rect("code-0.edit").ok_or("no text")?;
        assert!(text < high * 0.75, "the file starts at {text} of {high}");
    }
    Ok(())
}

/// Dies with a card that closes on the way to its links, or that covers the only way to the fix.
#[test]
fn the_reading_cards_fix_can_be_reached_and_pressed() -> Check {
    let mut desk = warned()?;
    let (col, _) = cols(&desk.host.text, LINE, WORD).ok_or("no word")?;
    desk.rest_on(LINE, col + 1)?;
    let [x, y, _, h] = desk.rect(&format!("code-0.row.L{LINE}")).ok_or("no line")?;
    let wide = rune::text::advance("m", yd_ui::theme::look::CODE_LINE);
    let from = (
        x + wide * (f32::from(u16::try_from(col)?) + 0.5),
        y + h / 2.0,
    );
    desk.reaches(from, "code-0.hover.link-definition")?;
    assert!(
        desk.rect("code-0.hover").is_some(),
        "it waits for the pointer"
    );
    let (x, y) = desk.reaches(from, "code-0.hover.link-fix")?;
    desk.press_at(x, y)?;
    desk.pass(500)?;
    let line = desk.host.text.lines().nth(LINE - 1).unwrap_or_default();
    assert!(line.contains("this"), "{line}");
    desk.rt.pointer_move(1.0, 1.0);
    desk.pass(600)?;
    assert!(desk.rect("code-0.hover").is_none(), "and it goes");
    Ok(())
}

/// Dies with a server that starts putting a line over a file nobody asked about, or with silence
/// for a person who did ask, whatever it was they asked.
#[test]
fn a_server_that_starts_says_so_to_the_person_who_asks() -> Check {
    const SAYS: &str = "gopls is starting";
    for command in [lsp::PROBLEMS, lsp::OUTLINE] {
        let mut desk = Desk::open(|_, host| {
            for what in ["diagnostics", "symbols"] {
                host.find(what, &format!(r#"{{"state":"starting","note":"{SAYS}"}}"#));
            }
        })?;
        desk.pass(300)?;
        assert!(!desk.says(SAYS), "{command:?}: nobody asked");
        desk.rt.update(|win, tx| {
            assert!(super::super::carry(win, tx, command, &Target::App));
        });
        desk.pass(300)?;
        assert!(desk.says(SAYS), "{command:?}: {:?}", desk.host.code_asks);
    }
    Ok(())
}

/// Dies with a phone's row of keys that goes back to its first one as a line comes over the file:
/// the finger on its way to Rename then hid the keyboard.
#[test]
fn a_line_that_comes_over_the_file_leaves_the_keys_where_they_were() -> Check {
    const KEY: &str = "code-0.keys.outline";
    let theme = Hub::new(&[], Vec::new()).try_borrow()?.model.tokens.clone();
    let small = phone(theme, 1.0);
    let k = zoom(&small);
    let mut desk = Desk::sized((375.0 / k, 700.0 / k), |hub, host| {
        hub.model.tokens = small;
        host.find("diagnostics", "[]");
    })?;
    desk.finger_line(1)?;
    desk.key_in_reach(KEY)?;
    let was = desk.rect(KEY);
    assert!(
        was.is_some_and(|[x, _, w, _]| x + w <= 375.0 / k),
        "{was:?}"
    );
    let starts = r#"{"state":"starting","note":"gopls is starting"}"#;
    desk.host.find("outline", starts);
    desk.tap(KEY)?;
    desk.pass(300)?;
    assert!(desk.says("gopls is starting"), "{:?}", desk.host.code_asks);
    assert_eq!(desk.rect(KEY), was);
    Ok(())
}

/// Dies with a server's failure written over the file, where it pushed the lines down as it came.
#[test]
fn a_server_that_fails_marks_the_menu_and_moves_no_line() -> Check {
    let theme = Hub::new(&[], Vec::new()).try_borrow()?.model.tokens.clone();
    for tokens in [phone(theme.clone(), 1.0), theme] {
        let k = zoom(&tokens);
        let mut desk = Desk::sized((375.0 / k, 700.0 / k), |hub, host| {
            hub.model.tokens = tokens;
            host.find("diagnostics", "[]");
        })?;
        let named = |desk: &Desk| {
            let shown = desk.rt.elements();
            let menu = shown
                .iter()
                .find(|e| e.key.as_deref() == Some("code-0.menu"));
            menu.and_then(|e| e.label.clone())
        };
        assert_eq!(named(&desk).as_deref(), Some("File menu"));
        let text = desk.rect("code-0.edit").or(desk.rect("code-0.code"));
        let server = Row::new("server:rust-analyzer")
            .cell("state", Value::Dot(Dot::Fail))
            .text("server", "rust-analyzer")
            .text("language", "Rust")
            .text(
                "status",
                "exited with code 1: é it ended\nhelp: another line",
            );
        let feed = Msg::Feed(LSP, FeedEvent::Upsert(server));
        desk.rt.update(move |win, _| dispatch(win, feed));
        for _ in 0..30 {
            desk.pass(16)?;
            let now = desk.rect("code-0.edit").or(desk.rect("code-0.code"));
            assert_eq!(now, text, "the text stays");
        }
        assert!(!desk.says("it ended") && desk.rect("code-0.menu.failed").is_some());
        let said = named(&desk);
        assert_eq!(said.as_deref(), Some("File menu, language server failed"));
        desk.tap("code-0.menu")?;
        desk.pass(500)?;
        assert!(desk.says("Restart") && !desk.says("it ended"));
    }
    Ok(())
}

/// Dies with an app that has no help for a file and does not say the host is too old for it.
#[test]
fn a_host_without_language_help_says_so_over_the_file() -> Check {
    let mut desk = Desk::open(|_, _| ())?;
    let hub = desk.rt.state.hub.clone();
    let refused = |id: u64| {
        let error = r#"{"code":-32601,"message":"no such method"}"#;
        format!(r#"{{"jsonrpc":"2.0","id":{id},"error":{error}}}"#)
    };
    desk.press_line(3)?;
    desk.typed("x");
    desk.pass(700)?;
    for id in 1..60 {
        let line = WireEvent::Line(refused(id));
        step(&mut hub.try_borrow_mut()?.model, Msg::Wire(line));
    }
    desk.pass(100)?;
    assert!(desk.says("This host is older and has no language help."));
    Ok(())
}

/// Dies with a second caret only a person who was told of ⌥-click can find.
#[test]
fn a_second_caret_is_a_command_with_a_key() -> Check {
    let mut desk = on(TWO, "[]")?;
    desk.press_line(2)?;
    desk.rt.update(|win, tx| {
        _ = carry(win, tx, CARET, &Target::App);
    });
    desk.typed("x");
    assert_eq!(desk.text(), TWO.replace("1;", "1;x").replace("é;", "é;x"));
    let hub = desk.rt.state.hub.try_borrow()?;
    let listed = yd_ui::menu::command_box::sheet(&hub, desk.rt.state.window, "caret");
    assert_eq!(listed.len(), 1, "it is in the list of keys");
    Ok(())
}

/// Dies with a file changed all over while its timeline or an open clash stands where its text
/// does, or with a command there that does nothing and says nothing.
#[test]
fn what_changes_a_covered_file_is_refused_in_words() -> Check {
    let all = [lsp::FORMAT, lsp::RENAME, lsp::QUICK_FIX];
    let never = |desk: &Desk| {
        let changes = ["format", "rename", "codeActions"];
        let asked = changes.map(|what| desk.asked(what));
        assert_eq!(asked, [0; 3], "{:?}", desk.host.code_asks);
    };
    let mut desk = warned()?;
    desk.press_line(3)?;
    desk.history()?;
    for command in all {
        desk.runs(command)?;
        assert!(desk.says("Close the timeline first, then ask again."));
        assert!(desk.rect("code-0.help.field").is_none());
    }
    never(&desk);

    let mut desk = warned()?;
    desk.press_line(3)?;
    desk.typed("x");
    desk.pass(600)?;
    let theirs = desk.host.disk.replace("WINDOW: Duration", "SPAN: Duration");
    desk.yi_writes(&theirs)?;
    desk.pass(500)?;
    for command in all {
        desk.runs(command)?;
        assert!(desk.says("Settle that first, then ask again."));
    }
    never(&desk);
    // The words go with the clash that they are about.
    desk.tap("code-0.compare")?;
    desk.tap("code-0.settle.yours-0.use")?;
    desk.tap("code-0.save")?;
    let hub = desk.rt.state.hub.clone();
    let poll = WireEvent::Poll { at: Millis(20_000) };
    step(&mut hub.try_borrow_mut()?.model, Msg::Wire(poll));
    desk.pass(100)?;
    assert!(desk.rect("code-0.settle").is_none());
    assert!(!desk.says("Settle that first, then ask again."));
    assert!(!desk.says("Settle this file first, then ask again."));
    Ok(())
}

/// Dies with a new name typed for a word of one file asked for in another, at the same byte.
#[test]
fn a_new_name_is_for_the_file_it_was_typed_over() -> Check {
    for chat in [true, false] {
        let mut desk = on(TWO, "[]")?;
        let [x, y, _, h] = desk.rect("code-0.row.L3").ok_or("no line")?;
        let wide = rune::text::advance("m", yd_ui::theme::look::CODE_LINE);
        desk.press_at(x + wide * 9.2, y + h / 2.0)?;
        desk.runs(lsp::RENAME)?;
        desk.typed("total");
        assert!(desk.rect("code-0.help.field").is_some());
        match chat {
            true => desk.next_chat("/work/atlas-api")?,
            false => desk.opens("src/routes/upload.rs")?,
        }
        let open = desk.rect("code-0.help.field").is_some();
        assert!(!open, "the other's, by chat: {chat}");
        press(&mut desk.rt, Key::Enter, false);
        desk.pass(100)?;
        assert_eq!(desk.asked("rename"), 0, "{:?}", desk.host.code_asks);
    }
    Ok(())
}

/// Dies with words to find, or to put in their place, typed in one chat and still there in the
/// next one the window shows.
#[test]
fn a_find_ends_with_the_chat_it_was_typed_in() -> Check {
    let mut desk = on(TWO, "[]")?;
    desk.rt
        .update(|win, tx| _ = carry(win, tx, FIND, &Target::App));
    desk.pass(200)?;
    desk.typed("let");
    desk.tap("code-0.find.swap")?;
    let put = rune::TextEdit::new("был");
    desk.rt.state.edits.insert(swap_of(SCENE_PANE), put);
    desk.pass(50)?;
    assert!(desk.says("1 of 2"));
    for path in ["src/routes/upload.rs", FILE] {
        desk.opens(path)?;
        let find = desk.rt.state.edits.get(&query_of(SCENE_PANE));
        assert!(find.is_some_and(|find| find.text == "let"), "{path}");
    }
    desk.next_chat("/work/atlas-api")?;
    assert!(desk.rect("code-0.find").is_none(), "the other chat's");
    desk.rt
        .update(|win, tx| _ = carry(win, tx, FIND, &Target::App));
    desk.pass(200)?;
    assert!(!desk.says("1 of 2"), "its words");
    let put = desk.rt.state.edits.get(&swap_of(SCENE_PANE));
    assert!(put.is_none_or(|put| put.text.is_empty()), "what replaces");
    Ok(())
}
