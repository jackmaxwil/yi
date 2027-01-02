//! What a person typing into a file would notice if it broke, on Rune's in-process runtime.

use std::cell::RefCell;
use std::error::Error;
use std::rc::Rc;

use rune::{Cx, El, Env, Ime, Key, KeyEvent, Runtime, TextEdit, TouchPhase, Tx, col};
use yd_core::address::uri::Address;
use yd_core::command::by_kind::TIMELINE;
use yd_core::command::run::{PREVIEW, opened_last, previewed, shown_path};
use yd_core::command::table::Target;
use yd_core::feed::{FILES, FeedEvent, OPEN_FILES};
use yd_core::ids::{Millis, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::{Effect, Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::debug::{DebugAsk, stand_in as debugs};
use yd_core::reduce::drafts::stand_in::Host;
use yd_core::reduce::past::stand_in::{self, answers};
use yd_core::reduce::state::Link;
use yd_core::row::{Row, Rows};
use yd_ui::grid_view::view::alone;
use yd_ui::menu::command_box;
use yd_ui::overlay::boxes;
use yd_ui::pane::{PaneDef, SCENE_PANE, Stage};
use yd_ui::theme::scale::{code_line, phone, wide, zoom};
use yd_ui::win::{Hub, Win};

use super::super::find::{MOST, query_of, search, swap_of};
use super::super::pane::DEF;
use super::super::pane::scenes::FILE;
use super::scenes::{opened, shown_file};
use super::{Editor, FIND, SAVE, carry, follow, text_of, undo, why};
use crate::dice::Dice;
use crate::test_support::{press, tap};

mod begin;
mod breakpoints;
mod menu;
mod past;
mod settle;

type Check = Result<(), Box<dyn Error>>;

static DEFS: &[&PaneDef] = &[&DEF];

fn root(win: &Win, cx: &mut Cx<Win>) -> El {
    let Ok(hub) = win.hub.try_borrow() else {
        return col();
    };
    // Both apps lay their boxes over the panes.
    let base = boxes::over(alone(win, &hub, cx, PaneKind::Code), &hub, cx);
    rune_kit::root(base, command_box::layer(win, &hub, cx))
}

/// A window on the file, the server that answers it, and the clock its poll reads.
pub(in crate::code_view) struct Desk {
    pub rt: Runtime<Win>,
    pub host: Host,
    asks: Rc<RefCell<Vec<Effect>>>,
    now: u64,
    /// What the debugger was asked, but for how it stands.
    debug: Vec<DebugAsk>,
    /// What was asked of the server but for the debugger, in order.
    did: Vec<String>,
    /// The server is slow: what is asked waits until this is false again.
    late: bool,
}

impl Desk {
    pub fn open(change: impl FnOnce(&mut Hub, &mut Host)) -> Result<Desk, Box<dyn Error>> {
        Self::sized((700.0, 460.0), change)
    }

    pub fn sized(
        size: (f32, f32),
        change: impl FnOnce(&mut Hub, &mut Host),
    ) -> Result<Desk, Box<dyn Error>> {
        let hub = Hub::new(DEFS, Vec::new());
        let asks = Rc::<RefCell<Vec<Effect>>>::default();
        let host = {
            let mut hub = hub.try_borrow_mut()?;
            hub.stage = Stage::Pane(PaneKind::Code);
            let mut host = opened(&mut hub, "");
            change(&mut hub, &mut host);
            let sink = asks.clone();
            hub.set_sink(move |effect| sink.borrow_mut().push(effect));
            host
        };
        let win = Win::new(hub, WindowId(0));
        let rt = Runtime::new(win, root, size, Env::new(true, 1.0));
        let mut desk = Desk {
            rt,
            host,
            asks,
            now: 10_000,
            debug: Vec::new(),
            did: Vec::new(),
            late: false,
        };
        desk.pass(300)?;
        Ok(desk)
    }

    /// Lets `ms` go by, polling and answering as the app and its server do.
    pub fn pass(&mut self, ms: u64) -> Check {
        for _ in 0..ms.div_ceil(16) {
            self.now += 16;
            let now = Millis(self.now);
            self.rt.update(move |win, tx| {
                yd_ui::code::state::tick(win, tx);
                crate::lsp::marks::follow(win, tx);
                super::super::refs::follow(win, tx);
                follow(win, tx, now);
            });
            self.rt.frame(0.016);
            if self.late {
                continue;
            }
            let asked = std::mem::take(&mut *self.asks.borrow_mut());
            for ask in &asked {
                if let Effect::Wire(request) = ask
                    && request.line.contains(r#""method":"_yi/draft""#)
                {
                    let did = request.line.split_once(r#""do":""#);
                    let did = did.and_then(|(_, did)| did.split_once('"'));
                    self.did.extend(did.map(|(did, _)| did.to_owned()));
                }
            }
            let debug = debugs::asks(&asked).into_iter();
            self.debug
                .extend(debug.filter(|ask| *ask != DebugAsk::Look));
            if !asked.is_empty() {
                let hub = self.rt.state.hub.clone();
                let model = &mut hub.try_borrow_mut()?.model;
                let asked = answers(model, asked);
                self.host.answer(model, asked);
            }
        }
        Ok(())
    }

    pub fn tap(&mut self, key: &str) -> Check {
        tap(&mut self.rt, key, |rt| _ = rt.frame(0.016))?;
        self.pass(100)
    }

    pub fn press_at(&mut self, x: f32, y: f32) -> Check {
        self.rt.pointer_move(x, y);
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.pass(100)
    }

    pub fn typed(&mut self, words: &str) {
        for c in words.chars() {
            press(&mut self.rt, Key::Text(c.to_string()), false);
        }
    }

    pub fn rect(&self, key: &str) -> Option<[f32; 4]> {
        let all = self.rt.elements();
        let mut live = all.iter().filter(|e| !e.exiting);
        Some(live.find(|e| e.key.as_deref() == Some(key))?.rect)
    }

    /// What the button at `key` says of why it cannot be pressed now.
    pub fn off(&self, key: &str) -> Option<String> {
        let mut all = self.rt.elements().into_iter().filter(|e| !e.exiting);
        let button = all.find(|e| e.key.as_deref() == Some(key))?;
        button.label.filter(|_| button.disabled)
    }

    pub fn says(&self, words: &str) -> bool {
        let all = self.rt.elements();
        let mut live = all.iter().filter(|e| !e.exiting);
        live.any(|e| e.text.as_deref().is_some_and(|text| text.contains(words)))
    }

    pub fn text(&self) -> &str {
        let edit = self.rt.state.edits.get(&text_of(SCENE_PANE));
        edit.map_or("", |edit| &edit.text)
    }

    /// Presses the end of line `n` and waits for the editor.
    pub fn press_line(&mut self, n: u32) -> Check {
        let [x, y, w, h] = self.rect(&format!("code-0.L{n}")).ok_or("no line")?;
        self.press_at(x + w.min(600.0) - 5.0, y + h / 2.0)
    }

    /// A finger taps at `x` along line `n`, moving no pointer there first.
    pub fn finger_at(&mut self, n: u32, x: f32) -> Check {
        let [_, y, _, h] = self.rect(&format!("code-0.L{n}")).ok_or("no line")?;
        let (y, at) = (y + h / 2.0, self.rt.clock());
        self.rt.touch(1, TouchPhase::Started, x, y, at);
        self.rt.touch(1, TouchPhase::Ended, x, y, at + 0.05);
        self.pass(100)
    }

    /// A finger taps past the end of line `n`.
    pub fn finger_line(&mut self, n: u32) -> Check {
        let [x, _, w, _] = self.rect("code-0.code").ok_or("no text")?;
        self.finger_at(n, x + w - 5.0)
    }

    /// Opens the file's timeline, or closes it, as the row of its menu does.
    pub fn history(&mut self) -> Check {
        let file = Address::new(Kind::File, FILE)?;
        let run = move |win: &mut Win, tx: &mut Tx| {
            _ = super::past::carry(win, tx, TIMELINE, &Target::Thing(file));
        };
        self.rt.update(run);
        self.pass(100)
    }

    /// Another app of the person's makes the server's text `text`.
    fn other_types(&mut self, text: &str) -> Check {
        text.clone_into(&mut self.host.text);
        let disk = self.host.disk.clone();
        self.yi_writes(&disk)
    }

    pub fn yi_writes(&mut self, text: &str) -> Check {
        let hub = self.rt.state.hub.clone();
        self.host.yi_writes(&mut hub.try_borrow_mut()?.model, text);
        self.pass(100)
    }
}

/// Dies with a press that does not begin typing where it landed, a key that is lost, words the
/// server is not told of within the half second, or a save that does not reach the file.
#[test]
fn a_press_begins_typing_there_and_save_writes_the_file() -> Check {
    let mut desk = Desk::open(|_, _| {})?;
    let disk = desk.host.disk.clone();
    let off = |desk: &Desk, command| -> Result<_, Box<dyn Error>> {
        let win = &desk.rt.state;
        Ok(why(&*win.hub.try_borrow()?, win.window, command))
    };
    assert_eq!(off(&desk, FIND)?, None);
    assert_eq!(off(&desk, SAVE)?, Some("Nothing here is unsaved"));
    desk.press_line(3)?;
    desk.typed(" // 日本");
    assert_eq!(off(&desk, SAVE)?, None);
    let typed = disk.replacen("u32 = 20;", "u32 = 20; // 日本", 1);
    assert_eq!(desk.text(), typed);
    desk.pass(500)?;
    assert_eq!(desk.host.text, typed, "the server holds the words");
    assert_eq!(desk.host.disk, disk, "and the file does not");
    assert!(desk.rect("code-0.save").is_some());
    press(&mut desk.rt, Key::Enter, false);
    desk.pass(500)?;
    assert_ne!(desk.host.text, typed);
    desk.tap("code-0.undo")?;
    desk.pass(500)?;
    assert_eq!(desk.host.text, typed, "undo is told to the server too");
    desk.rt.update(|win, tx| {
        _ = carry(win, tx, SAVE, &Target::App);
    });
    desk.pass(500)?;
    assert_eq!(desk.host.disk, desk.text());
    assert!(desk.rect("code-0.save").is_none());
    Ok(())
}

/// Dies with typed words lost when the file changes under them, a bar that does not say so, or
/// an answer for the whole file that does not do what it says.
#[test]
fn a_file_yi_changed_keeps_the_words_and_offers_both_whole() -> Check {
    for (answer, keeps) in [("code-0.keep", true), ("code-0.take", false)] {
        let mut desk = Desk::open(|_, _| {})?;
        let theirs = desk.host.disk.replacen("u32 = 20;", "u32 = 25;", 1);
        desk.press_line(3)?;
        desk.typed("// mine");
        let mine = desk.text().to_owned();
        desk.pass(500)?;
        desk.yi_writes(&theirs)?;
        assert!(desk.says("Yi changed this file while you were typing."));
        assert_eq!(desk.text(), mine);
        desk.typed("!");
        let mine = desk.text().to_owned();
        assert!(mine.contains("// mine!"), "typing goes on under the bar");
        desk.tap("code-0.save")?;
        desk.pass(500)?;
        assert_eq!(desk.host.disk, theirs, "a save never writes over it");
        desk.tap(answer)?;
        desk.pass(500)?;
        assert!(!desk.says("while you were typing"));
        assert_eq!(desk.text(), if keeps { &mine } else { &theirs });
        assert_eq!(desk.host.disk, theirs, "keeping saves nothing by itself");
        desk.typed("// more");
        assert!(
            desk.text().contains("// more"),
            "the keyboard is back in the text"
        );
        desk.pass(500)?;
        desk.yi_writes(&theirs.replacen("25;", "26;", 1))?;
        assert!(desk.says("Yi changed this file while you were typing."));
    }
    Ok(())
}

/// Dies with Yi's change to a file at rest not shown in the editor, or shown by throwing the
/// caret and the undo history away.
#[test]
fn a_file_at_rest_follows_yi_and_keeps_the_caret() -> Check {
    let mut desk = Desk::open(|_, _| {})?;
    desk.press_line(3)?;
    let theirs = format!("// new first line\n{}", desk.host.disk);
    let caret = |desk: &Desk| {
        let edit = desk.rt.state.edits.get(&text_of(SCENE_PANE));
        edit.map(|edit| (edit.focus, edit.focused))
    };
    let (before, _) = caret(&desk).ok_or("no editor")?;
    desk.yi_writes(&theirs)?;
    assert_eq!(desk.text(), theirs);
    let moved = "// new first line\n".len();
    assert_eq!(caret(&desk), Some((before + moved, true)));
    Ok(())
}

/// Dies with undo taking another app's words, or the server told that it did, one of two carets'
/// words left behind, or a step that is gone not said.
#[test]
fn undo_takes_back_only_what_was_typed_here() -> Check {
    let mut desk = Desk::open(|_, _| {})?;
    let disk = desk.host.disk.clone();
    desk.press_line(3)?;
    desk.typed("Q");
    desk.pass(500)?;
    let both = format!("// 日本 from the phone\n{}🦀\n", desk.host.text);
    desk.other_types(&both)?;
    assert_eq!(desk.text(), both);
    desk.tap("code-0.undo")?;
    desk.pass(500)?;
    let theirs = both.replacen('Q', "", 1);
    assert_eq!((desk.text(), &*desk.host.text), (&*theirs, &*theirs));
    desk.tap("code-0.undo")?;
    assert_eq!(desk.text(), theirs, "nothing of this app's is left");
    assert!(desk.off("code-0.undo").is_some(), "and the button says so");
    let edit = desk.rt.state.edits.get_mut(&text_of(SCENE_PANE));
    let edit = edit.ok_or("no editor")?;
    edit.set_caret(0);
    assert!(edit.add_caret(edit.text.len()));
    desk.typed("W");
    desk.pass(500)?;
    let both = desk.host.text.replacen("u32 = 20;", "u32 = 25;", 1);
    assert!(both.starts_with('W') && both.ends_with('W'));
    desk.other_types(&both)?;
    desk.typed("X");
    assert_eq!(desk.text().matches("WX").count(), 2, "both carets stay");
    desk.tap("code-0.undo")?;
    desk.tap("code-0.undo")?;
    assert_eq!(desk.text(), theirs.replacen("20;", "25;", 1));
    assert!(!desk.says("Undo skips"));
    // Words put over others, then changed in the other app: what they stood over is not guessed.
    desk.pass(500)?;
    let at = desk.text().find("25").ok_or("no number")?;
    let edit = desk.rt.state.edits.get_mut(&text_of(SCENE_PANE));
    edit.ok_or("no editor")?.set_selection(at, at + 2);
    desk.typed("7");
    desk.pass(500)?;
    let changed = desk.host.text.replacen("= 7;", "= 1000;", 1);
    desk.other_types(&changed)?;
    assert!(desk.says("Undo skips some of your edits."));
    desk.tap("code-0.undo")?;
    assert_eq!(desk.text(), changed);
    desk.pass(9_000)?;
    assert!(!desk.says("Undo skips"));
    assert_ne!(desk.host.text, disk);
    Ok(())
}

/// Dies with words put back in the file since they were taken out put in once more by undo.
#[test]
fn undo_puts_in_nothing_that_was_put_back_already() -> Check {
    let old = "a\nx é\nx é\n{\n  日本\n}\nend\n";
    let two: &[&str] = &["{\n", "  日本\n"];
    for gone in [&["é"][..], &["x é\n"], &["{\n  日本\n}\n"], two] {
        let mut desk = Desk::open(|hub, host| host.yi_writes(&mut hub.model, old))?;
        desk.press_line(1)?;
        for one in gone {
            let at = desk.text().find(one).ok_or("no words")?;
            let edit = desk.rt.state.edits.get_mut(&text_of(SCENE_PANE));
            let edit = edit.ok_or("no editor")?;
            edit.set_selection(at, at + one.len());
            press(&mut desk.rt, Key::Backspace, false);
        }
        desk.pass(500)?;
        assert_eq!(desk.text(), old.replacen(&gone.concat(), "", 1));
        desk.other_types(old)?;
        assert_eq!(desk.text(), old);
        for _ in gone {
            desk.rt.update(|win, tx| undo(win, SCENE_PANE, false, tx));
        }
        assert_eq!(desk.text(), old, "{gone:?}");
    }
    Ok(())
}

/// Dies with a Replace All, or the file's text taken, giving another app's line between its places
/// back or away when undone, on the Mac or on the phone.
#[test]
fn undoing_a_change_of_many_lines_leaves_the_lines_between() -> Check {
    for small in [false, true] {
        let open = || {
            Desk::open(|hub, host| {
                if small {
                    hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
                }
                host.yi_writes(&mut hub.model, "use(LIMIT);\nb = 2;\nc = 3;\nuse(LIMIT);\n");
            })
        };
        let mut desk = open()?;
        let before = desk.host.disk.clone();
        desk.rt
            .update(|win, tx| _ = carry(win, tx, FIND, &Target::App));
        desk.pass(200)?;
        desk.typed("LIMIT");
        desk.pass(100)?;
        desk.tap("code-0.find.swap")?;
        let field = swap_of(SCENE_PANE);
        desk.rt.state.edits.insert(field, TextEdit::new("CAP"));
        desk.tap("code-0.find.all")?;
        desk.pass(500)?;
        assert_eq!(desk.text(), before.replace("LIMIT", "CAP"));
        let theirs = |text: &str| text.replace("b = 2;\n", "b = 25;\n// theirs\n");
        let changed = theirs(&desk.host.text);
        desk.other_types(&changed)?;
        desk.rt.update(|win, tx| undo(win, SCENE_PANE, false, tx));
        assert_eq!(desk.text(), theirs(&before), "Replace All, {small}");

        let mut desk = open()?;
        if small {
            desk.finger_line(1)?;
        } else {
            desk.press_line(1)?;
        }
        for line in ["use(LIMIT);", "c = 3;\nuse(LIMIT);"] {
            let at = desk.text().find(line).ok_or("no line")? + line.len();
            let edit = desk.rt.state.edits.get_mut(&text_of(SCENE_PANE));
            edit.ok_or("no editor")?.set_caret(at);
            desk.typed("Q");
        }
        desk.pass(500)?;
        let mine = desk.text().to_owned();
        assert_eq!(mine.matches(";Q\n").count(), 2, "{mine}");
        let disk = before.replace("LIMIT", "CAP");
        desk.yi_writes(&disk)?;
        desk.tap("code-0.take")?;
        desk.pass(500)?;
        assert_eq!(desk.text(), disk);
        desk.other_types(&theirs(&disk))?;
        desk.rt.update(|win, tx| undo(win, SCENE_PANE, false, tx));
        assert_eq!(desk.text(), theirs(&mine), "Take the file's, {small}");
        assert!(!desk.says("Undo skips"));
    }
    Ok(())
}

/// Dies with the lines being read or typed into moving on screen as another app puts some in above
/// them, or takes some out.
#[test]
fn the_letters_stay_where_they_are_as_lines_come_above_them() -> Check {
    let long = |n: usize| {
        (0..n)
            .map(|n| format!("let line_{n} = {n};\n"))
            .collect::<String>()
    };
    let mut desk = Desk::open(|hub, host| host.yi_writes(&mut hub.model, &long(400)))?;
    desk.press_line(3)?;
    assert_eq!(desk.text(), long(400));
    desk.typed("Q");
    desk.pass(500)?;
    desk.rt.wheel(300.0, 200.0, -3_000.0);
    desk.pass(500)?;
    let row = |desk: &Desk, words: &str| -> Result<f32, Box<dyn Error>> {
        let [_, top, _, tall] = desk.rect("code-0.edit").ok_or("no text")?;
        let text = desk.text();
        let above = text
            .split(words)
            .next()
            .ok_or("no words")?
            .matches('\n')
            .count();
        Ok(top + tall * above as f32 / text.split('\n').count() as f32)
    };
    for caret in ["line_3 ", "line_160 "] {
        let at = desk.text().find(caret).ok_or("no line")?;
        let edit = desk.rt.state.edits.get_mut(&text_of(SCENE_PANE));
        edit.ok_or("no editor")?.set_caret(at);
        desk.pass(500)?;
        for theirs in [
            format!("// one\n// two\n// 日本\n{}", desk.text()),
            desk.text().to_owned(),
        ] {
            let before = row(&desk, "line_160 ")?;
            desk.other_types(&theirs)?;
            desk.pass(500)?;
            let after = row(&desk, "line_160 ")?;
            assert!((before - after).abs() < 1.0, "{caret}: {before} to {after}");
        }
    }
    Ok(())
}

/// Dies with the person's own answer to a clash out of undo's reach.
#[test]
fn taking_the_files_text_can_be_undone() -> Check {
    let mut desk = Desk::open(|_, _| {})?;
    desk.press_line(3)?;
    desk.typed("// mine");
    desk.pass(500)?;
    let (mine, disk) = (desk.text().to_owned(), desk.host.disk.clone());
    desk.yi_writes(&disk.replacen("u32 = 20;", "u32 = 25;", 1))?;
    desk.tap("code-0.take")?;
    desk.pass(500)?;
    assert!(!desk.text().contains("// mine"));
    press(&mut desk.rt, Key::Text("z".to_owned()), true);
    assert_eq!(desk.text(), mine);
    Ok(())
}

/// Dies with a letter of another app's moved, taken or left behind by this app's undo, over many
/// rounds of both. Capitals are typed here; the rest is the other app's.
#[test]
fn undo_leaves_exactly_the_other_apps_text() {
    let mut dice = Dice(20_261_225);
    let mut roll = |sides| dice.roll(sides);
    let others = ["é", "日本", "z\n", "\n", "🦀", "q\r\n"];
    for round in 0..300 {
        let mut edit = TextEdit::new("一 one\r\ntwo\nthree 🦀\n");
        for _ in 0..30 {
            let mut places: Vec<usize> = edit.text.char_indices().map(|(at, _)| at).collect();
            places.push(edit.text.len());
            let at = places[roll(places.len())];
            match roll(6) {
                0..=2 => {
                    edit.set_caret(at);
                    if roll(3) == 0 {
                        edit.add_caret(places[roll(places.len())]);
                    }
                    for c in ["A", "BC", "DEF"][roll(3)].chars() {
                        let key = Key::Text(c.to_string());
                        let mods = Default::default();
                        edit.key(&KeyEvent { key, mods }, None);
                    }
                }
                3 => edit.undo(),
                4 => edit.redo(),
                _ => {
                    let mut text = edit.text.clone();
                    let next = text.get(at..).and_then(|rest| rest.chars().next());
                    if roll(3) == 0 && next.is_some_and(|c| !c.is_ascii()) {
                        text.remove(at);
                    } else {
                        text.insert_str(at, others[roll(others.len())]);
                    }
                    let steps = edit.history_len();
                    let lost = super::steps::take_in(&mut edit, &text);
                    assert_eq!(edit.text, text, "round {round}");
                    // A step of two carets may lose one place and keep the other: said, not gone.
                    let left = edit.history_len();
                    let gone = steps.0 + steps.1 - left.0 - left.1;
                    assert!(gone <= lost, "round {round}: {gone} gone, {lost} said");
                }
            }
        }
        let theirs: String = edit
            .text
            .chars()
            .filter(|c| !matches!(c, 'A'..='F'))
            .collect();
        while edit.history_len().0 > 0 {
            edit.undo();
        }
        assert_eq!(edit.text, theirs, "round {round}");
    }
}

/// Dies with a file that cannot be edited taking keys, or not saying why.
#[test]
fn a_file_that_only_shows_says_why() -> Check {
    let why = "it is not text";
    for under in [false, true] {
        let mut desk = Desk::open(|hub, host| {
            host.read_only = Some(why.to_owned());
            host.yi_writes(&mut hub.model, "changed\n");
        })?;
        if under {
            let [x, y, _, h] = desk.rect("code-0.code").ok_or("no text")?;
            desk.press_at(x + 90.0, y + h - 6.0)?;
        } else {
            desk.press_line(1)?;
        }
        assert!(desk.says(&format!("This file only shows here: {why}")));
        assert_eq!(desk.text(), "", "no editor began");
    }
    Ok(())
}

/// Dies with a find that misses, counts wrong, leaves the match out of view, or a replace that
/// changes more or less than it says.
#[test]
fn find_steps_through_the_matches_and_replaces_them() -> Check {
    let mut desk = Desk::open(|_, _| {})?;
    desk.rt
        .update(|win, tx| _ = carry(win, tx, FIND, &Target::App));
    desk.pass(200)?;
    desk.typed("limit");
    desk.pass(100)?;
    let all = desk.host.disk.to_lowercase().matches("limit").count();
    assert!(all > 1 && desk.says(&format!("1 of {all}")));
    assert!(desk.says("All files") && !desk.says("This file"));
    press(&mut desk.rt, Key::Enter, false);
    assert!(desk.says(&format!("2 of {all}")));
    desk.tap("code-0.find.Aa")?;
    assert!(desk.says("No matches"), "the file spells it in capitals");
    desk.tap("code-0.find.Aa")?;
    desk.tap("code-0.find.swap")?;
    let field = swap_of(SCENE_PANE);
    desk.rt
        .state
        .edits
        .insert(field, rune::TextEdit::new("CAP"));
    desk.tap("code-0.find.all")?;
    assert_eq!(desk.text(), desk.host.disk.replace("LIMIT", "CAP"));
    desk.pass(500)?;
    assert_eq!(desk.host.text, desk.text(), "the server is told");
    press(&mut desk.rt, Key::Escape, false);
    desk.pass(100)?;
    assert!(desk.rect("code-0.find").is_none());
    let query = desk.rt.state.edits.get(&query_of(SCENE_PANE));
    assert_eq!(query.map(|edit| edit.text.as_str()), Some("limit"));
    Ok(())
}

/// Dies with a find that goes on counting the text Yi replaced, or a Previous or a Replace pressed
/// then that does nothing, or not to the match drawn as the one shown.
#[test]
fn a_find_counts_and_replaces_in_the_text_yi_left() -> Check {
    let mut desk = Desk::open(|_, _| {})?;
    let five = "é limit\n".repeat(5);
    desk.yi_writes(&five)?;
    desk.rt
        .update(|win, tx| _ = carry(win, tx, FIND, &Target::App));
    desk.pass(200)?;
    desk.typed("limit");
    desk.pass(100)?;
    desk.tap("code-0.find.back")?;
    assert!(desk.says("5 of 5"));
    desk.tap("code-0.find.swap")?;
    desk.yi_writes("limit é\nand limit é\n")?;
    assert!(desk.says("2 of 2"), "it counts the text of before");
    let drawn = |desk: &Desk| desk.rect("found").map(|[_, y, ..]| y);
    let second = drawn(&desk).ok_or("no match is drawn as the one shown")?;
    let field = swap_of(SCENE_PANE);
    desk.rt.state.edits.insert(field, TextEdit::new("Q"));
    desk.tap("code-0.find.back")?;
    desk.pass(100)?;
    assert!(desk.says("1 of 2"), "Previous goes to the one before");
    assert!(drawn(&desk).is_some_and(|first| first < second));
    desk.yi_writes(&five)?;
    desk.tap("code-0.find.back")?;
    desk.yi_writes("limit é\nand limit é\n")?;
    desk.tap("code-0.find.one")?;
    assert_eq!(desk.text(), "limit é\nand Q é\n");
    Ok(())
}

#[test]
fn a_search_knows_words_case_and_other_scripts() {
    let text = "limit Limit limits ÉTÉ été_x été";
    let at = |query: &str, case, whole| {
        let found = search(text, query, case, whole);
        found
            .iter()
            .map(|b| text.get(b.clone()).unwrap_or("?").to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(at("limit", false, false), ["limit", "Limit", "limit"]);
    assert_eq!(at("limit", true, true), ["limit"]);
    assert_eq!(at("été", false, false), ["ÉTÉ", "été", "été"]);
    assert_eq!(at("été", false, true), ["ÉTÉ", "été"]);
    assert!(at("", false, false).is_empty() && at("nope", false, false).is_empty());
    assert_eq!(search("aaaa", "aa", true, false), [0..2, 2..4]);
    for n in [MOST, MOST + 1, MOST + 9] {
        let found = search(&"x ".repeat(n), "x", true, false).len();
        assert_eq!(found, n.min(MOST + 1));
    }
}

/// Dies with a tap that does not begin typing at the letter it is on, as one a finger's press
/// told nothing of did, or with a phone without the keys code needs.
#[test]
fn a_tap_begins_typing_at_the_letter_under_the_finger() -> Check {
    let mut desk = Desk::open(|hub, _| {
        hub.model.tokens = wide(hub.model.tokens.clone(), 1.0);
    })?;
    assert!(desk.rect("code-0.keys").is_none());
    let words = "// naïve 日本 café\nfn left() {}\n";
    desk.yi_writes(words)?;
    let read = Row::new(format!("file:{FILE}")).text("text", words);
    let read = Msg::Feed(FILES, FeedEvent::Upsert(read));
    step(&mut desk.rt.state.hub.try_borrow_mut()?.model, read);
    desk.pass(100)?;
    let before = "// naïve 日本 ca";
    let [x, ..] = desk.rect("code-0.row.L1").ok_or("no line")?;
    let face = code_line(&desk.rt.state.hub.try_borrow()?.model.tokens);
    let at = x + rune::text::advance(before, face) + 1.0;
    desk.finger_at(1, at)?;
    let edit = desk.rt.state.edits.get(&text_of(SCENE_PANE));
    let edit = edit.ok_or("typing did not begin")?;
    assert_eq!((edit.focus, edit.focused), (before.len(), true));
    desk.typed("ñ");
    assert!(
        desk.text().starts_with("// naïve 日本 cañfé\n"),
        "{}",
        desk.text()
    );
    assert!(desk.rect("code-0.keys").is_some());
    let before = desk.text().len();
    desk.tap("code-0.keys.open")?;
    assert_eq!(
        desk.text().len(),
        before + 1,
        "the key types and keeps the keyboard"
    );
    assert!(desk.rect("code-0.keys").is_some());
    let before = desk.text().matches("    ").count();
    desk.tap("code-0.keys.tab")?;
    assert!(!desk.text().contains('\t'), "the file steps in by spaces");
    assert_eq!(desk.text().matches("    ").count(), before + 1);
    Ok(())
}

/// Dies with a last line that shows up, and a file that grows, once typing begins.
#[test]
fn a_file_has_as_many_lines_before_the_first_tap_as_after_it() -> Check {
    let mut desk = Desk::sized((402.0, 1400.0), |hub, _| {
        hub.model.tokens = wide(hub.model.tokens.clone(), 1.0);
    })?;
    let last = desk.host.disk.matches('\n').count() + 1;
    let tall = |desk: &Desk| Some(desk.rect("code-0.code.lines")?[3]);
    assert!(desk.host.disk.ends_with('\n'));
    assert!(desk.rect(&format!("code-0.L{last}")).is_some());
    assert!(desk.rect(&format!("code-0.L{}", last + 1)).is_none());
    let was = tall(&desk).ok_or("no text")?;
    desk.finger_line(3)?;
    let edit = desk.rect("code-0.edit").ok_or("typing did not begin")?;
    assert!((edit[3] - was).abs() < 1.0, "{was} became {}", edit[3]);
    Ok(())
}

/// Dies with a finger that only reads on raising the keyboard.
#[test]
fn a_drag_over_the_text_scrolls_and_types_nothing() -> Check {
    let mut desk = Desk::sized((402.0, 240.0), |hub, _| {
        hub.model.tokens = wide(hub.model.tokens.clone(), 1.0);
    })?;
    let line = |desk: &Desk| Some(desk.rect("code-0.L8")?[1]);
    let was = line(&desk).ok_or("no line")?;
    let at = desk.rt.clock();
    for (nth, phase) in [
        TouchPhase::Started,
        TouchPhase::Moved,
        TouchPhase::Moved,
        TouchPhase::Ended,
    ]
    .into_iter()
    .enumerate()
    {
        let step = f32::from(u8::try_from(nth)?);
        desk.rt.touch(
            1,
            phase,
            200.0,
            200.0 - 30.0 * step,
            at + f64::from(step) * 0.05,
        );
        desk.pass(16)?;
    }
    desk.pass(500)?;
    assert!(line(&desk).is_none_or(|now| now < was), "it scrolled");
    assert!(desk.rt.state.edits.is_empty(), "and nothing is typed into");
    Ok(())
}

/// Dies with a keyboard attached to an iPad that types nothing until a finger is put on the text,
/// or whose first letter is lost or put where the person is not looking.
#[test]
fn a_letter_typed_over_a_file_begins_typing_in_the_lines_in_view() -> Check {
    let mut desk = Desk::sized((402.0, 240.0), |hub, _| {
        hub.model.tokens = wide(hub.model.tokens.clone(), 1.0);
    })?;
    desk.rt.on_key = Some(super::super::begin::types);
    desk.rt.wheel(200.0, 200.0, -100.0);
    desk.pass(500)?;
    let was = desk.rect("code-0.row.L8").ok_or("no line")?[1];
    desk.typed("é");
    desk.pass(200)?;
    desk.typed("t");
    desk.pass(200)?;
    let at = desk.text().find("ét").ok_or_else(|| desk.text())?;
    let line = desk
        .text()
        .get(..at)
        .unwrap_or_default()
        .matches('\n')
        .count();
    assert!((3..8).contains(&line), "typed in line {line}");
    let row = code_line(&desk.rt.state.hub.try_borrow()?.model.tokens).line_px();
    let now = desk.rect("code-0.edit").ok_or("no text")?[1] + 7.0 * row;
    assert!(
        (now - was).abs() < 1.0,
        "the text moved from {was} to {now}"
    );
    Ok(())
}

/// Dies with the words a person typed elsewhere hidden behind the file until they press Edit.
#[test]
fn words_kept_from_another_app_show_at_once() -> Check {
    let mut desk = Desk::open(|_, host| host.text = "from the phone\n".to_owned())?;
    let disk = desk.host.disk.clone();
    desk.yi_writes(&disk)?;
    assert_eq!(desk.text(), "from the phone\n");
    assert!(desk.rect("code-0.save").is_some(), "to be saved from here");
    // Nothing of them was typed here, so an Undo that could be pressed would do nothing.
    let off = "Undo: Nothing left to undo";
    assert_eq!(desk.off("code-0.undo").as_deref(), Some(off));
    let editor = desk.rt.state.hub.try_borrow()?;
    let editor = editor
        .panes
        .get::<Editor>(Some(SCENE_PANE))
        .ok_or("no editor")?;
    assert_eq!(
        editor.on.as_ref().and_then(|on| on.draft.clone()),
        Some(shown_file())
    );
    Ok(())
}

/// Dies with a row over the file that grows with Save, moving the text at the first letter
/// typed and again at every save.
#[test]
fn the_text_stays_put_as_save_comes_and_goes() -> Check {
    for touched in [false, true] {
        let mut desk = Desk::sized((700.0, 460.0), |hub, _| {
            if touched {
                hub.model.tokens = wide(hub.model.tokens.clone(), 1.0);
            }
        })?;
        match touched {
            true => desk.finger_line(1)?,
            false => desk.press_line(3)?,
        }
        let top = |desk: &Desk| Some(desk.rect("code-0.code")?[1]);
        let before = top(&desk);
        desk.typed("x");
        desk.pass(500)?;
        assert!(desk.rect("code-0.save").is_some());
        assert_eq!(top(&desk), before, "typed");
        desk.tap("code-0.save")?;
        desk.pass(500)?;
        assert!(desk.rect("code-0.save").is_none());
        assert_eq!(top(&desk), before, "saved");
    }
    Ok(())
}

/// Dies with a file typed into still a passing look, whose tab the next file looked at takes.
#[test]
fn a_file_typed_into_keeps_its_tab() -> Check {
    let mut desk = Desk::open(|_, _| {})?;
    let hub = desk.rt.state.hub.clone();
    let look = |hub: &Rc<RefCell<Hub>>| -> Result<bool, Box<dyn Error>> {
        let hub = hub.try_borrow()?;
        let table = hub.model.tables.get(OPEN_FILES).ok_or("no open files")?;
        Ok((0..table.len())
            .filter_map(|at| table.get(at))
            .any(previewed))
    };
    {
        let model = &mut hub.try_borrow_mut()?.model;
        let path = shown_path(model, SCENE_PANE).ok_or("no file")?.to_owned();
        let table = model.tables.get(OPEN_FILES).ok_or("no open files")?;
        let mut rows = (0..table.len()).filter_map(|at| table.get(at));
        let row = rows.find(|row| row.words("path") == Some(path.as_str()));
        let row = row.ok_or("no row")?.clone().text(PREVIEW, "1");
        model.tables.apply(OPEN_FILES, FeedEvent::Upsert(row));
    }
    desk.press_line(3)?;
    assert!(look(&hub)?, "a press alone keeps nothing");
    desk.typed("x");
    assert!(!look(&hub)?);
    Ok(())
}

/// Dies with an answer cut off at the edge of a phone, where nobody can press it.
#[test]
fn every_answer_fits_a_phone() -> Check {
    let theme = Hub::new(DEFS, Vec::new())
        .try_borrow()?
        .model
        .tokens
        .clone();
    // A phone's view is drawn zoomed, so it is laid out in fewer points than the glass has.
    let small = phone(theme.clone(), 1.0);
    let k = zoom(&small);
    assert!(k > 1.0);
    for (tokens, wide, k) in [(wide(theme, 1.0), 402.0, 1.0), (small, 375.0 / k, k)] {
        let mut desk = Desk::sized((wide, 700.0 / k), |hub, _| hub.model.tokens = tokens)?;
        desk.finger_line(1)?;
        desk.typed("// mine");
        desk.pass(500)?;
        let theirs = desk.host.disk.replacen("u32 = 20;", "u32 = 25;", 1);
        desk.yi_writes(&theirs)?;
        // The bar moves in, and a press on it lands where it was drawn.
        desk.pass(500)?;
        for key in ["compare", "keep", "take", "save"] {
            let [x, _, w, h] = desk.rect(&format!("code-0.{key}")).ok_or(key)?;
            assert!(
                x >= 0.0 && x + w <= wide,
                "{key} ends at {} of {wide}",
                x + w
            );
            let (w, h) = (w * k, h * k);
            assert!(w >= 43.9 && h >= 43.9, "{key} is {w} by {h} on the glass");
        }
        desk.tap("code-0.compare")?;
        assert!(
            desk.rect("code-0.keys").is_none(),
            "keys over text not shown"
        );
    }
    Ok(())
}

/// Dies with a comparison against a version of the file that is no longer there: keeping one's
/// own words over it would throw away a write nobody was shown.
#[test]
fn a_comparison_shows_the_file_as_it_is_now() -> Check {
    let mut desk = Desk::open(|_, _| {})?;
    let disk = desk.host.disk.clone();
    desk.press_line(3)?;
    desk.typed(" // mine");
    desk.pass(200)?;
    desk.yi_writes(&disk.replacen("20", "40", 1))?;
    desk.tap("code-0.compare")?;
    assert!(desk.says("40"));
    desk.yi_writes(&disk.replacen("20", "7077", 1))?;
    assert!(desk.says("7077") && !desk.says("40"), "the write after it");
    Ok(())
}

/// Dies with words typed into one folder's file shown as another's, or typed there and told to
/// no one.
#[test]
fn a_file_of_the_same_name_in_another_folder_is_another_file() -> Check {
    let mut desk = Desk::open(|_, _| {})?;
    let disk = desk.host.disk.clone();
    desk.press_line(3)?;
    desk.typed(" // here");
    desk.pass(200)?;
    let here = std::mem::replace(&mut desk.host.text, disk.clone());
    assert!(here.contains("// here"));
    {
        let hub = desk.rt.state.hub.clone();
        let mut hub = hub.try_borrow_mut()?;
        for thread in hub.model.wire.threads.values_mut() {
            (thread.cwd, thread.workdir) = ("/other".to_owned(), None);
        }
    }
    desk.pass(300)?;
    assert!(!desk.says("// here"), "the other folder's words");
    desk.press_line(3)?;
    desk.typed(" // there");
    desk.pass(200)?;
    assert!(desk.host.text.contains("// there"), "{}", desk.host.text);
    assert!(desk.rect("code-0.save").is_some());
    Ok(())
}

/// Dies with kept words out of reach once the file itself cannot be read.
#[test]
fn words_kept_for_a_file_that_is_gone_still_show() -> Check {
    let mut desk = Desk::open(|hub, host| {
        host.text = host.disk.replacen("20;", "20; // from before", 1);
        hub.model.tables.apply(FILES, FeedEvent::Reset(Vec::new()));
        hub.model.wire.drafts = Default::default();
    })?;
    desk.pass(100)?;
    assert!(desk.rect("code-0.save").is_some() && desk.text().contains("// from before"));
    Ok(())
}

/// Dies with a word still being composed dropped by a key of the row over the keyboard or by a
/// write of Yi's.
#[test]
fn a_word_being_composed_is_never_cut_short() -> Check {
    let mut desk = Desk::open(|_, _| {})?;
    let disk = desk.host.disk.clone();
    desk.press_line(3)?;
    desk.rt
        .ime(Ime::Preedit("にほん".to_owned(), Some((9, 9)), Vec::new()));
    desk.yi_writes(&disk.replacen("fn ", "/* yi */ fn ", 1))?;
    let composing = desk.rt.state.edits.get(&text_of(SCENE_PANE));
    assert!(composing.is_some_and(TextEdit::is_composing));
    assert!(
        desk.text().contains("/* yi */"),
        "and the write is taken in"
    );
    desk.rt
        .update(|win, tx| super::insert(win, SCENE_PANE, "{", tx));
    desk.pass(200)?;
    assert!(desk.text().contains("にほん{"), "{}", desk.text());
    assert!(desk.text().contains("/* yi */"));
    Ok(())
}

/// Dies with words typed while no server is there said to be only a moment from kept.
#[test]
fn words_typed_with_no_connection_say_they_are_not_kept() -> Check {
    let mut desk = Desk::open(|_, _| {})?;
    desk.press_line(3)?;
    desk.typed("!");
    let hub = desk.rt.state.hub.clone();
    hub.try_borrow_mut()?.model.wire.link = Link::Starting;
    desk.pass(100)?;
    assert!(desk.says("Not kept: no connection"));
    Ok(())
}

/// Dies with a pane that moved to another window showing words from before it left, so the next
/// key throws the newer ones away, or taking no keys there at all.
#[test]
fn a_pane_that_changes_window_takes_its_words_along() -> Check {
    let mut desk = Desk::open(|_, _| {})?;
    desk.press_line(3)?;
    desk.typed(" // first");
    desk.pass(200)?;
    let left = std::mem::take(&mut desk.rt.state.edits);
    desk.rt.state.window = WindowId(1);
    desk.pass(100)?;
    assert!(desk.text().contains("// first"), "shown and typed into");
    desk.press_at(300.0, 200.0)?;
    desk.typed(" second");
    desk.pass(200)?;
    assert!(desk.host.text.contains(" second"), "{}", desk.host.text);
    desk.rt.state.edits = left;
    desk.rt.state.window = WindowId(0);
    desk.pass(100)?;
    desk.press_at(300.0, 200.0)?;
    desk.typed(" third");
    desk.pass(200)?;
    for word in ["// first", " second", " third"] {
        assert!(desk.host.text.contains(word), "{word}: {}", desk.host.text);
    }
    Ok(())
}

/// Dies with ⌘F on a file that only shows putting an empty page in its place.
#[test]
fn a_find_in_a_file_that_only_shows_reads_it() -> Check {
    let mut desk = Desk::open(|hub, host| {
        host.read_only = Some("it is too large".to_owned());
        hub.model.wire.drafts = Default::default();
    })?;
    desk.rt
        .update(|win, tx| _ = carry(win, tx, FIND, &Target::App));
    desk.pass(200)?;
    assert!(desk.text().contains("LIMIT"), "{}", desk.text());
    desk.typed("limit");
    desk.pass(100)?;
    assert!(desk.says("1 of "));
    Ok(())
}

/// Dies with a file only looked at taking the place of an open one in what the server watches, or
/// with a preview typed into, or kept, whose changes are not heard of.
#[test]
fn a_preview_is_looked_at_and_watched_once_a_person_stays() -> Check {
    let preview = |hub: &mut Hub, mark: &str| {
        let row = hub.model.tables.get(OPEN_FILES).and_then(opened_last);
        if let Some(row) = row.cloned() {
            let row = FeedEvent::Upsert(row.text(PREVIEW, mark));
            hub.model.tables.apply(OPEN_FILES, row);
        }
    };
    for typed in [true, false] {
        let mut desk = Desk::open(|hub, _| {
            hub.model.wire.drafts = Default::default();
            preview(hub, "1");
        })?;
        assert_eq!(desk.did, ["peek"]);
        if typed {
            desk.press_line(3)?;
        } else {
            let hub = desk.rt.state.hub.clone();
            preview(&mut *hub.try_borrow_mut()?, "");
            desk.pass(100)?;
        }
        assert_eq!(desk.did, ["peek", "open"], "typed into: {typed}");
    }
    Ok(())
}

/// Dies with a file on screen that no longer takes a key once many others were opened.
#[test]
fn a_file_on_screen_is_typed_into_after_many_others_opened() -> Check {
    let mut desk = Desk::open(|_, _| {})?;
    let hub = desk.rt.state.hub.clone();
    for n in 0..300 {
        use yd_core::msg::{Msg, step};
        use yd_core::reduce::drafts::{DraftAct, DraftMsg};
        let mut id = shown_file();
        id.path = format!("/elsewhere/{n}.rs");
        let open = Msg::Draft(DraftMsg::Act(id, DraftAct::Open));
        _ = step(&mut hub.try_borrow_mut()?.model, open);
    }
    let kept = |hub: &Hub| hub.model.wire.drafts.get(&shown_file()).is_some();
    assert!(!kept(&*hub.try_borrow()?), "pushed out");
    desk.pass(200)?;
    desk.press_line(3)?;
    desk.typed(" // still");
    desk.pass(200)?;
    assert!(desk.host.text.contains("// still"));
    Ok(())
}

/// Dies with a match under the keyboard that comes up for the field, or with a phone left typing,
/// its keyboard up, when a person who was reading closes the find.
#[test]
fn a_find_on_a_phone_shows_its_match_over_the_keyboard_and_closes_to_reading() -> Check {
    let mut desk = Desk::sized((402.0, 700.0), |hub, _| {
        hub.model.tokens = wide(hub.model.tokens.clone(), 1.0);
    })?;
    desk.tap("code-0.finds")?;
    desk.pass(200)?;
    desk.typed("refill_at - now");
    desk.pass(100)?;
    assert!(desk.says("1 of 1"));
    desk.rt.set_viewport((402.0, 300.0), 1.0);
    desk.pass(500)?;
    let row = code_line(&desk.rt.state.hub.try_borrow()?.model.tokens).line_px();
    let text = desk.text();
    let line = text
        .lines()
        .position(|line| line.contains("refill_at - now"));
    let line = f32::from(u8::try_from(line.ok_or("no match")?)?);
    let at = desk.rect("code-0.edit").ok_or("no text")?[1] + line * row;
    let bar = desk.rect("code-0.find").ok_or("no find")?;
    assert!(
        at >= bar[1] + bar[3] && at + row <= 300.0,
        "the match is at {at}"
    );

    desk.tap("code-0.find.close")?;
    desk.pass(200)?;
    assert!(desk.rect("code-0.find").is_none() && desk.rect("code-0.edit").is_none());
    Ok(())
}

/// Dies with Next, Close or Replace past the edge of a phone whose text is at its largest.
#[test]
fn find_has_every_press_on_the_screen_at_the_largest_text() -> Check {
    for size in [1.0, 2.0] {
        let theme = Hub::new(&[], Vec::new()).try_borrow()?.model.tokens.clone();
        let tokens = phone(theme, size);
        let wide = 375.0 / zoom(&tokens);
        let mut desk = Desk::sized((wide, 2.0 * wide), |hub, _| hub.model.tokens = tokens)?;
        desk.tap("code-0.finds")?;
        desk.pass(200)?;
        desk.tap("code-0.find.swap")?;
        desk.pass(200)?;
        let shown = desk.rt.elements();
        let mut parts = 0;
        for part in shown.iter().filter(|e| !e.exiting) {
            let key = part.key.as_deref().unwrap_or_default();
            if key.starts_with("code-0.find") {
                let [x, _, w, _] = part.rect;
                assert!(
                    x >= 0.0 && x + w <= wide + 0.5,
                    "{size}: {key} {:?}",
                    part.rect
                );
                parts += 1;
            }
        }
        assert!(parts > 10, "{parts}");
    }
    Ok(())
}

/// Dies with Replace under the keyboard where the text is large, or with a find bar that leaves no
/// line of the file to see: 375 by 667 points with 300 of them under the keyboard.
#[test]
fn find_leaves_the_file_in_sight_over_the_keyboard_and_reaches_every_press() -> Check {
    for (size, tall) in [(1.0, 300.0), (1.5, 201.0), (2.0, 151.0)] {
        let theme = Hub::new(&[], Vec::new()).try_borrow()?.model.tokens.clone();
        let tokens = phone(theme, size);
        let row = code_line(&tokens).line_px();
        let wide = 375.0 / zoom(&tokens);
        let mut desk = Desk::sized((wide, 2.0 * wide), |hub, _| hub.model.tokens = tokens)?;
        desk.tap("code-0.finds")?;
        desk.rt.set_viewport((wide, tall), 1.0);
        desk.pass(300)?;
        let seen = |desk: &Desk, key: &str| -> Result<([f32; 4], [f32; 4]), Box<dyn Error>> {
            let all = desk.rt.elements();
            let mut live = all.iter().filter(|e| !e.exiting);
            let one = live.find(|e| e.key.as_deref() == Some(key));
            one.map(|one| (one.rect, one.visible))
                .ok_or_else(|| format!("no {key}").into())
        };
        let whole = |desk: &Desk, key: &str| -> Result<bool, Box<dyn Error>> {
            let (rect, visible) = seen(desk, key)?;
            Ok(visible[3] >= rect[3] - 0.5 && rect[1] + rect[3] <= tall + 0.5)
        };
        desk.rt
            .update(|_, tx| tx.scroll_into_view("code-0.find.swap"));
        desk.pass(300)?;
        desk.tap("code-0.find.swap")?;
        desk.pass(300)?;
        for part in ["with", "one"] {
            let key = format!("code-0.find.{part}");
            assert!(whole(&desk, &key)?, "{size}: {part} shown by itself");
        }
        for part in [
            "query",
            "back",
            "next",
            "close",
            "everywhere",
            "Aa",
            "swap",
            "with",
            "one",
            "all",
        ] {
            let key = format!("code-0.find.{part}");
            let to = key.clone();
            desk.rt.update(move |_, tx| tx.scroll_into_view(to));
            desk.pass(300)?;
            assert!(
                whole(&desk, &key)?,
                "{size}: {key} {:?}",
                seen(&desk, &key)?
            );
        }
        let (_, text) = seen(&desk, "code-0.code")?;
        assert!(text[3] >= 2.0 * row, "{size}: {} of text", text[3]);
    }
    Ok(())
}
