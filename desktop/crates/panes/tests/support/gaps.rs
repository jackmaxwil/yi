//! What the terminal does that the apps once did not, done in the app's own window over a real
//! server's recording. Desktop's tests and the phone's run it: both do all of it.

use std::error::Error;

use rune::{ElementInfo, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use yd_core::address::attach::AttachMsg;
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::command::by_kind::{PROJECT_DOWN, PROJECT_UP};
use yd_core::ids::{Millis, ThreadId};
use yd_core::kind::Kind;
use yd_core::msg::{Effect, Msg, step};
use yd_core::pane::PaneKind;
use yd_core::wire::event::WireEvent;
use yd_core::wire::replay::play;
use yd_ui::grid_view::view;
use yd_ui::menu::context;
use yd_ui::win::{Win, dispatch};

use super::does::{App, Sent, ending, hold, playing, row, says, settle, tap};

type Fault = Box<dyn Error>;
type Check = Result<(), Fault>;

/// A server's answers to the lists an app reads, its settings' last.
pub const LISTS: &str = include_str!("../../../../fixtures/wire/lists.jsonl");
pub const SETTINGS: usize = 41;
/// Every setting a newer server sends: its fourth line.
const ROWS: &str = include_str!("../../../../fixtures/wire/projects.jsonl");
/// One prompt and its answer, whole.
pub const CHAT: &str = include_str!("../../../../fixtures/wire/chat-edits.jsonl");

/// The last request the app made of `method`, taken off the ones it sent.
pub fn asked(sent: &Sent, method: &str) -> Result<Value, Fault> {
    let mut sent = sent.borrow_mut();
    let named = format!("\"method\":\"{method}\"");
    let at = sent.iter().rposition(|line| line.contains(&named));
    let at = at.ok_or_else(|| format!("{method} was not asked: {sent:?}"))?;
    Ok(serde_json::from_str(&sent.remove(at))?)
}

/// The server's answer to `request`: `result` or `error`, and what it holds.
pub fn answer(runtime: &mut Runtime<Win>, request: &Value, part: &str, holds: &Value) -> Check {
    answered(runtime, request, part, holds).map(|_| ())
}

/// Plays `lines` of a recording to the app.
pub fn plays(runtime: &mut Runtime<Win>, lines: &str) -> Check {
    play(&mut runtime.state.hub.try_borrow_mut()?.model, lines)?;
    settle(runtime);
    Ok(())
}

/// The same, and what the app asked for because of it, a line each.
pub fn answered(
    runtime: &mut Runtime<Win>,
    request: &Value,
    part: &str,
    holds: &Value,
) -> Result<String, Fault> {
    let frame =
        json!({"dir": "recv", "frame": {"jsonrpc": "2.0", "id": request["id"], part: holds}});
    let then = play(
        &mut runtime.state.hub.try_borrow_mut()?.model,
        &frame.to_string(),
    )?;
    settle(runtime);
    let lines = then.into_iter().filter_map(|effect| match effect {
        Effect::Wire(request) => Some(request.line),
        _ => None,
    });
    Ok(lines.collect::<Vec<_>>().join("\n"))
}

pub fn write(runtime: &mut Runtime<Win>, words: &str) {
    runtime.key(KeyEvent {
        key: Key::Text(words.into()),
        mods: Mods::default(),
    });
    settle(runtime);
}

pub fn press(runtime: &mut Runtime<Win>, key: Key) {
    chord(runtime, key, false);
}

/// Strikes `key`, with ⌘ held when `cmd`. Off a Mac a text box takes Ctrl for it, and the
/// shortcut map does not: it reads ⌘ on every host, and Ctrl beside it as another chord.
pub fn chord(runtime: &mut Runtime<Win>, key: Key, cmd: bool) {
    let mods = Mods {
        cmd,
        logo: cmd && cfg!(target_os = "macos"),
        ctrl: cmd && !cfg!(target_os = "macos") && matches!(key, Key::Text(_)),
        ..Mods::default()
    };
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

/// Every pressed part whose key holds `within`, and how tall it is on the glass.
pub fn heights(runtime: &Runtime<Win>, within: &str) -> Vec<(String, f32)> {
    let zoom = runtime.zoom();
    let all = runtime.elements();
    let pressed = |e: &&ElementInfo| {
        let role = matches!(e.role, "button" | "textbox" | "textfield" | "input");
        !e.exiting && role && e.key.as_deref().is_some_and(|key| key.contains(within))
    };
    let tall = |e: &ElementInfo| (e.key.clone().unwrap_or_default(), e.rect[3] * zoom);
    all.iter().filter(pressed).map(tall).collect()
}

/// The app's settings, with `words` typed in the search over them.
pub fn settings(app: &App, runtime: &mut Runtime<Win>, words: &str) -> Check {
    // A Mac draws them in a window of their own, as wide as this pane beside the chat alone.
    let mac = !app.touch;
    if mac {
        runtime.set_viewport((2000.0, 900.0), 1.0);
    }
    runtime.update(move |win, tx| {
        if mac {
            view::act(win, tx, view::Act::Show("just-chat"));
        }
        view::show_pane(win, tx, PaneKind::Settings);
    });
    settle(runtime);
    tap(runtime, ".search.input")?;
    write(runtime, words);
    Ok(())
}

/// The recorded rows with `values` in place of what the server's own machine held.
pub fn rows_with(values: &[(&str, Value)]) -> Result<Value, Fault> {
    let read = ROWS.lines().nth(3).ok_or("no settings recorded")?;
    let mut read: Value = serde_json::from_str(read)?;
    let mut rows = read["frame"]["result"]["rows"].take();
    for (id, value) in values {
        let mut rows = rows.as_array_mut().into_iter().flatten();
        let row = rows.find(|row| row["id"] == *id);
        row.ok_or_else(|| format!("{id} was not recorded"))?["value"] = value.clone();
    }
    Ok(json!({ "rows": rows }))
}

/// A list setting is added to, put in another order and taken from, each change sent whole; the
/// row follows at once, and goes back to what Yi holds when Yi refuses.
pub fn a_list_setting_is_edited_in_place(app: &App, least: f32) -> Check {
    let (mut runtime, sent) = playing(app, LISTS, SETTINGS)?;
    let read = asked(&sent, "_yi/settings")?;
    answer(&mut runtime, &read, "result", &rows_with(&[])?)?;
    settings(app, &mut runtime, "routing.order")?;
    let row = ".control.routing.order";
    if app.touch {
        // A finger may press anywhere on the line, as on the name at its start.
        let [x, y, _, high] = ending(&runtime, ".row.routing.order")?.rect;
        runtime.pointer_down(x + 30.0, y + high / 2.0);
        runtime.pointer_up(x + 30.0, y + high / 2.0);
        settle(&mut runtime);
    } else {
        tap(&mut runtime, row)?;
    }
    // Opening reads the list again: another app may have changed it since.
    let read = asked(&sent, "_yi/settings")?;
    let held = |list: &Value| rows_with(&[("routing.order", list.clone())]);
    answer(&mut runtime, &read, "result", &held(&json!(["Größe AG"]))?)?;
    assert!(says(&runtime, "Größe AG"));
    let small: Vec<_> = heights(&runtime, row)
        .into_iter()
        .filter(|(_, tall)| *tall < least)
        .collect();
    assert!(small.is_empty(), "too small to press: {small:?}");

    tap(&mut runtime, &format!("{row}.add"))?;
    write(&mut runtime, "  DeepInfra ");
    let typed = ending(&runtime, &format!("{row}.add"))?.text;
    assert_eq!(typed.as_deref(), Some("  DeepInfra "), "drawn as typed");
    press(&mut runtime, Key::Enter);
    let set = asked(&sent, "_yi/set_default")?;
    assert_eq!(
        set["params"],
        json!({"id": "routing.order", "value": ["Größe AG", "DeepInfra"], "was": ["Größe AG"]})
    );
    // A second change before the answer is made to the list as it is drawn, not to the old one.
    tap(&mut runtime, &format!("{row}.raise.1"))?;
    let raised = asked(&sent, "_yi/set_default")?;
    let both = json!(["DeepInfra", "Größe AG"]);
    assert_eq!(raised["params"]["value"], both);
    assert_eq!(raised["params"]["was"], json!(["Größe AG", "DeepInfra"]));
    answer(
        &mut runtime,
        &set,
        "result",
        &held(&json!(["Größe AG", "DeepInfra"]))?,
    )?;
    answer(&mut runtime, &raised, "result", &held(&both)?)?;

    tap(&mut runtime, &format!("{row}.remove.0"))?;
    let cut = asked(&sent, "_yi/set_default")?;
    assert_eq!(cut["params"]["value"], json!(["Größe AG"]));
    let why = json!({"code": -32602, "message": "routing.order: the file is locked"});
    answer(&mut runtime, &cut, "error", &why)?;
    assert!(says(&runtime, "the file is locked"), "the refusal is said");
    ending(&runtime, &format!("{row}.remove.1"))?;

    for _ in 0..2 {
        tap(&mut runtime, &format!("{row}.remove.0"))?;
        let cut = asked(&sent, "_yi/set_default")?;
        let left = cut["params"]["value"].clone();
        answer(&mut runtime, &cut, "result", &held(&left)?)?;
        if left.is_null() {
            break;
        }
    }
    assert!(ending(&runtime, &format!("{row}.remove.0")).is_err());
    // An empty entry is not sent, and the pane says why nothing happened.
    tap(&mut runtime, &format!("{row}.go"))?;
    assert!(says(&runtime, "Type an entry first, then Add"));
    assert!(asked(&sent, "_yi/set_default").is_err());
    tap(&mut runtime, &format!("{row}.done"))?;
    assert!(ending(&runtime, &format!("{row}.add")).is_err(), "it shuts");
    Ok(())
}

/// A server from before the lists were sent whole says how many it holds: nothing to edit.
pub fn a_counted_list_is_only_read(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, LISTS, SETTINGS)?;
    settings(app, &mut runtime, "routing.order")?;
    tap(&mut runtime, ".control.routing.order")?;
    let read = asked(&sent, "_yi/settings")?;
    let counted = rows_with(&[("routing.order", json!(3))])?;
    answer(&mut runtime, &read, "result", &counted)?;
    assert!(ending(&runtime, ".control.routing.order.add").is_err());
    Ok(())
}

/// Types `words` in the shown chat's box and sends them.
pub fn say(runtime: &mut Runtime<Win>, words: &str) -> Check {
    tap(runtime, ".composer.input")?;
    write(runtime, words);
    tap(runtime, ".composer.send")
}

/// Goes to the window Settings is in: on a Mac, one of its own.
pub fn follow(runtime: &mut Runtime<Win>) -> Check {
    let window = {
        let hub = runtime.state.hub.try_borrow()?;
        let grid = &hub.model.grid;
        let mut panes = grid.panes.iter();
        let pane = panes.find(|pane| pane.kind == PaneKind::Settings);
        let window = pane.and_then(|pane| grid.window_of(pane.id));
        window.ok_or("no Settings")?
    };
    runtime.state.window = window;
    settle(runtime);
    Ok(())
}

/// `/mcp` and `/plugins` open Settings on their rows, and a phone lists both with its groups. A
/// login names the machine whose browser it opens and goes out on the second press alone.
pub fn plugins_and_servers_open_from_the_box(app: &App, least: f32) -> Check {
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    runtime.state.hub.try_borrow_mut()?.model.wire.far = Some("Büro-Mac".to_owned());
    say(&mut runtime, "/mcp")?;
    follow(&mut runtime)?;
    let read = asked(&sent, "_yi/ext_list")?;
    let row = |kind: &str, id: &str, state: &str, actions: &[&str]| {
        json!({"kind": kind, "id": id, "state": state, "applies": "live", "actions": actions,
            "summary": "Größe und Maß eines Dokuments lesen, ändern und drucken", "source": "file"})
    };
    let rows = json!({"rows": [
        row("mcp", "docs", "unauthorized", &["login", "probe", "openFile", "restart", "remove"]),
        row("plugin", "ripwire", "missing", &["install"]),
    ]});
    answer(&mut runtime, &read, "result", &rows)?;
    assert!(says(&runtime, "login needed"));
    let file = ending(&runtime, ".docs.OpenFile").is_ok();
    assert_eq!(
        file, !app.touch,
        "a paired host opens no file on its screen"
    );
    assert!(!says(&runtime, "ripwire"), "a plugin is on its own tab");
    let small: Vec<_> = heights(&runtime, ".docs.")
        .into_iter()
        .filter(|(_, tall)| *tall < least)
        .collect();
    assert!(small.is_empty(), "too small to press: {small:?}");
    tap(&mut runtime, ".docs.Login")?;
    assert!(asked(&sent, "_yi/ext_act").is_err(), "not on one press");
    assert!(says(&runtime, "in the browser of Büro-Mac"));
    tap(&mut runtime, ".docs.Login")?;
    let act = asked(&sent, "_yi/ext_act")?;
    assert_eq!(act["params"]["id"], "docs");
    assert_eq!(act["params"]["action"], "login");
    assert!(!says(&runtime, "in the browser of Büro-Mac"));
    let why = json!({"code": -32602, "message": "docs: no such server"});
    answer(&mut runtime, &act, "error", &why)?;
    assert!(says(&runtime, "docs: no such server"));
    if app.touch {
        tap(&mut runtime, "narrow.back")?;
        ending(&runtime, ".way.4")?;
        for title in ["Extensions", "MCP", "Providers", "Update"] {
            assert!(says(&runtime, title), "{title}");
        }
        assert!(!says(&runtime, "MCP servers") && !says(&runtime, "Yi plugins"));
        tap(&mut runtime, ".way.3")?;
    } else {
        tap(&mut runtime, ".tab-3.pane-tab")?;
    }
    assert!(says(&runtime, "ripwire"));
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    say(&mut runtime, "/plugins")?;
    follow(&mut runtime)?;
    let read = asked(&sent, "_yi/ext_list")?;
    answer(&mut runtime, &read, "result", &rows)?;
    assert!(says(&runtime, "ripwire") && !says(&runtime, "login needed"));
    Ok(())
}

/// `/server:prompt words` goes to Yi, which runs the server's prompt; it is not sent to the
/// model as the words it was typed as.
pub fn a_servers_prompt_is_a_command(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    say(&mut runtime, "/docs:review src/Maß.rs")?;
    let line = asked(&sent, "_yi/slash")?;
    assert_eq!(line["params"]["line"], "docs:review src/Maß.rs");
    assert!(asked(&sent, "session/prompt").is_err());
    late(&mut runtime)?;
    assert!(!says(&runtime, "in time"), "Yi waits up to 90 s itself");
    let why = "/docs:review: yi mcp prompt gave no answer in 90 s";
    answer(&mut runtime, &line, "result", &json!({"text": why}))?;
    assert!(says(&runtime, why), "the host's own reason");
    Ok(())
}

/// Lets the time pass in which a request is given up, and gives what the app then asks for.
pub fn late(runtime: &mut Runtime<Win>) -> Result<Vec<Value>, Fault> {
    let then = {
        let model = &mut runtime.state.hub.try_borrow_mut()?.model;
        let at = Millis(model.now.0.saturating_add(31_000));
        step(model, Msg::Wire(WireEvent::Poll { at }))
    };
    settle(runtime);
    let lines = then.into_iter().filter_map(|effect| match effect {
        Effect::Wire(request) => Some(serde_json::from_str(&request.line)),
        _ => None,
    });
    Ok(lines.collect::<Result<_, _>>()?)
}

/// A secret is typed into its own field the moment it is asked for, is on screen, in the copy
/// board, the box and the model nowhere, and leaves in one request; refused, it is typed again.
pub fn a_secret_is_shown_nowhere(app: &App, least: f32) -> Check {
    const VALUE: &str = "ghp-größe-0123456789";
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    let clipboard = rune::clipboard::memory();
    runtime.use_clipboard(&clipboard);
    let hidden = |runtime: &Runtime<Win>| -> Check {
        let drawn = format!("{:?}", runtime.elements());
        assert!(!drawn.contains("0123456789"), "on screen");
        let model = format!("{:?}", runtime.state.hub.try_borrow()?.model);
        assert!(!model.contains("0123456789"), "in the model");
        Ok(())
    };
    say(&mut runtime, "/secret github.token")?;
    let goes =
        "Commands to api.github.com get github.token from Yi, which does not show it to the model.";
    assert!(says(&runtime, goes));
    assert!(says(&runtime, yd_core::wire::request::KEYCHAIN_ASKS));
    // No press on the field: the keys must already be its own.
    write(&mut runtime, VALUE);
    hidden(&runtime)?;
    let boxed = ending(&runtime, ".composer.input")?.text;
    assert!(!boxed.unwrap_or_default().contains("ghp"), "in the box");
    for key in ["a", "c", "x"] {
        chord(&mut runtime, Key::Text(key.into()), true);
    }
    assert_eq!(clipboard.text(), None);
    let small: Vec<_> = heights(&runtime, ".composer.secret.")
        .into_iter()
        .filter(|(_, tall)| *tall < least)
        .collect();
    assert!(small.is_empty(), "too small to press: {small:?}");
    tap(&mut runtime, ".composer.secret.keep")?;
    let given = asked(&sent, "_yi/secret")?;
    assert_eq!(given["params"]["name"], "github.token");
    assert_eq!(given["params"]["value"], VALUE);
    hidden(&runtime)?;
    let no = json!({"ok": false, "text": "the keychain is locked"});
    answer(&mut runtime, &given, "result", &no)?;
    assert!(says(&runtime, "Not kept: the keychain is locked"));
    tap(&mut runtime, ".composer.secret.input")?;
    write(&mut runtime, "zwei-ß");
    press(&mut runtime, Key::Enter);
    let given = asked(&sent, "_yi/secret")?;
    assert_eq!(given["params"]["value"], "zwei-ß", "the first one was kept");
    let yes = json!({"ok": true, "text": "saved github.token (6 chars)"});
    answer(&mut runtime, &given, "result", &yes)?;
    assert!(ending(&runtime, ".composer.secret").is_err());
    assert!(says(&runtime, "saved github.token"));
    say(&mut runtime, "/secret ../oops")?;
    assert!(ending(&runtime, ".composer.secret").is_err());
    assert!(says(&runtime, "a name may only use letters"));
    assert!(sent.borrow().iter().all(|line| !line.contains("ghp-")));
    Ok(())
}

/// A value whose answer never came may be in the keychain: the card says so, waits as long as the
/// machine asks its person, and takes the answer to its own value alone.
pub fn a_secret_says_only_what_it_knows(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    runtime.state.hub.try_borrow_mut()?.model.wire.host = Some("Büro-Mac".to_owned());
    let give = |runtime: &mut Runtime<Win>, name: &str| -> Result<Value, Fault> {
        say(runtime, &format!("/secret {name}"))?;
        write(runtime, "größe-1");
        press(runtime, Key::Enter);
        asked(&sent, "_yi/secret")
    };
    let kept = json!({"ok": true, "text": "saved github.token (7 chars)"});
    let locked = json!({"ok": false, "text": "the keychain is locked"});

    let first = give(&mut runtime, "github.token")?;
    assert!(says(&runtime, "keychain of Büro-Mac"));
    late(&mut runtime)?;
    assert!(says(&runtime, "Keeping it"), "the keychain may be asking");
    tap(&mut runtime, ".composer.secret.cancel")?;
    let second = give(&mut runtime, "db.pass")?;
    answer(&mut runtime, &first, "result", &kept)?;
    assert!(says(&runtime, "saved github.token"));
    assert!(says(&runtime, "db.pass is kept in the keychain") && says(&runtime, "Keeping it"));
    tap(&mut runtime, ".composer.secret.cancel")?;
    let third = give(&mut runtime, "db.pass")?;
    answer(&mut runtime, &second, "result", &locked)?;
    assert!(says(&runtime, "db.pass · Not kept: the keychain is locked"));
    assert!(says(&runtime, "Keeping it"), "the later value's card stays");
    let left = "Yi stopped before it answered, so this may or may not have been done.";
    let ended = json!({"code": -32603, "message": left});
    answer(&mut runtime, &third, "error", &ended)?;
    let unsure = "No answer came, so it may have been kept. If it was, giving it again is refused";
    assert!(says(&runtime, unsure), "Yi restarted under the keychain");
    write(&mut runtime, "größe-1");
    press(&mut runtime, Key::Enter);
    asked(&sent, "_yi/secret")?;
    runtime.paste("zwei\nZeilen".to_owned());
    press(&mut runtime, Key::Enter);
    assert!(asked(&sent, "_yi/secret").is_err(), "one at a time");
    assert!(says(&runtime, "Keeping it"));
    {
        let model = &mut runtime.state.hub.try_borrow_mut()?.model;
        let (at, why) = (model.now, yd_core::wire::event::Down::NoServer);
        step(model, Msg::Wire(WireEvent::Down { at, why }));
    }
    settle(&mut runtime);
    assert!(says(&runtime, unsure));
    ending(&runtime, ".composer.secret.input")?;
    Ok(())
}

/// A key of several lines is refused where it is pasted: joined by spaces it opens nothing.
pub fn a_secret_of_several_lines_is_refused(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    let paste = |runtime: &mut Runtime<Win>, words: &str| {
        runtime.paste(words.to_owned());
        settle(runtime);
    };
    say(&mut runtime, "/secret deploy.key")?;
    paste(
        &mut runtime,
        "-----BEGIN KEY-----\r\nabc\r\n-----END KEY-----\n",
    );
    assert!(says(
        &runtime,
        "Not kept: a secret is one line, and this has 3"
    ));
    press(&mut runtime, Key::Enter);
    assert!(asked(&sent, "_yi/secret").is_err(), "a broken key left");
    // The refused field still has the keyboard, and one line that ends in a break is one line.
    paste(&mut runtime, "ghp_1\n");
    press(&mut runtime, Key::Enter);
    let given = asked(&sent, "_yi/secret")?;
    assert_eq!(given["params"]["value"], "ghp_1");
    Ok(())
}

/// A value typed and thrown away is not in the field the next secret opens.
pub fn a_secret_thrown_away_is_not_given_later(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    say(&mut runtime, "/secret github.token")?;
    write(&mut runtime, "größe-1");
    tap(&mut runtime, ".composer.secret.cancel")?;
    let mut held = runtime.state.edits.values();
    assert!(!held.any(|edit| edit.text.contains("größe-1")), "held on");
    say(&mut runtime, "/secret github.token")?;
    press(&mut runtime, Key::Enter);
    assert!(asked(&sent, "_yi/secret").is_err(), "a cancelled one left");
    write(&mut runtime, "größe-2");
    say(&mut runtime, "/secret github.token")?;
    press(&mut runtime, Key::Enter);
    assert!(asked(&sent, "_yi/secret").is_err(), "an older one left");
    Ok(())
}

/// What a real server said of its watchers; the tenth line lists two.
const WATCHERS: &str =
    include_str!("../../../../../crates/types/tests/fixtures/acp/host/watch-v1.jsonl");

/// Opens the card `words` asks for, with a real server's long answer in it. Return sends them: a
/// Mac's button is Stop while a turn runs.
pub fn card(runtime: &mut Runtime<Win>, sent: &Sent, words: &str) -> Check {
    match asks_card(runtime, sent, words)? {
        Some(ask) => answer_with(runtime, &ask),
        None => Ok(()),
    }
}

/// The request [`card`] is answered to, and what a real server said, not given yet.
pub fn asks_card(
    runtime: &mut Runtime<Win>,
    sent: &Sent,
    words: &str,
) -> Result<Option<[Value; 2]>, Fault> {
    tap(runtime, ".composer.input")?;
    write(runtime, words);
    press(runtime, Key::Enter);
    let (method, reply) = match words {
        "/quota all" => ("_yi/quota", QUOTA.lines().last()),
        "/watch" => ("_yi/host", WATCHERS.lines().nth(9)),
        _ => return Ok(None),
    };
    let reply: Value = serde_json::from_str(reply.ok_or("no reply recorded")?)?;
    Ok(Some([asked(sent, method)?, reply["result"].clone()]))
}

pub fn answer_with(runtime: &mut Runtime<Win>, [ask, reply]: &[Value; 2]) -> Check {
    answer(runtime, ask, "result", reply)
}

/// A window, what its bars and the keyboard cover, the size of its text, and whether the chat is a
/// document of its own.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    pub size: (f32, f32),
    pub bars: (f32, f32),
    pub text: f32,
    pub document: bool,
}

const SPEC: &str = include_str!("../../../../fixtures/wire/spec-todo.jsonl");
pub const APPROVAL: &str = include_str!("../../../../fixtures/wire/approval-allow.jsonl");

/// Puts the app in `room`, its keyboard up where one covers it.
pub fn fit(runtime: &mut Runtime<Win>, room: Room) {
    if room.document {
        runtime.update(|win, tx| view::act(win, tx, view::Act::Show("just-chat")));
        settle(runtime);
    }
    let ((width, height), (top, keyboard)) = (room.size, room.bars);
    runtime.set_viewport((width, height), 1.0);
    runtime.set_safe_area([top, 0.0, 34.0_f32.min(keyboard), 0.0]);
    runtime.set_keyboard_inset(keyboard);
    runtime.set_system_text_scale(room.text);
    settle(runtime);
}

/// What an element lacks of being wholly seen, or of filling all there is to see it in.
pub fn hidden(runtime: &Runtime<Win>, room: Room, key: &str) -> Result<f32, Fault> {
    let (zoom, all) = (runtime.zoom(), runtime.elements());
    let at = all
        .iter()
        .position(|e| !e.exiting && [&e.key, &e.text].map(|s| s.as_deref()).contains(&Some(key)));
    let one = at.and_then(|at| all.get(at)).ok_or("gone")?;
    let mut within = f32::MAX;
    let mut parent = one.parent.and_then(|at| all.get(at));
    while let Some(over) = parent {
        if over.scroll_axes[1] {
            within = within.min(over.visible[3]);
        }
        parent = over.parent.and_then(|at| all.get(at));
    }
    let ([.., h], [_, from, _, seen]) = (one.rect, one.visible);
    let (top, keyboard) = room.bars;
    let on_glass = |y: f32| (y * zoom).clamp(top, room.size.1 - keyboard);
    let seen = on_glass(from + seen) - on_glass(from);
    // Words taller than the scroller are read a part at a time, a button's height at least.
    let least = if one.role == "text" {
        h.min(within.max(28.0))
    } else {
        h
    };
    Ok(least * zoom - seen)
}

/// Everything over the box that cannot be brought wholly on screen in `room` while `waits` does,
/// and what of an open card is not there before it is scrolled to.
pub fn pushed_off(app: &App, room: Room, waits: &str) -> Result<Vec<String>, Fault> {
    let (recording, until) = match waits {
        "a question" => (ASK, ("\"method\": \"session/prompt\"", 1)),
        "an approval" => (APPROVAL, ("session/request_permission", 0)),
        "a plan" => (SPEC, ("no such line", 0)),
        _ => (CHAT, ("no such line", 0)),
    };
    let lines = recording.lines().enumerate();
    let mut lines = lines.filter(|(_, line)| line.contains(until.0));
    let after = usize::from(waits == "an approval");
    let to = lines.nth(until.1).map_or(usize::MAX, |(at, _)| at + after);
    let mut found = Vec::new();
    for words in ["/quota all", "/watch", "/secret github.token", "$", "/"] {
        let (mut runtime, sent) = playing(app, recording, to)?;
        // A turn's orb never rests, and each step here would wait it out.
        runtime.set_system_reduced_motion(true);
        fit(&mut runtime, room);
        match words {
            "$" | "/" => {
                tap(&mut runtime, ".composer.input")?;
                write(&mut runtime, words);
            }
            _ => card(&mut runtime, &sent, words)?,
        }
        if words == "$" {
            let listed: Value = serde_json::from_str(SKILLS.lines().nth(1).ok_or("no reply")?)?;
            let ask = asked(&sent, "_yi/skills")?;
            answer(&mut runtime, &ask, "result", &listed["result"])?;
        }
        if words.starts_with("/secret") {
            // A refusal of more than one line, with the field and its buttons under it.
            tap(&mut runtime, ".composer.secret.input")?;
            write(&mut runtime, "größe-1");
            press(&mut runtime, Key::Enter);
            let ask = asked(&sent, "_yi/secret")?;
            let gone = json!({"code": -32603, "message": "worker exited"});
            answer(&mut runtime, &ask, "error", &gone)?;
        }
        let keys = runtime.elements().into_iter().filter(|e| !e.exiting);
        let keys = keys.filter_map(|e| {
            let key = e.key?;
            let button = matches!(e.role, "button" | "textbox" | "textfield" | "input");
            let ours = [".composer.", ".question.", ".asks.row."];
            let ours = ours.iter().any(|part| key.contains(part));
            let words = [".secret.goes", ".secret.said"];
            let words = words.iter().any(|end| key.ends_with(end));
            (ours && (button || words)).then_some(key)
        });
        let mut keys: Vec<String> = keys.collect();
        // There from the start: what shuts a card, a secret's buttons, and what Return takes.
        let first = |key: &String| {
            let ends = match words {
                "$" => [".picks.0", ".composer.input", ".composer.send"].as_slice(),
                "/" => &[".commands.new", ".composer.input", ".composer.send"],
                "/quota all" => &[".limits.close", ".composer.input", ".composer.send"],
                "/watch" => &[".watching.close", ".composer.input", ".composer.send"],
                _ => &[
                    ".secret.keep",
                    ".secret.cancel",
                    ".composer.input",
                    ".composer.send",
                ],
            };
            ends.iter().any(|end| key.ends_with(end))
        };
        // The rows of a list are alike: its last stands for those between.
        let row = |key: &String| key.contains(".commands.") || key.contains(".picks.");
        let last = keys.iter().rposition(row);
        let mut at = 0..;
        keys.retain(|key| {
            let at = at.next();
            !row(key) || first(key) || at == last
        });
        keys.sort_by_key(|key| (!first(key), !key.contains(".composer.")));
        let own = keys.iter().filter(|key| first(key)).count();
        assert_eq!(
            own,
            3 + usize::from(words.starts_with("/secret")),
            "{keys:?}"
        );
        let deep = match words {
            "/watch" => ".check",
            "/secret github.token" => ".secret.goes",
            _ => ".composer.input",
        };
        assert!(keys.iter().any(|key| key.ends_with(deep)), "{keys:?}");
        for key in keys {
            // At a larger text a refusal alone may fill what a small phone leaves.
            if !first(&key) || (room.text > 1.0 && key.contains(".secret.")) {
                let to = key.clone();
                runtime.update(move |_, tx| tx.scroll_into_view(to));
                (0..3).for_each(|_| _ = runtime.frame(1.0 / 60.0));
            }
            let past = hidden(&runtime, room, &key)?;
            // A point is what laying out in whole pixels may take.
            if past > 1.0 {
                found.push(format!(
                    "{words} over {waits} in {room:?}: {key} by {past:.1}"
                ));
            }
        }
    }
    Ok(found)
}

/// One card stands over the box at a time, and Escape there closes it before it says that a
/// second one stops the turn.
pub fn escape_closes_the_open_card_before_it_stops_a_turn(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    for (words, open) in [
        ("/quota all", ".composer.limits"),
        ("/watch", ".composer.watching"),
        ("/secret github.token", ".composer.secret"),
        ("/quota all", ".composer.limits"),
    ] {
        card(&mut runtime, &sent, words)?;
        let cards = [".composer.limits", ".composer.watching", ".composer.secret"];
        let cards = cards
            .into_iter()
            .filter(|end| ending(&runtime, end).is_ok());
        assert_eq!(cards.collect::<Vec<_>>(), [open], "after {words}");
    }
    {
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        let thread = hub.model.wire.threads.values_mut().next();
        thread.ok_or("no session")?.state = yd_core::reduce::threads::Run::Running;
    }
    tap(&mut runtime, ".composer.input")?;
    press(&mut runtime, Key::Escape);
    assert!(ending(&runtime, ".composer.limits").is_err(), "still open");
    assert!(!says(&runtime, "Esc again stops the turn"));
    press(&mut runtime, Key::Escape);
    assert!(says(&runtime, "Esc again stops the turn"));
    Ok(())
}

/// What a real server said of a Kimi login, and of a provider with none: request, then reply.
const QUOTA: &str =
    include_str!("../../../../../crates/types/tests/fixtures/acp/apps/quota-v1.jsonl");

/// `/quota` opens what each subscription has left as a card: a share, a reset, every login on one
/// press; a provider that cannot be read says why, and an older server is asked for its text.
pub fn usage_limits_open_as_a_card(app: &App, least: f32) -> Check {
    let replies = QUOTA.lines().skip(1).step_by(2);
    let replies: Vec<Value> = replies
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let [own, kimi, anthropic, all] = replies.as_slice() else {
        return Err("four replies".into());
    };
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    say(&mut runtime, "/quota")?;
    assert!(says(&runtime, "Reading…"));
    let ask = asked(&sent, "_yi/quota")?;
    assert_eq!(ask["params"]["provider"], "");
    answer(&mut runtime, &ask, "error", &own["error"])?;
    assert!(says(&runtime, "faux has no subscription quota"));
    tap(&mut runtime, ".composer.limits.all")?;
    let ask = asked(&sent, "_yi/quota")?;
    assert_eq!(ask["params"]["provider"], "all");
    answer(&mut runtime, &ask, "result", &all["result"])?;
    for words in ["92% used", "<1% used", "resets in", "2027-09-11 18:00 UTC"] {
        assert!(says(&runtime, words), "{words}");
    }
    let small: Vec<_> = heights(&runtime, ".composer.limits.")
        .into_iter()
        .filter(|(_, tall)| *tall < least)
        .collect();
    assert!(small.is_empty(), "too small to press: {small:?}");
    tap(&mut runtime, ".composer.limits.close")?;
    assert!(ending(&runtime, ".composer.limits").is_err());

    say(&mut runtime, "/quota anthropic")?;
    let ask = asked(&sent, "_yi/quota")?;
    assert_eq!(ask["params"]["provider"], "anthropic");
    answer(&mut runtime, &ask, "result", &anthropic["result"])?;
    assert!(says(&runtime, "no credential for provider anthropic"));
    // An answer to what was asked before the last ask is not shown under the new one.
    say(&mut runtime, "/quota kimi")?;
    let late = asked(&sent, "_yi/quota")?;
    say(&mut runtime, "/quota anthropic")?;
    answer(&mut runtime, &late, "result", &kimi["result"])?;
    assert!(says(&runtime, "Reading…"));

    say(&mut runtime, "/quota kimi")?;
    let ask = asked(&sent, "_yi/quota")?;
    let old = json!({"code": -32601, "message": "unknown method: _yi/quota"});
    let then = answered(&mut runtime, &ask, "error", &old)?;
    assert!(
        then.contains("_yi/slash") && then.contains("quota kimi"),
        "{then}"
    );
    assert!(ending(&runtime, ".composer.limits").is_err());
    Ok(())
}

/// What a real server listed for a project with a skill of its own: request, then reply.
const SKILLS: &str =
    include_str!("../../../../../crates/types/tests/fixtures/acp/apps/skills-v1.jsonl");

/// `$` lists the skills of the chat's folder as the terminal's box does: more letters narrow the
/// list, a press or Return writes the name, and it goes to Yi in the message.
pub fn a_skill_is_picked_by_its_name(app: &App, least: f32) -> Check {
    let listed = SKILLS.lines().nth(1).ok_or("no reply")?;
    let listed: Value = serde_json::from_str(listed)?;
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    tap(&mut runtime, ".composer.input")?;
    write(&mut runtime, "Vérifie, das kostet $");
    let ask = asked(&sent, "_yi/skills")?;
    // The recording's own word for the folder its chat runs in.
    assert_eq!(ask["params"]["cwd"], "$PROJECT");
    answer(&mut runtime, &ask, "result", &listed["result"])?;
    assert!(says(&runtime, "Relire un texte avant de l'envoyer."));
    let rows = heights(&runtime, ".composer.picks.");
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(rows.iter().all(|(_, tall)| *tall >= least), "{rows:?}");
    write(&mut runtime, "dep");
    assert!(says(&runtime, "$deploy") && !says(&runtime, "$réviser"));
    assert!(!says(&runtime, "$pre-deploy-check"), "from its start");
    let again = asked(&sent, "_yi/skills");
    assert!(again.is_err(), "a letter asks the server nothing");
    tap(&mut runtime, ".composer.picks.0")?;
    assert!(ending(&runtime, ".composer.picks").is_err());
    write(&mut runtime, "et $r");
    press(&mut runtime, Key::Enter);
    tap(&mut runtime, ".composer.send")?;
    let prompt = asked(&sent, "session/prompt")?;
    let words = "Vérifie, das kostet $deploy et $réviser";
    assert!(prompt.to_string().contains(words), "{prompt}");
    answer(&mut runtime, &prompt, "result", &json!({}))?;

    // No skill starts with a 5, though one may hold it: Return sends the sum.
    tap(&mut runtime, ".composer.input")?;
    write(&mut runtime, "$");
    let ask = asked(&sent, "_yi/skills")?;
    let named = |name: &str| json!({"name": name, "description": ""});
    let some = json!({"skills": [named("mp5"), named("größe")], "more": 7});
    answer(&mut runtime, &ask, "result", &some)?;
    assert!(says(&runtime, "[… 2 of 9 skills"), "the cut is said");
    write(&mut runtime, "q");
    assert!(
        says(&runtime, "[… 2 of 9 skills"),
        "a name left out matches no row"
    );
    press(&mut runtime, Key::Backspace);
    write(&mut runtime, "5");
    press(&mut runtime, Key::Enter);
    let prompt = asked(&sent, "session/prompt")?;
    assert!(prompt.to_string().contains("\"$5\""), "{prompt}");
    answer(&mut runtime, &prompt, "result", &json!({}))?;

    // The skills of another folder, read since for a box over it, are not picked from here.
    tap(&mut runtime, ".composer.input")?;
    write(&mut runtime, "$gr");
    if let Some(read) = &mut runtime.state.hub.try_borrow_mut()?.model.wire.skills {
        read.cwd = "/anders".to_owned();
    }
    press(&mut runtime, Key::Enter);
    let prompt = asked(&sent, "session/prompt")?["params"]["prompt"].to_string();
    assert!(prompt.contains("\"$gr\""), "{prompt}");
    while asked(&sent, "_yi/skills").is_ok() {}

    tap(&mut runtime, ".composer.input")?;
    write(&mut runtime, "$");
    let ask = asked(&sent, "_yi/skills")?;
    let old = json!({"code": -32601, "message": "unknown method: _yi/skills"});
    answer(&mut runtime, &ask, "error", &old)?;
    assert!(says(&runtime, "this Yi is too old to list its skills"));

    press(&mut runtime, Key::Backspace);
    write(&mut runtime, "/");
    let commands = heights(&runtime, ".composer.commands.");
    assert!(commands.len() > 20, "{commands:?}");
    assert!(
        commands.iter().all(|(_, tall)| *tall >= least),
        "{commands:?}"
    );
    let list = ending(&runtime, ".composer.commands")?;
    let glass = list.visible[3] * runtime.zoom();
    assert!(
        glass <= app.size.1 * 0.6,
        "the list hides the chat: {glass}"
    );
    Ok(())
}

/// A turn a real server ended on two questions, up to the prompt that answered them.
pub const ASK: &str = include_str!("../../../../fixtures/wire/ask-goal.jsonl");

/// Two questions at once are each answered in words from the box: the first sends nothing, a
/// command still runs between them, and the last sends both with what was attached.
pub fn several_questions_are_answered_in_words(app: &App) -> Check {
    let prompts = ASK.lines().enumerate();
    let mut prompts = prompts.filter(|(_, line)| line.contains("\"method\": \"session/prompt\""));
    let (until, _) = prompts.nth(1).ok_or("no second prompt")?;
    let (mut runtime, sent) = playing(app, ASK, until)?;
    let file = Thing {
        label: "notes.md".to_owned(),
        address: Address::new(Kind::File, "notes.md")?,
        excerpt: None,
        image: None,
    };
    runtime.update(move |win, _| dispatch(win, Msg::Attach(AttachMsg::Toggle(file))));
    assert!(says(&runtime, "Keep the reader's cache, or drop it?"));
    say(&mut runtime, "Behalten, aber höchstens 1 s")?;
    assert!(asked(&sent, "session/prompt").is_err(), "one is left");
    assert!(says(&runtime, "How stale may a read be?"));
    say(&mut runtime, "/queue")?;
    assert_eq!(asked(&sent, "_yi/slash")?["params"]["line"], "queue");
    assert!(says(&runtime, "How stale may a read be?"));
    say(&mut runtime, "so frisch wie möglich")?;
    let prompt = asked(&sent, "session/prompt")?["params"]["prompt"].to_string();
    let both = "or drop it? → Behalten, aber höchstens 1 s\\nHow stale may a read be? → so frisch wie möglich";
    assert!(prompt.contains(both), "{prompt}");
    assert!(prompt.contains("notes.md"), "{prompt}");
    let hub = runtime.state.hub.try_borrow()?;
    assert!(hub.model.attached.things.is_empty(), "it goes once");
    Ok(())
}

/// The server's answer to a request the app made before its window was drawn.
pub fn told(runtime: &mut Runtime<Win>, method: &str, result: &Value) -> Check {
    let id = 9_000;
    let send = json!({"id": id, "jsonrpc": "2.0", "method": method, "params": {}});
    let recv = json!({"id": id, "jsonrpc": "2.0", "result": result});
    let lines = [("send", send), ("recv", recv)]
        .map(|(dir, frame)| json!({"dir": dir, "frame": frame}).to_string());
    play(
        &mut runtime.state.hub.try_borrow_mut()?.model,
        &lines.join("\n"),
    )?;
    settle(runtime);
    Ok(())
}

/// Closes the open menu, as Escape does in the window.
fn shut(runtime: &mut Runtime<Win>) {
    runtime.update(|win, _| {
        context::close(win);
    });
    settle(runtime);
}

/// The projects as the list draws them, from the top.
fn projects(runtime: &Runtime<Win>) -> Vec<String> {
    let all = runtime.elements();
    let mut heads: Vec<(f32, String)> = all
        .iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| {
            let key = element.key.as_deref()?.strip_prefix("shell.group.")?;
            let name = key.strip_suffix(".sidebar-label")?;
            Some((element.rect[1], name.to_owned()))
        })
        .collect();
    heads.sort_by(|a, b| a.0.total_cmp(&b.0));
    heads.into_iter().map(|(_, name)| name).collect()
}

/// The projects stand as Yi's saved order has them, a new one after those, and a project's menu
/// moves it one place; the order is sent whole, a folder with no session now kept in it.
pub fn projects_are_put_in_order(app: &App) -> Check {
    const ORDER: &str = "console.projectOrder";
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    let own = {
        let hub = runtime.state.hub.try_borrow()?;
        let thread = hub.model.wire.threads.values().next().ok_or("no thread")?;
        thread.cwd.clone()
    };
    let session = |cwd: &str, at: u64| json!({"sessionId": cwd, "cwd": cwd, "title": cwd, "_meta": {"yi": {"lastEventMs": at}}});
    let later = 4_000_000_000_000_u64;
    let all = [
        session("/srv/alpha", later + 3),
        session("/srv/Büro", later + 2),
        session("/srv/gamma", later + 1),
    ];
    told(&mut runtime, "session/list", &json!({ "sessions": all }))?;
    if app.touch {
        tap(&mut runtime, "narrow.back")?;
    }
    let head = |name: &str| format!("shell.group.{name}.sidebar-label");
    let last = yd_panes::thread_list::project(&own).to_owned();
    assert_eq!(projects(&runtime), ["alpha", "Büro", "gamma", &last]);
    hold(app, &mut runtime, &head("alpha"))?;
    assert!(says(&runtime, "Yi has not answered yet"));
    // An app reads the order as it connects, before anyone opens Settings; an older Yi has none.
    let read = asked(&sent, "_yi/settings")?;
    answer(&mut runtime, &read, "result", &json!({ "rows": [] }))?;
    assert!(says(&runtime, "This host's Yi keeps no order"));
    shut(&mut runtime);

    let kept = |list: &Value| rows_with(&[(ORDER, list.clone())]);
    let saved = json!(["/gone/Zebra", "/srv/Büro"]);
    told(&mut runtime, "_yi/settings", &kept(&saved)?)?;
    assert_eq!(projects(&runtime), ["Büro", "alpha", "gamma", &last]);

    hold(app, &mut runtime, &head("gamma"))?;
    tap(&mut runtime, &row(PROJECT_UP))?;
    let set = asked(&sent, "_yi/set_default")?;
    let order = json!(["/gone/Zebra", "/srv/Büro", "/srv/gamma", "/srv/alpha", own]);
    let was = json!(["/gone/Zebra", "/srv/Büro"]);
    assert_eq!(
        set["params"],
        json!({"id": ORDER, "value": order, "was": was})
    );
    // It is drawn at once, and a second move before the answer goes on from the first.
    assert_eq!(projects(&runtime), ["Büro", "gamma", "alpha", &last]);
    hold(app, &mut runtime, &head("alpha"))?;
    tap(&mut runtime, &row(PROJECT_DOWN))?;
    let second = asked(&sent, "_yi/set_default")?;
    let after = json!(["/gone/Zebra", "/srv/Büro", "/srv/gamma", own, "/srv/alpha"]);
    assert_eq!(second["params"]["value"], after);
    answer(&mut runtime, &set, "result", &kept(&order)?)?;
    let why = json!({"code": -32602, "message": "the file is locked"});
    answer(&mut runtime, &second, "error", &why)?;
    assert_eq!(projects(&runtime), ["Büro", "gamma", "alpha", &last]);

    hold(app, &mut runtime, &head("Büro"))?;
    let up = ending(&runtime, &row(PROJECT_UP))?;
    assert!(up.disabled && says(&runtime, "It is the first"), "{up:?}");
    tap(&mut runtime, &row(PROJECT_DOWN))?;
    let set = asked(&sent, "_yi/set_default")?;
    let order = json!(["/gone/Zebra", "/srv/gamma", "/srv/Büro", "/srv/alpha", own]);
    assert_eq!(set["params"]["value"], order);
    let why = json!({"code": -32602, "message": "the file is locked"});
    answer(&mut runtime, &set, "error", &why)?;
    assert_eq!(projects(&runtime), ["Büro", "gamma", "alpha", &last]);
    assert!(says(&runtime, "not saved: the file is locked"));
    tap(&mut runtime, "shell.order-refused")?;
    assert!(!says(&runtime, "the file is locked"));

    // Another client saved an order since: Yi refuses this one, and the list takes that one.
    hold(app, &mut runtime, &head("Büro"))?;
    tap(&mut runtime, &row(PROJECT_DOWN))?;
    let set = asked(&sent, "_yi/set_default")?;
    let why = "console.projectOrder was changed elsewhere, so this change was not saved";
    let why = json!({"code": -32602, "message": why});
    let read = answered(&mut runtime, &set, "error", &why)?;
    let read: Value = serde_json::from_str(&read).map_err(|_| "it was not read again")?;
    let theirs = json!(["/srv/alpha", "/srv/Büro", "/srv/gamma", own]);
    answer(&mut runtime, &read, "result", &kept(&theirs)?)?;
    assert_eq!(projects(&runtime), ["alpha", "Büro", "gamma", &last]);
    assert!(says(&runtime, "The order was changed elsewhere"));

    hold(app, &mut runtime, &head(&last))?;
    let down = ending(&runtime, &row(PROJECT_DOWN))?;
    assert!(
        down.disabled && says(&runtime, "It is the last"),
        "{down:?}"
    );
    Ok(())
}

/// The server says a run of `thread` is over, having read `content`; true when the app chimes.
fn ends(runtime: &mut Runtime<Win>, thread: &Value, event: &Value) -> Result<bool, Fault> {
    let mut update = event.clone();
    update["sessionUpdate"] = "_yi/event".into();
    let params = json!({"sessionId": thread, "update": update});
    let frame = json!({"jsonrpc": "2.0", "method": "session/update", "params": params});
    let line = json!({"dir": "recv", "frame": frame}).to_string();
    let then = play(&mut runtime.state.hub.try_borrow_mut()?.model, &line)?;
    settle(runtime);
    let thread = thread.as_str().map(ThreadId::new);
    let finished = |effect: &Effect| matches!(effect, Effect::Finished(of) if of.thread == thread);
    Ok(then.iter().any(finished))
}

/// The end of a run that read `content`, as the server words it.
fn end(content: &Value, reason: &str) -> Value {
    let read = json!({"role": "user", "content": content, "timestamp": 0});
    json!({"event": {"type": "agent_end", "messages": [read], "reason": reason}, "seq": 9000})
}

/// The end of a turn typed here chimes once, and no other: not another client's, not a helper's,
/// not one that was stopped, and none with `console.sound` off.
pub fn a_finished_turn_chimes_for_words_sent_here(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    let sound = |on: bool| rows_with(&[("console.sound", on.into())]);
    told(&mut runtime, "_yi/settings", &sound(true)?)?;
    let words = "Gr\u{f6}\u{df}e pr\u{fc}fen";
    let send = |runtime: &mut Runtime<Win>, words: &str| -> Result<Value, Fault> {
        say(runtime, words)?;
        let prompt = asked(&sent, "session/prompt")?;
        answer(runtime, &prompt, "result", &json!({}))?;
        Ok(prompt["params"]["sessionId"].clone())
    };
    let thread = send(&mut runtime, words)?;
    let read = json!(words);
    let mut helpers = end(&read, "stop");
    helpers["childId"] = "c1".into();
    assert!(!ends(&mut runtime, &thread, &helpers)?, "a helper's");
    let longer = [words, ", bitte"].concat();
    let others = end(&longer.into(), "stop");
    let ours = ends(&mut runtime, &thread, &others)?;
    assert!(!ours, "another client's, which starts as ours");
    assert!(ends(&mut runtime, &thread, &end(&read, "stop"))?);
    assert!(!ends(&mut runtime, &thread, &end(&read, "stop"))?, "twice");

    send(&mut runtime, "again")?;
    let again = end(&"again".into(), "aborted");
    assert!(!ends(&mut runtime, &thread, &again)?, "stopped");
    told(&mut runtime, "_yi/settings", &sound(false)?)?;
    send(&mut runtime, "quietly")?;
    let quietly = end(&"quietly".into(), "stop");
    assert!(!ends(&mut runtime, &thread, &quietly)?, "sound off");

    // A phone is not running once it is put away, and its setting says so.
    settings(app, &mut runtime, "console.sound")?;
    let short = says(&runtime, "only while Yi is open on the screen");
    assert_eq!(short, app.touch, "beside Chime");
    Ok(())
}

/// `/update` opens Update, which names the Yi and the machine it is on, and sends nothing until
/// the second press. Its lines and its answer show there, however long it takes.
pub fn yi_is_updated_after_one_question(app: &App, least: f32) -> Check {
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    runtime.state.hub.try_borrow_mut()?.model.wire.far = Some("B\u{fc}ro-Mac".to_owned());
    say(&mut runtime, "/update")?;
    follow(&mut runtime)?;
    assert!(says(&runtime, " on B\u{fc}ro-Mac"));
    let tall = heights(&runtime, ".update.go");
    assert!(
        tall.len() == 1 && tall.iter().all(|(_, high)| *high >= least),
        "{tall:?}"
    );
    tap(&mut runtime, ".update.go")?;
    assert!(says(&runtime, "in place of Yi on B\u{fc}ro-Mac"));
    assert!(asked(&sent, "_yi/slash").is_err(), "not on one press");
    tap(&mut runtime, ".update.go")?;
    let update = asked(&sent, "_yi/slash")?;
    assert_eq!(update["params"], json!({"sessionId": "", "line": "update"}));
    assert!(says(&runtime, "Updating Yi on"));
    assert!(ending(&runtime, ".update.go").is_err(), "it runs once");
    let line = json!({"sessionUpdate": "_yi/notice", "text": "installed yi 0.1.0 \u{2192} 0.2.0"});
    let params = json!({"sessionId": "", "update": line});
    let frame = json!({"jsonrpc": "2.0", "method": "session/update", "params": params});
    {
        let mut hub = runtime.state.hub.try_borrow_mut()?;
        play(
            &mut hub.model,
            &json!({"dir": "recv", "frame": frame}).to_string(),
        )?;
        // A download may take minutes: the wait for other answers is half of one.
        let at = Millis(hub.model.now.0.saturating_add(300_000));
        step(&mut hub.model, Msg::Wire(WireEvent::Poll { at }));
        let threads = &hub.model.wire.threads;
        assert!(!threads.contains_key(&ThreadId::new("")), "no such chat");
    }
    settle(&mut runtime);
    assert!(says(&runtime, "installed yi 0.1.0") && says(&runtime, "Updating Yi on"));
    let done = json!({"text": "the server now serves yi 0.2.0"});
    answer(&mut runtime, &update, "result", &done)?;
    assert!(says(&runtime, "now serves yi 0.2.0") && !says(&runtime, "Updating Yi"));

    tap(&mut runtime, ".update.go")?;
    tap(&mut runtime, ".update.go")?;
    let again = asked(&sent, "_yi/slash")?;
    assert!(!says(&runtime, "0.2.0"), "the last one's lines are gone");
    let why = json!({"code": -32601, "message": "unknown method _yi/slash"});
    answer(&mut runtime, &again, "error", &why)?;
    assert!(says(&runtime, "unknown method"));
    // Yi restarts on the new release with the line's answer still owed.
    tap(&mut runtime, ".update.go")?;
    tap(&mut runtime, ".update.go")?;
    let link = |runtime: &mut Runtime<Win>, event: WireEvent| -> Check {
        step(
            &mut runtime.state.hub.try_borrow_mut()?.model,
            Msg::Wire(event),
        );
        settle(runtime);
        Ok(())
    };
    let at = runtime.state.hub.try_borrow()?.model.now;
    let why = yd_core::wire::event::Down::NoServer;
    link(
        &mut runtime,
        WireEvent::Down {
            at,
            why: why.clone(),
        },
    )?;
    assert!(says(&runtime, "Yi went away before it said more"));
    let (server, latency) = ("0.2.0".to_owned(), None);
    let up = WireEvent::Up {
        at,
        server,
        latency,
    };
    link(&mut runtime, up)?;
    assert!(says(&runtime, "Yi 0.2.0 on B\u{fc}ro-Mac"));
    ending(&runtime, ".update.go")?;
    link(&mut runtime, WireEvent::Down { at, why })?;
    assert!(says(&runtime, "Not joined to Yi on B\u{fc}ro-Mac"));
    assert!(ending(&runtime, ".update.go").is_err());
    Ok(())
}

/// What a real server answered: two watchers made, listed, one checked, listed again, the other
/// stopped, an id it does not know, and the list after.
const WATCH: &str =
    include_str!("../../../../../crates/types/tests/fixtures/acp/host/watch-v1.jsonl");

/// `/watch` lists the chat's watchers with a check made now and a stop that asks once; with words
/// after it, and on a Yi that has no list for an app, the line is Yi's to answer.
pub fn watchers_are_checked_and_stopped(app: &App, least: f32) -> Check {
    let replies = WATCH.lines().skip(1).step_by(2).map(serde_json::from_str);
    let replies: Vec<Value> = replies.collect::<Result<_, _>>()?;
    let [_, _, list, check, checked, cancel, unknown, stopped] = replies.as_slice() else {
        return Err("eight replies".into());
    };
    let verb = |ask: &Value| {
        let of = |at| ask["params"][at].as_str().unwrap_or_default().to_owned();
        (of("verb"), ask["params"]["payload"].clone())
    };
    let host = "_yi/host";
    let (mut runtime, sent) = playing(app, CHAT, usize::MAX)?;
    say(&mut runtime, "/watch")?;
    assert!(says(&runtime, "Reading…"));
    let ask = asked(&sent, host)?;
    assert_eq!(verb(&ask), ("rlm_watch.list".to_owned(), json!({})));
    answer(&mut runtime, &ask, "result", &list["result"])?;
    for words in ["the export", "test -f done", "every 5m", "not checked yet"] {
        assert!(says(&runtime, words), "{words}");
    }
    let rows = heights(&runtime, ".composer.watching.");
    assert_eq!(rows.len(), 6, "{rows:?}");
    assert!(rows.iter().all(|(_, tall)| *tall >= least), "{rows:?}");

    tap(&mut runtime, ".watch-74d244fd.check")?;
    let ask = asked(&sent, host)?;
    let id = json!({"id": "watch-74d244fd"});
    assert_eq!(verb(&ask), ("rlm_watch.check".to_owned(), id));
    let then = answered(&mut runtime, &ask, "result", &check["result"])?;
    assert!(then.contains("rlm_watch.list"), "read again: {then}");
    answer(
        &mut runtime,
        &serde_json::from_str(&then)?,
        "result",
        &checked["result"],
    )?;
    assert!(says(&runtime, "3 of 12 pages"));

    tap(&mut runtime, ".watch-44cda966.stop")?;
    assert!(says(&runtime, "Confirm stop"));
    assert!(asked(&sent, host).is_err(), "not on one press");
    // A question asked of one watcher is not an answer for the other.
    tap(&mut runtime, ".watch-74d244fd.stop")?;
    tap(&mut runtime, ".watch-44cda966.stop")?;
    assert!(asked(&sent, host).is_err(), "asked of another");
    tap(&mut runtime, ".watch-44cda966.stop")?;
    let ask = asked(&sent, host)?;
    let id = json!({"id": "watch-44cda966"});
    assert_eq!(verb(&ask), ("rlm_watch.cancel".to_owned(), id));
    let then = answered(&mut runtime, &ask, "result", &cancel["result"])?;
    answer(
        &mut runtime,
        &serde_json::from_str(&then)?,
        "result",
        &stopped["result"],
    )?;
    assert!(says(&runtime, "stopped"));
    assert!(ending(&runtime, ".watch-44cda966.stop").is_err());

    tap(&mut runtime, ".watch-74d244fd.check")?;
    let ask = asked(&sent, host)?;
    answer(&mut runtime, &ask, "error", &unknown["error"])?;
    assert!(says(&runtime, "no watcher with id") && says(&runtime, "the export"));
    tap(&mut runtime, ".composer.watching.close")?;
    assert!(ending(&runtime, ".composer.watching").is_err());

    say(&mut runtime, "/watch show watch-74d244fd")?;
    let ask = asked(&sent, "_yi/slash")?;
    assert_eq!(ask["params"]["line"], "watch show watch-74d244fd");
    say(&mut runtime, "/watch")?;
    let ask = asked(&sent, host)?;
    let old = json!({"code": -32601, "message": "unknown method: _yi/host"});
    let then = answered(&mut runtime, &ask, "error", &old)?;
    assert!(
        then.contains("_yi/slash") && then.contains(r#""line":"watch""#),
        "{then}"
    );
    assert!(ending(&runtime, ".composer.watching").is_err());
    Ok(())
}
