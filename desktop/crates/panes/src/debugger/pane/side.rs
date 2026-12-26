//! The side panel: threads, variables, watches, call stack and breakpoints, and the rule in its
//! foot.

use rune::{Cursor, El, TextCase, TextStyle, Tx, col, el, row, text};
use yd_core::feed::Table;
use yd_core::ids::RowId;
use yd_core::list::ListDesc;
use yd_core::pane::PaneKind;
use yd_core::reduce::debug::{DebugAsk, DebugField, DebugState, DebugView, more};
use yd_core::row::Rows;
use yd_ui::list::state::Lists;
use yd_ui::list::view::{on_page, part};
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{LABEL, META, colour, white};
use yd_ui::theme::scale::HIT;
use yd_ui::win::Win;

use crate::debugger::desc::{
    BREAKPOINTS, BREAKPOINTS_PART, STACK, STACK_PART, THREADS, THREADS_PART, VARIABLES,
    VARIABLES_PART, WATCH_PART, WATCHES,
};
use crate::debugger::fields::{self, MARK, Typing, WATCH, input};
use crate::debugger::rows;

pub const WIDTH: f32 = 252.0;
const HEADING_H: f32 = 24.0;
/// Three facts and the space round them, which stand under an open row until it is measured.
const FACTS_H: f32 = 64.0;
/// The rule the pane states (record 6.2): said in the foot of the side panel.
pub const RULE: &str = "The agent can read this state. It cannot step.";
/// What brings the next rows of a list that is cut.
const NEXT: &str = "press for the next";
const HEADING: TextStyle = TextStyle {
    weight: 500.0,
    tracking: 0.57,
    ..META
};

struct Section {
    name: &'static str,
    title: &'static str,
    desc: &'static ListDesc,
    rows: fn(&DebugView) -> Table,
}

const SECTIONS: [Section; 5] = [
    Section {
        name: THREADS_PART,
        title: "Threads",
        desc: &THREADS,
        rows: rows::threads,
    },
    Section {
        name: VARIABLES_PART,
        title: "Variables",
        desc: &VARIABLES,
        rows: rows::variables,
    },
    Section {
        name: WATCH_PART,
        title: "Watch",
        desc: &WATCHES,
        rows: rows::watches,
    },
    Section {
        name: STACK_PART,
        title: "Call stack",
        desc: &STACK,
        rows: rows::frames,
    },
    Section {
        name: BREAKPOINTS_PART,
        title: "Breakpoints",
        desc: &BREAKPOINTS,
        rows: rows::breakpoints,
    },
];

fn heading(pane: &PaneCx<'_>, key: &str, words: &str) -> El {
    let tokens = pane.tokens();
    row()
        .key(format!("{key}.heading"))
        .w_full()
        .px(tokens.gutter)
        .pt(8.0)
        .pb(2.0)
        .child(
            text(words)
                .font(HEADING)
                .text_case(TextCase::Uppercase)
                .color(colour(tokens.faint)),
        )
}

/// A line of a section that is typed in, under words that say what for.
fn typed(pane: &PaneCx<'_>, name: &'static str, label: &str, hint: &str) -> El {
    let tokens = pane.tokens();
    row()
        .key(format!("{}.line", fields::key(pane.pane, name)))
        .w_full()
        .min_h(tokens.row)
        .px(tokens.gutter)
        .gap(6.0)
        .center_y()
        .child(input(pane, name, label, hint))
}

/// What is typed in the foot of the list `name`.
fn field(pane: &PaneCx<'_>, name: &str) -> Option<El> {
    let typing = pane.state::<Typing>();
    match name {
        WATCH_PART if typing.is_some_and(|typing| typing.watch.is_some()) => {
            Some(typed(pane, WATCH, "Change the watch", "Nothing removes it"))
        }
        WATCH_PART => Some(typed(pane, WATCH, "Add a watch", "Watch an expression")),
        BREAKPOINTS_PART => {
            let (on, label, hint) = match typing?.mark.as_ref()? {
                DebugField::Print(on) => (
                    on,
                    "What to print",
                    "Prints this and runs on; {name} is its value",
                ),
                DebugField::Condition(on) => (on, "When to stop", "Stops only when this is true"),
                _ => return None,
            };
            let line = format!("{label}, line {}", on.line);
            Some(typed(pane, MARK, &line, hint))
        }
        _ => None,
    }
}

/// The `[…]` rows of the list `name`, each with what a press on it asks, when more can come.
fn cuts(view: &DebugView, name: &str) -> Vec<(String, DebugAsk)> {
    let state = &view.state;
    match name {
        STACK_PART => more(state.frames.len(), state.frames_total, "frames", NEXT)
            .map(|said| (said, DebugAsk::Frames))
            .into_iter()
            .collect(),
        VARIABLES_PART => rows::cuts(state)
            .into_iter()
            .filter_map(|(of, id, shown, total)| {
                let noun = match of.as_str() {
                    "" => "values".to_owned(),
                    of => format!("values of {of}"),
                };
                let said = more(shown, total, &noun, NEXT)?;
                Some((said, DebugAsk::Expand { id }))
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A row under a list that says what the list leaves out, and is pressed for it.
fn under(pane: &PaneCx<'_>, key: String, said: String, ink: yd_core::tokens::Rgba) -> El {
    let tokens = pane.tokens();
    let said = text(said).font(LABEL).color(colour(ink)).wrap();
    row()
        .key(key)
        .w_full()
        .min_h(HIT.of(tokens).max(tokens.row))
        .px(tokens.gutter)
        .center_y()
        .child(said.grow(1.0).min_w(0.0))
        .cursor(Cursor::Pointer)
}

fn cut(pane: &PaneCx<'_>, key: &str, n: usize, (said, ask): (String, DebugAsk)) -> El {
    let id = pane.pane;
    under(pane, format!("{key}.cut.{n}"), said, pane.tokens().need)
        .on_press(move |win: &mut Win, _: &mut Tx| fields::ask(win, id, ask.clone()))
}

/// Opens the frames a page that scrolls as one leaves out, or puts them away again.
fn fold(pane: &PaneCx<'_>, key: &str, state: &DebugState, left_out: usize, opened: bool) -> El {
    let id = pane.pane;
    let held = state.frames.len();
    let all = state.frames_total.and_then(|all| usize::try_from(all).ok());
    let more = left_out.saturating_add(all.unwrap_or(held).saturating_sub(held));
    let said = match (opened, more) {
        (true, _) => "Show fewer frames".to_owned(),
        (false, 1) => "… 1 more frame".to_owned(),
        (false, more) => format!("… {more} more frames"),
    };
    under(pane, format!("{key}.fold"), said, pane.tokens().dim).on_press(
        move |win: &mut Win, _: &mut Tx| {
            fields::with(win, id, |typing| typing.frames = !opened);
        },
    )
}

fn section(
    pane: &PaneCx<'_>,
    key: &str,
    view: &DebugView,
    at: &Section,
    whole: bool,
) -> Option<El> {
    let tokens = pane.tokens();
    let left_out = match whole && at.name == STACK_PART {
        true => view
            .state
            .frames
            .len()
            .saturating_sub(view.state.few_frames()),
        false => 0,
    };
    let opened = pane.state::<Typing>().is_some_and(|typing| typing.frames);
    let folded = left_out > 0 && !opened;
    let drawn = match folded {
        true => rows::first_frames(view, view.state.few_frames()),
        false => (at.rows)(view),
    };
    let key = format!("{key}.{}", at.name);
    let rows = u16::try_from(drawn.len()).unwrap_or(u16::MAX);
    let always = matches!(at.name, WATCH_PART | BREAKPOINTS_PART);
    if (rows == 0 && !always) || (at.name == THREADS_PART && rows < 2) {
        return None;
    }
    let tall = HIT.of(tokens).max(tokens.row);
    let state = pane.state::<Lists>();
    let state = state.and_then(|lists| lists.list(at.name));
    let open = |row: &RowId| drawn.find(row).is_some();
    let detail = match state.filter(|state| state.open().is_some_and(open)) {
        Some(state) => state.detail().unwrap_or(FACTS_H + tall),
        None => 0.0,
    };
    // The room the rows want, so spare height stays at the foot of the panel as the mockup has it.
    let wants = f32::from(rows) * tall + detail;
    let none = (rows == 0 && at.name == BREAKPOINTS_PART).then(|| {
        let said = text("Press beside a line number to set one.").font(LABEL);
        let said = said.color(colour(tokens.faint)).wrap();
        row().w_full().px(tokens.gutter).py(4.0).child(said)
    });
    let list = (rows > 0).then(|| {
        let draw = if whole { on_page } else { part };
        let list = draw(pane, PaneKind::Debugger, at.name, at.desc, Some(&drawn));
        let room = col().w_full().child(list);
        match whole {
            true => room,
            false => room.grow(1.0).min_h(0.0).max_h(wants),
        }
    });
    let more = (left_out > 0).then(|| fold(pane, &key, &view.state, left_out, opened));
    // The row that opens the rest already counts the frames the host holds back.
    let cuts = match folded {
        true => Vec::new(),
        false => cuts(view, at.name),
    };
    let field = field(pane, at.name);
    // The words of a cut take two lines at this width.
    let under = usize::from(none.is_some() || field.is_some());
    let lines = cuts.len().saturating_mul(2).saturating_add(under);
    let lines = f32::from(u16::try_from(lines).unwrap_or(u16::MAX));
    let extra = HEADING_H + lines * tall;
    let section = col()
        .key(format!("{key}.section"))
        .w_full()
        .child(heading(pane, &key, at.title))
        .children(none)
        .children(list)
        .children(
            cuts.into_iter()
                .enumerate()
                .map(|(n, said)| cut(pane, &key, n, said)),
        )
        .children(more)
        .children(field);
    Some(match whole {
        true => section,
        false => section
            .grow(f32::from(rows))
            .min_h(extra)
            .max_h(wants + extra),
    })
}

/// The lists where the pane scrolls as one: a value comes before what leads to it.
const WHOLE: [&str; 5] = [
    VARIABLES_PART,
    STACK_PART,
    WATCH_PART,
    BREAKPOINTS_PART,
    THREADS_PART,
];

/// The panel beside the source, or `whole` under it, where the pane scrolls as one.
pub fn view(pane: &PaneCx<'_>, key: &str, view: &DebugView, whole: bool) -> El {
    let tokens = pane.tokens();
    let mut sections: Vec<&Section> = SECTIONS.iter().collect();
    if whole {
        sections.sort_by_key(|at| WHOLE.iter().position(|name| *name == at.name));
    }
    let sections = sections.into_iter();
    let sections = sections.filter_map(|at| section(pane, key, view, at, whole));
    let dot = el().size(7.0, 7.0).radius(3.5).fill(colour(tokens.accent));
    let rule = text(RULE).font(META).color(colour(tokens.faint)).truncate();
    let rule = row()
        .key(format!("{key}.footer"))
        .w_full()
        .h(tokens.row)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], colour(white(tokens.inner_lines)))
        .child(dot)
        .child(rule);
    let panel = col().key(format!("{key}.side"));
    if whole {
        return panel.w_full().children(sections).child(rule);
    }
    panel
        .w(WIDTH)
        .h_full()
        .border_sides([0.0, 0.0, 0.0, 1.0], colour(white(tokens.inner_lines)))
        .clip_rounded(0.0)
        .child(col().w_full().grow(1.0).min_h(0.0).children(sections))
        .child(rule)
}
