//! The sidebar's Pinned group: a pin from the row's menu or its key heads the sidebar once Yi
//! answers it, an unpin takes it out, and a restart reads the pins back from Yi's list.

use yd_core::wire::replay::play;

use super::*;

const TIDY: &str = "tidy-ci-cache-keys";
const SHOWN: &str = "rate-limit-the-upload-endpoint";
const MENU_PIN: &str = "window.context-menu.row.thread.pin";
const GROUP: &str = "shell.pinned.sidebar-label";

fn pinned_row(id: &str) -> String {
    ["shell.pinned.", id, ".sidebar-row"].concat()
}

fn right_click(runtime: &mut Runtime<Win>, key: &str) -> Check {
    let (x, y) = centre(runtime, key)?;
    runtime.pointer_move(x, y);
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    rest(runtime);
    Ok(())
}

/// The value written after `"name":` in a one-line frame, up to the next comma or brace.
fn field<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (_, after) = line.split_once(&["\"", name, "\":"].concat())?;
    let end = after.find([',', '}']).unwrap_or(after.len());
    after.get(..end)
}

/// The last `_yi/pin` the window sent: its id as written, the thread, and whether it pins.
fn last_pin(lines: &RefCell<Vec<String>>) -> Result<(String, String, bool), Box<dyn Error>> {
    let lines = lines.borrow();
    let line = lines
        .iter()
        .rev()
        .find(|line| line.contains("\"_yi/pin\""))
        .ok_or("no _yi/pin was sent")?;
    let id = field(line, "id").ok_or("no id")?.to_owned();
    let thread = field(line, "sessionId")
        .ok_or("no thread")?
        .trim_matches('"');
    let pins = field(line, "pinned").ok_or("no pinned")? == "true";
    Ok((id, thread.to_owned(), pins))
}

/// Yi's answer to that pin, as `yi serve` writes it.
fn answer(runtime: &mut Runtime<Win>, id: &str, pinned_ms: Option<u64>) {
    let at = pinned_ms.map_or_else(|| "null".to_owned(), |ms| ms.to_string());
    let frame = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"pinnedMs":{at}}}}}"#);
    feed(
        runtime,
        &format!(r#"{{"dir":"recv","frame":{frame}}}"#),
        0,
        1,
    );
}

/// The project lists' rows, top to bottom.
fn projects(runtime: &Runtime<Win>) -> Vec<String> {
    let shown = runtime.elements();
    let mut rows: Vec<_> = shown
        .iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| Some((e.rect[1], e.key.as_deref()?)))
        .filter(|(_, key)| key.starts_with("shell.thread.") || key.starts_with("shell.group."))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter().map(|(_, key)| key.to_owned()).collect()
}

#[test]
fn a_thread_pinned_from_its_menu_heads_the_sidebar_and_unpinning_takes_it_out() -> Check {
    let mut runtime = runtime("shell/mockup")?;
    let lines = sent(&runtime)?;
    assert!(!live(&runtime, GROUP), "no pins, no group");
    right_click(
        &mut runtime,
        &["shell.thread.", TIDY, ".sidebar-row"].concat(),
    )?;
    let said = row_text(&runtime.elements(), MENU_PIN)?;
    assert!(
        said.starts_with("Pin to the top"),
        "the menu offers it: {said}"
    );
    tap(&mut runtime, MENU_PIN)?;
    let (id, thread, pins) = last_pin(&lines)?;
    assert_eq!(
        (thread.as_str(), pins),
        (TIDY, true),
        "Yi is asked to pin it"
    );
    let before = projects(&runtime);
    answer(&mut runtime, &id, Some(1_794_679_000_000));
    assert!(live(&runtime, GROUP), "the group heads the sidebar");
    let row = row_text(&runtime.elements(), &pinned_row(TIDY))?;
    assert!(row.starts_with("Tidy CI cache keys"), "{row}");
    assert_eq!(projects(&runtime), before, "the projects stay newest first");
    right_click(&mut runtime, &pinned_row(TIDY))?;
    let said = row_text(&runtime.elements(), MENU_PIN)?;
    assert!(
        said.starts_with("Unpin"),
        "a pinned row offers the unpin: {said}"
    );
    tap(&mut runtime, MENU_PIN)?;
    let (id, thread, pins) = last_pin(&lines)?;
    assert_eq!(
        (thread.as_str(), pins),
        (TIDY, false),
        "Yi is asked to unpin it"
    );
    answer(&mut runtime, &id, None);
    assert!(
        !live(&runtime, &pinned_row(TIDY)),
        "the row leaves the group"
    );
    assert!(!live(&runtime, GROUP), "and the empty group goes");
    Ok(())
}

#[test]
fn the_pin_key_pins_the_thread_the_window_shows_and_unpins_it_again() -> Check {
    let mut runtime = runtime("shell/mockup")?;
    let lines = sent(&runtime)?;
    let held = Mods {
        shift: true,
        ..cmd()
    };
    strike(&mut runtime, Key::Text("p".into()), held);
    let (id, thread, pins) = last_pin(&lines)?;
    assert_eq!((thread.as_str(), pins), (SHOWN, true), "the shown thread");
    answer(&mut runtime, &id, Some(1_794_679_000_000));
    assert!(live(&runtime, &pinned_row(SHOWN)), "it heads the sidebar");
    strike(&mut runtime, Key::Text("p".into()), held);
    let (_, thread, pins) = last_pin(&lines)?;
    assert_eq!(
        (thread.as_str(), pins),
        (SHOWN, false),
        "the same key unpins"
    );
    Ok(())
}

#[test]
fn a_pinned_row_opens_its_thread_on_a_press() -> Check {
    let mut runtime = runtime("shell/pinned")?;
    let shown = |runtime: &Runtime<Win>| -> Result<String, Box<dyn Error>> {
        let hub = runtime.state.hub.try_borrow()?;
        let thread = view::current(&hub, root::MAIN).ok_or("no thread shows")?;
        Ok(thread.id.as_str().to_owned())
    };
    assert_eq!(shown(&runtime)?, SHOWN);
    tap(&mut runtime, &pinned_row(TIDY))?;
    assert_eq!(shown(&runtime)?, TIDY, "the press shows it");
    Ok(())
}

/// Desktop keeps no pin of its own: a fresh start reads them from the list Yi's ledger gives.
#[test]
fn a_restart_reads_the_pins_back_from_yis_list() -> Check {
    let recorded = include_str!("../../../../../../fixtures/wire/lists.jsonl");
    let win = root::init();
    let mut runtime = Runtime::new(win, root::view, (1200.0, 750.0), Env::new(true, 1.0));
    runtime.poll = Some(root::poll);
    // A restarted `yi serve`: the hello, then the list it wrote after the pin (rows 34-35).
    let start = [lines(recorded, 0, 2), lines(recorded, 33, 35)].join("\n");
    runtime.update(move |win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            let _ = play(&mut hub.model, &start);
        }
    });
    rest(&mut runtime);
    let live_id = "01a1de97-d02c-79c2-940c-f7bb1e2b2cd8";
    assert!(live(&runtime, GROUP), "the group comes back");
    let row = row_text(&runtime.elements(), &pinned_row(live_id))?;
    assert!(row.starts_with("something to fork"), "{row}");
    Ok(())
}

/// Dies with a row that can be pinned only from its menu: the pointer resting on a row shows
/// its pin, a press on the pin asks Yi to pin it, and the pinned row keeps the pin as its mark.
#[test]
fn the_pin_under_the_pointer_pins_its_row_and_stays_as_its_mark() -> Check {
    let mut runtime = runtime("shell/mockup")?;
    let lines = sent(&runtime)?;
    let button = ["shell.pin.thread.", TIDY].concat();
    assert!(
        !live(&runtime, &button),
        "no pin until the pointer rests on the row"
    );
    let (x, y) = centre(&runtime, &["shell.thread.", TIDY, ".sidebar-row"].concat())?;
    runtime.pointer_move(x, y);
    rest(&mut runtime);
    tap(&mut runtime, &button)?;
    let (id, thread, pins) = last_pin(&lines)?;
    assert_eq!(
        (thread.as_str(), pins),
        (TIDY, true),
        "Yi is asked to pin it"
    );
    answer(&mut runtime, &id, Some(1_794_679_000_000));
    runtime.pointer_move(1.0, 1.0);
    rest(&mut runtime);
    assert!(
        live(&runtime, &["shell.pin.pinned.", TIDY].concat()),
        "the pinned row wears the pin with no pointer on it"
    );
    Ok(())
}
