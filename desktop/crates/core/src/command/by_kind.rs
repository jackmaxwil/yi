//! The right-click items each kind of thing adds (record 4.10), the fixed groups around them,
//! and the kind-specific values their hints show.

use serde_json::Value;

use crate::address::in_folder;
use crate::address::uri::Address;
use crate::command::table::{Command, Route};
use crate::command::tools::{container, lsp, plugin};
use crate::grid::windows::Windows;
use crate::ids::{CommandId, PaneId};
use crate::kind::Kind;
use crate::pane::{Opens, PaneKind, Place};
use crate::reduce::step::commands as wire;
use crate::reduce::threads::Thread;
use crate::reduce::turns::Message;

/// The record's line icons by name; the view draws each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Plus,
    Chat,
    Branch,
    Search,
    Reload,
    Target,
    Folder,
    Diff,
    Stop,
    Sliders,
    File,
    Term,
    Monitor,
    Edit,
    Check,
    Eye,
    Shield,
    Panel,
    Out,
    X,
    Pin,
    Clock,
    Up,
    Down,
}

/// What an item shows at its right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    None,
    /// Its command's shortcut, as a keycap.
    Key,
    /// Words of its own: a key that only works inside the menu, or a `›` for more.
    Said(&'static str),
    /// The turn of the shown thread that wrote the thing.
    Turn,
    /// A tick while what the item says is so: its word on its pane is the one in force, or the
    /// view it opens shows, and picking it again shuts it.
    Chosen,
}

/// One row of the right-click menu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Item {
    pub command: CommandId,
    /// What the menu says, in the record's words.
    pub label: &'static str,
    pub icon: Icon,
    pub hint: Hint,
}

const fn item(command: CommandId, label: &'static str, icon: Icon, hint: Hint) -> Item {
    Item {
        command,
        label,
        icon,
        hint,
    }
}

const fn plain(command: CommandId, label: &'static str, icon: Icon) -> Item {
    item(command, label, icon, Hint::None)
}

macro_rules! ids {
    ($($name:ident $id:literal),+ $(,)?) => { $(pub const $name: CommandId = CommandId($id);)+ };
}

ids! {
    ATTACH "thing.attach", ASK "thing.ask", EXPLAIN "thing.explain",
    WHY_HERE "thing.why-here", IS_SAFE "thing.is-it-safe", FINDING "thing.finding", NEW_FINDING "finding.new",
    COPY_ADDRESS "thing.copy-address", COPY_SELECTION "selection.copy", PASTE "selection.paste",
    REFERENCES "lines.references", WHICH_TURN "lines.which-turn", PUT_BACK "lines.put-back",
    BREAK_HERE "lines.break", REVEAL "file.reveal", FILE_CHANGES "file.changes",
    FIND "code.find", PROJECT_FOLDER "file.project-folder", COPY_PATH "file.copy-path",
    TIMELINE "file.timeline",
    THREAD_FORK "thread.fork-end", THREAD_STOP "thread.stop",
    THREAD_TRACE "thread.trace", AGENT_STOP "agent.stop", AGENT_TRACE "agent.trace",
    LOG_AROUND "log-line.around", LOG_SOURCE "log-line.source", FINDING_ASSIGN "finding.assign",
    FINDING_DISMISS "finding.dismiss",
    FINDING_ACCEPT "finding.accept", FINDING_PROOF "finding.ask-proof",
    FINDING_ALLOW_TEST "finding.allow-test", FINDING_MERGE "finding.merge",
    FINDING_NOT_A_PROBLEM "finding.not-a-problem",
    PROBLEM_OPEN "problem.open", PROBLEM_FIX "problem.fix", SERVER_LOGS "lsp.logs",
    SPAN_LOGS "span.logs", SPAN_SLOW "span.slow",
    CONTAINER_LOGS "container.logs", CONTAINER_SHELL "container.shell",
    CONTAINER_RESTART "container.restart", SERVICE_LOGS "service.logs", SERVICE_RESTART "service.restart",
    SERVICE_STOP "service.stop",
    ANSWER_TRACE "answer.trace", ANSWER_REWIND "answer.rewind", ANSWER_COPY "answer.copy",
    MESSAGE_FORK "message.fork", MESSAGE_EDIT "message.edit", MESSAGE_COPY "message.copy", TAB_SPLIT_RIGHT "tab.split-right",
    TAB_SPLIT_DOWN "tab.split-down", TAB_PULL_OUT "tab.pull-out", FRAME_OPEN "stack-frame.open",
    FRAME_EXPLAIN "stack-frame.explain", VARIABLE_WATCH "variable.watch",
    VARIABLE_SET "variable.where-set", ELEMENT_DESIGN "element.design",
    ELEMENT_SOURCE "element.source", SCREEN_SHOT "screen.screenshot", SCREEN_MARK "screen.mark-up",
    SETTING_COPY "setting.copy-key", SETTING_RESET "setting.reset",
    PROJECT_UP "project.up", PROJECT_DOWN "project.down",
    PANE_ALWAYS "pane.always-here",
    TAB_KEEP "tab.keep", TAB_KEEP_ACROSS "tab.keep-across", TAB_CLOSE_OTHERS "tab.close-others",
    PANE_TO_WORK "pane.to-work", PANE_TO_SIDE "pane.to-side", PANE_TO_SHELF "pane.to-shelf",
}

/// The place a bar's row moves its pane to. The chat's place is the chat's alone.
pub fn moves(command: CommandId) -> Option<Place> {
    match command {
        PANE_TO_WORK => Some(Place::Work),
        PANE_TO_SIDE => Some(Place::Side),
        PANE_TO_SHELF => Some(Place::Shelf),
        _ => None,
    }
}

/// What a right-click on a pane's bar offers, the same on the pane and on its tab: where it
/// goes, how long it stays, and the person's word on its kind opening by itself.
const BAR_ITEMS: [Item; 10] = [
    plain(PANE_TO_WORK, "Move to work", Icon::Panel),
    plain(PANE_TO_SIDE, "Move to side", Icon::Panel),
    plain(PANE_TO_SHELF, "Move to shelf", Icon::Panel),
    plain(TAB_SPLIT_RIGHT, "Split right", Icon::Panel),
    plain(TAB_SPLIT_DOWN, "Split down", Icon::Panel),
    plain(TAB_PULL_OUT, "Pull out as a window", Icon::Out),
    item(TAB_KEEP, "Keep", Icon::Shield, Hint::Chosen),
    item(
        TAB_KEEP_ACROSS,
        "Keep across sessions",
        Icon::Branch,
        Hint::Chosen,
    ),
    plain(TAB_CLOSE_OTHERS, "Close others", Icon::X),
    item(PANE_ALWAYS, "Always open here", Icon::Target, Hint::Chosen),
];

/// The pane `address` names, a pane's or its tab's (`<pane>/<tab>`).
pub fn pane_named(address: &Address) -> Option<PaneId> {
    let named = matches!(address.kind(), Kind::Pane | Kind::Tab);
    let pane = address.id().split('/').next().filter(|_| named)?;
    Some(PaneId(pane.parse().ok()?))
}

/// Whether the tick of a bar row is on for `pane`: it is kept, here or across sessions.
/// None for a row that is no keeping.
pub fn keeps(grid: &Windows, command: CommandId, pane: PaneId) -> Option<bool> {
    let across = match command {
        TAB_KEEP => false,
        TAB_KEEP_ACROSS => true,
        _ => return None,
    };
    Some(grid.kept(pane) == Some(across))
}

/// What `command` says of the pane `address` names, a pane's or its tab's: the pane, its kind
/// and the word, always in the place the pane is in now. None for a pane no word covers.
pub fn word(
    grid: &Windows,
    command: CommandId,
    address: &Address,
) -> Option<(PaneId, PaneKind, Opens)> {
    let pane = pane_named(address)?;
    let kind = grid.ruled(pane)?;
    let word = match command {
        PANE_ALWAYS => Opens::Always(grid.slot_place(pane)?),
        _ => return None,
    };
    Some((pane, kind, word))
}

/// The quick questions under the header, each on the kinds its command is aimed at.
pub const ASKS: &[CommandId] = &[EXPLAIN, WHY_HERE, IS_SAFE];

/// What every menu opens with: attach, ask.
pub const TOP: &[Item] = &[
    item(ATTACH, "Attach to chat", Icon::Plus, Hint::Said("⏎")),
    item(ASK, "Ask Yi about this…", Icon::Chat, Hint::Said("⌘K")),
];

/// The groups after the kind's own items, each under a separator.
/// Copy and Paste: what a menu on a shell leads with, Copy only while text is selected.
pub const SELECTION: &[Item] = &[
    plain(COPY_SELECTION, "Copy", Icon::File),
    plain(PASTE, "Paste", Icon::File),
];

/// What language help adds to a line's own rows, where a server helps with its file.
pub const HELP: &[Item] = &[
    plain(lsp::EXPLAIN, "Info", Icon::Eye),
    plain(lsp::DEFINITION, "Go to definition", Icon::File),
    plain(lsp::RENAME, "Rename…", Icon::Edit),
    plain(lsp::QUICK_FIX, "Quick fix…", Icon::Check),
    plain(lsp::OUTLINE, "Outline of the file", Icon::Panel),
    plain(lsp::SYMBOLS, "Go to symbol…", Icon::Search),
    plain(lsp::PROBLEMS, "Problems in the file", Icon::Shield),
];

pub const ENDS: &[&[Item]] = &[
    &[plain(FINDING, "Make it a finding", Icon::Shield)],
    &[item(
        COPY_ADDRESS,
        "Copy its address",
        Icon::File,
        Hint::Key,
    )],
];

/// Every row of a file's menu, a rule between the groups. They are the whole menu: what the
/// others open and end with would make it twice as long as a phone shows.
const FILE: &[&[Item]] = &[
    &[
        plain(ATTACH, "Attach to chat", Icon::Plus),
        item(FIND, "Find", Icon::Search, Hint::Key),
        item(TIMELINE, "History", Icon::Clock, Hint::Chosen),
        plain(FILE_CHANGES, "Changes", Icon::Diff),
        plain(lsp::OUTLINE, "Outline", Icon::Panel),
        plain(lsp::PROBLEMS, "Problems", Icon::Shield),
        plain(lsp::SYMBOLS, "Go to symbol", Icon::Target),
    ],
    &[
        item(PROJECT_FOLDER, "Project folder", Icon::Folder, Hint::Chosen),
        plain(lsp::RESTART, "Restart", Icon::Reload),
    ],
    &[plain(COPY_PATH, "Copy path", Icon::File)],
];

/// The groups of the menu of a kind that has one whole of its own, without [`ASKS`], [`TOP`]
/// and [`ENDS`].
pub fn whole(kind: Kind) -> Option<&'static [&'static [Item]]> {
    (kind == Kind::File).then_some(FILE)
}

/// The line under the items.
pub const FOOTER: &str = "Same menu on anything. Hold ⌥ for the system menu.";

/// The words a row that is a question to Yi begins in the chat; [`ASK`] begins the person's own.
pub fn question(command: CommandId) -> Option<&'static str> {
    match command {
        ASK => Some(""),
        EXPLAIN => Some("Explain"),
        WHY_HERE => Some("Why is this here?"),
        IS_SAFE => Some("Is it safe?"),
        SPAN_SLOW => Some("Why was it slow?"),
        FRAME_EXPLAIN => Some("Explain how we got here"),
        VARIABLE_SET => Some("Where is it set?"),
        _ => None,
    }
}

/// What a row says under a finger, in a menu whose head already names the thing: a word or two.
/// Rows not here are as short as that already.
pub fn short(command: CommandId) -> Option<&'static str> {
    Some(match command {
        ATTACH => "Attach",
        ASK => "Ask Yi",
        FINDING => "Make a finding",
        COPY_ADDRESS => "Copy address",
        WHICH_TURN => "Its turn",
        BREAK_HERE => "Break here",
        THREAD_FORK | MESSAGE_FORK => "Fork",
        THREAD_STOP | AGENT_STOP => "Stop",
        THREAD_TRACE | AGENT_TRACE | ANSWER_TRACE => "Trace",
        wire::PIN => "Pin",
        LOG_AROUND => "Logs around it",
        FINDING_ACCEPT => "Accept",
        FINDING_ASSIGN => "Give to an agent",
        FINDING_MERGE => "Merge",
        FINDING_DISMISS => "Never raise again",
        SPAN_LOGS => "Logs",
        SCREEN_SHOT => "Screenshot",
        SCREEN_MARK => "Mark up",
        ANSWER_REWIND => "Go back",
        ANSWER_COPY | MESSAGE_COPY => "Copy",
        MESSAGE_EDIT => "Edit",
        FRAME_OPEN => "Open line",
        FRAME_EXPLAIN => "Explain",
        ELEMENT_SOURCE => "Show code",
        SETTING_COPY => "Copy key",
        SETTING_RESET => "Reset",
        lsp::RESTART => "Restart",
        SERVER_LOGS => "Log",
        plugin::OPEN_SOURCE => "Open source",
        plugin::RELOAD => "Reload",
        _ => return None,
    })
}

/// The kind's own items, the middle group. A kind the record gives none has none.
pub fn items(kind: Kind) -> &'static [Item] {
    match kind {
        Kind::Lines => {
            const {
                &[
                    item(
                        REFERENCES,
                        "Find references",
                        Icon::Search,
                        Hint::Said("⌘ click"),
                    ),
                    item(
                        WHICH_TURN,
                        "Which turn wrote this",
                        Icon::Branch,
                        Hint::Turn,
                    ),
                    plain(PUT_BACK, "Revert", Icon::Reload),
                    plain(BREAK_HERE, "Stop here in the debugger", Icon::Target),
                ]
            }
        }
        Kind::Thread => {
            const {
                &[
                    plain(THREAD_FORK, "Fork from here", Icon::Branch),
                    plain(THREAD_STOP, "Stop it", Icon::Stop),
                    plain(THREAD_TRACE, "Show its trace", Icon::Sliders),
                    item(wire::PIN, "Pin to the top", Icon::Pin, Hint::Key),
                ]
            }
        }
        Kind::Agent => {
            const {
                &[
                    plain(AGENT_STOP, "Stop it", Icon::Stop),
                    plain(AGENT_TRACE, "Show its trace", Icon::Sliders),
                ]
            }
        }
        Kind::LogLine => {
            const {
                &[
                    plain(LOG_AROUND, "Show logs around this moment", Icon::File),
                    plain(LOG_SOURCE, "Only this source", Icon::Search),
                ]
            }
        }
        Kind::Finding => {
            const {
                &[
                    plain(FINDING_ACCEPT, "Accept it", Icon::Check),
                    plain(FINDING_ASSIGN, "Give it to an agent", Icon::Branch),
                    plain(FINDING_PROOF, "Ask for proof", Icon::Shield),
                    plain(FINDING_ALLOW_TEST, "Allow its test", Icon::Check),
                    plain(FINDING_MERGE, "Merge into the same place", Icon::Diff),
                    plain(FINDING_NOT_A_PROBLEM, "Not a problem", Icon::X),
                    plain(
                        FINDING_DISMISS,
                        "Not a problem, and stop raising it",
                        Icon::X,
                    ),
                ]
            }
        }
        Kind::Span => {
            const {
                &[
                    plain(SPAN_LOGS, "Logs for this step", Icon::File),
                    plain(SPAN_SLOW, "Why was it slow?", Icon::Sliders),
                ]
            }
        }
        Kind::Container => {
            const {
                &[
                    plain(CONTAINER_LOGS, "Logs", Icon::File),
                    plain(CONTAINER_SHELL, "Shell", Icon::Term),
                    plain(CONTAINER_RESTART, "Restart", Icon::Reload),
                    plain(container::STOP, "Stop", Icon::Stop),
                    plain(container::START, "Start", Icon::Check),
                    plain(container::REMOVE, "Remove", Icon::X),
                ]
            }
        }
        Kind::Service => {
            const {
                &[
                    plain(SERVICE_LOGS, "Logs", Icon::File),
                    plain(SERVICE_RESTART, "Restart", Icon::Reload),
                    plain(SERVICE_STOP, "Stop", Icon::Stop),
                ]
            }
        }
        Kind::Screen => {
            const {
                &[
                    plain(SCREEN_SHOT, "Screenshot it", Icon::Monitor),
                    plain(SCREEN_MARK, "Mark it up", Icon::Edit),
                ]
            }
        }
        Kind::Answer => {
            const {
                &[
                    plain(ANSWER_TRACE, "Show the trace of this answer", Icon::Sliders),
                    plain(ANSWER_REWIND, "Go back to before this answer", Icon::Reload),
                    plain(ANSWER_COPY, "Copy as text", Icon::File),
                    plain(MESSAGE_FORK, "Fork from here", Icon::Branch),
                ]
            }
        }
        Kind::Message => {
            const {
                &[
                    plain(MESSAGE_EDIT, "Edit and send again", Icon::Edit),
                    plain(MESSAGE_COPY, "Copy as text", Icon::File),
                    plain(MESSAGE_FORK, "Fork from here", Icon::Branch),
                ]
            }
        }
        Kind::Tab | Kind::Pane => &BAR_ITEMS,
        Kind::StackFrame => {
            const {
                &[
                    plain(FRAME_OPEN, "Open this line", Icon::File),
                    plain(FRAME_EXPLAIN, "Explain how we got here", Icon::Search),
                ]
            }
        }
        Kind::Variable => {
            const {
                &[
                    plain(VARIABLE_WATCH, "Watch it", Icon::Eye),
                    plain(VARIABLE_SET, "Where is it set?", Icon::Search),
                ]
            }
        }
        Kind::Element => {
            const {
                &[
                    plain(ELEMENT_DESIGN, "Design this", Icon::Sliders),
                    plain(ELEMENT_SOURCE, "Show the code that draws it", Icon::File),
                ]
            }
        }
        Kind::Setting => {
            const {
                &[
                    plain(SETTING_COPY, "Copy its key", Icon::File),
                    plain(SETTING_RESET, "Put the default back", Icon::Reload),
                ]
            }
        }
        Kind::Problem => {
            const {
                &[
                    plain(PROBLEM_OPEN, "Open the line", Icon::File),
                    plain(PROBLEM_FIX, "Quick fix", Icon::Edit),
                ]
            }
        }
        Kind::LanguageServer => {
            const {
                &[
                    plain(lsp::RESTART, "Restart it", Icon::Reload),
                    plain(SERVER_LOGS, "Show its log", Icon::File),
                ]
            }
        }
        // A stat or a row a plugin drew answers for its plugin.
        Kind::Plugin | Kind::Number => {
            const {
                &[
                    plain(plugin::OPEN_SOURCE, "Open its source", Icon::File),
                    plain(plugin::RELOAD, "Reload it", Icon::Reload),
                ]
            }
        }
        Kind::Place => {
            const {
                &[
                    plain(wire::NEW, "New chat here", Icon::Plus),
                    plain(PROJECT_UP, "Move up", Icon::Up),
                    plain(PROJECT_DOWN, "Move down", Icon::Down),
                ]
            }
        }
        // A file's menu is [`whole`]. A command and an approval are answered on their card.
        Kind::File
        | Kind::Command
        | Kind::Approval
        | Kind::Comment
        | Kind::Step
        | Kind::Turn
        | Kind::Card
        | Kind::Page
        | Kind::Reference
        | Kind::Breakpoint
        | Kind::Notification
        | Kind::Theme
        | Kind::ThemeValue
        | Kind::Check
        | Kind::StandingCheck
        | Kind::Property => &[],
    }
}

/// The turn of `thread` that last wrote the file at `path`: the newest with a call in its messages
/// whose patch is of that file.
pub fn turn_of(thread: &Thread, path: &str) -> Option<u32> {
    // Incident: a file written in one turn and read in the next was said to be the next one's.
    let path = in_folder(path, &thread.cwd);
    let ours = |patched: &str| {
        let named = in_folder(patched, &thread.cwd);
        // A file in another tree, as in a Yi checkout, keeps its whole path.
        let elsewhere = named.starts_with('/').then_some(named);
        let tree = elsewhere.and_then(|named| named.strip_suffix(path));
        named == path || tree.is_some_and(|tree| tree.ends_with('/'))
    };
    let wrote = |id: &str| {
        let Some(tool) = thread.transcript.tools.get(id) else {
            return false;
        };
        let patch = tool.details.get("patch").and_then(Value::as_str);
        let lines = patch.into_iter().flat_map(str::lines);
        let mut to = lines.filter_map(|line| line.strip_prefix("+++ b/"));
        crate::writes(&tool.name, &tool.details) && to.any(ours)
    };
    let messages = &thread.transcript.messages;
    let mut turns = thread.transcript.turns().into_iter().rev();
    let last = turns.find(|turn| {
        let end = turn.first.saturating_add(turn.len);
        let own = messages.get(turn.first..end).unwrap_or_default();
        own.iter().flat_map(Message::calls).any(wrote)
    })?;
    Some(last.number)
}

pub const fn aimed(id: CommandId, title: &'static str, kinds: &'static [Kind]) -> Command {
    Command {
        id,
        title,
        key: None,
        menu: None,
        kinds,
        route: Route::Model,
    }
}

/// The rows of every id the menu adds; the wire's allow, always and fork are the wire's own.
pub const COMMANDS: &[Command] = &[
    aimed(ATTACH, "Attach to Chat", Kind::ALL),
    aimed(ASK, "Ask Yi About This", Kind::ALL),
    aimed(EXPLAIN, "Explain This", Kind::ALL),
    aimed(WHY_HERE, "Why Is This Here", Kind::ALL),
    aimed(
        IS_SAFE,
        "Is It Safe",
        &[
            Kind::File,
            Kind::Lines,
            Kind::Command,
            Kind::Step,
            Kind::Approval,
        ],
    ),
    aimed(FINDING, "Make It a Finding", Kind::ALL),
    aimed(NEW_FINDING, "New Finding", Kind::ALL),
    Command {
        key: Some("cmd+shift+c"),
        ..aimed(COPY_ADDRESS, "Copy Its Address", Kind::ALL)
    },
    aimed(REFERENCES, "Find References", &[Kind::Lines]),
    aimed(WHICH_TURN, "Which Turn Wrote This", &[Kind::Lines]),
    aimed(PUT_BACK, "Revert", &[Kind::Lines]),
    aimed(BREAK_HERE, "Stop Here in the Debugger", &[Kind::Lines]),
    aimed(TIMELINE, "File History", &[Kind::File]),
    aimed(REVEAL, "Show in the File Tree", &[Kind::File]),
    aimed(FILE_CHANGES, "What This Thread Changed", &[Kind::File]),
    aimed(PROJECT_FOLDER, "Project Folder", &[Kind::File]),
    aimed(COPY_PATH, "Copy Path", &[Kind::File]),
    aimed(PROJECT_UP, "Move Project Up", &[Kind::Place]),
    aimed(PROJECT_DOWN, "Move Project Down", &[Kind::Place]),
    aimed(THREAD_FORK, "Fork Thread", &[Kind::Thread]),
    aimed(THREAD_STOP, "Stop Thread", &[Kind::Thread]),
    aimed(THREAD_TRACE, "Show Thread Trace", &[Kind::Thread]),
    aimed(AGENT_STOP, "Stop Agent", &[Kind::Agent]),
    aimed(AGENT_TRACE, "Show Agent Trace", &[Kind::Agent]),
    aimed(LOG_AROUND, "Show Logs Around This Moment", &[Kind::LogLine]),
    aimed(LOG_SOURCE, "Only This Source", &[Kind::LogLine]),
    aimed(FINDING_ASSIGN, "Give Finding to an Agent", &[Kind::Finding]),
    aimed(FINDING_DISMISS, "Dismiss Finding", &[Kind::Finding]),
    aimed(FINDING_ACCEPT, "Accept Finding", &[Kind::Finding]),
    aimed(FINDING_PROOF, "Ask for Proof", &[Kind::Finding]),
    aimed(FINDING_ALLOW_TEST, "Allow Its Test", &[Kind::Finding]),
    aimed(FINDING_MERGE, "Merge Into the Same Place", &[Kind::Finding]),
    aimed(FINDING_NOT_A_PROBLEM, "Not a Problem", &[Kind::Finding]),
    aimed(PROBLEM_OPEN, "Open the Problem's Line", &[Kind::Problem]),
    aimed(PROBLEM_FIX, "Quick Fix", &[Kind::Problem]),
    Command {
        route: Route::Wire,
        ..aimed(
            lsp::RESTART,
            "Restart Language Server",
            &[Kind::LanguageServer],
        )
    },
    aimed(
        SERVER_LOGS,
        "Show Language Server Logs",
        &[Kind::LanguageServer],
    ),
    aimed(SPAN_LOGS, "Logs for This Step", &[Kind::Span]),
    aimed(SPAN_SLOW, "Why Was It Slow", &[Kind::Span]),
    aimed(CONTAINER_LOGS, "Container Logs", &[Kind::Container]),
    aimed(CONTAINER_SHELL, "Container Shell", &[Kind::Container]),
    aimed(CONTAINER_RESTART, "Restart Container", &[Kind::Container]),
    aimed(container::STOP, "Stop Container", &[Kind::Container]),
    aimed(container::START, "Start Container", &[Kind::Container]),
    aimed(container::REMOVE, "Remove Container", &[Kind::Container]),
    aimed(
        plugin::OPEN_SOURCE,
        "Open Plugin Source",
        &[Kind::Plugin, Kind::Number],
    ),
    aimed(
        plugin::RELOAD,
        "Reload Plugin",
        &[Kind::Plugin, Kind::Number],
    ),
    aimed(SERVICE_LOGS, "Service Logs", &[Kind::Service]),
    aimed(SERVICE_RESTART, "Restart Service", &[Kind::Service]),
    aimed(SERVICE_STOP, "Stop Service", &[Kind::Service]),
    aimed(ANSWER_TRACE, "Show Answer Trace", &[Kind::Answer]),
    aimed(
        ANSWER_REWIND,
        "Go Back to Before This Answer",
        &[Kind::Answer],
    ),
    aimed(ANSWER_COPY, "Copy Answer as Text", &[Kind::Answer]),
    aimed(
        MESSAGE_FORK,
        "Fork from This Message",
        &[Kind::Message, Kind::Answer],
    ),
    aimed(MESSAGE_EDIT, "Edit and Send Again", &[Kind::Message]),
    aimed(MESSAGE_COPY, "Copy Message as Text", &[Kind::Message]),
    aimed(SETTING_COPY, "Copy Setting Key", &[Kind::Setting]),
    aimed(SETTING_RESET, "Reset Setting", &[Kind::Setting]),
    aimed(TAB_SPLIT_RIGHT, "Split Right", &[Kind::Pane, Kind::Tab]),
    aimed(TAB_SPLIT_DOWN, "Split Down", &[Kind::Pane, Kind::Tab]),
    aimed(
        TAB_PULL_OUT,
        "Pull Out as a Window",
        &[Kind::Pane, Kind::Tab],
    ),
    aimed(PANE_TO_WORK, "Move Pane to Work", &[Kind::Pane, Kind::Tab]),
    aimed(PANE_TO_SIDE, "Move Pane to Side", &[Kind::Pane, Kind::Tab]),
    aimed(
        PANE_TO_SHELF,
        "Move Pane to Shelf",
        &[Kind::Pane, Kind::Tab],
    ),
    aimed(TAB_KEEP, "Keep Tab", &[Kind::Pane, Kind::Tab]),
    aimed(
        TAB_KEEP_ACROSS,
        "Keep Tab Across Sessions",
        &[Kind::Pane, Kind::Tab],
    ),
    aimed(
        TAB_CLOSE_OTHERS,
        "Close Other Tabs",
        &[Kind::Pane, Kind::Tab],
    ),
    aimed(
        PANE_ALWAYS,
        "Always Open Pane Here",
        &[Kind::Pane, Kind::Tab],
    ),
    aimed(FRAME_OPEN, "Open This Line", &[Kind::StackFrame]),
    aimed(
        FRAME_EXPLAIN,
        "Explain How We Got Here",
        &[Kind::StackFrame],
    ),
    aimed(VARIABLE_WATCH, "Watch Variable", &[Kind::Variable]),
    aimed(VARIABLE_SET, "Where Is It Set", &[Kind::Variable]),
    aimed(ELEMENT_DESIGN, "Design This", &[Kind::Element]),
    aimed(
        ELEMENT_SOURCE,
        "Show the Code That Draws It",
        &[Kind::Element],
    ),
    aimed(SCREEN_SHOT, "Screenshot It", &[Kind::Screen]),
    aimed(SCREEN_MARK, "Mark It Up", &[Kind::Screen]),
];

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;
    use crate::command::table::{Commands, declared};

    #[test]
    fn every_item_the_menu_shows_has_a_command_row() {
        let table = Commands::new(declared());
        let fixed = TOP.iter().chain(ENDS.iter().copied().flatten());
        let middle = Kind::ALL.iter().flat_map(|kind| items(*kind));
        // Find, and what language help and a wire command do, are declared by the Code panel.
        let own = [FIND, lsp::OUTLINE, lsp::PROBLEMS, lsp::SYMBOLS];
        let files = FILE.iter().copied().flatten();
        let files = files.filter(|item| !own.contains(&item.command));
        let missing: Vec<&str> = fixed
            .chain(middle)
            .chain(files)
            .filter(|item| table.find(item.command).is_none())
            .map(|item| item.label)
            .collect();
        assert_eq!(missing, Vec::<&str>::new());
    }

    /// Dies with a finger's menu that is wordy again: its head names the thing, so a row need not.
    #[test]
    fn a_finger_reads_a_word_or_two_in_every_row() {
        let fixed = TOP.iter().chain(ENDS.iter().copied().flatten());
        let rows = fixed.chain(Kind::ALL.iter().flat_map(|kind| items(*kind)));
        let said = rows.map(|item| short(item.command).unwrap_or(item.label));
        let long: Vec<&str> = said.filter(|said| said.chars().count() > 20).collect();
        assert_eq!(long, Vec::<&str>::new());
    }

    /// The mockup's rows with nothing behind them: no command and no host's verb does one.
    const LEFT_OUT: [&str; 3] = [
        "Hand it to another agent",
        "Watch for this",
        "Open in a new pane",
    ];

    /// The mockup's own table of the lines menu (`data/context_menu.json`), item by item.
    #[test]
    fn the_lines_menu_reads_as_the_mockup_draws_it() -> Result<(), Box<dyn Error>> {
        let drawn: Value = serde_json::from_str(include_str!(
            "../../../../fixtures/mockup/data/context_menu.json"
        ))?;
        let rows = drawn
            .get("items")
            .and_then(Value::as_array)
            .ok_or("no items")?;
        let said: Vec<&str> = rows
            .iter()
            .filter(|row| row.get("type").and_then(Value::as_str) == Some("item"))
            .filter_map(|row| row.get("text").and_then(Value::as_str))
            .filter(|said| !LEFT_OUT.contains(said))
            .collect();
        let ends = ENDS.iter().copied().flatten();
        let ours: Vec<&str> = TOP
            .iter()
            .chain(items(Kind::Lines))
            .chain(ends)
            .map(|item| item.label)
            .collect();
        // One word an act: a file's own row says Revert too.
        let drawn_as = |said| match said {
            "Put these lines back as they were" => "Revert",
            said => said,
        };
        let said: Vec<&str> = said.into_iter().map(drawn_as).collect();
        assert_eq!(ours, said);
        let chips = drawn
            .get("chips")
            .and_then(Value::as_array)
            .ok_or("no chips")?;
        let chips: Vec<&str> = chips.iter().filter_map(Value::as_str).collect();
        let asked: Vec<&str> = ASKS.iter().filter_map(|id| question(*id)).collect();
        assert_eq!(chips, asked);
        let foot = rows
            .last()
            .and_then(|row| row.get("text"))
            .and_then(Value::as_str);
        assert_eq!(foot, Some(FOOTER));
        Ok(())
    }

    #[test]
    fn a_kind_with_no_items_of_its_own_has_an_empty_middle() {
        assert!(items(Kind::Comment).is_empty());
        assert_eq!(items(Kind::Approval), items(Kind::Command));
    }
}
