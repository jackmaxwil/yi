//! The session list on a phone: the box the next chat is typed in, the host's chip over it.

use rune::{Key, KeyEvent};
use yd_core::ids::{Millis, ThreadId};
use yd_core::reduce::state::Link;
use yd_core::wire::event::Down;
use yd_panes::new_chat::view::{FOLDERS, PROJECT, record};
use yd_ui::grid_view::view::narrow::{self, Screen};

use super::{ALLOWED, Check, MAIN, Phone, THREAD, opened};

/// Dies with no box under the list, a folder picked there leaving the list, or a send from it
/// landing anywhere but the new session's own chat, in the folder picked.
#[test]
fn a_chat_typed_under_the_list_starts_in_the_folder_picked_there_and_opens() -> Check {
    let mut phone = Phone::start(ALLOWED)?;
    phone.until("the host answers", |model| {
        matches!(model.wire.link, Link::Up { .. })
    })?;
    record(&phone.runtime.state, "/srv/tally");
    phone.press("phone.back")?;
    phone.press(PROJECT)?;
    phone.press(&format!("{FOLDERS}.tally"))?;
    phone.rect("narrow.threads")?;
    phone.press("new-chat.composer.input")?;
    let words = KeyEvent::from(Key::Text("count the files".into()));
    phone.runtime.key(words);
    phone.frame();
    phone.press("new-chat.composer.send")?;
    let screen = {
        let hub = phone.runtime.state.hub.try_borrow()?;
        narrow::of(&hub, MAIN).map(|one| one.screen)
    };
    assert_eq!(screen, Some(Screen::Pane), "the list gives way to the chat");
    phone.until("the session is made", |model| {
        model.wire.threads.contains_key(&ThreadId::new(THREAD))
    })?;
    phone.rect("narrow.back")?;
    let asked: Vec<_> = phone.heard.try_iter().collect();
    let new = asked.iter().find(|frame| frame["method"] == "session/new");
    let cwd = new.map(|frame| frame["params"]["cwd"].clone());
    assert_eq!(cwd, Some("/srv/tally".into()), "{asked:?}");
    Ok(())
}

/// Dies with the host's chip over a chat whose link is up, or none there once it drops: the
/// list always has it, and it says its name only aloud.
#[test]
fn the_computer_is_over_the_list_and_over_a_chat_only_once_its_link_drops() -> Check {
    const CHIP: &str = "phone.hosts.open";
    let mut phone = opened(ALLOWED, THREAD)?;
    assert!(phone.rect(CHIP).is_err(), "nothing dropped: no chip");
    phone.press("narrow.back")?;
    phone.rect(CHIP)?;
    let shown = phone.runtime.elements();
    let said = shown.iter().filter_map(|e| e.text.as_deref());
    assert_eq!(said.filter(|t| *t == "Hosts").count(), 0, "the icon alone");
    drop(shown);
    phone.press(&format!("shell.thread.{THREAD}.sidebar-row"))?;
    if let Ok(mut hub) = phone.runtime.state.hub.try_borrow_mut() {
        hub.model.wire.link = Link::Down {
            why: Down::Closed("the Mac went to sleep".to_owned()),
            since: Millis(1),
        };
    }
    phone.frame();
    phone.rect(CHIP)?;
    Ok(())
}
