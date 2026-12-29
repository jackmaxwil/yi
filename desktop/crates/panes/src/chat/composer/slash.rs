//! Slash lines typed in the composer, read as the terminal reads them, and the `/` menu.

use rune::{Cursor, El, Tx, row, text};
use yd_core::command::table::Route;
use yd_core::ids::PaneId;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::{SAY, SLASH};
use yd_core::tokens::Tokens;
use yd_ui::grid_view::view::show_pane;
use yd_ui::theme::look::{META, colour};
use yd_ui::win::{Win, dispatch};

use super::lists::{high, over};
use crate::chat::messages::line;
use crate::settings::pane::act;
use crate::settings::pane::state::Tab;

/// The verbs the menu offers, in the terminal's order and words. Yi answers each over
/// `_yi/slash` but those [`run`] opens here; Yi refuses any other word in its own words.
pub(crate) const COMMANDS: [(&str, &str); 32] = [
    ("new", "start a session"),
    ("undo", "restore the last turn's files"),
    ("tree", "open the entry tree"),
    ("editor", "edit the draft in an editor"),
    (
        "advise",
        "get a second opinion, on a question or the latest work",
    ),
    ("plan", "open a plan"),
    ("plantree", "show the plan tree"),
    ("goal", "set the session goal"),
    ("agents", "show the agents"),
    ("mcp", "manage MCP servers"),
    ("plugins", "install and manage plugins"),
    ("model", "choose a model"),
    ("permissions", "show the permission mode"),
    ("compact", "compact the session"),
    ("sessions", "list sessions"),
    ("pin", "pin or unpin this session atop every list"),
    ("lanes", "show the lanes"),
    ("land", "land the lane"),
    ("discard", "discard the lane"),
    ("heartbeat", "show the heartbeat"),
    ("watch", "list, check, or cancel durable watchers"),
    ("todo", "show the todo list"),
    ("theme", "choose a theme"),
    ("learn", "read a skill"),
    ("queue", "run a message after this turn"),
    (
        "secret",
        "keep a secret for this chat, as /secret github.token",
    ),
    ("quota", "show subscription quota and when it resets"),
    ("recap", "say where the work stands and what comes next"),
    ("host", "list machines boxes can start on, or pick one"),
    ("update", "install the latest release and restart onto it"),
    ("reload", "load this session, project or all of Yi again"),
    (
        "local",
        "install, start, stop or remove a local inference engine",
    ),
];

/// What `/editor` says when no editor tab can be opened (no app folder to write the draft to).
const NO_EDITOR: &str = "/editor could not open an editor here: edit the draft in the box";

/// What a sent draft is.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Typed<'a> {
    /// A slash line without its slash: the verb, then what follows it.
    Command(&'a str),
    /// Words for the model.
    Words(&'a str),
}

/// Invariant: `/word` is a command, a mistyped one included, and `//word` sends `/word` as
/// words. A `/usr/...` path or a `/*` comment is no word, so it goes as written.
pub(crate) fn read(draft: &str) -> Typed<'_> {
    let word = |rest: &str| {
        let head = rest.split(char::is_whitespace).next().unwrap_or_default();
        let named = |word: &str, marks: &str| {
            let fits = |c: char| c.is_ascii_alphanumeric() || marks.contains(c);
            !word.is_empty() && word.chars().all(fits)
        };
        // `/server:prompt` runs an MCP server's prompt, whose names may hold a full stop.
        named(head, "-_")
            || head
                .split_once(':')
                .is_some_and(|(server, prompt)| named(server, "-_.") && named(prompt, "-_."))
    };
    match draft.trim().strip_prefix('/') {
        Some(rest) if word(rest) => Typed::Command(rest.trim()),
        Some(rest) if rest.strip_prefix('/').is_some_and(word) => Typed::Words(rest),
        _ => Typed::Words(draft),
    }
}

/// The verb being written, while the draft is a slash and one unfinished word.
fn asking(draft: &str) -> Option<&str> {
    let rest = draft.strip_prefix('/')?;
    let open = rest
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c));
    open.then_some(rest)
}

/// The menu's verbs for `draft`, in table order; none once a space or a second slash follows.
pub(crate) fn matching(draft: &str) -> Option<Vec<(&'static str, &'static str)>> {
    let word = asking(draft)?.to_lowercase();
    let found = COMMANDS.iter().filter(|(name, _)| name.starts_with(&word));
    Some(found.copied().collect())
}

/// Carries out a slash line in the pane's thread: the verbs this app has a view for open it,
/// and every other line goes to Yi, whose answer or refusal shows as a note in the thread.
pub(super) fn run(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str, line: &str) {
    match line.split_whitespace().next().unwrap_or_default() {
        "new" => {
            yd_ui::shown::start(win);
            tx.focus_when_shown("new-chat.composer.input", false);
        }
        "model" => {
            let anchor = format!("{key}.composer.model");
            super::picker(win, tx, pane, &["thought_level", "model"], anchor, false);
        }
        "agents" => {
            show_pane(win, tx, PaneKind::Agents);
        }
        "theme" => {
            show_pane(win, tx, PaneKind::Themes);
        }
        // With words after it the line is Yi's to answer: `/mcp add name url`.
        "mcp" if line.trim() == "mcp" => act::show(win, tx, Tab::Mcp),
        "plugins" if line.trim() == "plugins" => act::show(win, tx, Tab::Plugins),
        "update" if line.trim() == "update" => act::show(win, tx, Tab::Update),
        "secret" => {
            let name = line.trim().strip_prefix("secret").unwrap_or_default();
            super::secret::open(win, tx, pane, key, name);
        }
        "quota" => super::limits::open(win, pane, line.trim().trim_start_matches("quota")),
        // With words after it the line is Yi's to answer: `/watch show <id>`.
        "watch" if line.trim() == "watch" => super::watching::open(win, pane),
        "tree" => crate::chat::pane::tree::open(win, tx, pane, key),
        "plantree" => crate::chat::pane::tree::open_plan(win, tx, pane, key),
        "editor" => {
            if super::editor::open(win, tx, pane, key) {
                return;
            }
            if let Some(run) = super::thread_run(win, pane, SAY, Some(NO_EDITOR.to_owned())) {
                dispatch(win, Msg::Command(Route::Wire, run));
            }
        }
        _ => {
            if let Some(run) = super::thread_run(win, pane, SLASH, Some(line.to_owned())) {
                dispatch(win, Msg::Command(Route::Wire, run));
            }
        }
    }
}

/// The `/` menu over the composer: each verb a press that runs it; Return runs the first.
pub(super) fn menu(tokens: &Tokens, key: &str, pane: PaneId, draft: &str) -> Option<El> {
    let found = matching(draft)?;
    let composer = key.to_owned();
    let key = format!("{key}.composer.commands");
    if found.is_empty() {
        let none = format!("No command starts with {}", line(draft, 60));
        let said = text(none).font(META).color(colour(tokens.faint));
        return Some(over(tokens, &key, std::iter::once(said)).px(8.0));
    }
    let list = key.clone();
    let rows = found.into_iter().map(move |(name, what)| {
        let composer = composer.clone();
        let name_cell = text(format!("/{name}")).font(META).color(colour(tokens.fg));
        let what_cell = text(what).font(META).color(colour(tokens.dim)).truncate();
        row()
            .key(format!("{key}.{name}"))
            .w_full()
            .h(high(tokens))
            .px(8.0)
            .gap(10.0)
            .center_y()
            .cursor(Cursor::Pointer)
            .label(format!("Run /{name}"))
            .child(name_cell.w(84.0))
            .child(what_cell.min_w(0.0).grow(1.0))
            .on_press(move |win: &mut Win, tx: &mut Tx| {
                super::clear(win, pane);
                run(win, tx, pane, &composer, name);
            })
    });
    Some(over(tokens, &list, rows))
}

#[cfg(test)]
mod tests {
    use super::{Typed, matching, read};

    #[test]
    fn a_slash_word_is_a_command_and_a_double_slash_sends_the_words() {
        assert_eq!(read("/goal ship it"), Typed::Command("goal ship it"));
        assert_eq!(read("  /undo \n"), Typed::Command("undo"));
        assert_eq!(read("/nosuch"), Typed::Command("nosuch"));
        assert_eq!(
            read("/docs.v2:re-view a b"),
            Typed::Command("docs.v2:re-view a b")
        );
        assert_eq!(read("/tmp/x:y look"), Typed::Words("/tmp/x:y look"));
        assert_eq!(read("/a:b:c"), Typed::Words("/a:b:c"));
        assert_eq!(read("/https://x"), Typed::Words("/https://x"));
        assert_eq!(read("//goal is a verb"), Typed::Words("/goal is a verb"));
        assert_eq!(read("/usr/bin/env"), Typed::Words("/usr/bin/env"));
        assert_eq!(read("/* a comment */"), Typed::Words("/* a comment */"));
        assert_eq!(read("fix /tmp"), Typed::Words("fix /tmp"));
    }

    #[test]
    fn the_menu_lists_the_verbs_a_prefix_starts_and_closes_at_a_space() {
        let names = |draft| matching(draft).map(|found| found.iter().map(|(n, _)| *n).collect());
        assert_eq!(names("/la"), Some(vec!["lanes", "land"]));
        assert_eq!(
            names("/"),
            Some(super::COMMANDS.iter().map(|(n, _)| *n).collect())
        );
        assert_eq!(names("/zz"), Some(Vec::new()));
        assert_eq!(names("/goal "), None, "a space ends the word");
        assert_eq!(names("hello"), None);
        assert_eq!(names("//goal"), None);
    }
}
