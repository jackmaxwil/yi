//! New chat on a far host: a fresh phone knows no folder, so one is typed and the host's own
//! refusal is shown; a thread's `/new` and Esc reach New chat and the way back from it.

use yd_panes::new_chat::view::{CHOOSE, HOST_FOLDER, PROJECT};

use super::*;

const HOST: &str = "studio";

fn type_in(phone: &mut Phone, field: &str, words: &str) -> Check {
    phone.press(field)?;
    phone
        .runtime
        .key(KeyEvent::from(Key::Text(words.to_owned())));
    phone.frame();
    Ok(())
}

fn has(phone: &Phone, end: &str) -> bool {
    phone.rect(end).is_ok()
}

fn new_sessions(phone: &Phone) -> Vec<Value> {
    let heard = phone.heard.try_iter();
    heard
        .filter(|frame| frame["method"] == "session/new")
        .collect()
}

/// Dies with a fresh phone, whose host lists no session and whose saved projects are empty, with
/// no field for a folder, no chooser that is not the phone's own, and a Send that does nothing.
#[test]
fn a_fresh_phone_types_a_folder_on_the_host_and_starts_a_session_there() -> Check {
    let mut phone = Phone::start_on(ALLOWED, Some(HOST))?;
    phone.until("the host answers", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    assert!(has(&phone, HOST_FOLDER), "a field for a folder on the host");
    assert!(!has(&phone, PROJECT), "no folder is known, so no chip");

    type_in(&mut phone, ".composer.input", "run the command")?;
    phone.press(".composer.send")?;
    let said = phone.runtime.elements();
    let said = said
        .iter()
        .find(|e| e.key.as_deref() == Some("new-chat.refusal"));
    let said = said.and_then(|e| e.text.clone());
    assert_eq!(said.as_deref(), Some("Pick a folder on studio first"));
    assert!(new_sessions(&phone).is_empty(), "nothing went to the host");

    type_in(&mut phone, HOST_FOLDER, "/srv/tally")?;
    phone.runtime.key(KeyEvent::from(Key::Enter));
    phone.frame();
    assert!(
        !has(&phone, "new-chat.refusal"),
        "a folder takes the refusal away"
    );
    let kept = phone
        .runtime
        .state
        .hub
        .try_borrow()?
        .model
        .settings
        .projects();
    assert_eq!(kept, ["/srv/tally"], "a folder used once is kept");
    phone.press(PROJECT)?;
    let menu = phone
        .runtime
        .popup_menu()
        .ok_or("the chip opened no menu")?;
    let last = menu.find(CHOOSE).map(|item| item.title().to_owned());
    assert_eq!(
        last.as_deref(),
        Some("Another folder on studio…"),
        "the phone's own Files app is not offered as the host's folders"
    );
    // The phone draws its menus in the window: a press off the menu dismisses it.
    phone.press("window.popup-scrim")?;
    assert!(!has(&phone, "window.popup-menu"), "the menu went");

    phone.press(".composer.send")?;
    phone.until("the session is made", |model| {
        !model.wire.threads.is_empty()
    })?;
    let made = new_sessions(&phone);
    let cwd = made.first().map(|frame| frame["params"]["cwd"].clone());
    assert_eq!(cwd, Some(Value::from("/srv/tally")));
    Ok(())
}

/// Dies with `/new` in a conversation opened from the list showing the list again: the list had
/// been the thing a fresh window drew, and nothing noticed a conversation had replaced it.
#[test]
fn slash_new_in_a_thread_opens_new_chat_not_the_list() -> Check {
    let mut phone = opened(ALLOWED, THREAD)?;
    type_in(&mut phone, ".composer.input", "/new")?;
    phone.runtime.key(KeyEvent::from(Key::Enter));
    phone.frame();
    if !has(&phone, "new-chat.composer.input") {
        phone.runtime.key(KeyEvent::from(Key::Enter));
        phone.frame();
    }
    assert!(has(&phone, "new-chat.composer.input"), "New chat shows");
    assert!(
        !has(&phone, "narrow.threads"),
        "the list does not take its place"
    );
    phone.press("phone.back")?;
    assert!(has(&phone, "narrow.threads"), "back is the list");
    Ok(())
}

/// Dies with Esc in New chat leaving the window on neither New chat nor a way back to the list.
#[test]
fn esc_in_new_chat_leaves_it_and_back_shows_the_list() -> Check {
    let mut phone = Phone::start(ALLOWED)?;
    phone.until("the host answers", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    phone.press(".composer.input")?;
    phone.runtime.key(KeyEvent::from(Key::Escape));
    phone.frame();
    phone.frame();
    assert!(!has(&phone, "new-chat.composer.input"), "Esc left New chat");
    phone.rect("narrow.back")?;
    phone.press("narrow.back")?;
    assert!(has(&phone, "narrow.threads"), "back is the list");
    phone.press("shell.new")?;
    assert!(has(&phone, "new-chat.composer.input"), "New opens it again");
    Ok(())
}

/// Dies with "Choose a folder…" in the project menu of a phone joined to its own Mac, which
/// opened the iPhone's Files app and sent a phone folder as the session's `cwd`, and with the
/// host's projects dropped because no such folder is on the phone: the Mac's folders are the
/// host's, listed and typed as a far host's are.
#[test]
fn a_phone_on_its_own_mac_offers_the_macs_folders_not_its_own() -> Check {
    let mut phone = opened(ALLOWED, THREAD)?;
    phone.press("narrow.back")?;
    phone.press("shell.new")?;
    phone.press(PROJECT)?;
    let menu = phone
        .runtime
        .popup_menu()
        .ok_or("the chip opened no menu")?;
    let ids: Vec<&str> = menu
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            rune::PopupEntry::Item(item) => Some(item.id()),
            _ => None,
        })
        .collect();
    assert!(ids.contains(&"$PROJECT"), "the host's project: {ids:?}");
    let last = menu.find(CHOOSE).map(|item| item.title().to_owned());
    assert_eq!(last.as_deref(), Some("Another folder on this Mac…"));
    phone.runtime.resolve_popup(Some(CHOOSE))?;
    phone.frame();
    assert!(has(&phone, HOST_FOLDER), "a field for a folder on the Mac");
    Ok(())
}

const FOLDERS: &str = include_str!("../../../../../fixtures/wire/far-folders.jsonl");

/// The text a key's element shows, when it is drawn.
fn said(phone: &Phone, end: &str) -> Option<String> {
    let shown = phone.runtime.elements();
    let found = shown
        .iter()
        .filter(|e| !e.exiting)
        .find(|e| e.key.as_deref().is_some_and(|key| key.ends_with(end)));
    found.and_then(|e| e.text.clone())
}

/// Dies with a phone that can reach a folder on its host only by typing the path: before any
/// session exists it lists the host's home, opens a folder, goes back up and picks it.
#[test]
fn a_fresh_phone_browses_the_hosts_folders_and_picks_one() -> Check {
    let mut phone = Phone::start_on(FOLDERS, Some(HOST))?;
    phone.until("the host answers", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    phone.press(yd_panes::new_chat::browse::OPEN)?;
    let listed = |name: &'static str| {
        move |model: &Model| {
            let table = model.tables.get(yd_core::feed::FOLDERS);
            let at = table.and_then(|t| t.find(&yd_core::ids::RowId::new("at")));
            at.and_then(|row| row.words("path")) == Some(name)
        }
    };
    phone.until("the home is listed", listed("$HOME"))?;
    assert_eq!(
        said(&phone, "browse.folder.0.name").as_deref(),
        Some("Documents")
    );
    assert_eq!(said(&phone, "browse.folder.1.name").as_deref(), Some("src"));
    phone.press("browse.folder.1")?;
    phone.until("src is listed", listed("$HOME/src"))?;
    assert_eq!(
        said(&phone, "browse.folder.0.name").as_deref(),
        Some("atlas-api")
    );
    assert_eq!(
        said(&phone, "browse.folder.1.name").as_deref(),
        Some("Écoles")
    );
    phone.press("browse.up")?;
    phone.until("the home again", listed("$HOME"))?;
    phone.press("browse.use")?;
    assert!(!has(&phone, "new-chat.browse"), "a pick closes the browser");
    let kept = phone
        .runtime
        .state
        .hub
        .try_borrow()?
        .model
        .settings
        .projects();
    assert_eq!(kept, ["$HOME"], "the folder picked is New chat's");
    Ok(())
}

/// Dies with a folder that cannot be read leaving the browser with no way up: its error shows
/// under its name with the back row, and nothing to use. The recording's fourth answer is a refusal.
#[test]
fn a_folder_that_cannot_be_read_keeps_the_way_up() -> Check {
    let mut phone = Phone::start_on(FOLDERS, Some(HOST))?;
    phone.until("the host answers", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    phone.press(yd_panes::new_chat::browse::OPEN)?;
    let at = |model: &Model| {
        let table = model.tables.get(yd_core::feed::FOLDERS);
        let row = table.and_then(|t| t.find(&yd_core::ids::RowId::new("at")));
        row.and_then(|row| row.words("path")).map(str::to_owned)
    };
    phone.until("the home", |model| at(model).as_deref() == Some("$HOME"))?;
    phone.press("browse.folder.1")?;
    phone.until("src", |model| at(model).as_deref() == Some("$HOME/src"))?;
    phone.press("browse.up")?;
    phone.until("the home again", |model| {
        at(model).as_deref() == Some("$HOME")
    })?;
    phone.press("browse.folder.1")?;
    phone.until("the refusal", |model| {
        let table = model.tables.get(yd_core::feed::FOLDERS);
        matches!(
            table.map(|t| t.status()),
            Some(yd_core::feed::FeedStatus::Error(_))
        )
    })?;
    let why = said(&phone, "browse.said").unwrap_or_default();
    assert!(
        why.contains("$HOME/gone: No such file or directory"),
        "{why}"
    );
    assert_eq!(said(&phone, "browse.up.name").as_deref(), Some("$HOME"));
    assert!(
        !has(&phone, "browse.use"),
        "an unread folder is not offered"
    );
    Ok(())
}
