//! What a person typed or pressed in Settings and over a question is kept, asked about once, and
//! never written over what another client saved. Driven in either real app.

use std::error::Error;

use rune::{ElementInfo, Key, Runtime};
use serde_json::{Value, json};
use yd_core::address::attach::AttachMsg;
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::command::table::{OPEN_FILE, Route, Run, Target};
use yd_core::feed::{FILES, FeedEvent};
use yd_core::ids::{Millis, PaneId, SettingKey};
use yd_core::kind::Kind;
use yd_core::msg::{Effect, Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::drafts::DraftId;
use yd_core::reduce::drafts::stand_in::Host;
use yd_core::row::Row;
use yd_core::wire::event::{Down, WireEvent};
use yd_core::wire::replay::play;
use yd_core::wire::request::Request;
use yd_panes::code_view::edit::SAVE;
use yd_panes::settings::pane::act;
use yd_ui::menu::command_box;
use yd_ui::win::{Win, dispatch};

use super::does::{App, Sent, begun, ending, panel, playing, says, settle, tap};
use super::gaps::{
    ASK, CHAT, LISTS, SETTINGS, answer, asked, chord, follow, heights, late, plays, press,
    rows_with, say, settings, told, write,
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

/// Dies with every refused entry but the first lost: two sent one after the other come back, the
/// first in the field and the second when the row is opened again.
pub fn each_refused_entry_is_given_back(app: &App) -> Check {
    let was = json!(["Größe AG"]);
    let (mut runtime, sent) = open(app, "routing.order", &was)?;
    let mut sets = Vec::new();
    for entry in ["eins", "zwei"] {
        write(&mut runtime, entry);
        press(&mut runtime, Key::Enter);
        sets.push(asked(&sent, "_yi/set_default")?);
    }
    let why = json!({"code": -32602, "message": "routing.order: the file is locked"});
    for set in &sets {
        answer(&mut runtime, set, "error", &why)?;
    }
    let now = rows_with(&[("routing.order", was)])?;
    while let Ok(read) = asked(&sent, "_yi/settings") {
        answer(&mut runtime, &read, "result", &now)?;
    }
    assert!(says(&runtime, "Not saved: eins, zwei"));
    assert_eq!(typed(&runtime, "routing.order")?, "eins");
    press(&mut runtime, Key::Enter);
    let set = asked(&sent, "_yi/set_default")?;
    let one = rows_with(&[("routing.order", json!(["Größe AG", "eins"]))])?;
    answer(&mut runtime, &set, "result", &one)?;
    tap(&mut runtime, &format!("{ORDER}.done"))?;
    tap(&mut runtime, ORDER)?;
    assert_eq!(typed(&runtime, "routing.order")?, "zwei");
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
        chord(runtime, Key::Text("a".into()), true);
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

/// Dies with words sent under answers that were not sent taken as the answer to a question that
/// came after them and is not on screen.
pub fn words_answer_no_question_that_is_not_shown(app: &App) -> Check {
    let (mut runtime, sent) = asking(app)?;
    say(&mut runtime, "Größe behalten")?;
    let lines: Vec<&str> = ASK.lines().collect();
    let prompts = lines.iter().enumerate();
    let prompts = prompts.filter(|(_, line)| line.contains("\"method\": \"session/prompt\""));
    let [(first, _), (second, _)] = prompts.collect::<Vec<_>>()[..] else {
        return Err("two prompts are recorded".into());
    };
    // Another client's prompt and its turn, then the recording's first turn over again under
    // new names: the same two questions, asked anew.
    let goal = |line: &&str| line.contains("_yi/goal");
    let goal = lines.iter().position(goal).ok_or("no goal")?;
    let mut heard = lines.get(second..goal).ok_or("no turn")?.join("\n");
    let ends = |line: &&&str| line.contains("\"agent_end\"");
    let end = lines.iter().take(goal).rfind(ends).ok_or("no end")?;
    let end: Value = serde_json::from_str(end)?;
    let end = end["frame"]["params"]["update"]["seq"].as_u64();
    let end = end.ok_or("no number")?;
    for line in lines.get(first..second).ok_or("no turn")? {
        let mut line: Value = serde_json::from_str(line)?;
        let update = &mut line["frame"]["params"]["update"];
        if let Some(seq) = update["seq"].as_u64() {
            update["seq"] = json!(end + 1 + seq);
        }
        let line = line.to_string().replace("01a25472-17", "01a25473-17");
        let line = (1..=5).fold(line.replace("\"msg_", "\"msg_n"), |line, n| {
            line.replace(&format!("\"c{n}\""), &format!("\"d{n}\""))
        });
        heard.push('\n');
        heard.push_str(&line);
    }
    let heard: Vec<&str> = heard.lines().filter(|line| line.contains("recv")).collect();
    super::gaps::plays(&mut runtime, &heard.join("\n"))?;
    assert!(says(&runtime, "perhaps from another device"));
    let new = |runtime: &Runtime<Win>| -> Result<usize, Fault> {
        let hub = runtime.state.hub.try_borrow()?;
        let mut threads = hub.model.wire.threads.values();
        let thread = threads.next().ok_or("no thread")?;
        Ok(yd_panes::chat::question::waiting(thread).len())
    };
    assert_eq!(new(&runtime)?, 2, "two new questions wait");
    say(&mut runtime, "ganz neu")?;
    let prompt = asked(&sent, "session/prompt")?["params"]["prompt"].to_string();
    assert!(prompt.contains("\"ganz neu\""), "{prompt}");
    tap(&mut runtime, ".question.missed.drop")?;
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
    assert_eq!(off(&runtime)?, Some("No file is open"));
    let row = Row::new("file:limit.rs").text("path", "limit.rs");
    let row = FeedEvent::Upsert(row.text("text", TEXT));
    dispatch(&mut runtime.state, Msg::Feed(FILES, row));
    let run = Run::new(OPEN_FILE).on(Target::Thing("yi://file/limit.rs".parse()?));
    dispatch(&mut runtime.state, Msg::Command(Route::Model, run));
    panel(&mut runtime, PaneKind::Code)?;
    serve(&mut runtime)?;
    assert_eq!(off(&runtime)?, Some("Nothing here is unsaved"));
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
    assert_eq!(off(&runtime)?, None);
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
    chord(&mut runtime, Key::Text("a".into()), true);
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

/// A session's replay as a phone keeps it: no folder, which only the host's list names.
const SAVED: (&str, usize) = (
    include_str!("../../../../fixtures/wire/resume-cursor.jsonl"),
    57,
);
/// Lines of [`LISTS`] a host says as it answers, to its first list of sessions.
const ANSWERS: usize = 29;
const NEW: &str = "new-chat.composer.input";

/// The app on New chat with its host not there yet, over what it `saved` of it.
fn waiting(app: &App, saved: bool) -> Result<(Runtime<Win>, Sent), Fault> {
    let win = (app.init)();
    {
        let mut hub = win.hub.try_borrow_mut()?;
        hub.model.wire.far = Some("studio".to_owned());
        hub.model.wire.host = Some("studio".to_owned());
        let line = SAVED.0.lines().nth(SAVED.1).filter(|_| saved);
        play(&mut hub.model, line.unwrap_or_default())?;
        yd_ui::shown::start_in(&mut hub, win.window);
    }
    begun(app, win)
}

/// The host answers, and names its sessions, the `newest`th of them worked in last.
fn answers(runtime: &mut Runtime<Win>, newest: usize) -> Check {
    let lines: Vec<&str> = LISTS.lines().take(ANSWERS).collect();
    for line in &lines {
        plays(runtime, line)?;
    }
    let list: Value = serde_json::from_str(lines.last().ok_or("no list")?)?;
    let mut list = list["frame"]["result"].clone();
    list["sessions"][newest]["_meta"]["yi"]["lastEventMs"] = json!(1_999_999_999_999_u64);
    told(runtime, "session/list", &list)
}

fn drops(runtime: &mut Runtime<Win>) -> Check {
    let down = WireEvent::Down {
        at: Millis(1),
        why: Down::Closed("no route to host".to_owned()),
    };
    step(
        &mut runtime.state.hub.try_borrow_mut()?.model,
        Msg::Wire(down),
    );
    settle(runtime);
    Ok(())
}

fn reads(runtime: &Runtime<Win>, field: &str) -> Result<String, Fault> {
    Ok(ending(runtime, field)?.text.unwrap_or_default())
}

/// Dies with words typed in New chat gone as the host answers, or as another session is worked
/// in, or with a folder still asked for once one is there.
pub fn words_in_new_chat_outlast_the_host(app: &App) -> Check {
    for saved in [true, false] {
        let (mut runtime, sent) = waiting(app, saved)?;
        let file = Address::new(Kind::File, "src/Maß.rs")?;
        let thing = Thing::at(&runtime.state.hub.try_borrow()?.model, file);
        dispatch(&mut runtime.state, Msg::Attach(AttachMsg::Toggle(thing)));
        tap(&mut runtime, NEW)?;
        write(&mut runtime, "frag zuerst, größer");
        press(&mut runtime, Key::Enter);
        assert!(says(&runtime, "Pick a folder on studio first"));
        assert_eq!(reads(&runtime, NEW)?, "frag zuerst, größer");
        answers(&mut runtime, 1)?;
        assert_eq!(reads(&runtime, NEW)?, "frag zuerst, größer", "{saved}");
        assert!(!says(&runtime, "Pick a folder"), "a folder is there");
        write(&mut runtime, "!");
        answers(&mut runtime, 4)?;
        assert_eq!(reads(&runtime, NEW)?, "frag zuerst, größer!", "{saved}");
        drops(&mut runtime)?;
        write(&mut runtime, "?");
        answers(&mut runtime, 2)?;
        assert_eq!(reads(&runtime, NEW)?, "frag zuerst, größer!?", "{saved}");
        let held = runtime.state.hub.try_borrow()?.model.attached.things.len();
        assert_eq!(held, 1, "what was attached");
        press(&mut runtime, Key::Enter);
        let new = asked(&sent, "session/new")?;
        assert!(
            new["params"]["cwd"]
                .as_str()
                .is_some_and(|at| !at.is_empty())
        );
        assert_eq!(reads(&runtime, NEW)?, "", "sent");
        write(&mut runtime, "danach");
        drops(&mut runtime)?;
        assert_eq!(
            reads(&runtime, NEW)?,
            "danach\nfrag zuerst, größer!?",
            "no session was made of them"
        );
        write(&mut runtime, "!");
        let typed = reads(&runtime, NEW)?;
        assert_eq!(typed, "danach\nfrag zuerst, größer!?!", "typed on");
    }
    Ok(())
}

/// Dies with a folder the app knows asked for, or with words sent while the host is away gone:
/// what is saved of the last session names no folder, and nothing is asked of a host that is away.
pub fn words_sent_with_the_host_away_stay(app: &App) -> Check {
    let (mut runtime, sent) = waiting(app, true)?;
    yd_panes::new_chat::view::record(&runtime.state, "/srv/Büro");
    tap(&mut runtime, NEW)?;
    write(&mut runtime, "los");
    press(&mut runtime, Key::Enter);
    assert!(!says(&runtime, "Pick a folder"));
    assert!(says(&runtime, "studio is not answering"));
    assert_eq!(reads(&runtime, NEW)?, "los");
    answers(&mut runtime, 1)?;
    assert!(!says(&runtime, "is not answering"), "it does now");
    press(&mut runtime, Key::Enter);
    assert_eq!(asked(&sent, "session/new")?["params"]["cwd"], "/srv/Büro");
    Ok(())
}

/// Dies with words typed in a chat's own box gone when the link drops and comes back. A phone
/// draws no box while a far host is away.
pub fn words_in_a_chat_outlast_the_link(app: &App) -> Check {
    for far in [None, Some("studio".to_owned())] {
        let (mut runtime, _) = playing(app, CHAT, CHAT.lines().count())?;
        let away = far.is_some();
        runtime.state.hub.try_borrow_mut()?.model.wire.far = far;
        tap(&mut runtime, ".composer.input")?;
        write(&mut runtime, "noch größer");
        drops(&mut runtime)?;
        if !away {
            write(&mut runtime, "!");
        }
        answers(&mut runtime, 1)?;
        let words = if away {
            "noch größer"
        } else {
            "noch größer!"
        };
        assert_eq!(reads(&runtime, ".composer.input")?, words, "{away}");
    }
    Ok(())
}

/// Dies with New chat's first words gone when the host refuses them, or the link drops, once
/// another session is open, or with why unsaid; or with another session put in front by them.
pub fn words_sent_come_back_behind_another_session(app: &App) -> Check {
    for how in ["refused", "dropped", "made"] {
        let (mut runtime, sent) = waiting(app, false)?;
        answers(&mut runtime, 1)?;
        tap(&mut runtime, NEW)?;
        write(&mut runtime, "Maß nehmen");
        press(&mut runtime, Key::Enter);
        let new = asked(&sent, "session/new")?;
        assert_eq!(reads(&runtime, NEW).unwrap_or_default(), "", "sent");
        let other = {
            let hub = runtime.state.hub.try_borrow()?;
            let listed = hub.model.wire.listed();
            listed.last().ok_or("no session")?.id.clone()
        };
        let open = other.clone();
        runtime.update(move |win, _| yd_ui::shown::show(win, open));
        settle(&mut runtime);
        match how {
            "refused" => {
                let why = json!({"code": -32000, "message": "no model for größe"});
                answer(&mut runtime, &new, "error", &why)?;
            }
            "dropped" => drops(&mut runtime)?,
            _ => answer(&mut runtime, &new, "result", &json!({"sessionId": "neu"}))?,
        }
        let front = {
            let hub = runtime.state.hub.try_borrow()?;
            yd_ui::shown::thread(&hub, runtime.state.window).map(|thread| thread.id.clone())
        };
        assert_eq!(front.as_ref(), Some(&other), "{how}: what was open stays");
        runtime.update(|win, _| yd_ui::shown::start(win));
        settle(&mut runtime);
        let words = if how == "made" { "" } else { "Maß nehmen" };
        assert_eq!(reads(&runtime, NEW)?, words, "{how}");
        let said = says(&runtime, "no model for größe");
        assert_eq!(said, how == "refused", "{how}");
    }
    Ok(())
}

/// Dies with words sent by the button not drawn once refused, the box without the keyboard.
pub fn words_sent_by_the_button_come_back(app: &App) -> Check {
    let (mut runtime, sent) = waiting(app, false)?;
    answers(&mut runtime, 1)?;
    tap(&mut runtime, NEW)?;
    write(&mut runtime, "Maß nehmen");
    tap(&mut runtime, "new-chat.composer.send")?;
    runtime.update(|_, tx| tx.blur());
    settle(&mut runtime);
    let new = asked(&sent, "session/new")?;
    let why = json!({"code": -32000, "message": "no model"});
    answer(&mut runtime, &new, "error", &why)?;
    assert_eq!(reads(&runtime, NEW)?, "Maß nehmen");
    Ok(())
}
