//! What a person typed or pressed in Settings and over a question is kept, asked about once, and
//! never written over what another client saved. Driven in either real app.

use std::error::Error;

use rune::{ElementInfo, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use yd_core::command::table::{OPEN_FILE, Route, Run, Target};
use yd_core::feed::{FILES, FeedEvent};
use yd_core::ids::{Millis, PaneId, SettingKey};
use yd_core::msg::{Effect, Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::drafts::DraftId;
use yd_core::reduce::drafts::stand_in::Host;
use yd_core::row::Row;
use yd_core::wire::event::{Down, WireEvent};
use yd_core::wire::request::Request;
use yd_panes::code_view::edit::SAVE;
use yd_panes::settings::pane::act;
use yd_ui::menu::command_box;
use yd_ui::win::{Win, dispatch};

use super::does::{App, Sent, ending, panel, playing, says, settle, tap};
use super::gaps::{
    ASK, CHAT, LISTS, SETTINGS, answer, asked, follow, heights, late, press, rows_with, say,
    settings, told, write,
};

type Fault = Box<dyn Error>;
type Check = Result<(), Fault>;

pub const ORDER: &str = ".control.routing.order";

/// Settings with the row `id` in front, holding `value`, and its list open.
pub fn open(app: &App, id: &str, value: &Value) -> Result<(Runtime<Win>, Sent), Fault> {
    let (mut runtime, sent) = playing(app, LISTS, SETTINGS)?;
    let rows = rows_with(&[(id, value.clone())])?;
    told(&mut runtime, "_yi/settings", &rows)?;
    // The table of apps is one of many rows that say "open".
    settings(
        app,
        &mut runtime,
        if id == "open" { "markdown" } else { id },
    )?;
    while let Ok(read) = asked(&sent, "_yi/settings") {
        answer(&mut runtime, &read, "result", &rows)?;
    }
    tap(&mut runtime, &format!(".control.{id}"))?;
    let read = asked(&sent, "_yi/settings")?;
    answer(&mut runtime, &read, "result", &rows)?;
    tap(&mut runtime, &format!(".control.{id}.add"))?;
    Ok((runtime, sent))
}

fn typed(runtime: &Runtime<Win>, id: &str) -> Result<String, Fault> {
    let field = ending(runtime, &format!(".control.{id}.add"))?;
    Ok(field.text.unwrap_or_default())
}

pub fn pane(runtime: &Runtime<Win>) -> Result<PaneId, Fault> {
    let hub = runtime.state.hub.try_borrow()?;
    let mut panes = hub.model.grid.panes.iter();
    let pane = panes.find(|pane| pane.kind == PaneKind::Settings);
    Ok(pane.ok_or("no Settings")?.id)
}

/// Dies with words typed for a list thrown away by Escape, by the row's own press or by Done, or
/// with a phone's keyboard putting a capital or a curly quote in a pattern.
pub fn words_typed_for_a_list_stay(app: &App) -> Check {
    let (mut runtime, sent) = open(app, "routing.order", &json!(["Größe AG"]))?;
    assert_eq!(
        runtime.core().focused_editable_autocorrect(),
        Some(false),
        "a provider's name is no word to correct"
    );
    write(&mut runtime, "deepInfra");
    press(&mut runtime, Key::Escape);
    assert!(typed(&runtime, "routing.order").is_err(), "it shuts");
    tap(&mut runtime, ORDER)?;
    assert_eq!(typed(&runtime, "routing.order")?, "deepInfra");
    tap(&mut runtime, ORDER)?;
    assert!(typed(&runtime, "routing.order").is_err(), "it shuts");
    tap(&mut runtime, ORDER)?;
    assert_eq!(typed(&runtime, "routing.order")?, "deepInfra");
    assert!(asked(&sent, "_yi/set_default").is_err(), "nothing was sent");
    tap(&mut runtime, &format!("{ORDER}.done"))?;
    let set = asked(&sent, "_yi/set_default")?;
    assert_eq!(set["params"]["value"], json!(["Größe AG", "deepInfra"]));
    assert!(typed(&runtime, "routing.order").is_err(), "Done shuts it");
    let both = rows_with(&[("routing.order", json!(["Größe AG", "deepInfra"]))])?;
    answer(&mut runtime, &set, "result", &both)?;
    tap(&mut runtime, ORDER)?;
    let left = typed(&runtime, "routing.order")?;
    assert!(!left.contains("deepInfra"), "saved words are done with");
    tap(&mut runtime, &format!("{ORDER}.add"))?;
    write(&mut runtime, "deepInfra");
    tap(&mut runtime, &format!("{ORDER}.done"))?;
    assert!(asked(&sent, "_yi/set_default").is_err(), "it is there");
    assert!(says(&runtime, "“deepInfra” is in the list already"));
    typed(&runtime, "routing.order")?;
    Ok(())
}

/// Dies with a list written over one another client saved: Yi refuses it by name, the app shows
/// what Yi holds now, says so, and gives the words back.
pub fn a_list_changed_elsewhere_is_not_written_over(app: &App) -> Check {
    let (mut runtime, sent) = open(app, "routing.order", &json!(["rm", "Größe AG"]))?;
    write(&mut runtime, "DeepInfra");
    press(&mut runtime, Key::Enter);
    let set = asked(&sent, "_yi/set_default")?;
    assert_eq!(set["params"]["was"], json!(["rm", "Größe AG"]));
    let why = "routing.order was changed elsewhere, so this change was not saved";
    let why = json!({"code": -32602, "message": why});
    let then = super::gaps::answered(&mut runtime, &set, "error", &why)?;
    let read: Value = serde_json::from_str(&then).map_err(|_| "it was not read again")?;
    assert_eq!(read["method"], "_yi/settings");
    let now = rows_with(&[("routing.order", json!(["Größe AG"]))])?;
    answer(&mut runtime, &read, "result", &now)?;
    assert!(says(&runtime, "was changed elsewhere"));
    assert_eq!(typed(&runtime, "routing.order")?, "DeepInfra");
    assert!(!says(&runtime, " rm "), "the list as Yi holds it now");
    press(&mut runtime, Key::Enter);
    let set = asked(&sent, "_yi/set_default")?;
    assert_eq!(set["params"]["was"], json!(["Größe AG"]));
    assert_eq!(set["params"]["value"], json!(["Größe AG", "DeepInfra"]));
    Ok(())
}

/// Dies with a save whose answer never came called unsaved, though the list read again holds it;
/// or with the words lost when it does not.
pub fn a_save_with_no_answer_says_only_what_is_known(app: &App) -> Check {
    let (mut runtime, sent) = open(app, "routing.order", &json!(["Größe AG"]))?;
    let holding = |list: Value| rows_with(&[("routing.order", list)]);
    let quiet = |runtime: &Runtime<Win>| {
        let lines = ["Not saved", "No answer came", "in time", "closed before"];
        assert!(!lines.iter().any(|line| says(runtime, line)), "{lines:?}");
    };
    let read = |then: Vec<Value>| {
        let mut then = then.into_iter();
        then.find(|request| request["method"] == "_yi/settings")
    };

    write(&mut runtime, "eins");
    press(&mut runtime, Key::Enter);
    asked(&sent, "_yi/set_default")?;
    let again = read(late(&mut runtime)?).ok_or("the list was not read again")?;
    quiet(&runtime);
    let one = holding(json!(["Größe AG", "eins"]))?;
    answer(&mut runtime, &again, "result", &one)?;
    quiet(&runtime);
    assert!(!typed(&runtime, "routing.order")?.contains("eins"));

    write(&mut runtime, "zwei");
    press(&mut runtime, Key::Enter);
    asked(&sent, "_yi/set_default")?;
    let again = read(late(&mut runtime)?).ok_or("the list was not read again")?;
    answer(&mut runtime, &again, "result", &one)?;
    let known = "No answer came, and Settings do not show it saved: zwei";
    assert!(says(&runtime, known));
    assert_eq!(typed(&runtime, "routing.order")?, "zwei");
    while let Ok(read) = asked(&sent, "_yi/settings") {
        answer(&mut runtime, &read, "result", &one)?;
    }

    press(&mut runtime, Key::Enter);
    asked(&sent, "_yi/set_default")?;
    let link = |runtime: &mut Runtime<Win>, event: WireEvent| -> Check {
        step(
            &mut runtime.state.hub.try_borrow_mut()?.model,
            Msg::Wire(event),
        );
        settle(runtime);
        Ok(())
    };
    let at = Millis(9_000_000);
    let why = Down::NoServer;
    link(&mut runtime, WireEvent::Down { at, why })?;
    assert!(!says(&runtime, "zwei"), "nobody knows yet");
    let (server, latency) = ("1".to_owned(), None);
    let up = WireEvent::Up {
        at,
        server,
        latency,
    };
    link(&mut runtime, up)?;
    let again = asked(&sent, "_yi/settings")?;
    let both = holding(json!(["Größe AG", "eins", "zwei"]))?;
    answer(&mut runtime, &again, "result", &both)?;
    quiet(&runtime);
    assert!(!typed(&runtime, "routing.order")?.contains("zwei"));
    Ok(())
}

/// Dies with a table saved over one that changed while it was typed in, without a word.
pub fn a_table_changed_elsewhere_is_asked_about(app: &App) -> Check {
    let was = json!([{"name": "Lesen", "command": ["open", "{path}"]}]);
    let (mut runtime, sent) = open(app, "open", &was)?;
    let other = json!([{"name": "Größe", "command": ["wc", "{path}"]}]);
    told(
        &mut runtime,
        "_yi/settings",
        &rows_with(&[("open", other.clone())])?,
    )?;
    tap(&mut runtime, ".control.open.go")?;
    assert!(says(&runtime, "changed elsewhere since you opened it"));
    assert!(asked(&sent, "_yi/set_default").is_err(), "not on one press");
    tap(&mut runtime, ".control.open.go")?;
    let set = asked(&sent, "_yi/set_default")?;
    assert_eq!(set["params"]["value"], was);
    assert_eq!(set["params"]["was"], other);
    Ok(())
}

/// Dies with a table Yi refused, put right and saved, said to be changed elsewhere and not sent.
pub fn a_refused_table_is_put_right_and_saved(app: &App) -> Check {
    let was = json!([{"name": "Lesen", "command": ["open", "{path}"]}]);
    let (mut runtime, sent) = open(app, "open", &was)?;
    let types = |runtime: &mut Runtime<Win>, words: Value| -> Check {
        tap(runtime, ".control.open.add")?;
        let mods = Mods {
            cmd: true,
            ..Mods::default()
        };
        runtime.key(KeyEvent {
            key: Key::Text("a".into()),
            mods,
        });
        write(runtime, &words.to_string());
        Ok(())
    };
    types(&mut runtime, json!([{"name": "Größe"}]))?;
    tap(&mut runtime, ".control.open.go")?;
    let set = asked(&sent, "_yi/set_default")?;
    let why = json!({"code": -32602, "message": "open: every entry needs a command"});
    answer(&mut runtime, &set, "error", &why)?;
    assert!(says(&runtime, "every entry needs a command. Not saved: "));
    let right = json!([{"name": "Größe", "command": ["wc"]}]);
    types(&mut runtime, right.clone())?;
    tap(&mut runtime, ".control.open.go")?;
    assert!(!says(&runtime, "changed elsewhere"), "nobody else did");
    let set = asked(&sent, "_yi/set_default")?;
    assert_eq!(set["params"]["value"], right);
    assert_eq!(set["params"]["was"], was);
    Ok(())
}

/// Dies with an entry taken out or moved by where it stood once the list has moved on, or with a
/// list whose order means nothing offering one.
pub fn an_entry_goes_only_as_it_was_drawn(app: &App) -> Check {
    let held = json!(["bash rm *", "bash ls"]);
    let (mut runtime, sent) = open(app, "permissions.allow", &held)?;
    ending(&runtime, ".control.permissions.allow.remove.1")?;
    assert!(ending(&runtime, ".control.permissions.allow.raise.1").is_err());
    let (pane, key) = (pane(&runtime)?, SettingKey::new("permissions.allow"));
    let stale = (0, "bash b*".to_owned());
    let moved = (1, "bash b*".to_owned());
    runtime.update(move |win, _| {
        act::remove(win, pane, &key, &stale);
        act::raise(win, pane, &key, &moved);
    });
    settle(&mut runtime);
    let set = asked(&sent, "_yi/set_default");
    assert!(set.is_err(), "another entry stands there now: {set:?}");
    let (runtime, _) = open(app, "routing.order", &held)?;
    ending(&runtime, &format!("{ORDER}.raise.1"))?;
    Ok(())
}

/// Dies with the line that says where a login goes on still there on the next page, or a press
/// that waits for its second still armed after one left.
pub fn what_a_page_asked_goes_with_it(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    let leave = |runtime: &mut Runtime<Win>, back: &str| -> Check {
        match app.touch {
            true => {
                tap(runtime, "narrow.back")?;
                tap(runtime, &format!(".way.{back}"))
            }
            false => {
                let other = if back == "4" { "3" } else { "4" };
                tap(runtime, &format!(".tab-{other}.pane-tab"))?;
                tap(runtime, &format!(".tab-{back}.pane-tab"))
            }
        }
    };
    say(&mut runtime, "/mcp")?;
    follow(&mut runtime)?;
    let read = asked(&sent, "_yi/ext_list")?;
    let row = json!({"kind": "mcp", "id": "docs", "state": "unauthorized", "applies": "live",
        "actions": ["login", "probe", "remove"], "summary": "Größe", "source": "file"});
    answer(&mut runtime, &read, "result", &json!({ "rows": [row] }))?;
    assert!(says(&runtime, "Check") && !says(&runtime, "Probe"));
    tap(&mut runtime, ".docs.Remove")?;
    assert!(says(&runtime, "Confirm"));
    leave(&mut runtime, "4")?;
    assert!(!says(&runtime, "Confirm"), "still armed on another visit");
    tap(&mut runtime, ".docs.Login")?;
    tap(&mut runtime, ".docs.Login")?;
    let act = asked(&sent, "_yi/ext_act")?;
    let why = json!({"code": -32602, "message": "docs: no such server"});
    answer(&mut runtime, &act, "error", &why)?;
    assert!(says(&runtime, "docs: no such server"));
    leave(&mut runtime, "4")?;
    assert!(!says(&runtime, "docs: no such server"), "said on the next");
    Ok(())
}

/// Dies with "Reset these" putting every default back on one press.
pub fn many_settings_are_reset_on_the_second_press(app: &App) -> Check {
    let (mut runtime, sent) = open(app, "routing.order", &json!(["Größe AG"]))?;
    tap(&mut runtime, ORDER)?;
    let button = |runtime: &Runtime<Win>| -> Result<String, Fault> {
        let all = heights(runtime, ".reset").into_iter();
        let mut all = all.filter(|(key, _)| key.ends_with(".reset"));
        Ok(all.next().ok_or("no reset")?.0)
    };
    let reset = button(&runtime)?;
    tap(&mut runtime, &reset)?;
    assert!(asked(&sent, "_yi/set_default").is_err(), "not on one press");
    assert!(says(&runtime, "Reset 1?"));
    tap(&mut runtime, &reset)?;
    let set = asked(&sent, "_yi/set_default")?;
    assert_eq!(set["params"]["id"], "routing.order");
    assert_eq!(set["params"]["value"], Value::Null);
    Ok(())
}

/// Up to the prompt that answered two questions, those on screen.
fn asking(app: &App) -> Result<(Runtime<Win>, Sent), Fault> {
    let prompts = ASK.lines().enumerate();
    let mut prompts = prompts.filter(|(_, line)| line.contains("\"method\": \"session/prompt\""));
    let (until, _) = prompts.nth(1).ok_or("no second prompt")?;
    playing(app, ASK, until)
}

/// Dies with a mistaken answer that cannot be gone back to while the next question waits.
pub fn an_earlier_question_is_opened_again(app: &App) -> Check {
    let (mut runtime, sent) = asking(app)?;
    assert!(
        ending(&runtime, ".question.back").is_err(),
        "it is the first"
    );
    say(&mut runtime, "Weg damit")?;
    assert!(says(&runtime, "How stale may a read be?"));
    tap(&mut runtime, ".question.back")?;
    assert!(says(&runtime, "Keep the reader's cache, or drop it?"));
    assert!(says(&runtime, "You answered: Weg damit"));
    say(&mut runtime, "Behalten")?;
    tap(&mut runtime, ".question.back")?;
    tap(&mut runtime, ".question.keep")?;
    say(&mut runtime, "1 s")?;
    let prompt = asked(&sent, "session/prompt")?["params"]["prompt"].to_string();
    assert!(prompt.contains("or drop it? → Behalten\\n"), "{prompt}");
    Ok(())
}

/// Dies with an answer typed here gone without a word when another device answers first, on the
/// question after it or gone back to.
pub fn an_answer_given_elsewhere_keeps_the_words_typed_here(app: &App) -> Check {
    for back in [false, true] {
        answered_elsewhere(app, back)?;
    }
    Ok(())
}

fn answered_elsewhere(app: &App, back: bool) -> Check {
    let (mut runtime, sent) = asking(app)?;
    say(&mut runtime, "Größe behalten")?;
    if back {
        tap(&mut runtime, ".question.back")?;
    }
    tap(&mut runtime, ".composer.input")?;
    write(&mut runtime, "halb");
    // The recording's own next lines: the prompt another client sent, and its turn.
    let prompts = ASK.lines().enumerate();
    let mut prompts = prompts.filter(|(_, line)| line.contains("\"method\": \"session/prompt\""));
    let (from, _) = prompts.nth(1).ok_or("no second prompt")?;
    let heard = ASK.lines().skip(from).filter(|line| line.contains("recv"));
    let heard: Vec<&str> = heard.collect();
    super::gaps::plays(&mut runtime, &heard.join("\n"))?;
    assert!(says(&runtime, "perhaps from another device"));
    assert!(says(&runtime, "Größe behalten"));
    tap(&mut runtime, ".question.missed.keep")?;
    assert!(!says(&runtime, "perhaps from another device"));
    let held = ending(&runtime, ".composer.input")?.text;
    assert_eq!(held.as_deref(), Some("halb\nGröße behalten"));
    assert!(asked(&sent, "session/prompt").is_err(), "nothing was sent");
    Ok(())
}

/// A file typed into and a card over the box each keep their own keys: Return and Escape in the
/// file leave the secret's card and its value alone, and the card's are not the file's.
pub fn a_file_typed_into_and_an_open_card_keep_their_own_keys(app: &App) -> Check {
    const TEXT: &str = "fn limit() {}\n// 日本\n";
    let (mut runtime, sent) = playing(app, &CHAT.replace("$PROJECT", "/repo"), usize::MAX)?;
    say(&mut runtime, "/secret github.token")?;
    write(&mut runtime, "größe-1");
    let thread = {
        let hub = runtime.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.keys().next().cloned();
        thread.ok_or("no session")?
    };
    let id = DraftId {
        thread,
        path: "/repo/limit.rs".to_owned(),
    };
    let mut host = Host::on(&id, "limit.rs", TEXT);
    // The server's side of the file, over the pause after a key.
    let mut serve = |runtime: &mut Runtime<Win>| -> Check {
        for _ in 0..4 {
            std::thread::sleep(std::time::Duration::from_millis(80));
            settle(runtime);
            while let Ok(ask) = asked(&sent, "_yi/draft") {
                let request = Request {
                    id: None,
                    line: ask.to_string(),
                };
                let asked = vec![Effect::Wire(request)];
                host.answer(&mut runtime.state.hub.try_borrow_mut()?.model, asked);
                settle(runtime);
            }
        }
        Ok(())
    };
    let off = |runtime: &Runtime<Win>| -> Result<Option<&'static str>, Fault> {
        let win = &runtime.state;
        let hub = win.hub.try_borrow()?;
        Ok(command_box::why(&hub, win.window, SAVE, &Target::App))
    };
    assert_eq!(off(&runtime)?, Some("Open a file first"));
    let row = Row::new("file:limit.rs").text("path", "limit.rs");
    let row = FeedEvent::Upsert(row.text("text", TEXT));
    dispatch(&mut runtime.state, Msg::Feed(FILES, row));
    let run = Run::new(OPEN_FILE).on(Target::Thing("yi://file/limit.rs".parse()?));
    dispatch(&mut runtime.state, Msg::Command(Route::Model, run));
    panel(&mut runtime, PaneKind::Code)?;
    serve(&mut runtime)?;
    assert_eq!(off(&runtime)?, None);
    let line = |e: &ElementInfo| {
        e.key
            .clone()
            .filter(|key| key.starts_with("code-") && key.ends_with(".L2"))
    };
    let line = runtime.elements().iter().find_map(line).ok_or("no line")?;
    tap(&mut runtime, if app.touch { ".begin" } else { &line })?;
    press(&mut runtime, Key::Enter);
    write(&mut runtime, "x");
    serve(&mut runtime)?;
    let typed = |runtime: &Runtime<Win>| -> Result<String, Fault> {
        let hub = runtime.state.hub.try_borrow()?;
        Ok(hub
            .model
            .wire
            .drafts
            .get(&id)
            .ok_or("no draft")?
            .text
            .clone())
    };
    let words = typed(&runtime)?;
    assert_eq!(words.len(), TEXT.len() + 2, "Return and x: {words:?}");
    press(&mut runtime, Key::Escape);
    assert!(asked(&sent, "_yi/secret").is_err(), "the file's Return");
    panel(&mut runtime, PaneKind::Chat)?;
    tap(&mut runtime, ".composer.secret.input")?;
    press(&mut runtime, Key::Enter);
    let given = asked(&sent, "_yi/secret")?;
    assert_eq!(given["params"]["value"], "größe-1");
    assert_eq!(typed(&runtime)?, words, "the card's Return");
    Ok(())
}

/// Dies with an emptied table that was saved, its answer lost, said not to be saved.
pub fn an_emptied_table_is_known_saved(app: &App) -> Check {
    let was = json!([{"name": "Größe", "command": ["wc", "{path}"]}]);
    let (mut runtime, sent) = open(app, "open", &was)?;
    let mods = Mods {
        cmd: true,
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Text("a".into()),
        mods,
    });
    press(&mut runtime, Key::Backspace);
    tap(&mut runtime, ".control.open.go")?;
    let set = asked(&sent, "_yi/set_default")?;
    assert_eq!(set["params"]["value"], Value::Null);
    let mut then = late(&mut runtime)?.into_iter();
    let read = then.find(|request| request["method"] == "_yi/settings");
    let read = read.ok_or("the table was not read again")?;
    let unset = rows_with(&[("open", Value::Null)])?;
    answer(&mut runtime, &read, "result", &unset)?;
    assert!(!says(&runtime, "do not show it saved"));
    assert!(!says(&runtime, "Not saved"));
    Ok(())
}
