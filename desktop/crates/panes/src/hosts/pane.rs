//! Hosts pane: every machine boxes run on, one band each, the boxes under it, and the square
//! code a phone pairs with this app's own daemon by.

use crate::copy::plural;
use rune::{Cursor, Cx, El, col, el, row, text};
use yd_core::command::table::{Route, Run};
use yd_core::feed::{FeedEvent, FeedStatus, HOSTS, Table};
use yd_core::ids::{FeedId, RowId};
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::PAIR_SQUARE;
use yd_core::row::{Dot, Row, Rows, Value, rows_from_json};
use yd_core::tokens::Rgba;
use yd_ui::chrome::tabs::{Tab, Tabs};
use yd_ui::kit::bars::{footer, header, lead};
use yd_ui::kit::chip::{Chip, chip};
use yd_ui::list::state::Lists;
use yd_ui::list::view::worded;
use yd_ui::overlay::pick::Finder;
use yd_ui::pane::{PaneCx, PaneDef, SCENE_PANE, Scene, Stage};
use yd_ui::theme::look::{LABEL, META, colour};
use yd_ui::win::{Hub, Win, dispatch};

use super::desc::DESC;
use super::states::WORDS;

/// The feed this pane lists; its source declares the same name.
pub const FEED: FeedId = HOSTS;

const ROWS: &str = include_str!("../../../../fixtures/mockup/hosts.rows.json");

pub const DEF: PaneDef = PaneDef {
    kind: PaneKind::Hosts,
    view,
    scenes: &[
        Scene {
            name: "hosts/stub",
            stage: Stage::Pane(PaneKind::Hosts),
            setup: |_| {},
        },
        Scene {
            name: "hosts/card",
            stage: Stage::Pane(PaneKind::Hosts),
            setup: card,
        },
    ],
    commands: &[],
    settings: &[],
    tabs: Some(tabs),
    on_tab: None,
    finder: Some(Finder::Rows(&DESC)),
};

/// The card's rows as the source would send them, with scan-01 open.
fn card(hub: &mut Hub) {
    let event = match rows_from_json(ROWS) {
        Ok(rows) => FeedEvent::Reset(rows),
        Err(error) => FeedEvent::Status(FeedStatus::Error(error.to_string())),
    };
    step(&mut hub.model, Msg::Feed(FEED, event));
    if let Some(lists) = hub.panes.get_mut::<Lists>(Some(SCENE_PANE)) {
        lists
            .list_mut("")
            .set_open(Some(RowId::new("box:build1:scan-01")));
    }
}

fn hosts(table: Option<&Table>) -> impl Iterator<Item = &Row> {
    let rows = table
        .into_iter()
        .flat_map(|table| (0..table.len()).filter_map(move |at| table.get(at)));
    rows.filter(|row| row.parent.is_none())
}

fn boxes(table: Option<&Table>) -> impl Iterator<Item = &Row> {
    let rows = table
        .into_iter()
        .flat_map(|table| (0..table.len()).filter_map(move |at| table.get(at)));
    rows.filter(|row| row.parent.is_some())
}

fn tabs(pane: &PaneCx<'_>) -> Tabs {
    let total = boxes(pane.model().tables.get(FEED)).count();
    let tab = Tab {
        count: u32::try_from(total).ok().filter(|total| *total > 0),
        meta: plural(
            hosts(pane.model().tables.get(FEED)).count(),
            "host",
            "hosts",
        ),
        ..Tab::of(PaneKind::Hosts)
    };
    Tabs {
        tabs: vec![tab],
        ..Tabs::default()
    }
}

/// The header bar: how many hosts, how many boxes run, and how many hosts did not answer.
fn headline(pane: &PaneCx<'_>, key: &str, table: Option<&Table>) -> El {
    let tokens = pane.tokens();
    let total = hosts(table).count();
    let running = boxes(table)
        .filter(|row| matches!(row.get("state"), Some(Value::Dot(Dot::Run))))
        .count();
    let down = hosts(table)
        .filter(|row| matches!(row.get("state"), Some(Value::Dot(Dot::Fail))))
        .count();
    let mut left = vec![
        chip(
            tokens,
            Chip::Plain,
            &plural(total, "host", "hosts"),
            None,
            true,
        ),
        lead(tokens, &format!("{running} boxes up")),
    ];
    if down > 0 {
        left.push(
            text(format!("{down} unreachable"))
                .font(LABEL)
                .color(colour(tokens.bad)),
        );
    }
    let pair = chip(tokens, Chip::Plain, "Pair a phone", None, false)
        .key(format!("{key}.pair"))
        .cursor(Cursor::Pointer)
        .on_press(|win: &mut Win| {
            dispatch(win, Msg::Command(Route::Wire, Run::new(PAIR_SQUARE)));
        });
    header(tokens, left, vec![pair]).key(format!("{key}.pane-header"))
}

/// A module's side in points, and the light modules round the square a camera needs.
const MODULE: f32 = 5.0;
const QUIET: f32 = 2.0;

/// The daemon's square code in black on white whatever the theme, its link and its life; or
/// the daemon's refusal, which names why when this app is a paired device and not the host.
fn square(pane: &PaneCx<'_>, key: &str) -> Option<El> {
    let tokens = pane.tokens();
    let said = |words: String| {
        text(words)
            .font(META)
            .color(colour(tokens.dim))
            .wrap()
            .min_w(0.0)
    };
    let answer = match pane.model().wire.square.as_ref()? {
        Ok(answer) => answer,
        Err(why) => {
            return Some(
                col()
                    .key(format!("{key}.square"))
                    .padding(12.0)
                    .child(said(why.clone())),
            );
        }
    };
    // Invariant: dark modules on light in every theme, the theme's text and window colours
    // ordered by brightness and made opaque, since a camera reads the dark modules as ink.
    let bright = |c: Rgba| u32::from(c.r) * 299 + u32::from(c.g) * 587 + u32::from(c.b) * 114;
    let (a, b) = (tokens.fg.alpha(1.0), tokens.window.alpha(1.0));
    let (ink, paper) = if bright(a) < bright(b) {
        (a, b)
    } else {
        (b, a)
    };
    let runs = |line: &String| {
        let cells = line.as_bytes().chunk_by(|a, b| a == b).map(|run| {
            let dark = run.first() == Some(&b'1');
            let wide = MODULE * f32::from(u16::try_from(run.len()).unwrap_or(0));
            el().w(wide)
                .h(MODULE)
                .fill(colour(if dark { ink } else { paper }))
        });
        row().children(cells)
    };
    let modules = u16::try_from(answer.rows.len()).unwrap_or(0);
    let side = MODULE * (f32::from(modules) + 2.0 * QUIET);
    let drawn = col()
        .key(format!("{key}.square.code"))
        .w(side)
        .h(side)
        .label(format!("pairing code for {}", answer.link.host))
        .padding(MODULE * QUIET)
        .fill(colour(paper))
        .children(answer.rows.iter().map(runs));
    let minutes = answer.expires_in_secs / 60;
    let life =
        format!("Point a phone's camera at the square. It pairs once, within {minutes} minutes.");
    Some(
        col()
            .key(format!("{key}.square"))
            .padding(12.0)
            .gap(8.0)
            .child(drawn)
            .child(said(life)),
    )
}

fn base(pane: &PaneCx<'_>, key: &str) -> El {
    let tokens = pane.tokens();
    let legend = vec![
        text("A box that asks for more than the default waits for your yes in its session")
            .font(META)
            .color(colour(tokens.faint)),
    ];
    footer(tokens, legend, Vec::new()).key(format!("{key}.footer"))
}

fn view(pane: &PaneCx<'_>, _cx: &mut Cx<Win>) -> El {
    let key = pane.key(PaneKind::Hosts);
    let table = pane.model().tables.get(FEED);
    let tokens = pane.tokens();
    col()
        .key(key.clone())
        .w_full()
        .h_full()
        .fill(colour(tokens.pane_tint.alpha(tokens.glass_pane)))
        .child(headline(pane, &key, table))
        .children(square(pane, &key))
        .child(worded(
            pane,
            PaneKind::Hosts,
            "",
            &DESC,
            table,
            &WORDS,
            false,
        ))
        .child(base(pane, &key))
}
