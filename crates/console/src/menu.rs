//! The right-click menu: what was clicked, the verbs it offers, and where each level draws.
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use yi_tui::colors::Theme;

use yi_tui::transcript::Said;
use yi_types::entry::Entry;

use crate::keys::{Action, Code, chord_for};
use crate::layout::PaneId;

pub enum Target {
    /// Invariant: the source and its entry are read when the menu opens, so a verb acts on what
    /// was clicked even when the transcript streams or clears under the open menu.
    Message {
        pane: PaneId,
        source: String,
        said: Said,
        entry: Option<Box<Entry>>,
    },
    Pane(PaneId),
    Session(usize),
    /// The project directories a new session can start in, as the sidebar lists them.
    NewSession(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Copy,
    CopyPlain,
    CopyJson,
    Quote,
    Rewind {
        files: bool,
    },
    Fork {
        at: bool,
    },
    Inspect,
    OpenWith(usize),
    Act(Action),
    CopyPath,
    Open,
    OpenBeside,
    Pin,
    /// Put the session on the focused chat's prompt.
    Attach,
    /// Start a session in the nth project directory of a `NewSession` menu.
    NewIn(usize),
}

#[derive(Clone)]
pub struct Item {
    pub label: String,
    pub hint: String,
    pub verb: Option<Verb>,
    /// Why an item that applies to this target cannot run now; one that never applies is absent.
    pub blocked: Option<&'static str>,
    pub children: Vec<Item>,
}

pub struct Level {
    pub items: Vec<Item>,
    pub cursor: usize,
    /// The first row drawn in a box with fewer rows than items.
    top: usize,
}

impl Level {
    fn new(items: Vec<Item>) -> Self {
        Self {
            items,
            cursor: 0,
            top: 0,
        }
    }

    /// The first row drawn in a box this high: the cursor's row is always one of them.
    fn first(&self, height: u16) -> usize {
        let rows = usize::from(height.saturating_sub(2)).max(1);
        let least = self.cursor.saturating_add(1).saturating_sub(rows);
        let last = self.items.len().saturating_sub(rows);
        self.top.max(least).min(self.cursor).min(last)
    }
}

pub struct Menu {
    pub target: Target,
    pub at: (u16, u16),
    pub levels: Vec<Level>,
}

fn item(label: &str, verb: Verb, hint: &str) -> Item {
    Item {
        label: label.to_owned(),
        hint: hint.to_owned(),
        verb: Some(verb),
        blocked: None,
        children: Vec::new(),
    }
}

pub struct Facts {
    pub cmd: bool,
    pub running: bool,
    /// The apps `open` in config.json names, in order; empty, there is no Open in.
    pub open: Vec<String>,
    pub last_pane: bool,
    /// The pane is a file's.
    pub file: bool,
    /// The file is read through a session, whose changes there are to show.
    pub owned: bool,
    pub zoomed: bool,
    pub pinned: bool,
    /// A language server helps with the file in the pane, and whether the folder is asked about.
    pub code: Option<bool>,
    /// The pane shows a review.
    pub review: bool,
}

pub fn items(target: &Target, facts: &Facts) -> Vec<Item> {
    let act = |label, action| item(label, Verb::Act(action), chord_for(action, facts.cmd));
    match target {
        Target::Message { said, entry, .. } => message_items(*said, entry.is_some(), facts),
        Target::Pane(_) => {
            let file = facts.file.then(|| file_items(facts)).into_iter().flatten();
            let review = facts
                .review
                .then(|| act("Comment on a line", Action::Comment));
            let pane = [
                Item {
                    blocked: facts.last_pane.then_some("last pane"),
                    ..act("Close pane", Action::ClosePane)
                },
                act(if facts.zoomed { "Unzoom" } else { "Zoom" }, Action::Zoom),
                act("Split right", Action::SplitRight),
                act("Split down", Action::SplitDown),
                act("New session in…", Action::NewElsewhere),
            ];
            // Over a file they only ask for a chat to be opened first.
            let lists = (!facts.file).then(|| act("Findings, trace and logs", Action::Records));
            file.chain(review).chain(pane).chain(lists).collect()
        }
        Target::NewSession(roots) => roots
            .iter()
            .enumerate()
            .map(|(at, root)| item(crate::render::short_path(root), Verb::NewIn(at), ""))
            .chain([act("A worktree or folder…", Action::NewElsewhere)])
            .collect(),
        Target::Session(_) => vec![
            item("Open", Verb::Open, "enter"),
            item("Open beside", Verb::OpenBeside, ""),
            item(
                if facts.pinned { "Unpin" } else { "Pin" },
                Verb::Pin,
                chord_for(Action::Pin, facts.cmd),
            ),
            item("Attach to the prompt", Verb::Attach, ""),
        ],
    }
}

fn file_items(facts: &Facts) -> Vec<Item> {
    let act = |(label, action): &(&str, Action)| {
        item(label, Verb::Act(*action), chord_for(*action, facts.cmd))
    };
    let trust = [
        (
            "Run this folder's code for more help",
            Action::Code(Code::Trust(true)),
        ),
        (
            "Keep this folder's code off",
            Action::Code(Code::Trust(false)),
        ),
    ];
    let file = [
        ("Find", Action::Find),
        ("History", Action::Timeline),
        ("Changes", Action::ToggleDiff),
    ];
    let help = [
        ("Outline", Action::Code(Code::Outline)),
        ("Problems", Action::Code(Code::Problems)),
        ("Go to symbol", Action::Code(Code::Symbols)),
        ("Restart", Action::Code(Code::Restart)),
    ];
    let line = [
        ("Show completions", Action::Code(Code::Complete)),
        ("Show what it is", Action::Code(Code::Explain)),
        ("Go to definition", Action::Code(Code::Definition)),
        ("Find references", Action::Code(Code::References)),
        ("Rename…", Action::Code(Code::Rename)),
        ("Quick fix…", Action::Code(Code::Fixes)),
        ("Format", Action::Code(Code::Format)),
    ];
    let helped = |_: &&(&str, Action)| facts.code.is_some();
    let owned = |row: &&(&str, Action)| facts.owned || row.1 != Action::ToggleDiff;
    // A folder's question comes first: its line says ⌥c answers it.
    let trust = trust.iter().filter(|_| facts.code == Some(true));
    let own = trust
        .chain(file.iter().filter(owned))
        .chain(help.iter().filter(helped))
        .map(act);
    let copy = item("Copy path", Verb::CopyPath, "");
    let line = line.iter().filter(helped).map(act);
    let who = act(&("Who wrote this line", Action::WhoWrote));
    own.chain([copy]).chain(line).chain([who]).collect()
}

fn parent(label: &str, children: Vec<Item>) -> Item {
    Item {
        label: label.to_owned(),
        hint: "▸".to_owned(),
        verb: None,
        blocked: None,
        children,
    }
}

fn message_items(said: Said, saved: bool, facts: &Facts) -> Vec<Item> {
    // A reply still streaming is saved when its turn ends; one that never matches stays found
    // by nothing, and saying "not saved yet" forever would be a lie.
    let missing = if facts.running {
        "not saved yet"
    } else {
        "not found in the ledger"
    };
    let unsaved = (!saved).then_some(missing);
    let ledger = |label, verb| Item {
        blocked: unsaved,
        ..item(label, verb, "")
    };
    let mut items = vec![
        item("Copy", Verb::Copy, ""),
        parent(
            "Copy as",
            vec![
                item("Plain text", Verb::CopyPlain, ""),
                ledger("Raw JSON", Verb::CopyJson),
            ],
        ),
        item("Quote", Verb::Quote, ""),
    ];
    let rewind = |label, files| Item {
        blocked: unsaved.or(facts.running.then_some("wait for the turn to end")),
        ..item(label, Verb::Rewind { files }, "")
    };
    match said {
        Said::User => {
            items.push(ledger("Re-ask from here", Verb::Fork { at: false }));
            items.push(parent(
                "Rewind to here",
                vec![
                    rewind("Conversation", false),
                    rewind("Conversation and files", true),
                ],
            ));
        }
        Said::Assistant => items.push(ledger("Fork here", Verb::Fork { at: true })),
        Said::Thought => {}
    }
    if !facts.open.is_empty() {
        let apps = facts.open.iter().enumerate();
        items.push(parent(
            "Open in",
            apps.map(|(at, name)| item(name, Verb::OpenWith(at), ""))
                .collect(),
        ));
    }
    items.push(ledger("Inspect", Verb::Inspect));
    items
}

impl Menu {
    pub fn new(target: Target, at: (u16, u16), facts: &Facts) -> Self {
        let items = items(&target, facts);
        Self {
            target,
            at,
            levels: vec![Level::new(items)],
        }
    }

    pub fn current(&self) -> Option<&Item> {
        let level = self.levels.last()?;
        level.items.get(level.cursor)
    }

    pub fn descend(&mut self) -> bool {
        let Some(items) = self.current().map(|item| item.children.clone()) else {
            return false;
        };
        let opened = !items.is_empty();
        if opened {
            self.levels.push(Level::new(items));
        }
        opened
    }

    pub fn step(&mut self, down: bool) {
        if let Some(level) = self.levels.last_mut() {
            let count = level.items.len().max(1);
            level.cursor = if down {
                level.cursor.saturating_add(1) % count
            } else {
                level
                    .cursor
                    .checked_sub(1)
                    .unwrap_or(count.saturating_sub(1))
            };
        }
    }

    /// Keeps what the boxes last drawn show in place until the cursor leaves it.
    pub fn keep(&mut self, rects: &[Rect]) {
        for (level, rect) in self.levels.iter_mut().zip(rects) {
            level.top = level.first(rect.height);
        }
    }

    pub fn point(&mut self, depth: usize, row: usize) -> bool {
        let deeper = self.levels.len() != depth.saturating_add(1);
        let Some(level) = self.levels.get_mut(depth) else {
            return false;
        };
        if row >= level.items.len() {
            return false;
        }
        let moved = level.cursor != row || deeper;
        level.cursor = row;
        self.levels.truncate(depth.saturating_add(1));
        moved
    }
}

fn shown_hint(item: &Item) -> &str {
    item.blocked.unwrap_or(&item.hint)
}

fn size(items: &[Item]) -> (u16, u16) {
    let label = items.iter().map(|item| item.label.chars().count()).max();
    let hint = items
        .iter()
        .map(|item| shown_hint(item).chars().count())
        .max();
    let width = label
        .unwrap_or(0)
        .saturating_add(hint.unwrap_or(0))
        .saturating_add(6);
    let height = items.len().saturating_add(2);
    (
        u16::try_from(width).unwrap_or(u16::MAX),
        u16::try_from(height).unwrap_or(u16::MAX),
    )
}

/// Each level's box on `screen`: the first at the click, a submenu beside its parent's row,
/// flipped left where the right edge would cut it.
pub fn rects(menu: &Menu, screen: Rect) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    for (depth, level) in menu.levels.iter().enumerate() {
        let (width, height) = size(&level.items);
        let (width, height) = (width.min(screen.width), height.min(screen.height));
        let (x, y) = match (out.last(), depth.checked_sub(1)) {
            (Some(parent), Some(up)) => {
                let cursor = menu.levels.get(up).map_or(0, |level| {
                    level.cursor.saturating_sub(level.first(parent.height))
                });
                let row = parent.y.saturating_add(u16::try_from(cursor).unwrap_or(0));
                if parent.right().saturating_add(width) <= screen.right() {
                    (parent.right(), row)
                } else {
                    (parent.x.saturating_sub(width), row)
                }
            }
            _ => menu.at,
        };
        let x = x.min(screen.right().saturating_sub(width)).max(screen.x);
        let y = y.min(screen.bottom().saturating_sub(height)).max(screen.y);
        out.push(Rect::new(x, y, width, height));
    }
    out
}

pub fn hit(menu: &Menu, rects: &[Rect], x: u16, y: u16) -> Option<(usize, Option<usize>)> {
    let (depth, rect) = rects
        .iter()
        .enumerate()
        .rev()
        .find(|(_, rect)| rect.contains(Position::new(x, y)))?;
    let row = y.checked_sub(rect.y.saturating_add(1)).map(usize::from);
    let row = row.filter(|row| *row < usize::from(rect.height.saturating_sub(2)));
    let row = row.zip(menu.levels.get(depth)).and_then(|(row, level)| {
        let row = row.saturating_add(level.first(rect.height));
        (row < level.items.len()).then_some(row)
    });
    Some((depth, row))
}

pub fn render(menu: &Menu, rects: &[Rect], frame: &mut Frame<'_>, theme: &Theme) {
    for (level, rect) in menu.levels.iter().zip(rects) {
        frame.render_widget(Clear, *rect);
        let first = level.first(rect.height);
        let rows = usize::from(rect.height.saturating_sub(2));
        let under = (level.items.len()).saturating_sub(first.saturating_add(rows));
        let more = |arrow: &str, rows: usize| match rows {
            0 => String::new(),
            _ => format!(" {arrow} {rows} more "),
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(theme.muted_style())
            .title_top(more("↑", first))
            .title_bottom(more("↓", under))
            .style(Style::default().bg(theme.selection_bg()));
        let label_width = level
            .items
            .iter()
            .map(|item| item.label.chars().count())
            .max()
            .unwrap_or(0);
        let inner = usize::from(rect.width.saturating_sub(2));
        let lines: Vec<Line<'static>> = level
            .items
            .iter()
            .enumerate()
            .skip(first)
            .map(|(row, item)| {
                let hint = shown_hint(item);
                let pad = inner
                    .saturating_sub(label_width)
                    .saturating_sub(hint.chars().count())
                    .saturating_sub(2);
                let text = format!(" {:<label_width$}{} {hint}", item.label, " ".repeat(pad));
                let base = if item.blocked.is_some() {
                    theme.dim_style()
                } else {
                    Style::default().fg(theme.text)
                };
                let style = if row == level.cursor {
                    base.add_modifier(Modifier::REVERSED)
                } else {
                    base
                };
                Line::from(Span::styled(text, style))
            })
            .collect();
        frame.render_widget(Paragraph::new(lines).block(block), *rect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            cmd: false,
            running: false,
            open: Vec::new(),
            last_pane: false,
            file: false,
            owned: true,
            zoomed: false,
            pinned: false,
            code: None,
            review: false,
        }
    }

    /// Dies with a file's menu that has other words here than on the Mac and the phone, a row that
    /// asks a language server where none reads the file, or a file's row on a chat's pane.
    #[test]
    fn a_files_menu_has_the_words_the_other_apps_have() {
        let pane = crate::layout::PaneIds::default().allocate();
        let rows = |file, code| {
            let facts = Facts {
                file,
                code,
                ..facts()
            };
            let items = items(&Target::Pane(pane), &facts).into_iter();
            items.map(|item| item.label).collect::<Vec<_>>()
        };
        let none = ["Find", "History", "Changes", "Copy path"];
        assert_eq!(
            rows(true, None).get(..4),
            Some(&none.map(str::to_owned)[..])
        );
        let helped = [
            "Find",
            "History",
            "Changes",
            "Outline",
            "Problems",
            "Go to symbol",
            "Restart",
            "Copy path",
        ];
        assert_eq!(
            rows(true, Some(false)).get(..8),
            Some(&helped.map(str::to_owned)[..])
        );
        assert_eq!(
            rows(false, None).first().map(String::as_str),
            Some("Close pane")
        );
        let lone = Facts {
            file: true,
            owned: false,
            ..facts()
        };
        let lone = items(&Target::Pane(pane), &lone);
        assert!(lone.iter().all(|item| item.label != "Changes"));
    }

    /// Dies with the cursor on a row nobody sees, rows cut with no word of them, or a press that
    /// takes another row than the one under it.
    #[test]
    fn a_menu_taller_than_the_screen_scrolls_to_its_cursor_and_says_what_is_cut()
    -> Result<(), Box<dyn std::error::Error>> {
        let pane = crate::layout::PaneIds::default().allocate();
        let facts = Facts {
            file: true,
            code: Some(true),
            ..facts()
        };
        let mut menu = Menu::new(Target::Pane(pane), (4, 2), &facts);
        let labels: Vec<String> = (menu.levels.iter())
            .flat_map(|level| level.items.iter().map(|item| item.label.clone()))
            .collect();
        let count = labels.len();
        let wide = labels.iter().map(|label| label.chars().count()).max();
        let is_whole = |row: &String, label: &str| {
            let cells = row.chars().skip(6).take(wide.unwrap_or(0));
            cells.collect::<String>().trim_end() == label
        };
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        for height in [20_u16, 16, 8] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, height))?;
            // Up from the first row goes to the last, and up again through every row.
            for turn in 0..=count {
                let mut boxes = Vec::new();
                terminal.draw(|frame| {
                    boxes = rects(&menu, frame.area());
                    render(&menu, &boxes, frame, &theme);
                })?;
                menu.keep(&boxes);
                let buffer = terminal.backend().buffer();
                let rows: Vec<String> = (0..height)
                    .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect())
                    .collect();
                let on = menu.current().ok_or("no row")?.label.clone();
                let y = (rows.iter().position(|row| is_whole(row, &on)))
                    .ok_or_else(|| format!("{turn}: {on} is not shown in {rows:#?}"))?;
                let cell = (10, u16::try_from(y)?);
                assert!(buffer[cell].modifier.contains(Modifier::REVERSED), "{on}");
                let hit = hit(&menu, &boxes, 10, cell.1);
                let cursor = labels.iter().position(|label| *label == on);
                assert_eq!(hit, Some((0, cursor)), "{on}");
                let seen = |label: &&String| rows.iter().any(|row| is_whole(row, label));
                let shown = labels.iter().filter(seen).count();
                let said = |arrow: &str| -> usize {
                    let row = rows.iter().find_map(|row| row.split_once(arrow));
                    let said = row.and_then(|(_, rest)| rest.trim().split(' ').next());
                    said.and_then(|n| n.parse().ok()).unwrap_or(0)
                };
                let cut = said("\u{2191} ") + said("\u{2193} ");
                assert_eq!(shown + cut, count, "{height}, {turn}: {rows:#?}");
                assert!(cut > 0, "nothing was cut at {height}");
                let last = boxes.first().ok_or("no box")?;
                let edge = super::hit(&menu, &boxes, 10, last.bottom() - 1);
                assert_eq!(edge, Some((0, None)), "the frame is no row");
                menu.step(false);
            }
        }
        Ok(())
    }

    #[test]
    fn a_submenu_flips_left_where_the_right_edge_would_cut_it() -> Result<(), String> {
        let target = Target::Message {
            pane: crate::layout::PaneIds::default().allocate(),
            source: "hi".to_owned(),
            said: Said::Assistant,
            entry: None,
        };
        let mut menu = Menu::new(target, (70, 3), &facts());
        menu.point(0, 1);
        assert!(menu.descend());
        let screen = Rect::new(0, 0, 80, 24);
        let boxes = rects(&menu, screen);
        let (Some(root), Some(sub)) = (boxes.first(), boxes.get(1)) else {
            return Err(format!("two levels drew {boxes:?}"));
        };
        assert!(root.right() <= screen.right());
        assert_eq!(
            sub.right(),
            root.x,
            "the submenu sits flush left of its parent"
        );
        assert_eq!(
            sub.y,
            root.y.saturating_add(1),
            "its first row beside Copy as"
        );
        Ok(())
    }

    /// A reply still streaming has no entry and a running turn cannot rewind: both stay on
    /// the menu, greyed with the reason, rather than vanishing.
    #[test]
    fn ledger_verbs_grey_with_their_reason() -> Result<(), String> {
        let pane = crate::layout::PaneIds::default().allocate();
        let prompt = Target::Message {
            pane,
            source: "go".to_owned(),
            said: Said::User,
            entry: None,
        };
        let running = Facts {
            running: true,
            ..facts()
        };
        let menu = Menu::new(prompt, (0, 0), &running);
        let items = &menu.levels.first().ok_or("no level")?.items;
        let reason = |label: &str| {
            items
                .iter()
                .find(|item| item.label == label)
                .and_then(|item| item.blocked)
        };
        assert_eq!(reason("Re-ask from here"), Some("not saved yet"));
        assert_eq!(reason("Inspect"), Some("not saved yet"));
        let rewind = items
            .iter()
            .find(|item| item.label == "Rewind to here")
            .ok_or("no rewind")?;
        assert!(
            rewind
                .children
                .iter()
                .all(|child| child.blocked == Some("not saved yet"))
        );
        assert_eq!(reason("Copy"), None, "copy needs no ledger");
        let saved: Entry =
            serde_json::from_value(serde_json::json!({"type": "message", "id": "e1",
            "parentId": null, "timestamp": 0, "seq": 1,
            "message": {"role": "user", "content": "go", "timestamp": 0}}))
            .map_err(|error| error.to_string())?;
        let prompt = Target::Message {
            pane,
            source: "go".to_owned(),
            said: Said::User,
            entry: Some(Box::new(saved)),
        };
        let menu = Menu::new(prompt, (0, 0), &running);
        let items = &menu.levels.first().ok_or("no level")?.items;
        let rewind = items
            .iter()
            .find(|item| item.label == "Rewind to here")
            .ok_or("no rewind")?;
        assert!(
            rewind
                .children
                .iter()
                .all(|child| child.blocked == Some("wait for the turn to end"))
        );
        assert!(
            items
                .iter()
                .all(|item| item.label == "Rewind to here" || item.blocked.is_none())
        );
        Ok(())
    }
}
