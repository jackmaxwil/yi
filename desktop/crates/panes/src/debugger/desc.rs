//! The debugger's side lists: threads, variables, watches, call stack, breakpoints.

use yd_core::address::attach::ATTACH;
use yd_core::address::uri::Address;
use yd_core::command::table::{Command, OPEN_FILE, Route};
use yd_core::command::tools::debug::{BREAK, EXPAND, FOLD, STAND};
use yd_core::ids::CommandId;
use yd_core::kind::Kind;
use yd_core::list::{Col, Detail, ListDesc, Main, RowHeight, Text, Width};
use yd_core::row::{Row, Value};

use super::rows::{BREAKPOINT, FRAME, THREAD, VARIABLE, WATCH};

pub const WATCH_VARIABLE: CommandId = CommandId("debugger.watch-variable");
pub const EDIT_WATCH: CommandId = CommandId("debugger.edit-watch");
pub const REMOVE_WATCH: CommandId = CommandId("debugger.remove-watch");
pub const CONDITION: CommandId = CommandId("debugger.condition");
pub const PRINT: CommandId = CommandId("debugger.print");
pub const TURN: CommandId = CommandId("debugger.turn");

/// An opened row's button, declared so the row draws it; the pane carries each out.
pub const fn row_command(id: CommandId, title: &'static str, kinds: &'static [Kind]) -> Command {
    Command {
        id,
        title,
        key: None,
        menu: None,
        kinds,
        route: Route::Model,
    }
}

/// The names of the lists, which key them and keep their open rows.
pub const THREADS_PART: &str = "threads";
pub const VARIABLES_PART: &str = "variables";
pub const WATCH_PART: &str = "watch";
pub const STACK_PART: &str = "stack";
pub const BREAKPOINTS_PART: &str = "breakpoints";

const fn col(field: &'static str, width: Width, text: Text) -> Col {
    Col {
        field,
        title: "",
        width,
        text,
    }
}

const fn list(
    kind: Kind,
    columns: &'static [Col],
    tree: bool,
    detail: fn(&Row) -> Detail,
) -> ListDesc {
    ListDesc {
        kind,
        columns,
        tree,
        height: RowHeight::Row,
        facts_per_line: 1,
        detail,
        footer: None,
    }
}

pub const THREADS: ListDesc = list(
    Kind::StackFrame,
    &[
        col("name", Width::Fr(1.0), Text::Name),
        col("stands", Width::Px(56.0), Text::Faint),
    ],
    false,
    thread,
);

pub const VARIABLES: ListDesc = list(
    Kind::Variable,
    &[
        col("name", Width::Px(90.0), Text::Name),
        col("value", Width::Px(56.0), Text::Plain),
        col("shown_type", Width::Fr(1.0), Text::Faint),
    ],
    true,
    variable,
);

pub const WATCHES: ListDesc = list(
    Kind::Variable,
    &[
        col("expression", Width::Fr(1.0), Text::Name),
        col("value", Width::Px(70.0), Text::Plain),
    ],
    false,
    watch,
);

pub const STACK: ListDesc = list(
    Kind::StackFrame,
    &[
        col("frame", Width::Px(30.0), Text::Name),
        col("function", Width::Fr(1.0), Text::Plain),
        col("at", Width::Px(84.0), Text::Faint),
    ],
    false,
    frame,
);

pub const BREAKPOINTS: ListDesc = list(
    Kind::Breakpoint,
    &[
        col("mark", Width::Px(12.0), Text::Plain),
        col("where", Width::Px(96.0), Text::Name),
        col("says", Width::Fr(1.0), Text::Faint),
        col("hits", Width::Px(40.0), Text::Number),
    ],
    false,
    breakpoint,
);

/// The list a row belongs to, by its id.
pub fn of_row(id: &str) -> Option<&'static ListDesc> {
    [
        (THREAD, &THREADS),
        (VARIABLE, &VARIABLES),
        (WATCH, &WATCHES),
        (FRAME, &STACK),
        (BREAKPOINT, &BREAKPOINTS),
    ]
    .into_iter()
    .find_map(|(prefix, desc)| id.starts_with(prefix).then_some(desc))
}

fn flag(row: &Row, field: &str) -> bool {
    row.get(field) == Some(&Value::Flag(true))
}

fn fact(row: &Row, label: &str, field: &str) -> Option<(String, Value)> {
    let said = row.words(field).filter(|said| !said.is_empty())?;
    Some((label.to_owned(), Value::Text(said.to_owned())))
}

/// The characters a side panel has room for in a value's column, and in its type's.
const VALUE_FITS: usize = 8;
const TYPE_FITS: usize = 12;

/// A fact the row above says already, unless `field` is too long to be whole there.
fn cut(row: &Row, label: &str, field: &str, fits: usize) -> Option<(String, Value)> {
    let long = row.words(field)?.chars().nth(fits).is_some();
    long.then(|| fact(row, label, field)).flatten()
}

/// The line a row names with its `path` and `line` cells.
pub fn line_of(row: &Row) -> Option<Address> {
    let path = row.words("path").filter(|path| !path.is_empty())?;
    let line: u32 = row.words("line")?.parse().ok()?;
    let file = Address::new(Kind::Lines, path).ok()?;
    Some(file.part(format!("L{line}")))
}

/// A button: its command, its words, and the thing it is aimed at when not the row.
type Button = (CommandId, &'static str, Option<Address>);

const ATTACHED: Button = (ATTACH, "Attach", None);

fn detail_of(
    facts: impl IntoIterator<Item = Option<(String, Value)>>,
    buttons: impl IntoIterator<Item = Option<Button>>,
    opens: Option<CommandId>,
) -> Detail {
    let mut detail = Detail {
        facts: facts.into_iter().flatten().collect(),
        main: Main::Neither,
        opens,
        ..Detail::default()
    };
    for (id, title, aim) in buttons.into_iter().flatten() {
        detail.commands.push(id);
        detail.titles.push((id, title.to_owned()));
        detail.aims.extend(aim.map(|aim| (id, aim)));
    }
    detail
}

fn thread(row: &Row) -> Detail {
    detail_of([fact(row, "Thread", "name")], [Some(ATTACHED)], Some(STAND))
}

fn variable(row: &Row) -> Detail {
    let (holds, open) = (flag(row, "expandable"), flag(row, "open"));
    let facts = [
        cut(row, "Type", "shown_type", TYPE_FITS),
        cut(row, "Now", "value", VALUE_FITS),
    ];
    let buttons = [
        Some((WATCH_VARIABLE, "Watch", None)),
        open.then_some((FOLD, "Hide what it holds", None)),
        Some(ATTACHED),
    ];
    detail_of(facts, buttons, (holds && !open).then_some(EXPAND))
}

fn watch(row: &Row) -> Detail {
    let facts = [
        cut(row, "Result", "value", VALUE_FITS),
        fact(row, "Type", "type"),
        fact(row, "Was", "was"),
    ];
    let buttons = [
        Some((EDIT_WATCH, "Edit", None)),
        Some((REMOVE_WATCH, "Remove", None)),
        Some(ATTACHED),
    ];
    detail_of(facts, buttons, None)
}

fn frame(row: &Row) -> Detail {
    let facts = [fact(row, "Function", "function"), fact(row, "At", "at")];
    let line = line_of(row).map(|line| (OPEN_FILE, "Open line", Some(line)));
    detail_of(facts, [line, Some(ATTACHED)], Some(STAND))
}

fn breakpoint(row: &Row) -> Detail {
    let (on, prints) = (flag(row, "on"), row.words("log").is_some());
    let when = row.words("condition").is_some();
    let every = (on && !when && !prints).then(|| {
        let said = Value::Text("every time".to_owned());
        ("Stops".to_owned(), said)
    });
    let facts = [
        every,
        fact(row, "Only when", "condition"),
        fact(row, "Prints", "log"),
        fact(row, "Note", "unbound"),
        fact(row, "Hit", "hits"),
    ];
    let condition = match when {
        true => "Edit condition",
        false => "Add a condition",
    };
    let print = match prints {
        true => "Edit what it prints",
        false => "Print instead",
    };
    let line = line_of(row);
    let buttons = [
        Some((CONDITION, condition, None)),
        Some((PRINT, print, None)),
        Some((TURN, if on { "Turn off" } else { "Turn on" }, None)),
        line.clone().map(|line| (BREAK, "Remove", Some(line))),
        line.map(|line| (OPEN_FILE, "Open line", Some(line))),
        Some(ATTACHED),
    ];
    detail_of(facts, buttons, None)
}
