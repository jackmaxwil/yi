//! All on a phone: every panel the host serves is a tile to open, and the panels read only while
//! they are looked at are read while All is, so their tiles carry the host's own numbers.

use yd_core::address::uri::Address;
use yd_core::command::table::{OPEN_FILE, Target};
use yd_core::pane::PaneKind;
use yd_core::reduce::langs::{LangAct, LangMsg};
use yd_panes::code_view::edit::{id_of, panes};
use yi_types::settle::{BringFile, BringResult};

use super::*;

const FAR_HOST: &str = include_str!("../../../../../fixtures/wire/far-host.jsonl");
const FAR_THREAD: &str = "01a26cd6-a7ca-7820-aefb-63ab467eea4a";

/// The slugs All draws as tiles, and whether a "Nothing to show yet" heading is on screen.
fn tiles(phone: &Phone) -> (Vec<String>, bool) {
    let shown = phone.runtime.elements();
    let live = shown.iter().filter(|e| !e.exiting);
    let mut nothing = false;
    let mut slugs = Vec::new();
    for e in live {
        let Some(key) = e.key.as_deref() else {
            continue;
        };
        nothing |= key.ends_with("narrow.all.nothing");
        let tile =
            e.role == "button" && !e.label.as_deref().unwrap_or_default().contains("nothing");
        if let Some(slug) = key.strip_prefix("narrow.all.").filter(|_| tile) {
            slugs.push(slug.to_owned());
        }
    }
    (slugs, nothing)
}

/// Dies with a served panel greyed under "Nothing to show yet": the owner opens every panel the
/// host serves from All, and an empty one says why inside it.
#[test]
fn every_panel_the_host_serves_is_a_tile_on_all() -> Check {
    let mut phone = opened(FAR_HOST, FAR_THREAD)?;
    phone.press("narrow.bar.all")?;
    let (slugs, nothing) = tiles(&phone);
    assert!(!nothing, "a Nothing to show yet heading: {slugs:?}");
    let shown = phone.runtime.elements();
    let texts: Vec<&str> = shown
        .iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.text.as_deref())
        .collect();
    for heading in yd_panes::has::LACKS {
        assert!(!texts.contains(&heading), "a section heading: {heading}");
    }
    for kind in [
        PaneKind::Changes,
        PaneKind::Code,
        PaneKind::Agents,
        PaneKind::Logs,
        PaneKind::Containers,
        PaneKind::Daemons,
        PaneKind::IPython,
    ] {
        assert!(
            slugs.iter().any(|s| s == kind.slug()),
            "no {} tile: {slugs:?}",
            kind.slug()
        );
    }
    Ok(())
}

/// Dies with a tile saying "Open Yi on your Mac": the host, or the phone itself, fills every
/// panel a phone lists, language servers among them.
#[test]
fn all_asks_for_the_mac_app_nowhere() -> Check {
    let mut phone = opened(FAR_HOST, FAR_THREAD)?;
    phone.press("narrow.bar.all")?;
    let (slugs, _) = tiles(&phone);
    assert!(!slugs.iter().any(|slug| slug == "remote"), "{slugs:?}");
    let shown = phone.runtime.elements();
    let labels = shown
        .iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.label.as_deref());
    let asks = labels.filter_map(|l| l.strip_suffix(yd_panes::compact::MAC_APP));
    let asks: Vec<&str> = asks.collect();
    assert_eq!(asks, Vec::<&str>::new());
    // Incident: Language servers opened on advice about opening files.
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.lsp")?;
    let shown = phone.runtime.elements();
    let shown = shown.iter().filter(|e| !e.exiting);
    let texts: Vec<&str> = shown.filter_map(|e| e.text.as_deref()).collect();
    assert!(!texts.contains(&yd_panes::compact::MAC_APP), "{texts:?}");
    Ok(())
}

/// Dies with a phone's panel sure that a file in front, which no server has checked, has no
/// problems. The file is behind the panel: a phone shows one of the two.
#[test]
fn the_language_panel_speaks_of_the_file_that_is_open() -> Check {
    let mut phone = opened(FAR_HOST, FAR_THREAD)?;
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.code")?;
    let file = Address::new(Kind::File, "/work/a.rs")?;
    let open = Ran::new(OPEN_FILE).on(Target::Thing(file));
    let win = &mut phone.runtime.state;
    dispatch(win, Msg::Command(Route::Model, open));
    phone.frame();
    let pane = panes(&phone.runtime.state).first().copied();
    let id = {
        let hub = phone.runtime.state.hub.try_borrow()?;
        pane.and_then(|pane| id_of(&hub, pane)).ok_or("no file")?
    };
    let look = LangAct::Look("é\n".to_owned());
    dispatch(&mut phone.runtime.state, Msg::Lang(LangMsg::Act(id, look)));
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.lsp")?;
    let shown = phone.runtime.elements();
    let shown = shown.iter().filter(|e| !e.exiting);
    let texts: Vec<&str> = shown.filter_map(|e| e.text.as_deref()).collect();
    assert!(texts.contains(&"Still checking this file."), "{texts:?}");
    assert!(!texts.iter().any(|word| word.contains("No problems")));
    Ok(())
}

/// Dies with the host's log, containers and services unread while All shows: their tiles could
/// say nothing of them until each panel had been opened once.
#[test]
fn all_reads_the_host_feeds_its_tiles_speak_for() -> Check {
    let mut phone = opened(FAR_HOST, FAR_THREAD)?;
    phone.heard.try_iter().for_each(drop);
    phone.press("narrow.bar.all")?;
    let began = Instant::now();
    let mut asked: Vec<String> = Vec::new();
    while began.elapsed() < PATIENCE && !asked.iter().any(|a| a == "log://worker") {
        phone.frame();
        let read = phone.heard.try_iter().filter(|f| f["method"] == "_yi/read");
        asked.extend(read.filter_map(|f| f["params"]["address"].as_str().map(str::to_owned)));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        asked.iter().any(|a| a == "log://worker"),
        "the log was not read: {asked:?}"
    );
    Ok(())
}

/// The key of the one button an empty panel's state offers, by the end of its key.
fn state_button(phone: &Phone, end: &str) -> Result<String, Box<dyn Error>> {
    let shown = phone.runtime.elements();
    let found = shown
        .iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.key.clone());
    let mut found = found.filter(|key| key.contains(".state.") && key.ends_with(end));
    Ok(found.next().ok_or_else(|| format!("no …{end} button"))?)
}

/// Dies with an empty IPython panel that only says so: its Run code sends the chat a turn that
/// starts the kernel, from the phone.
#[test]
fn an_empty_ipython_runs_code_to_start_its_kernel() -> Check {
    let mut phone = opened(ALLOWED, THREAD)?;
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.ipython")?;
    let run = state_button(&phone, "ipython.start")?;
    phone.heard.try_iter().for_each(drop);
    phone.press(&run)?;
    phone.frame();
    let prompts: Vec<Value> = phone
        .heard
        .try_iter()
        .filter(|f| f["method"] == "session/prompt")
        .collect();
    let [prompt] = prompts.as_slice() else {
        return Err(format!("{} prompts sent", prompts.len()).into());
    };
    let words = prompt["params"]["prompt"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(words.contains("Python"), "{words}");
    Ok(())
}

/// Dies with an empty Agents panel that only says so: Start an agent opens the chat with the ask
/// begun in its composer, for the person to finish.
#[test]
fn an_empty_agents_panel_begins_the_ask_in_the_chat() -> Check {
    let mut phone = opened(ALLOWED, THREAD)?;
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.agents")?;
    let start = state_button(&phone, "agents.start")?;
    phone.press(&start)?;
    phone.frame();
    let shown = phone.runtime.elements();
    let field = shown.iter().filter(|e| !e.exiting).find(|e| {
        e.key
            .as_deref()
            .is_some_and(|key| key.ends_with(".composer.input"))
    });
    let words = field.and_then(|e| e.text.clone()).unwrap_or_default();
    assert!(words.starts_with("Start an agent"), "composer: {words:?}");
    Ok(())
}

/// Dies with an empty Code panel that only says so: Pick a file opens Files, the host's tree,
/// where a press opens one in Code.
#[test]
fn an_empty_code_panel_picks_a_file_from_files() -> Check {
    let mut phone = opened(ALLOWED, THREAD)?;
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.code")?;
    let pick = state_button(&phone, "code.pick-file")?;
    phone.press(&pick)?;
    phone.frame();
    let filled = {
        let hub = phone.runtime.state.hub.try_borrow()?;
        let grid = &hub.model.grid;
        grid.fills(MAIN).and_then(|pane| grid.kind(pane))
    };
    assert_eq!(filled, Some(PaneKind::Files));
    Ok(())
}

/// Dies with a clashing file opened behind the list it was pressed in: a phone shows one panel,
/// so the press did nothing a person could see.
#[test]
fn a_clashing_file_comes_to_the_front() -> Check {
    let mut phone = opened(FAR_HOST, FAR_THREAD)?;
    phone.press("narrow.bar.changes")?;
    let stands = BringResult {
        from: "main".to_owned(),
        into: "yi/1".to_owned(),
        active: true,
        files: vec![BringFile {
            path: "src/日本.rs".to_owned(),
            left: 2,
        }],
        ..BringResult::default()
    };
    phone.runtime.update(move |win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            let brings = &mut hub.model.wire.brings;
            brings.entry(ThreadId::new(FAR_THREAD)).or_default().stands = Some(stands);
        }
    });
    phone.frame();
    phone.press(".bring-file.src/日本.rs")?;
    for _ in 0..60 {
        phone.frame();
    }
    let shown = phone.runtime.elements();
    let front = |slug: &str| {
        let mut keys = shown.iter().filter(|e| !e.exiting);
        keys.any(|e| e.key.as_deref().is_some_and(|key| key.starts_with(slug)))
    };
    assert_eq!((front("changes-"), front("code-")), (false, true));
    Ok(())
}

/// Dies with Settings out of reach on a phone whose host has no chat yet: All's tile opened New
/// chat again. New chat, once asked for, still fills the window over it.
#[test]
fn settings_open_on_a_host_with_no_chat_yet() -> Check {
    let mut phone = Phone::start(include_str!(
        "../../../../../fixtures/wire/empty-list.jsonl"
    ))?;
    phone.until("the list came", |model| model.wire.listed)?;
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.settings")?;
    let shown = |phone: &Phone, end: &str| {
        let all = phone.runtime.elements();
        let mut live = all.iter().filter(|e| !e.exiting);
        live.any(|e| e.key.as_deref().is_some_and(|key| key.ends_with(end)))
    };
    assert!(shown(&phone, ".groups"), "no settings");
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.new")?;
    assert!(shown(&phone, "new-chat.composer.input"), "no New chat");
    Ok(())
}
