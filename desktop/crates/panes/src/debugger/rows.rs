//! The host's debugger as the rows this pane's lists draw. A row's id is what its thing is asked
//! for by, after a prefix that names the list.

use yd_core::feed::{FeedEvent, FeedStatus, Table};
use yd_core::ids::RowId;
use yd_core::path::base_name;
use yd_core::reduce::debug::{
    Breakpoint, DebugFrame, DebugState, DebugThread, DebugVariable, DebugView, DebugWatch,
};
use yd_core::row::{Row, Tone, Value};
use yd_ui::code::marks::GutterMark;

pub const VARIABLE: &str = "var:";
pub const WATCH: &str = "watch:";
pub const THREAD: &str = "thread:";
pub const FRAME: &str = "frame:";
pub const BREAKPOINT: &str = "bp:";

fn table(rows: Vec<Row>) -> Table {
    let mut table = Table::default();
    table.apply(FeedEvent::Reset(rows));
    table.apply(FeedEvent::Status(FeedStatus::Live));
    table
}

/// `file.rs:18`, short: a side panel has no room for the folders.
fn place(path: &str, line: u64) -> String {
    format!("{}:{line}", base_name(path))
}

pub fn threads(view: &DebugView) -> Table {
    let state = &view.state;
    let row = |thread: &DebugThread| {
        let here = state.thread.as_ref() == Some(&thread.id);
        Row {
            tone: here.then_some(Tone::Fg),
            ..Row::new(format!("{THREAD}{}", thread.id))
                .text("name", &thread.name)
                .text("stands", if thread.paused { "paused" } else { "running" })
                .cell("current", Value::Flag(here))
        }
    };
    table(state.threads.iter().map(row).collect())
}

pub fn frames(view: &DebugView) -> Table {
    first_frames(view, view.state.frames.len())
}

/// The first `few` frames. The shown one's words are bright, the others dim.
pub fn first_frames(view: &DebugView, few: usize) -> Table {
    let state = &view.state;
    let row = |(n, frame): (usize, &DebugFrame)| {
        let here = n == state.frame;
        let row = Row::new(format!("{FRAME}{n}"))
            .text("frame", format!("#{n}"))
            .text("function", &frame.name)
            .cell("current", Value::Flag(here));
        let row = match (&frame.path, frame.place()) {
            (_, Some((path, line))) => row
                .text("at", place(path, line))
                .text("path", view.relative(path))
                .text("line", line.to_string()),
            (Some(path), None) => row.text("at", base_name(path)),
            (None, None) => row.text("at", "no source"),
        };
        Row {
            tone: here.then_some(Tone::Fg),
            ..row
        }
    };
    table(state.frames.iter().take(few).enumerate().map(row).collect())
}

/// A value that changed since the last stop is in the need colour, with what it was.
fn valued(row: Row, value: &str, kind: &str, was: Option<&str>) -> Row {
    let mut row = row.text("value", value).text("type", kind);
    if let Some(was) = was {
        row = row.text("was", was);
    }
    Row {
        tone: was.is_some().then_some(Tone::Need),
        ..row
    }
}

pub fn variables(view: &DebugView) -> Table {
    let held = &view.state.variables;
    let row = |(n, variable): (usize, &DebugVariable)| {
        let next = held.get(n.saturating_add(1));
        let open = next.is_some_and(|next| next.parent.as_ref() == Some(&variable.id));
        let (kind, was) = (variable.kind.as_str(), variable.was.as_deref());
        let shown = match was {
            Some(was) if kind.is_empty() => format!("was {was}"),
            Some(was) => format!("{kind} · was {was}"),
            None => kind.to_owned(),
        };
        let row = Row::new(format!("{VARIABLE}{}", variable.id))
            .text("name", &variable.name)
            .text("shown_type", shown)
            .cell("expandable", Value::Flag(variable.expandable))
            .cell("open", Value::Flag(open));
        Row {
            parent: (variable.parent.as_ref())
                .map(|parent| RowId::new(format!("{VARIABLE}{parent}"))),
            ..valued(row, &variable.value, kind, was)
        }
    };
    table(held.iter().enumerate().map(row).collect())
}

pub fn watches(view: &DebugView) -> Table {
    let row = |watch: &DebugWatch| {
        let row = Row::new(format!("{WATCH}{}", watch.n)).text("expression", &watch.expression);
        valued(row, &watch.value, &watch.kind, watch.was.as_deref())
    };
    table(view.state.watches.iter().map(row).collect())
}

/// How a breakpoint is drawn beside its line, in every place that draws one.
pub fn mark(held: &Breakpoint) -> GutterMark {
    match held {
        held if held.off => GutterMark::Off,
        held if held.log.is_some() => GutterMark::Log,
        held if held.condition.is_some() => GutterMark::Condition,
        _ => GutterMark::Breakpoint,
    }
}

fn id_of(view: &DebugView, held: &Breakpoint) -> String {
    format!("{BREAKPOINT}{}:{}", view.relative(&held.path), held.line)
}

pub fn breakpoints(view: &DebugView) -> Table {
    let row = |held: &Breakpoint| {
        let unbound = held.unbound.as_deref();
        let when = held.condition.as_ref().map(|when| format!("when {when}"));
        let prints = held.log.as_ref().map(|log| format!("prints {log}"));
        let says = [when, prints, unbound.map(str::to_owned)];
        let says: Vec<String> = says.into_iter().flatten().collect();
        let hits = match held.hits {
            _ if held.off => "off".to_owned(),
            0 => String::new(),
            hits => format!("hit {hits}"),
        };
        let mut row = Row::new(id_of(view, held))
            .text("mark", mark(held).text())
            .text("where", place(&held.path, held.line))
            .text("says", says.join(" · "))
            .text("hits", hits)
            .text("path", view.relative(&held.path))
            .text("line", held.line.to_string())
            .cell("on", Value::Flag(!held.off));
        for (field, said) in [
            ("condition", held.condition.as_deref()),
            ("log", held.log.as_deref()),
            ("unbound", unbound),
        ] {
            if let Some(said) = said {
                row = row.text(field, said);
            }
        }
        Row {
            dim: held.off,
            ..row
        }
    };
    table(view.state.breakpoints.iter().map(row).collect())
}

/// The breakpoint a row of [`breakpoints`] is about.
pub fn breakpoint<'a>(view: &'a DebugView, id: &str) -> Option<&'a Breakpoint> {
    let mut held = view.state.breakpoints.iter();
    held.find(|held| id_of(view, held) == id)
}

/// The row with `id`, whichever list has it.
pub fn find(view: &DebugView, id: &RowId) -> Option<Row> {
    let lists = [threads, frames, variables, watches, breakpoints];
    lists
        .into_iter()
        .find_map(|list| list(view).find(id).cloned())
}

/// Each list of variables that is cut: whose it is, the id that brings its next ones, how many
/// show and how many there are.
pub fn cuts(state: &DebugState) -> Vec<(String, String, usize, Option<u64>)> {
    let shown = |parent: Option<&str>| {
        let mut held = state.variables.iter();
        held.by_ref()
            .filter(|variable| variable.parent.as_deref() == parent)
            .count()
    };
    let own = (
        String::new(),
        String::new(),
        shown(None),
        state.variables_total,
    );
    let under = state.variables.iter().filter_map(|variable| {
        let shown = shown(Some(&variable.id));
        (shown > 0).then(|| {
            (
                variable.name.clone(),
                variable.id.clone(),
                shown,
                variable.total,
            )
        })
    });
    let own = (own.2 > 0).then_some(own);
    own.into_iter()
        .chain(under)
        .filter(|(_, _, shown, total)| {
            total.is_some_and(|total| u64::try_from(*shown).is_ok_and(|shown| shown < total))
        })
        .collect()
}
