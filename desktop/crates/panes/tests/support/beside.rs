//! An open card and the debugger beside it, in either real app: each has its own keys, its own
//! chat's words.

use std::error::Error;

use rune::{Key, Runtime};
use yd_core::ids::ThreadId;
use yd_core::pane::PaneKind;
use yd_core::reduce::debug::stand_in;
use yd_ui::shown;
use yd_ui::win::Win;

use super::does::{App, Sent, ending, panel, playing, settle, tap};
use super::gaps::{CHAT, answer, asked, press, say, write};

type Fault = Box<dyn Error>;
type Check = Result<(), Fault>;

const STOP: &str = include_str!("../../src/debugger/pane/sample/paused.json");

fn thread(runtime: &Runtime<Win>) -> Result<ThreadId, Fault> {
    let hub = runtime.state.hub.try_borrow()?;
    let thread = hub.model.wire.threads.keys().next().cloned();
    Ok(thread.ok_or("no session")?)
}

/// Puts the keyboard in the debugger's own line, which a short pane scrolls to.
fn typing(runtime: &mut Runtime<Win>) -> Check {
    let key = ending(runtime, ".eval.input")?.key.ok_or("no key")?;
    runtime.update(move |_, tx| tx.scroll_into_view(key));
    settle(runtime);
    tap(runtime, ".eval.input")
}

/// What was asked of the debugger since the last look, in order.
fn debugged(sent: &Sent) -> Vec<String> {
    let mut asks = Vec::new();
    while let Ok(ask) = asked(sent, "_yi/debug") {
        asks.insert(
            0,
            ask["params"]["do"].as_str().unwrap_or_default().to_owned(),
        );
    }
    asks.retain(|ask| ask != "look");
    asks
}

/// Dies with the debugger's keys or its line answering the card beside it, or closing it, with
/// the card's Return moving the program, or with the keyboard lost once the card is gone.
pub fn a_debugger_and_an_open_card_keep_their_own_keys(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    runtime.on_key = Some(app.keys);
    let own = thread(&runtime)?;
    {
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        stand_in::told(&mut hub.model, &own, &stand_in::read(STOP));
    }
    settle(&mut runtime);
    say(&mut runtime, "/secret github.token")?;
    write(&mut runtime, "größe-1");
    press(&mut runtime, Key::Function(10));
    assert_eq!(debugged(&sent), ["over"]);
    panel(&mut runtime, PaneKind::Debugger)?;
    typing(&mut runtime)?;
    write(&mut runtime, "ß + 1");
    press(&mut runtime, Key::Enter);
    assert_eq!(debugged(&sent), ["eval"]);
    write(&mut runtime, "ö");
    press(&mut runtime, Key::Escape);
    panel(&mut runtime, PaneKind::Chat)?;
    tap(&mut runtime, ".composer.secret.input")?;
    assert!(asked(&sent, "_yi/secret").is_err(), "not the card's Return");
    press(&mut runtime, Key::Enter);
    let given = asked(&sent, "_yi/secret")?;
    assert_eq!(given["params"]["value"], "größe-1");
    assert_eq!(debugged(&sent), Vec::<String>::new());
    let ok = serde_json::json!({"ok": true});
    answer(&mut runtime, &given, "result", &ok)?;
    assert!(ending(&runtime, ".composer.secret.input").is_err(), "open");
    // A touch screen's keyboard goes down with the card.
    if app.touch {
        return Ok(());
    }
    write(&mut runtime, "danach");
    assert_eq!(
        ending(&runtime, ".composer.input")?.text.as_deref(),
        Some("danach")
    );
    Ok(())
}

/// Dies with a value typed for one chat shown, or given, in another one of the same window.
pub fn a_secrets_words_stay_in_their_chat(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    let first = thread(&runtime)?;
    let other = {
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        let threads = &mut hub.model.wire.threads;
        let mut copy = threads.get(&first).ok_or("no chat")?.clone();
        copy.id = ThreadId::new("other-größe");
        let id = copy.id.clone();
        threads.insert(id.clone(), copy);
        id
    };
    say(&mut runtime, "/secret github.token")?;
    write(&mut runtime, "größe-1");
    let to = other.clone();
    runtime.update(move |win, _| shown::show(win, to));
    settle(&mut runtime);
    let drawn = ending(&runtime, ".composer.secret.input").is_ok();
    assert!(!drawn, "drawn in the other chat");
    press(&mut runtime, Key::Enter);
    assert!(
        asked(&sent, "_yi/secret").is_err(),
        "given in the other chat"
    );
    say(&mut runtime, "/secret github.token")?;
    press(&mut runtime, Key::Enter);
    let given = asked(&sent, "_yi/secret");
    assert!(given.is_err(), "given for the other chat: {given:?}");
    Ok(())
}
