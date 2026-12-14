//! All on a phone: every panel the host serves is a tile to open, and the panels read only while
//! they are looked at are read while All is, so their tiles carry the host's own numbers.

use yd_core::pane::PaneKind;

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
