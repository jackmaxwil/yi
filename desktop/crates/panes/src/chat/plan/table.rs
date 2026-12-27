//! The frame the spec and the TODO list share: a title with its count over a framed table of one
//! line columns, drawn as the agents table is. Only a row that failed or asks is filled.

use rune::{Color, Cursor, El, Icon, TextStyle, col, row, spacer, text};
use yd_core::ids::PaneId;
use yd_core::tokens::{Rgba, Tokens};
use yd_ui::kit::button::finger;
use yd_ui::line_icon;
use yd_ui::theme::look::{BODY, LABEL, colour};
use yd_ui::theme::scale::{DETAIL, LINE_MENU, SOFT, line_hit, touch};
use yd_ui::win::Win;

use super::rows::{ASK, BOLD, CHECK, CROSS, PLAY, RING, mark};
use crate::chat::pane::chat_mut;
use crate::chat::waits::CLOCK;
use crate::chat::work::chevron;

pub(super) static AGAIN: Icon =
    line_icon!("again", r#"<path d="M20 12a8 8 0 1 1-2.6-5.9M20 4v5h-5"/>"#);

const MARK: f32 = 26.0;
const NUMBER: f32 = 36.0;
const TIME: f32 = 62.0;
const FIGURES: TextStyle = BODY.features("'tnum' 1");

/// How a row stands, which picks its mark, its weight and its fill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    Passed,
    Failed,
    Asks,
    Running,
    Waits,
    Stale,
    Open,
}

impl Look {
    pub fn mark(self, tokens: &Tokens) -> El {
        match self {
            Self::Passed => mark(&CHECK, tokens.ok),
            Self::Failed => mark(&CROSS, tokens.bad),
            Self::Asks => mark(&ASK, tokens.fg),
            Self::Running => mark(&PLAY, tokens.accent),
            Self::Waits => mark(&CLOCK, tokens.dim),
            Self::Stale => mark(&AGAIN, tokens.dim),
            Self::Open => mark(&RING, tokens.dim),
        }
    }

    /// The row the reader is to look at.
    pub fn bold(self) -> bool {
        matches!(self, Self::Failed | Self::Asks | Self::Running)
    }
}

/// One column of a table: what it holds decides its width, so a row's cells sit under the header's.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Column {
    Mark,
    Number,
    /// Words, which share what the other columns leave.
    Words,
    Side,
}

/// What both tables are drawn from.
#[derive(Clone, Copy)]
pub(super) struct Sheet<'a> {
    /// What every key of the table starts with.
    pub key: &'a str,
    pub pane: PaneId,
    pub tokens: &'a Tokens,
    /// Rows and tables the reader pressed, by key.
    pub pressed: &'a [String],
}

impl Sheet<'_> {
    fn line(&self) -> Color {
        colour(LINE_MENU.of(self.tokens))
    }

    /// A finger's window: no header, no number column, and rows a finger can hit.
    pub fn narrow(&self) -> bool {
        touch(self.tokens)
    }

    pub fn words(&self, words: impl Into<String>, bold: bool, ink: Rgba) -> El {
        text(words.into())
            .font(if bold { BOLD } else { BODY })
            .color(colour(ink))
            .wrap()
            .grow(1.0)
            .min_w(0.0)
    }

    pub fn figures(&self, words: impl Into<String>) -> El {
        text(words.into())
            .font(FIGURES)
            .color(colour(self.tokens.dim))
    }

    fn cell(&self, column: Column, last: bool, inner: El) -> El {
        let narrow = self.narrow();
        let cell = match column {
            Column::Mark => row().w(MARK).min_w(MARK).justify_center(),
            Column::Number => row().w(NUMBER).min_w(NUMBER).px(9.0),
            Column::Words => row().w(0.0).min_w(0.0).grow(1.0).px(9.0),
            Column::Side => row().w(TIME).min_w(TIME).px(9.0).justify_end(),
        };
        // A phone draws one line, beside the marks.
        let edged = !last && (!narrow || column == Column::Mark);
        cell.py(if narrow { 8.0 } else { 4.0 })
            .border_sides([0.0, f32::from(u8::from(edged)), 0.0, 0.0], self.line())
            .child(inner)
    }

    /// The cells of one row, filled when `look` needs the reader.
    pub fn row(&self, key: String, look: Look, cells: Vec<(Column, El)>) -> El {
        let last = cells.len().saturating_sub(1);
        let cells: Vec<El> = cells
            .into_iter()
            .enumerate()
            .map(|(at, (column, inner))| self.cell(column, at == last, inner))
            .collect();
        let row = row().key(key).w_full().children(cells);
        match look {
            Look::Failed => row.fill(colour(self.tokens.bad.alpha(0.13))),
            Look::Asks => row.fill(colour(SOFT.of(self.tokens))),
            _ => row,
        }
    }

    /// `row`, which a press opens and closes again under `held`.
    pub fn pressable(&self, row: El, held: String, name: &str) -> El {
        let open = self.pressed.contains(&held);
        let pane = self.pane;
        finger(row, self.tokens)
            .cursor(Cursor::Pointer)
            .label(format!("{} {name}", if open { "Close" } else { "Open" }))
            .on_background_press(move |win: &mut Win, _: &mut rune::Tx| press(win, pane, &held))
    }

    pub fn frame(&self, header: Option<&[(Column, &str)]>, rows: Vec<El>) -> El {
        let header = header.filter(|_| !self.narrow()).map(|titles| {
            let last = titles.len().saturating_sub(1);
            let cells = titles.iter().enumerate().map(|(at, (column, title))| {
                let words = text((*title).to_owned()).font(LABEL);
                self.cell(*column, at == last, words.color(colour(self.tokens.dim)))
            });
            row()
                .key(format!("{}.table-header", self.key))
                .w_full()
                .border_sides([0.0, 0.0, 1.0, 0.0], self.line())
                .children(cells)
        });
        col()
            .key(format!("{}.frame", self.key))
            .w_full()
            .radius(6.0)
            .clip_rounded(6.0)
            .fill(colour(DETAIL.of(self.tokens)))
            .border(1.0, self.line())
            .children(header)
            .children(rows)
    }

    /// `Spec 3/4` or `TODO 7/8`, then what stands at the right.
    fn title(&self, word: &str, count: (usize, usize)) -> [El; 2] {
        let (done, of) = count;
        let count = text(format!("{done}/{of}")).font(FIGURES);
        [
            text(word.to_owned())
                .font(BOLD)
                .color(colour(self.tokens.fg)),
            count.color(colour(self.tokens.dim)),
        ]
    }

    /// A table under its title; once everything in it is done, one framed line a press opens.
    pub fn whole(
        &self,
        (word, count): (&str, (usize, usize)),
        time: Option<String>,
        done: bool,
        table: impl FnOnce() -> El,
    ) -> El {
        let key = self.key;
        let time = time.map(|time| self.figures(time).key(format!("{key}.clock")));
        let held = format!("{key}.whole");
        let open = !done || self.pressed.contains(&held);
        let title = row().w_full().gap(6.0).center_y();
        let title = title
            .children(done.then(|| Look::Passed.mark(self.tokens)))
            .children(self.title(word, count))
            .child(spacer())
            .children(time)
            .children(done.then(|| chevron(self.tokens, open)));
        let title = title.key(format!("{key}.title"));
        if !done {
            let title = title.h(24.0);
            return col().key(key).w_full().pb(6.0).child(title).child(table());
        }
        let title = self.pressable(title.px(7.0).py(5.0), held, word);
        if open {
            return col().key(key).w_full().child(title).child(table());
        }
        let framed = row().w_full().radius(6.0).clip_rounded(6.0);
        let framed = framed
            .fill(colour(DETAIL.of(self.tokens)))
            .border(1.0, self.line());
        col().key(key).w_full().child(framed.child(title))
    }

    /// The line over the reply box: the title, a bead a row, and the row to look at. A press
    /// opens the table under it.
    pub fn resting(
        &self,
        (word, count): (&str, (usize, usize)),
        beads: Vec<Look>,
        first: Option<(Look, String)>,
        table: impl FnOnce() -> El,
    ) -> El {
        let (tokens, key) = (self.tokens, self.key);
        let held = format!("{key}.open");
        let open = self.pressed.contains(&held);
        let shown = !self.narrow() && beads.len() <= super::BEADS_MAX;
        let beads = shown.then(|| {
            let beads = beads.into_iter().map(|look| bead(tokens, look));
            row()
                .key(format!("{key}.beads"))
                .gap(3.0)
                .center_y()
                .children(beads)
        });
        let first = first.map(|(look, words)| {
            row()
                .gap(6.0)
                .center_y()
                .grow(1.0)
                .min_w(0.0)
                .child(look.mark(tokens))
                .child(
                    text(words)
                        .key(format!("{key}.first"))
                        .font(BODY)
                        .color(colour(tokens.fg))
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                )
        });
        let pane = self.pane;
        let line = row()
            .key(format!("{key}.line"))
            .w_full()
            .h(line_hit(tokens).max(18.0))
            .gap(6.0)
            .center_y()
            .cursor(Cursor::Pointer)
            .label(format!("{} {word}", if open { "Close" } else { "Open" }))
            .child(chevron(tokens, open))
            .children(self.title(word, count))
            .children(beads)
            .children(first)
            .on_press(move |win: &mut Win| press(win, pane, &held));
        let table = open.then(|| {
            // Half a phone at the most: past it the table scrolls and the reply box stays.
            let table = col().w_full().child(table());
            col()
                .key(format!("{key}.sheet"))
                .w_full()
                .max_h(320.0)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .child(table)
        });
        col().key(key).w_full().gap(2.0).child(line).children(table)
    }
}

fn bead(tokens: &Tokens, look: Look) -> El {
    let bead = rune::el().size(7.0, 7.0).radius(3.5);
    match look {
        Look::Passed => bead.fill(colour(tokens.ok)),
        Look::Failed => bead.fill(colour(tokens.bad)),
        Look::Running => bead.fill(colour(tokens.accent)),
        Look::Asks => bead.fill(colour(tokens.need)),
        Look::Waits | Look::Stale | Look::Open => bead.border(1.2, colour(tokens.faint)),
    }
}

fn press(win: &mut Win, pane: PaneId, held: &str) {
    chat_mut(win, pane, |chat| {
        // A line over the reply box is apart from the conversation, which goes on following
        // its newest line: its keys are kept in a list of their own.
        let pressed = match held.contains(".rest.") {
            true => &mut chat.resting,
            false => &mut chat.plans,
        };
        match pressed.iter().position(|open| open == held) {
            Some(at) => {
                pressed.remove(at);
            }
            None => pressed.push(held.to_owned()),
        }
    });
}
