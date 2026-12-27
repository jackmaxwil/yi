//! The home view, New chat over threads that exist: its top bar and the chips that pick
//! what the next thread starts with, pressed as a person presses them.

use yd_panes::new_chat::view::{BRANCH, PROJECT};
use yd_ui::grid_view::picker::BUTTON;

use super::*;

const PLUS: &str = "new-chat.composer.plus";
const MODEL: &str = "new-chat.composer.model";
/// The shown thread's options again, its effort offered high or low.
const EFFORTS: &str = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"rate-limit-the-upload-endpoint","update":{"sessionUpdate":"_yi/config","contextWindow":200000,"configOptions":[{"configId":"mode","name":"Mode","type":"select","currentValue":"supervised","options":[{"value":"supervised","name":"Supervised"}]},{"configId":"model","name":"Model","type":"select","currentValue":"anthropic/claude-opus-5-5","options":[{"value":"anthropic/claude-opus-5-5","name":"Opus 5.5"}]},{"configId":"thought_level","name":"Effort","type":"select","currentValue":"high","options":[{"value":"high","name":"High"},{"value":"low","name":"Low"}]}]}}}"#;

#[test]
fn new_chat_keeps_the_top_bar_and_its_panes_button_at_the_right() -> Check {
    let mut runtime = runtime("shell/new-chat")?;
    rest(&mut runtime);
    let shown = runtime.elements();
    assert!(live(&runtime, "new-chat.chat-column"), "New chat shows");
    let bar = by_key(&shown, "shell.top-bar").ok_or("New chat has no top bar")?;
    let panes = by_key(&shown, BUTTON).ok_or("no Panes button")?;
    let right = |rect: [f32; 4]| rect[0] + rect[2];
    assert!(
        right(bar.rect) - right(panes.rect) < 24.0,
        "Panes sits at the bar's right end: {:?} in {:?}",
        panes.rect,
        bar.rect
    );
    let title = row_text(&shown, "shell.title")?;
    assert!(title.starts_with("atlas-api / New chat"), "{title:?}");
    drop(shown);
    tap(&mut runtime, BUTTON)?;
    assert!(
        live(&runtime, "grid.panel"),
        "a press opens the panes panel"
    );
    Ok(())
}

#[test]
fn new_chats_plus_model_and_project_chips_each_open_their_menu() -> Check {
    for (key, item) in [
        (PLUS, "mode=supervised"),
        (MODEL, "model=anthropic/claude-opus-5-5"),
        (MODEL, "thought_level=high"),
    ] {
        let mut runtime = runtime("shell/new-chat")?;
        rest(&mut runtime);
        tap(&mut runtime, key)?;
        let menu = runtime
            .popup_menu()
            .ok_or(format!("{key} opened no menu"))?;
        assert!(menu.find(item).is_some(), "{key} offers {item}");
    }
    let mut runtime = runtime("shell/new-chat")?;
    rest(&mut runtime);
    let mode = by_key(&runtime.elements(), "new-chat.composer.mode").is_some();
    assert!(
        !mode,
        "the mode is in the plus menu, as in a pane, not a chip"
    );
    tap(&mut runtime, PROJECT)?;
    assert!(runtime.popup_menu().is_some(), "the project chip's menu");
    Ok(())
}

#[test]
fn a_pick_in_new_chat_sets_the_new_thread_and_leaves_the_shown_one_alone() -> Check {
    let mut runtime = runtime("shell/new-chat")?;
    runtime.update(|win, _| {
        let line = yd_core::wire::event::WireEvent::Line(EFFORTS.to_owned());
        yd_ui::win::dispatch(win, yd_core::msg::Msg::Wire(line));
    });
    rest(&mut runtime);
    let lines = sent(&runtime)?;
    tap(&mut runtime, MODEL)?;
    runtime.resolve_popup(Some("thought_level=low"))?;
    rest(&mut runtime);
    let chip = row_text(&runtime.elements(), MODEL)?;
    assert_eq!(
        chip, "Default model Low",
        "the chip says what was picked, and no model the shown thread has"
    );
    assert!(
        !lines
            .borrow()
            .iter()
            .any(|l| l.contains("set_config_option")),
        "the thread shown before is not changed: {:?}",
        lines.borrow()
    );
    tap(&mut runtime, "new-chat.composer.input")?;
    strike(&mut runtime, Key::Text("go".into()), Mods::default());
    strike(&mut runtime, Key::Enter, Mods::default());
    let asked = lines
        .borrow()
        .iter()
        .find(|l| l.contains("session/new"))
        .cloned();
    let asked = asked.ok_or("no session/new")?;
    let id = asked.split("\"id\":").nth(1);
    let id = id
        .and_then(|rest| rest.split([',', '}']).next())
        .ok_or("no id")?;
    let made = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"sessionId":"fresh"}}}}"#);
    runtime.update(move |win, _| {
        let line = yd_core::wire::event::WireEvent::Line(made);
        yd_ui::win::dispatch(win, yd_core::msg::Msg::Wire(line));
    });
    rest(&mut runtime);
    let after: Vec<String> = lines.borrow().iter().skip(1).cloned().collect();
    let set = after.iter().position(|l| l.contains("set_config_option"));
    let prompt = after.iter().position(|l| l.contains("session/prompt"));
    let set = set.ok_or(format!("the new thread was not set: {after:?}"))?;
    assert!(
        after[set].contains(r#""sessionId":"fresh""#),
        "{}",
        after[set]
    );
    assert!(after[set].contains(r#""value":"low""#), "{}", after[set]);
    assert!(
        prompt.is_some_and(|p| p > set),
        "set before its first prompt: {after:?}"
    );
    Ok(())
}

/// The options the server answered a `session/new` with: its own mode and model.
const DEFAULTS: &str = r#"[{"configId":"mode","name":"Mode","type":"select","currentValue":"yolo","options":[{"value":"supervised","name":"Supervised"},{"value":"yolo","name":"Yolo"}]},{"configId":"model","name":"Model","type":"select","currentValue":"deepseek/v4","options":[{"value":"anthropic/claude-opus-5-5","name":"Opus 5.5"},{"value":"deepseek/v4","name":"DeepSeek V4"}]}]"#;

fn heard(runtime: &mut Runtime<Win>, line: String) {
    runtime.update(move |win, _| {
        let line = yd_core::wire::event::WireEvent::Line(line.clone());
        yd_ui::win::dispatch(win, yd_core::msg::Msg::Wire(line));
    });
    rest(runtime);
}

/// Dies with New chat's chips naming the thread looked at last, Supervised and Opus 5.5, while
/// the thread New chat makes starts on the server's own mode and model.
#[test]
fn new_chats_chips_say_what_the_new_thread_starts_on_not_the_shown_threads() -> Check {
    let mut runtime = runtime("shell/new-chat")?;
    rest(&mut runtime);
    // The mode is the plus menu's checked row; the model is its chip.
    let chips = |runtime: &mut Runtime<Win>| -> Result<[String; 2], Box<dyn Error>> {
        let model = row_text(&runtime.elements(), MODEL)?;
        tap(runtime, PLUS)?;
        let menu = runtime.popup_menu().ok_or("the plus opened no menu")?;
        let mut modes = menu.entries().iter().filter_map(|entry| match entry {
            rune::PopupEntry::Item(item) if item.id().starts_with("mode=") => Some(item),
            _ => None,
        });
        let mode = modes.find(|item| item.is_checked());
        let mode = mode.map_or("Default mode", |item| item.title()).to_owned();
        runtime.resolve_popup(None)?;
        rest(runtime);
        Ok([mode, model])
    };
    assert_eq!(
        chips(&mut runtime)?,
        ["Default mode", "Default model"],
        "before the server has made a thread, its defaults are not known"
    );
    let lines = sent(&runtime)?;
    tap(&mut runtime, "new-chat.composer.input")?;
    strike(&mut runtime, Key::Text("go".into()), Mods::default());
    strike(&mut runtime, Key::Enter, Mods::default());
    let asked = lines
        .borrow()
        .iter()
        .find(|l| l.contains("session/new"))
        .cloned();
    let asked = asked.ok_or("no session/new")?;
    let id = asked.split("\"id\":").nth(1);
    let id = id
        .and_then(|rest| rest.split([',', '}']).next())
        .ok_or("no id")?;
    let made = format!(
        r#"{{"jsonrpc":"2.0","id":{id},"result":{{"sessionId":"fresh","configOptions":{DEFAULTS}}}}}"#
    );
    heard(&mut runtime, made);
    let changed = DEFAULTS
        .replace(r#""currentValue":"yolo""#, r#""currentValue":"supervised""#)
        .replace(
            r#""currentValue":"deepseek/v4""#,
            r#""currentValue":"anthropic/claude-opus-5-5""#,
        );
    let update = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fresh","update":{"sessionUpdate":"_yi/config","configOptions":CHANGED}}}"#;
    heard(&mut runtime, update.replace("CHANGED", &changed));
    runtime.update(|win, _| yd_ui::shown::start(win));
    rest(&mut runtime);
    assert_eq!(
        chips(&mut runtime)?,
        ["Yolo", "DeepSeek V4"],
        "the server's defaults, not the thread last shown"
    );
    tap(&mut runtime, PLUS)?;
    runtime.resolve_popup(Some("mode=supervised"))?;
    rest(&mut runtime);
    assert_eq!(
        chips(&mut runtime)?[0],
        "Supervised",
        "a pick is shown over them"
    );
    let model = Target::Thing(Address::new(Kind::Setting, "model")?);
    let saved = Run {
        text: Some("anthropic/claude-opus-5-5".to_owned()),
        ..Run::new(yd_core::reduce::step::commands::SETTINGS_WRITE).on(model)
    };
    runtime.update(move |win, _| {
        let route = yd_core::command::table::Route::Wire;
        yd_ui::win::dispatch(win, yd_core::msg::Msg::Command(route, saved.clone()));
    });
    rest(&mut runtime);
    assert_eq!(
        chips(&mut runtime)?[1],
        "Default model",
        "a default saved since is not known until a thread is made on it"
    );
    Ok(())
}

/// The last frame the window sent that names `method`.
fn last(lines: &RefCell<Vec<String>>, method: &str) -> Option<String> {
    let lines = lines.borrow();
    lines.iter().rev().find(|l| l.contains(method)).cloned()
}

/// Showed "on branch 629762f0": a base named only by its commit, as a phone's host sends it,
/// names no branch, and a detached head says so.
#[test]
fn new_chats_branch_chip_never_shows_a_bare_commit() -> Check {
    let mut runtime = runtime("shell/new-chat")?;
    let repo = |cells: &[(&str, &str)]| {
        let row = cells
            .iter()
            .fold(yd_core::row::Row::new("repo"), |row, (k, v)| {
                row.text(k, *v)
            });
        let up = yd_core::feed::FeedEvent::Upsert(row);
        move |win: &mut Win, _: &mut rune::Tx| {
            yd_ui::win::dispatch(
                win,
                yd_core::msg::Msg::Feed(yd_core::feed::CHANGES, up.clone()),
            );
        }
    };
    runtime.update(repo(&[("base", "629762f0")]));
    rest(&mut runtime);
    assert!(!live(&runtime, BRANCH), "a commit is not a branch");
    runtime.update(repo(&[("branch", "(detached)")]));
    rest(&mut runtime);
    assert_eq!(row_text(&runtime.elements(), BRANCH)?, "detached head");
    Ok(())
}

/// Dies with the branch chip a plain label, or a pick that leaves the thread in a checkout of
/// its own: the thread works in the picked checkout, on its branch, and claims no other.
#[test]
fn new_chats_branch_chip_starts_the_thread_in_the_checkout_picked() -> Check {
    let mut runtime = runtime("shell/new-chat")?;
    let theirs = "/Users/ana/src/atlas-api-fix";
    let row = yd_core::row::Row::new("checkout:fix-upload").text("path", theirs);
    runtime.update(move |win, _| {
        let up = yd_core::feed::FeedEvent::Upsert(row.clone());
        yd_ui::win::dispatch(win, yd_core::msg::Msg::Feed(yd_core::feed::CHANGES, up));
    });
    rest(&mut runtime);
    assert_eq!(row_text(&runtime.elements(), BRANCH)?, "on branch main");
    let lines = sent(&runtime)?;
    tap(&mut runtime, BRANCH)?;
    runtime.resolve_popup(Some(theirs))?;
    rest(&mut runtime);
    assert_eq!(
        row_text(&runtime.elements(), BRANCH)?,
        "on branch fix-upload"
    );
    tap(&mut runtime, "new-chat.composer.input")?;
    strike(&mut runtime, Key::Text("go".into()), Mods::default());
    strike(&mut runtime, Key::Enter, Mods::default());
    let asked = last(&lines, "session/new").ok_or("no session/new")?;
    let cwd = format!(r#""cwd":"{theirs}""#);
    assert!(asked.contains(&cwd), "{asked}");
    assert!(asked.contains(r#""launch":{"here":true}"#), "{asked}");
    Ok(())
}
