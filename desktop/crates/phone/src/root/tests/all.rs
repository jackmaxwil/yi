//! All on a phone: every panel the host serves is a tile to open, and the panels read only while
//! they are looked at are read while All is, so their tiles carry the host's own numbers.

use yd_core::address::uri::Address;
use yd_core::kind::Kind;
use yd_core::pane::PaneKind;
use yd_ui::grid_view::view::open_here;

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

/// The kind of the panel the phone shows.
fn filled(phone: &Phone) -> Result<Option<PaneKind>, Box<dyn Error>> {
    let hub = phone.runtime.state.hub.try_borrow()?;
    let grid = &hub.model.grid;
    Ok(grid.fills(MAIN).and_then(|pane| grid.kind(pane)))
}

/// Dies with an empty Code panel that only says so, or with the Files it opens to pick one in
/// having no way back.
#[test]
fn an_empty_code_panel_picks_a_file_from_files() -> Check {
    let mut phone = opened(ALLOWED, THREAD)?;
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.code")?;
    let pick = state_button(&phone, "code.pick-file")?;
    phone.press(&pick)?;
    phone.frame();
    assert_eq!(filled(&phone)?, Some(PaneKind::Files));
    phone.press("narrow.back")?;
    phone.frame();
    let pick = state_button(&phone, "code.pick-file")?;

    // Once a file is open the empty panel is no place to go back to.
    phone.press(&pick)?;
    phone.frame();
    let file = Address::new(Kind::File, "src/é.rs")?;
    phone
        .runtime
        .update(move |win, tx| open_here(win, tx, file));
    phone.frame();
    for kind in [PaneKind::Code, PaneKind::Files] {
        assert_eq!(filled(&phone)?, Some(kind));
        phone.press("narrow.back")?;
        phone.frame();
    }
    phone.rect("narrow.all.code")?;
    Ok(())
}

/// Dies with a language command that no finger's press carries out.
#[test]
fn the_phone_carries_every_language_command() -> Check {
    let mut phone = opened(ALLOWED, THREAD)?;
    let missed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let into = missed.clone();
    phone.runtime.update(move |win, tx| {
        for command in yd_panes::code_view::help::COMMANDS {
            if !super::super::carry(win, tx, command.id, &Target::App) {
                into.borrow_mut().push(command.title);
            }
        }
    });
    assert!(missed.borrow().is_empty(), "{:?}", missed.borrow());
    Ok(())
}
