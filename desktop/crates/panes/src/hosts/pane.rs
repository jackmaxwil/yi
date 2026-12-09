//! Hosts pane: every machine boxes run on, one band each, the boxes under it.

use rune::{Cx, El, col, text};
use yd_core::feed::{FeedEvent, FeedStatus, HOSTS, Table};
use yd_core::ids::{FeedId, RowId};
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::row::{Dot, Row, Rows, Value, rows_from_json};
use yd_ui::chrome::tabs::{Tab, Tabs};
use yd_ui::kit::bars::{footer, header, lead};
use yd_ui::kit::chip::{Chip, chip};
use yd_ui::list::state::Lists;
use yd_ui::list::view::worded;
use yd_ui::overlay::pick::Finder;
use yd_ui::pane::{PaneCx, PaneDef, SCENE_PANE, Scene, Stage};
use yd_ui::theme::look::{LABEL, META, colour};
use yd_ui::win::{Hub, Win};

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
        meta: format!("{} hosts", hosts(pane.model().tables.get(FEED)).count()),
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
        chip(tokens, Chip::Plain, &format!("{total} hosts"), None, true),
        lead(tokens, &format!("{running} boxes up")),
    ];
    if down > 0 {
        left.push(
            text(format!("{down} unreachable"))
                .font(LABEL)
                .color(colour(tokens.bad)),
        );
    }
    header(tokens, left, Vec::new()).key(format!("{key}.pane-header"))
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
