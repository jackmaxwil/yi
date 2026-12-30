//! Typing that begins in a file which is read, in the whole window: what lies over a pane there,
//! and where else the keyboard is, no test of the pane alone can see.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use rune::TouchPhase;
use yd_core::feed::{FILES, FeedEvent};
use yd_core::ids::{Millis, PaneId, ThreadId};
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::drafts::stand_in::Host;
use yd_core::reduce::drafts::{DraftAct, DraftId, DraftMsg};
use yd_core::reduce::searches::stand_in::answer;
use yd_core::row::Row;
use yd_panes::code_view::edit;
use yd_ui::grid_view::picker::BUTTON;
use yd_ui::grid_view::view::{Act, act, narrow};
use yd_ui::win::dispatch;

use super::bar::one;
use super::*;

const PATH: &str = "src/main.rs";
const SAID: &str = "fn main() {}\nlet é = 1;\nlet b = 2;\n";

/// A third of a second of frames.
const SOON: usize = 20;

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
        settle(&mut runtime, SOON);
        tap(&mut runtime, &format!("files-1.row.{PATH}"))?;
        runtime.update(|win, _| {
            let text = Row::new(format!("file:{PATH}")).text("path", PATH);
            let text = FeedEvent::Upsert(text.text("text", SAID));
            dispatch(win, Msg::Feed(FILES, text));
        });
        settle(&mut runtime, SOON);
        Read::on(runtime)
    }

    /// A wide iPad: the chat beside the file, both for fingers.
    fn pad() -> Result<Read, Box<dyn Error>> {
        let mut read = Read::mac()?;
        read.runtime.update(|win, _| {
            if let Ok(mut hub) = win.hub.try_borrow_mut() {
                hub.model.tokens = yd_ui::theme::scale::wide(hub.model.tokens.clone(), 1.0);
            }
        });
        settle(&mut read.runtime, SOON);
        Ok(read)
    }

    fn phone() -> Result<Read, Box<dyn Error>> {
        let mut runtime = unframed_at("shell/narrow-file", (402.0, 874.0))?;
        runtime.update(|win, _| narrow::change(win, |one| one.insets = None));
        settle(&mut runtime, SOON);
        Read::on(runtime)
    }

    fn on(mut runtime: Runtime<Win>) -> Result<Read, Box<dyn Error>> {
        runtime.set_key_platform(rune::KeyPlatform::Mac);
        let pane = one(&runtime, PaneKind::Code)?;
        let id = edit::id_of(&*runtime.state.hub.try_borrow()?, pane).ok_or("no file")?;
        Ok(Read { runtime, pane, id })
    }

    /// The host says how the file stands: it can be typed into.
    fn answered(&mut self) -> Result<Host, Box<dyn Error>> {
        self.told(None)
    }

    /// The host says how the file stands: `only` is why it cannot be typed into.
    fn told(&mut self, only: Option<&str>) -> Result<Host, Box<dyn Error>> {
        let path = self.id.path.clone();
        let path = path.find("src/").and_then(|at| path.get(at..));
        let mut host = Host::on(&self.id, path.ok_or("no path")?, SAID);
        host.read_only = only.map(str::to_owned);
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
        settle(&mut self.runtime, SOON);
        Ok(host)
    }

    /// The pane now shows `path`, which the host sends and has nothing against writing.
    fn opened(&mut self, path: &'static str) -> Check {
        let id = edit::id_of(&*self.runtime.state.hub.try_borrow()?, self.pane);
        self.id = id.ok_or("no file")?;
        assert!(self.id.path.ends_with(path), "{:?}", self.id);
        self.runtime.update(move |win, _| {
            let text = Row::new(format!("file:{path}")).text("path", path);
            let text = FeedEvent::Upsert(text.text("text", SAID));
            dispatch(win, Msg::Feed(FILES, text));
        });
        self.answered()?;
        Ok(())
    }

    /// The person is in the file's pane, with no field that takes the keys.
    fn looked_at(&mut self) {
        let pane = self.pane;
        self.runtime.update(move |win, tx| {
            act(win, tx, Act::Focus(pane));
            tx.blur();
        });
        settle(&mut self.runtime, SOON);
    }

    fn typed(&mut self, words: &str) {
        for letter in words.chars() {
            let (key, mods) = (Key::Text(letter.to_string()), Mods::default());
            self.runtime.key(KeyEvent { key, mods });
            self.runtime.frame(1.0 / 60.0);
        }
    }

    fn enter(&mut self, mods: Mods) {
        let key = Key::Enter;
        self.runtime.key(KeyEvent { key, mods });
    }

    /// The chat's agent asks to run a command. What the window sends from then on.
    fn ask(&mut self) -> Result<Rc<RefCell<Vec<String>>>, Box<dyn Error>> {
        ask(&mut self.runtime, &self.id.thread)
    }

    /// Longer than a letter waits for a tap.
    fn waits(&mut self) {
        std::thread::sleep(Duration::from_millis(300));
        settle(&mut self.runtime, SOON);
    }

    fn press(&mut self, key: &str) -> Check {
        let (x, y) = centre(&self.runtime, key)?;
        self.runtime.pointer_move(x, y);
        self.runtime.pointer_down(x, y);
        self.runtime.pointer_up(x, y);
        settle(&mut self.runtime, SOON);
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

/// The agent of `thread` asks to run a command. What the window sends from then on.
fn ask(
    runtime: &mut Runtime<Win>,
    thread: &ThreadId,
) -> Result<Rc<RefCell<Vec<String>>>, Box<dyn Error>> {
    let thread = thread.as_str();
    let ask = format!(
        r#"{{"dir":"recv","frame":{{"jsonrpc":"2.0","id":"perm-é","method":"session/request_permission","params":{{"sessionId":"{thread}","title":"bash requires permission","options":[{{"optionId":"allow_once","name":"Allow once","kind":"allow_once"}}]}}}}}}"#
    );
    {
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        // The scene's own asks would be answered before this one.
        hub.model.wire.asks.clear();
        play(&mut hub.model, &ask)?;
    }
    settle(runtime, 2 * SOON);
    assert_eq!(runtime.state.hub.try_borrow()?.model.wire.asks.len(), 1);
    sent(runtime)
}

/// Whether the ask of [`ask`] was answered.
fn answered(sent: &Rc<RefCell<Vec<String>>>) -> bool {
    sent.borrow().iter().any(|line| line.contains("perm-é"))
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
        settle(&mut read.runtime, SOON);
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

/// Dies with a Return right behind the first letter taken as the window's Allow: the line break is
/// lost, the phone leaves the file for the chat, or what waits there is allowed.
#[test]
fn a_return_behind_the_first_letter_is_the_files() -> Check {
    for (phone, asked) in [(false, false), (false, true), (true, false), (true, true)] {
        let at = format!("phone: {phone}, asked: {asked}");
        let mut read = if phone { Read::phone()? } else { Read::mac()? };
        if !phone {
            read.answered()?;
        }
        let sent = if asked { Some(read.ask()?) } else { None };
        read.looked_at();
        let was = read.said()?;
        read.typed("ñ");
        read.enter(Mods::default());
        read.typed("d");
        read.waits();
        assert_eq!(read.said()?, format!("ñ\nd{was}"), "{at}");
        assert!(live(&read.runtime, &read.part("code")), "{at}");
        assert!(!sent.as_ref().is_some_and(answered), "{at}");
    }
    Ok(())
}

/// Dies with a Return meant for a file that takes no letter, for a menu, for a panel or for a field
/// allowing what the chat asks for, or taking the phone from its file.
#[test]
fn a_return_meant_for_something_else_answers_no_ask() -> Check {
    let menu = |read: &mut Read, part: &str| {
        let sign = read.part(part);
        read.press(&sign)
    };
    let (none, held) = (Mods::default(), cmd());
    let mut wrong = Vec::new();
    for (phone, over, mods) in [
        (false, "a refusal", none),
        (true, "a refusal", none),
        (true, "nothing", none),
        (false, "menu", none),
        (false, "menu", held),
        (true, "menu", none),
        (false, "right", none),
        (true, "narrow.session", none),
        (false, BUTTON, none),
        (false, "shell.bell", none),
        (false, "shell.bell", held),
        (false, "shell.command-box", none),
        (false, "find", held),
    ] {
        let at = format!("phone: {phone}, {over}, {mods:?}");
        let mut read = if phone { Read::phone()? } else { Read::mac()? };
        read.told((over == "a refusal").then_some("it is too large"))?;
        let sent = read.ask()?;
        read.looked_at();
        match over {
            "nothing" => {}
            "a refusal" => {
                read.typed("ñ");
                read.waits();
            }
            "menu" => menu(&mut read, "menu")?,
            "right" => {
                let row = "shell.thread.migrate-sessions-to-uuids.sidebar-row";
                let (x, y) = centre(&read.runtime, row)?;
                read.runtime.secondary_down(x, y);
                read.runtime.secondary_up(x, y);
                settle(&mut read.runtime, SOON);
            }
            "find" => {
                let (key, mods) = (Key::Text("f".to_owned()), cmd());
                read.runtime.key(KeyEvent { key, mods });
                settle(&mut read.runtime, SOON);
            }
            own => read.press(own)?,
        }
        read.enter(mods);
        read.waits();
        if answered(&sent) || !live(&read.runtime, &read.part("code")) {
            wrong.push(at);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// Dies with a key for a menu answering the ask of a chat whose box or card still has the keyboard,
/// or with Escape there on its way to stopping the turn and the menu still open.
#[test]
fn a_key_for_a_menu_answers_no_ask_where_the_chat_has_the_keyboard() -> Check {
    let (none, held) = (Mods::default(), cmd());
    let row = "shell.thread.migrate-sessions-to-uuids.sidebar-row";
    let mut wrong = Vec::new();
    for card in [None, Some("asks.row.perm-é")] {
        let mut read = Read::mac()?;
        read.answered()?;
        let chat = format!("chat-{}", one(&read.runtime, PaneKind::Chat)?.0);
        let dots = read.part("menu");
        for over in [Some(true), Some(false), None] {
            for (key, mods) in [(Key::Enter, none), (Key::Enter, held), (Key::Escape, none)] {
                let sent = read.ask()?;
                read.press(&format!("{chat}.composer.input"))?;
                if let Some(card) = card.map(|card| format!("{chat}.{card}")) {
                    assert!(live(&read.runtime, &card));
                    read.runtime.update(move |_, tx| tx.focus(card, false));
                    settle(&mut read.runtime, SOON);
                }
                match over {
                    Some(true) => read.press(&dots)?,
                    Some(false) => {
                        let (x, y) = centre(&read.runtime, row)?;
                        read.runtime.secondary_down(x, y);
                        read.runtime.secondary_up(x, y);
                        settle(&mut read.runtime, SOON);
                    }
                    None => {}
                }
                let escape = key == Key::Escape;
                let at = format!("{card:?}, a file's dots: {over:?}, {key:?}, {mods:?}");
                read.runtime.key(KeyEvent { key, mods });
                settle(&mut read.runtime, SOON);
                let open = yd_ui::menu::open(&read.runtime.state);
                let said = read.runtime.elements().into_iter().filter_map(|e| e.text);
                let stops = said
                    .into_iter()
                    .any(|said| said.contains("Esc again stops"));
                let left = over.is_some() && !escape;
                if answered(&sent) != over.is_none() || open != left || stops {
                    wrong.push(at);
                }
                read.runtime.update(|win, _| _ = yd_ui::menu::shut(win));
                settle(&mut read.runtime, SOON);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// Dies with a Return over a phone's commit sheet leaving it for the chat, whose ask waits.
#[test]
fn a_return_over_the_commit_sheet_stays_on_it() -> Check {
    let mut runtime = unframed_at("shell/narrow-commit", (402.0, 874.0))?;
    settle(&mut runtime, SOON);
    let pane = one(&runtime, PaneKind::Changes)?;
    let sheet = format!("changes-{}.foot.sheet", pane.0);
    let thread = {
        let hub = runtime.state.hub.try_borrow()?;
        let shown = yd_ui::shown::thread(&hub, runtime.state.window);
        shown.ok_or("no thread")?.id.clone()
    };
    ask(&mut runtime, &thread)?;
    runtime.update(|_, tx| tx.blur());
    assert!(live(&runtime, &sheet));
    strike(&mut runtime, Key::Enter, Mods::default());
    assert!(live(&runtime, &sheet));
    Ok(())
}

/// Dies with a commit sheet that is no longer drawn, as the window was made wide, keeping every key
/// from the ask in view.
#[test]
fn a_commit_sheet_left_open_in_a_window_made_wide_keeps_no_key() -> Check {
    let mut runtime = unframed_at("shell/narrow-commit", (402.0, 874.0))?;
    settle(&mut runtime, SOON);
    let pane = one(&runtime, PaneKind::Changes)?;
    let sheet = format!("changes-{}.foot.sheet", pane.0);
    assert!(live(&runtime, &sheet));
    let over = |runtime: &Runtime<Win>| -> Result<bool, Box<dyn Error>> {
        let hub = runtime.state.hub.try_borrow()?;
        Ok(yd_panes::acts::over(&hub, runtime.state.window))
    };
    assert!(over(&runtime)?);
    {
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        hub.stage = yd_ui::pane::Stage::App;
        narrow::set(&mut hub, root::MAIN, false);
    }
    runtime.set_viewport((1200.0, 750.0), 1.0);
    settle(&mut runtime, SOON);
    assert!(!live(&runtime, &sheet));
    assert!(!over(&runtime)?);
    Ok(())
}

/// Dies with Return no longer the window's Allow while a file is only looked at beside the chat, on
/// a Mac or a wide iPad, or once what lay over the window is closed.
#[test]
fn a_return_beside_a_file_that_is_only_read_still_allows() -> Check {
    for (pad, opened) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut read = if pad { Read::pad()? } else { Read::mac()? };
        read.answered()?;
        let sent = read.ask()?;
        read.looked_at();
        if opened {
            let menu = read.part("menu");
            read.press(&menu)?;
            let (key, mods) = (Key::Escape, Mods::default());
            read.runtime.key(KeyEvent { key, mods });
            settle(&mut read.runtime, SOON);
        }
        read.enter(Mods::default());
        settle(&mut read.runtime, SOON);
        assert!(answered(&sent), "pad: {pad}, opened: {opened}");
    }
    Ok(())
}

/// Dies with a paste that is lost because it comes while the first letter waits for a tap.
#[test]
fn a_paste_behind_the_first_letter_goes_in_behind_it() -> Check {
    let mut read = Read::phone()?;
    let was = read.said()?;
    read.typed("ñ");
    read.runtime.paste("é\r\nü");
    read.runtime.frame(1.0 / 60.0);
    read.waits();
    assert_eq!(read.said()?, format!("ñé\nü{was}"));
    Ok(())
}

/// Dies with a paste that is the first act over a file and is lost, or that goes in where a letter
/// would not: behind an open menu, or while the chat's box or a list has the keyboard.
#[test]
fn a_paste_begins_typing_as_a_letter_does() -> Check {
    for (phone, over, goes) in [
        (false, "", true),
        (true, "", true),
        (false, "menu", false),
        (true, "menu", false),
        (false, "chat-8.composer.input", false),
        (false, "files-1.row.src/main.rs", false),
    ] {
        let at = format!("phone: {phone}, over: {over}");
        let mut read = if phone { Read::phone()? } else { Read::mac()? };
        if !phone {
            read.answered()?;
        }
        read.looked_at();
        let was = read.said()?;
        match over {
            "" => {}
            "menu" => {
                let sign = read.part(over);
                read.press(&sign)?;
            }
            own => read.press(own)?,
        }
        // The words of a Windows page.
        read.runtime.paste("é\r\nü");
        read.runtime.frame(1.0 / 60.0);
        read.waits();
        let put = if goes { "é\nü" } else { "" };
        assert_eq!(read.said()?, format!("{put}{was}"), "{at}");
    }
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
            settle(&mut read.runtime, SOON);
        } else {
            read.press(list)?;
        }
        if *list == row {
            let (key, mods) = (Key::Down, Mods::default());
            read.runtime.key(KeyEvent { key, mods });
            settle(&mut read.runtime, SOON);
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
        settle(&mut read.runtime, SOON);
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
    settle(&mut read.runtime, SOON);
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
    settle(&mut read.runtime, SOON);
    read.typed("ñ");
    read.waits();
    assert_eq!(read.said()?, SAID, "its box has no keyboard");
    Ok(())
}

/// Dies with a letter in a file the person has left, read or typed into, for a place that took the
/// keyboard or one that did not. A step to the file brings the typing back.
#[test]
fn a_letter_goes_into_no_file_the_person_has_left() -> Check {
    let mut wrong = Vec::new();
    let places = [
        "chat-8.composer.input",
        "chat-8.message.5.meta",
        "chat-8.agents.unrecorded.headline",
        "shell.title",
        "shell.thread.rate-limit-uploads.sidebar-row",
        "⌘K",
        "the menu",
    ];
    let begun = [
        "chat-8.message.5.meta",
        "chat-8.agents.unrecorded.headline",
        "shell.title",
    ];
    let read_only = places.into_iter().map(|left| (left, false));
    for (left, typed) in read_only.chain(begun.map(|left| (left, true))) {
        let mut read = Read::mac()?;
        read.answered()?;
        read.looked_at();
        if typed {
            let line = read.part("L2");
            read.press(&line)?;
            read.typed("a");
            read.waits();
            assert_ne!(read.said()?, SAID);
        }
        let was = read.said()?;
        if left == "⌘K" {
            strike(&mut read.runtime, Key::Text("k".to_owned()), cmd());
            strike(&mut read.runtime, Key::Escape, Mods::default());
        } else if left == "the menu" {
            // Closed by a press on the chat beside it.
            let (sign, chat) = (read.part("menu"), "chat-8.message.5.meta");
            read.press(&sign)?;
            read.press(chat)?;
        } else {
            read.press(left)?;
        }
        read.typed("ñ");
        read.waits();
        if read.said()? != was {
            wrong.push((left, typed));
        }
        read.looked_at();
        read.typed("ö");
        read.waits();
        assert!(read.said()?.contains('ö'), "back from {left}");
    }
    assert!(wrong.is_empty(), "left for {wrong:?}");
    Ok(())
}

/// Dies with the keyboard taken from a file by a press on what belongs to it, or from the chat's
/// box by a press in the chat; and with ⌘S or ⌘C lost after a press that took it.
#[test]
fn a_press_takes_the_keyboard_only_from_a_file_that_was_left() -> Check {
    let holds = |read: &mut Read, key: &str| {
        let holds = Rc::new(RefCell::new(false));
        let (out, key) = (holds.clone(), key.to_owned());
        read.runtime
            .update(move |_, tx| *out.borrow_mut() = tx.focus_within(&key));
        holds.take()
    };
    let typing = || -> Result<Read, Box<dyn Error>> {
        let mut read = Read::mac()?;
        read.answered()?;
        let line = read.part("L2");
        read.press(&line)?;
        read.typed("a");
        read.waits();
        Ok(read)
    };

    let mut read = typing()?;
    let (text, sign, finds) = (
        read.part("edit"),
        read.part("menu"),
        read.part("find.query"),
    );
    assert!(holds(&mut read, &text));
    read.press(&sign)?;
    assert!(holds(&mut read, &text), "its menu");
    let (key, mods) = (Key::Escape, Mods::default());
    read.runtime.key(KeyEvent { key, mods });
    strike(&mut read.runtime, Key::Text("f".into()), cmd());
    read.press(&finds)?;
    assert!(holds(&mut read, &finds), "its find bar");

    // A line beside it, or the edge of the list of chats, dragged to make room.
    let mut read = typing()?;
    let shown = read.runtime.elements();
    let line = |key: &&str| key.starts_with("grid.line.right-");
    let lines = shown.iter().filter_map(|e| e.key.as_deref()).filter(line);
    let mut lines: Vec<_> = lines.map(str::to_owned).collect();
    assert!(!lines.is_empty(), "no line between two panes");
    lines.push("shell.sidebar.edge".to_owned());
    for line in lines {
        let (x, y) = centre(&read.runtime, &line)?;
        read.runtime.pointer_move(x, y);
        read.runtime.pointer_down(x, y);
        read.runtime.pointer_move(x + 9.0, y);
        read.runtime.pointer_up(x + 9.0, y);
        settle(&mut read.runtime, SOON);
        assert!(holds(&mut read, &text), "{line}");
    }

    let mut read = typing()?;
    let boxed = "chat-8.composer.input";
    read.press(boxed)?;
    read.press("chat-8.message.5.meta")?;
    assert!(holds(&mut read, boxed), "the chat's box");

    // Words of the chat are picked with the pointer and copied, and the file is saved.
    let mut read = Read::mac()?;
    let mut host = read.answered()?;
    let line = read.part("L2");
    read.press(&line)?;
    let clipboard = rune::clipboard::memory();
    read.runtime.use_clipboard(&clipboard);
    let sent = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&sent);
    let mut hub = read.runtime.state.hub.try_borrow_mut()?;
    hub.set_sink(move |effect| sink.borrow_mut().push(effect));
    drop(hub);
    read.typed("a");
    let reveal = rune::rune_a11y::Action::ScrollIntoView;
    let bubble = "chat-8.message.2.bubble";
    read.runtime.accessibility_action(bubble, reveal, None);
    settle(&mut read.runtime, SOON);
    let shown = read.runtime.elements();
    let asked = |text: &&str| text.starts_with("Uploads can be hammered.");
    let asked = |e: &&ElementInfo| !e.exiting && e.text.as_deref().filter(asked).is_some();
    // Its last line.
    let [x, y, w, h] = shown.iter().find(asked).ok_or("no words")?.rect;
    let (y, right) = (y + h - 6.0, x + w - 1.0);
    let runtime = &mut read.runtime;
    runtime.pointer_move(x + 1.0, y);
    runtime.pointer_down(x + 1.0, y);
    settle(runtime, SOON);
    runtime.pointer_move(right, y);
    settle(runtime, SOON);
    runtime.pointer_up(right, y);
    settle(runtime, SOON);
    assert!(!holds(&mut read, &text), "the words of the chat");
    strike(&mut read.runtime, Key::Text("c".into()), cmd());
    let copied = clipboard.text().map(|text| text.to_string());
    assert_eq!(copied.as_deref(), Some("After."), "⌘C from the chat");
    strike(&mut read.runtime, Key::Text("s".into()), cmd());
    for _ in 0..4 {
        read.waits();
        let asks = std::mem::take(&mut *sent.borrow_mut());
        host.answer(&mut read.runtime.state.hub.try_borrow_mut()?.model, asks);
    }
    assert!(host.disk.contains('a'), "⌘S from the chat");
    Ok(())
}

/// Dies with the words after a scroll of the chat lost: on an iPad the finger that scrolls it took
/// the keyboard from the file beside it.
#[test]
fn a_finger_that_scrolls_the_chat_leaves_the_keyboard_in_the_file() -> Check {
    let mut read = Read::pad()?;
    read.answered()?;
    let line = read.part("L2");
    read.press(&line)?;
    read.typed("a");
    read.waits();
    let was = read.said()?;
    assert_ne!(was, SAID);
    let (x, y) = centre(&read.runtime, "chat-8.conversation")?;
    let answer = "chat-8.message.5.answer";
    let (_, before) = centre(&read.runtime, answer)?;
    let at = read.runtime.clock();
    read.runtime.touch(1, TouchPhase::Started, x, y, at);
    read.runtime.frame(1.0 / 60.0);
    for step in 1..=6_u8 {
        let (down, at) = (f32::from(step) * 12.0, at + f64::from(step) * 0.02);
        read.runtime.touch(1, TouchPhase::Moved, x, y + down, at);
        read.runtime.frame(1.0 / 60.0);
    }
    read.runtime
        .touch(1, TouchPhase::Ended, x, y + 72.0, at + 0.2);
    settle(&mut read.runtime, SOON);
    let (_, after) = centre(&read.runtime, answer)?;
    assert!(after > before + 30.0, "no scroll: {before}, {after}");
    read.typed("ñ");
    read.waits();
    assert_eq!(read.said()?.replacen('ñ', "", 1), was);
    assert!(read.said()?.contains('ñ'), "the letter is lost");
    Ok(())
}

/// Dies with a letter lost after a press on a file's path, on a row of its menu or beside that menu,
/// while the chat's box had the keyboard until then.
#[test]
fn a_press_on_the_file_brings_its_typing_back_from_the_chat() -> Check {
    for ended in ["", "window.context-menu.row.file.copy-path", "its path"] {
        let mut read = Read::mac()?;
        read.answered()?;
        read.press("chat-8.composer.input")?;
        let (path, sign) = (read.part("path"), read.part("menu"));
        read.press(&path)?;
        if !ended.is_empty() {
            read.press(&sign)?;
            read.press(if ended == "its path" { &path } else { ended })?;
        }
        read.runtime.update(|_, tx| tx.blur());
        settle(&mut read.runtime, SOON);
        read.typed("ñ");
        read.waits();
        assert!(read.said()?.contains('ñ'), "its menu ended by: {ended:?}");
    }
    Ok(())
}

/// Dies with the first letter lost after a file is opened from a phone's own list of files: a tap
/// gives the list's row the keyboard in the frame that opens the file.
#[test]
fn a_file_opened_from_a_phones_list_takes_the_first_letter() -> Check {
    let mut read = Read::phone()?;
    read.runtime.update(|win, _| {
        let mut scenes = yd_panes::registry::scenes();
        let files = scenes.find(|scene| scene.name == "files/mockup");
        if let (Some(files), Ok(mut hub)) = (files, win.hub.try_borrow_mut()) {
            (files.setup)(&mut hub);
        }
    });
    settle(&mut read.runtime, SOON);
    for key in [
        "narrow.bar.all",
        "narrow.all.files",
        "files-1.row.src/middleware/auth.rs",
    ] {
        read.press(key)?;
    }
    read.opened("src/middleware/auth.rs")?;
    read.typed("ñ");
    read.waits();
    assert_eq!(read.said()?, format!("ñ{SAID}"));
    Ok(())
}

/// Dies with a line found in another file that opens without its whole path, that takes no letter,
/// or that has no way back to the lines found.
#[test]
fn a_line_found_opens_its_file_to_type_in_and_back_returns_to_the_lines() -> Check {
    const FOUND: &str = "src/routes/upload.rs";
    let mut read = Read::phone()?;
    let hub = Rc::clone(&read.runtime.state.hub);
    let asked = Rc::<RefCell<Vec<Effect>>>::default();
    let sink = Rc::clone(&asked);
    hub.try_borrow_mut()?
        .set_sink(move |effect| sink.borrow_mut().push(effect));
    read.press(&read.part("finds"))?;
    strike(
        &mut read.runtime,
        Key::Text("LIMIT".into()),
        Mods::default(),
    );
    read.press(&read.part("find.everywhere"))?;
    // The window's own poll sends the search once the typing has paused.
    for _ in 0..4 {
        read.waits();
        let owed = std::mem::take(&mut *asked.borrow_mut());
        answer(&mut hub.try_borrow_mut()?.model, owed);
        // A frame of the server's wakes the window.
        read.runtime.update(|_, _| {});
    }
    read.waits();
    let shown = read.runtime.elements();
    let mut lines = shown.iter().filter_map(|e| e.key.as_deref());
    let line = lines.find(|key| key.ends_with(&format!(".hit.{FOUND}:24")));
    let line = line.ok_or("no line found")?;
    read.press(line)?;
    let whole = by_key(&read.runtime.elements(), &read.part("path")).and_then(|e| e.label.clone());
    assert_eq!(whole.as_deref(), Some(FOUND));

    read.opened(FOUND)?;
    read.typed("ñ");
    read.waits();
    let said = read.said()?;
    assert_eq!(said.replacen('ñ', "", 1), SAID, "{said}");
    assert_ne!(said, SAID);

    read.press("narrow.back")?;
    assert!(live(&read.runtime, line), "the lines as they were");
    Ok(())
}

type Posed = (Runtime<Win>, Rc<RefCell<Vec<String>>>);

/// `scene` with `row` pressed and words in the chat's box, and every line it sends from then on.
fn posed(scene: &str, row: Option<&str>) -> Result<Posed, Box<dyn Error>> {
    let mut runtime = unframed(scene)?;
    tools::linked(&mut runtime.state.hub.try_borrow_mut()?.model);
    settle(&mut runtime, SOON);
    if let Some(row) = row {
        tap(&mut runtime, row)?;
    }
    if live(&runtime, BOX) {
        runtime.update(|_, tx| tx.focus(BOX, false));
        settle(&mut runtime, 1);
        runtime.paste("né".to_owned());
        settle(&mut runtime, SOON);
    }
    let sent = sent(&runtime)?;
    Ok((runtime, sent))
}

const BOX: &str = "chat-8.composer.input";

/// All that is drawn, and the words of the question's card, which go on to the next question with an
/// answer.
fn drawn(runtime: &Runtime<Win>) -> Vec<String> {
    let shown = runtime.elements().into_iter().filter(|e| !e.exiting);
    let said = |e: ElementInfo| match e.path.contains(".question") {
        true => e.text.or(e.key),
        false => e.key,
    };
    shown.filter_map(said).collect()
}

/// Whether `key` changes what is drawn or sends anything, with the keyboard at `at`.
fn hits(runtime: &mut Runtime<Win>, sent: &RefCell<Vec<String>>, at: &str, key: &Key) -> bool {
    let at = at.to_owned();
    runtime.update(move |_, tx| tx.focus(at, false));
    settle(runtime, 1);
    let was = drawn(runtime);
    let (key, mods) = (key.clone(), Mods::default());
    runtime.key(KeyEvent { key, mods });
    settle(runtime, 2);
    !sent.take().is_empty() || drawn(runtime) != was
}

/// Dies with a button under an open menu, or the words in the chat's box, that a key for the menu
/// presses or sends: Allow had the keyboard, and Return for a file's menu allowed the command.
#[test]
fn a_key_for_a_menu_presses_nothing_under_it() -> Check {
    let agent = Some("agents-0.row.tests");
    let scenes: [(&str, Option<&str>, &[&str]); 4] = [
        (
            "shell/everything",
            None,
            &["chat-8.asks.row.perm-1.approval.allow", BOX],
        ),
        (
            "shell/narrow-asked",
            None,
            &["chat-8.question.option.1", "chat-8.question.skip", BOX],
        ),
        // Return there folds the row and Space peeks, so neither presses its Allow.
        ("agents/live", agent, &[]),
        ("trace/live", None, &["trace-0.detail.wait-c1.trace.run"]),
    ];
    let (space, mut wrong) = (Key::Text(" ".into()), Vec::new());
    for (scene, row, answers) in scenes {
        for at in answers {
            let (mut runtime, sent) = posed(scene, row)?;
            let done = hits(&mut runtime, &sent, at, &Key::Enter);
            assert!(done, "{at} with no menu");
        }
        let under = || -> Result<_, Box<dyn Error>> {
            let (mut runtime, sent) = posed(scene, row)?;
            let pane = answers.first().copied().unwrap_or("agents-0.rows");
            runtime.update(move |win, _| {
                assert!(yd_ui::menu::context::secondary(win, [40.0; 2], pane, None));
            });
            settle(&mut runtime, SOON);
            Ok((runtime, sent))
        };
        let (mut runtime, mut sent) = under()?;
        let shown = runtime.elements().into_iter().filter(|e| !e.exiting);
        let held = shown.filter(|e| e.role == "button" || e.key.as_deref() == Some(BOX));
        // The menu's own rows, and the name that opens a phone's list of chats, which is a menu too.
        let own = [yd_ui::menu::context::KEY, "narrow.session"];
        let held = held.filter_map(|e| e.key);
        let held = held.filter(|key| !own.iter().any(|own| key.starts_with(own)));
        let held: Vec<String> = held.collect();
        assert!(answers.iter().all(|at| held.iter().any(|held| held == at)));
        for at in held {
            for key in [&Key::Enter, &space] {
                if hits(&mut runtime, &sent, &at, key) {
                    wrong.push(format!("{scene}: {key:?} on {at}"));
                    // What the key did may keep the next ones from the rest.
                    (runtime, sent) = under()?;
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// Dies with a Return the window leaves alone over a menu or the bell's panel: the Mac's menu bar
/// has its own Allow on that key, for any the window has no use for.
#[test]
fn a_key_that_may_not_answer_is_not_left_to_the_menu_bar() -> Check {
    for bell in [false, true] {
        for mods in [Mods::default(), cmd()] {
            let mut read = Read::mac()?;
            read.answered()?;
            let sent = read.ask()?;
            read.runtime.update(move |win, tx| match bell {
                true => assert!(yd_panes::notifications::view::run(
                    win,
                    tx,
                    yd_panes::notifications::view::TOGGLE,
                )),
                false => assert!(yd_ui::menu::context::secondary(
                    win, [40.0; 2], "chat-8", None
                )),
            });
            settle(&mut read.runtime, SOON);
            read.runtime.update(move |win, tx| {
                let key = Key::Enter;
                assert!(root::on_key(win, &KeyEvent { key, mods }, tx), "{bell}");
            });
            assert!(!answered(&sent), "bell: {bell}, {mods:?}");
        }
    }
    Ok(())
}

/// Dies with a phone's list of chats, which counts as a menu, deaf to the Return that opened it or
/// to one on a chat in it.
#[test]
fn a_return_reaches_the_list_of_chats() -> Check {
    let mut runtime = unframed("shell/narrow-asked")?;
    settle(&mut runtime, SOON);
    let sent = sent(&runtime)?;
    for at in ["narrow.session", "narrow.sessions.all"] {
        hits(&mut runtime, &sent, "narrow.session", &Key::Enter);
        settle(&mut runtime, SOON);
        assert!(yd_ui::menu::open(&runtime.state));
        hits(&mut runtime, &sent, at, &Key::Enter);
        assert!(!yd_ui::menu::open(&runtime.state), "{at}");
    }
    Ok(())
}
