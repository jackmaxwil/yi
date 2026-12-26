//! Typing that begins in a file which is read, in the whole window: what lies over a pane there,
//! and where else the keyboard is, no test of the pane alone can see.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use rune::TouchPhase;
use yd_core::feed::{FILES, FeedEvent};
use yd_core::ids::{Millis, PaneId};
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::drafts::stand_in::Host;
use yd_core::reduce::drafts::{DraftAct, DraftId, DraftMsg};
use yd_core::row::Row;
use yd_panes::code_view::edit;
use yd_ui::grid_view::picker::BUTTON;
use yd_ui::grid_view::view::{Act, act, narrow};
use yd_ui::win::dispatch;

use super::bar::one;
use super::*;

const PATH: &str = "src/main.rs";
const SAID: &str = "fn main() {}\nlet é = 1;\nlet b = 2;\n";

/// A third of a second of frames: the Mac's window has orbs, which never come to rest.
fn settle(runtime: &mut Runtime<Win>) {
    for _ in 0..20 {
        runtime.frame(1.0 / 60.0);
    }
}

/// A window on a file that is only read.
struct Read {
    runtime: Runtime<Win>,
    pane: PaneId,
    id: DraftId,
}

impl Read {
    /// The Mac's window, the file just opened: the host has not said how it stands.
    fn mac() -> Result<Read, Box<dyn Error>> {
        let mut runtime = unframed("shell/everything")?;
        tools::linked(&mut runtime.state.hub.try_borrow_mut()?.model);
        rest(&mut runtime);
        tap(&mut runtime, &format!("files-1.row.{PATH}"))?;
        runtime.update(|win, _| {
            let text = Row::new(format!("file:{PATH}")).text("path", PATH);
            let text = FeedEvent::Upsert(text.text("text", SAID));
            dispatch(win, Msg::Feed(FILES, text));
        });
        rest(&mut runtime);
        Read::on(runtime)
    }

    fn phone() -> Result<Read, Box<dyn Error>> {
        let mut runtime = unframed_at("shell/narrow-file", (402.0, 874.0))?;
        runtime.update(|win, _| narrow::change(win, |one| one.insets = None));
        rest(&mut runtime);
        Read::on(runtime)
    }

    fn on(runtime: Runtime<Win>) -> Result<Read, Box<dyn Error>> {
        let pane = one(&runtime, PaneKind::Code)?;
        let id = edit::id_of(&*runtime.state.hub.try_borrow()?, pane).ok_or("no file")?;
        Ok(Read { runtime, pane, id })
    }

    /// The host says how the file stands: it can be typed into.
    fn answered(&mut self) -> Check {
        let path = self.id.path.clone();
        let path = path.find("src/").and_then(|at| path.get(at..));
        let mut host = Host::on(&self.id, path.ok_or("no path")?, SAID);
        {
            let mut hub = self.runtime.state.hub.try_borrow_mut()?;
            let model = &mut hub.model;
            model.wire.drafts = Default::default();
            let asks = step(
                model,
                Msg::Draft(DraftMsg::Act(self.id.clone(), DraftAct::Open)),
            );
            host.answer(model, asks);
            let later = Millis(model.now.0 + 1_000);
            let asks = step(model, Msg::Draft(DraftMsg::Now(later)));
            host.answer(model, asks);
        }
        settle(&mut self.runtime);
        Ok(())
    }

    /// The person is in the file's pane, with no field that takes the keys.
    fn looked_at(&mut self) {
        let pane = self.pane;
        self.runtime.update(move |win, tx| {
            act(win, tx, Act::Focus(pane));
            tx.blur();
        });
        settle(&mut self.runtime);
    }

    fn typed(&mut self, words: &str) {
        for letter in words.chars() {
            let (key, mods) = (Key::Text(letter.to_string()), Mods::default());
            self.runtime.key(KeyEvent { key, mods });
            self.runtime.frame(1.0 / 60.0);
        }
    }

    /// Longer than a letter waits for a tap.
    fn waits(&mut self) {
        std::thread::sleep(Duration::from_millis(300));
        settle(&mut self.runtime);
    }

    fn press(&mut self, key: &str) -> Check {
        let (x, y) = centre(&self.runtime, key)?;
        self.runtime.pointer_move(x, y);
        self.runtime.pointer_down(x, y);
        self.runtime.pointer_up(x, y);
        settle(&mut self.runtime);
        Ok(())
    }

    fn said(&self) -> Result<String, Box<dyn Error>> {
        let hub = self.runtime.state.hub.try_borrow()?;
        let draft = hub.model.wire.drafts.get(&self.id).ok_or("no draft")?;
        Ok(draft.text.clone())
    }

    fn part(&self, part: &str) -> String {
        format!("code-{}.{part}", self.pane.0)
    }
}

/// Dies with a letter lost to what every window lays over its panes.
#[test]
fn a_letter_alone_begins_typing_in_the_whole_window() -> Check {
    for phone in [false, true] {
        let mut read = if phone { Read::phone()? } else { Read::mac()? };
        if !phone {
            read.answered()?;
        }
        read.looked_at();
        let was = read.said()?;
        read.typed("ñ");
        read.waits();
        assert_eq!(read.said()?, format!("ñ{was}"), "phone: {phone}");
    }
    Ok(())
}

/// Dies with a letter that goes in before the finger that is down has said where.
#[test]
fn a_letter_while_the_finger_is_down_lands_on_the_line_under_it() -> Check {
    let mut read = Read::phone()?;
    let (x, y) = centre(&read.runtime, &read.part("L4"))?;
    let was = read.said()?;
    let line = |text: &str| text.lines().nth(3).unwrap_or_default().to_owned();
    let at = read.runtime.clock();
    read.runtime.touch(1, TouchPhase::Started, x, y, at);
    read.runtime.frame(1.0 / 60.0);
    read.typed("ñ");
    read.runtime.touch(1, TouchPhase::Ended, x, y, at + 0.04);
    read.runtime.frame(1.0 / 60.0);
    read.waits();
    let now = read.said()?;
    assert_eq!(now.replacen('ñ', "", 1), was);
    assert!(line(&now).contains('ñ'), "{now}");
    Ok(())
}

/// Dies with a letter in the file while a menu the person looks at is open beside it or over it,
/// whether the file was typed into before or not, and with an Escape that leaves the menu open.
#[test]
fn a_letter_under_an_open_menu_goes_nowhere() -> Check {
    for (phone, sign, typing) in [
        (false, "menu", false),
        (false, "menu", true),
        (true, "menu", false),
        (true, "menu", true),
        (true, "narrow.session", false),
        (true, "narrow.session", true),
    ] {
        let at = format!("phone: {phone}, {sign}, typing: {typing}");
        let mut read = if phone { Read::phone()? } else { Read::mac()? };
        if !phone {
            read.answered()?;
        }
        read.looked_at();
        if typing {
            let line = read.part("L2");
            read.press(&line)?;
            read.typed("ñ");
            read.waits();
            assert!(read.said()?.contains('ñ'), "{at}");
        }
        let was = read.said()?;
        let key = match sign {
            "menu" => read.part(sign),
            own => own.to_owned(),
        };
        read.press(&key)?;
        let open = |read: &Read| yd_ui::menu::open(&read.runtime.state);
        assert!(open(&read), "{at}");
        read.typed("é");
        read.waits();
        assert_eq!(read.said()?, was, "{at}");
        let (key, mods) = (Key::Escape, Mods::default());
        read.runtime.key(KeyEvent { key, mods });
        settle(&mut read.runtime);
        assert!(!open(&read), "{at}: Escape");
        read.typed("ö");
        read.waits();
        assert!(read.said()?.contains('ö'), "{at}: closed again");
    }
    Ok(())
}

/// Dies with the end of a word typed to the chat in a file: its host answered in the middle of it,
/// and the file, pressed before, took the keyboard.
#[test]
fn an_answer_that_comes_late_leaves_the_keyboard_where_it_is() -> Check {
    let boxed = "chat-8.composer.input";
    for first in [None, Some(boxed)] {
        let mut read = Read::mac()?;
        if let Some(first) = first {
            read.press(first)?;
        }
        let line = read.part("L2");
        read.press(&line)?;
        read.waits();
        read.press(boxed)?;
        read.typed("hé");
        read.answered()?;
        read.waits();
        read.typed("llo");
        read.waits();
        assert_eq!(read.said()?, SAID);
        let edits = &read.runtime.state.edits;
        let words: Vec<_> = edits.values().map(|edit| edit.text.as_str()).collect();
        assert!(words.contains(&"héllo"), "{words:?}");

        // Pressed and not left, the file takes what is typed as soon as it can.
        let mut read = Read::mac()?;
        if let Some(first) = first {
            read.press(first)?;
        }
        read.press(&line)?;
        read.typed("ñ");
        read.answered()?;
        read.waits();
        read.typed("o");
        read.waits();
        assert!(read.said()?.contains("ño"), "{first:?}: {}", read.said()?);
    }
    Ok(())
}

/// Dies with a paste that is lost because it comes while the first letter waits for a tap.
#[test]
fn a_paste_behind_the_first_letter_goes_in_behind_it() -> Check {
    let mut read = Read::phone()?;
    let was = read.said()?;
    read.typed("ñ");
    read.runtime.paste("é\nü");
    read.runtime.frame(1.0 / 60.0);
    read.waits();
    assert_eq!(read.said()?, format!("ñé\nü{was}"));
    Ok(())
}

/// Dies with a letter meant for a list, taken out of it and put in the file that is the pane in
/// use: the lists of a Mac keep the keyboard once a row of theirs is pressed or reached.
#[test]
fn a_letter_for_a_list_stays_out_of_the_file() -> Check {
    let row = format!("files-1.row.{PATH}");
    let tab = "changes-2.tab-0.pane-tab";
    let chat = "shell.thread.rate-limit-uploads.sidebar-row";
    let mut wrong = Vec::new();
    for list in [&row, BUTTON, tab, chat] {
        let mut read = Read::mac()?;
        read.answered()?;
        read.looked_at();
        if list == tab {
            read.runtime
                .update(|_, tx| tx.focus("changes-2.tab-0.pane-tab", true));
            settle(&mut read.runtime);
        } else {
            read.press(list)?;
        }
        if *list == row {
            let (key, mods) = (Key::Down, Mods::default());
            read.runtime.key(KeyEvent { key, mods });
            settle(&mut read.runtime);
        }
        let holds = |read: &mut Read| {
            let held = Rc::new(RefCell::new(None));
            let out = held.clone();
            read.runtime
                .update(move |_, tx| *out.borrow_mut() = tx.focused().map(str::to_owned));
            held.take()
        };
        let held = holds(&mut read);
        assert!(held.is_some(), "{list} has no keyboard");
        read.typed("ñ");
        read.waits();
        if read.said()? != SAID || holds(&mut read) != held {
            wrong.push(list.to_owned());
        }
    }
    assert!(wrong.is_empty(), "the letter left {wrong:?}");
    Ok(())
}

/// Dies with a letter lost after a press on the tab of the file that shows: the tab keeps the
/// keyboard. The tab of a file that only waits keeps its letter.
#[test]
fn a_letter_after_a_press_on_the_files_tab_goes_into_it() -> Check {
    let mut read = Read::mac()?;
    read.answered()?;
    read.looked_at();
    let shown = read.runtime.elements();
    let own = shown.iter().filter(|e| !e.exiting);
    let own = own.filter_map(|e| e.key.clone());
    let bar = read.part("tab-");
    let own: Vec<_> = own
        .filter(|key| key.starts_with(&bar) && key.ends_with(".pane-tab"))
        .collect();
    let mut took = Vec::new();
    for tab in own {
        let mut read = Read::mac()?;
        read.answered()?;
        read.looked_at();
        let at = tab.clone();
        read.runtime.update(move |_, tx| tx.focus(at, true));
        settle(&mut read.runtime);
        read.typed("ñ");
        read.waits();
        took.push(read.said()?.contains('ñ'));
        if took.last() == Some(&true) {
            let mut read = Read::mac()?;
            read.answered()?;
            read.press(&tab)?;
            read.typed("ñ");
            read.waits();
            assert!(read.said()?.contains('ñ'), "{tab} pressed");
        }
    }
    let took: Vec<_> = took.iter().filter(|took| **took).collect();
    assert_eq!(took.len(), 1, "one tab is the file's on show");
    Ok(())
}

/// Dies with the letters of a sent message that is written again in the file beside the chat, or
/// with the ones typed once its box has lost the keyboard.
#[test]
fn a_message_written_again_keeps_its_letters_from_the_file_beside_it() -> Check {
    let mut read = Read::mac()?;
    read.answered()?;
    {
        let mut hub = read.runtime.state.hub.try_borrow_mut()?;
        for thread in hub.model.wire.threads.values_mut() {
            thread.state = yd_core::reduce::threads::Run::Idle { stop: None };
            for message in &mut thread.transcript.messages {
                message.entry = Some(yd_core::ids::EntryId::new("stored"));
            }
        }
    }
    read.looked_at();
    let shown = read.runtime.elements();
    let mut keys = shown.iter().filter(|e| !e.exiting);
    let mut key = |end: &str| {
        let ours = |key: &&str| key.contains(".message.") && key.ends_with(end);
        let key = keys.find_map(|e| e.key.as_deref().filter(ours));
        key.map(str::to_owned).ok_or("no message to edit")
    };
    let edit = key(".edit")?;
    let reveal = rune::rune_a11y::Action::ScrollIntoView;
    read.runtime.accessibility_action(&edit, reveal, None);
    settle(&mut read.runtime);
    read.press(&edit)?;
    let chat = one(&read.runtime, PaneKind::Chat)?;
    let boxed = |read: &Read| {
        let edits = &read.runtime.state.edits;
        let own = edits.iter().filter(|(field, _)| field.0 == Some(chat));
        own.map(|(_, edit)| edit.text.clone()).collect::<String>()
    };
    let words = boxed(&read);
    assert!(!words.is_empty(), "the message is in the box");
    read.typed("ñ");
    read.waits();
    assert_eq!(read.said()?, SAID);
    assert_eq!(boxed(&read), words + "ñ");
    read.runtime.update(|_, tx| tx.blur());
    settle(&mut read.runtime);
    read.typed("ñ");
    read.waits();
    assert_eq!(read.said()?, SAID, "its box has no keyboard");
    Ok(())
}
