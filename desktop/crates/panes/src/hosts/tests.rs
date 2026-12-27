//! The square code as the Hosts pane paints it, read back from its pixels with no GPU.

use std::error::Error;

use rune::{Env, Runtime};
use yd_core::ids::WindowId;
use yd_core::tokens::rgb;
use yd_core::wire::{PairLink, PairSquareResult};
use yd_ui::pane::{PaneCx, PaneDef, SCENE_PANE};
use yd_ui::win::{Hub, Win};

use super::pane::DEF;

type Check = Result<(), Box<dyn Error>>;

/// Recorded from `yi serve --relay`'s answer to `_yi/pair_code {"square": true}`.
const ANSWER: &str =
    include_str!("../../../../../crates/types/tests/fixtures/pair-square-result-v1.json");

fn root(win: &Win, cx: &mut rune::Cx<Win>) -> rune::El {
    let Ok(hub) = win.hub.try_borrow() else {
        return rune::col();
    };
    let pane = PaneCx {
        hub: &hub,
        pane: SCENE_PANE,
        focused: true,
        edits: Some(&win.edits),
    };
    (DEF.view)(&pane, cx)
}

// Incident: this crate cannot name serde_json, so the fixture's two fields are cut out by hand.
fn answer() -> Result<PairSquareResult, Box<dyn Error>> {
    let field = |name: &str| ANSWER.split(&format!("\"{name}\":")).nth(1);
    let link = field("link").and_then(|rest| rest.split('"').nth(1));
    let rows = field("rows").and_then(|rest| rest.split(']').next());
    let bits = |part: &&str| !part.is_empty() && part.bytes().all(|b| b == b'0' || b == b'1');
    let rows = rows
        .ok_or("no rows")?
        .split('"')
        .filter(bits)
        .map(str::to_owned);
    Ok(PairSquareResult {
        link: PairLink::parse(link.ok_or("no link")?)?,
        rows: rows.collect(),
        expires_in_secs: 600,
    })
}

fn painted(light_theme: bool) -> Result<Runtime<Win>, Box<dyn Error>> {
    static DEFS: [&PaneDef; 1] = [&DEF];
    let hub = Hub::new(&DEFS, Vec::new());
    {
        let mut hub = hub.try_borrow_mut()?;
        hub.model.wire.square = Some(Ok(answer()?));
        if light_theme {
            (hub.model.tokens.fg, hub.model.tokens.window) = (rgb(28, 28, 30), rgb(250, 250, 247));
        }
    }
    let mut rt = Runtime::new(
        Win::new(hub, WindowId(0)),
        root,
        (900.0, 900.0),
        Env::new(true, 1.0),
    );
    for _ in 0..4 {
        rt.frame(0.016);
    }
    Ok(rt)
}

/// Each module's centre, dark or light, for the square and its two-module margin, read from
/// the pixels the pane painted.
fn read_back(light_theme: bool) -> Result<Vec<String>, Box<dyn Error>> {
    let mut rt = painted(light_theme)?;
    let found = rt
        .elements()
        .into_iter()
        .find_map(|e| e.key.filter(|k| k.ends_with(".square.code")));
    let key = found.ok_or("no square drawn")?;
    let (width, _, rgba) = rt
        .capture_subtree_pixels(&key)?
        .to_rgba()
        .ok_or("no pixels")?;
    let modules = usize::try_from(width)? / 5;
    let luma = |x: usize, y: usize| {
        let at = (y * usize::try_from(width).unwrap_or(0) + x) * 4;
        let channel = |i: usize| u32::from(rgba.get(at + i).copied().unwrap_or(0));
        channel(0) * 299 + channel(1) * 587 + channel(2) * 114
    };
    let read = (0..modules).map(|my| {
        let dark = |mx: usize| {
            if luma(mx * 5 + 2, my * 5 + 2) < 128_000 {
                '1'
            } else {
                '0'
            }
        };
        (0..modules).map(dark).collect()
    });
    Ok(read.collect())
}

/// Dies when the pane's square loses a module or its margin, or paints light on dark: read from
/// its pixels it is the daemon's rows in two light modules, in a dark theme and a light one.
#[test]
fn the_painted_square_is_the_daemons_rows_dark_on_light_in_either_theme() -> Check {
    let answer = answer()?;
    let margin = "0".repeat(answer.rows.len() + 4);
    let mut want = vec![margin.clone(), margin.clone()];
    want.extend(answer.rows.iter().map(|row| format!("00{row}00")));
    want.extend([margin.clone(), margin]);
    assert_eq!(read_back(false)?, want, "Yi's dark theme");
    assert_eq!(read_back(true)?, want, "a light theme");
    Ok(())
}

/// Dies when the square's link, which holds the pairing secret, is in the pane's text or
/// labels, where any app reading the accessibility tree has it.
#[test]
fn the_link_is_in_no_label_or_text_and_the_square_is_named_for_its_host() -> Check {
    let rt = painted(false)?;
    let link = answer()?.link.to_string();
    let secret = link.split(['/', '?']).nth(3).ok_or("no code in the link")?;
    let elements = rt.elements();
    let said = elements
        .iter()
        .flat_map(|e| [e.label.as_deref(), e.text.as_deref()])
        .flatten();
    for words in said {
        assert!(!words.contains(secret), "the secret is readable: {words}");
    }
    let square = elements.iter().find(|e| {
        e.key
            .as_deref()
            .is_some_and(|k| k.ends_with(".square.code"))
    });
    let label = square.and_then(|e| e.label.as_deref());
    assert_eq!(label, Some("pairing code for forge"));
    Ok(())
}

/// Dies with "1 hosts" on All's tile and in the panel's bar.
#[test]
fn one_host_is_said_as_one() -> Check {
    use yd_core::feed::{FeedEvent, HOSTS};
    use yd_core::msg::Msg;
    use yd_core::msg::step;
    use yd_core::row::Row;
    let hub = Hub::new(crate::registry::PANES, Vec::new());
    let mut hub = hub.try_borrow_mut()?;
    for (names, said) in [
        (vec![], "0 hosts"),
        (vec!["zürich"], "1 host"),
        (vec!["zürich", "lab"], "2 hosts"),
    ] {
        let rows = names.into_iter().map(Row::new).collect();
        let _ = step(&mut hub.model, Msg::Feed(HOSTS, FeedEvent::Reset(rows)));
        let line = crate::has::line(&hub, WindowId(0), yd_core::pane::PaneKind::Hosts);
        assert_eq!(line.as_deref(), Some(said));
    }
    Ok(())
}
