//! The lines found, under the file each is in: ticks, the match struck and its replacement
//! beside it, or under it where a phone is too narrow for both.

use std::borrow::Cow;

use rune::{Cursor, El, GrowthSpec, Icon, Key, KeyEvent, ScrollSpec, Span, Tx, col, rich, row};
use rune::{spacer, text};
use yd_core::ids::PaneId;
use yd_core::reduce::searches::{Finder, Piece, SearchAct, SearchFile, SearchHit, Tick};
use yd_core::tokens::Tokens;
use yd_ui::a11y;
use yd_ui::kit::button::finger;
use yd_ui::kit::icons::glyph;
use yd_ui::line_icon;
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{CODE_LINE, META, NONE, colour};
use yd_ui::theme::scale::{
    CODE_MATCH, FILE_HEAD, LINE_TREE, ON_ACCENT, RADIUS_BADGE, code_line, soft_edges,
};
use yd_ui::win::{Hub, Win};

use super::{State, act, finder_of, look, phone};

static CHECK: Icon = line_icon!("check", r#"<path d="M5 12.5l4.5 4.5L19 7"/>"#);
static DASH: Icon = line_icon!("dash", r#"<path d="M6 12h12"/>"#);

/// How strong the red under a match and the green under its replacement are.
const MARK: f32 = 0.22;

/// What one row shows, by its place in what was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    File(usize),
    Hit(usize, usize),
    Cut(usize),
}

fn items(finder: &Finder) -> Vec<Item> {
    let mut items = Vec::new();
    for (at, file) in finder.files().iter().enumerate() {
        items.push(Item::File(at));
        items.extend((0..file.hits.len()).map(|hit| Item::Hit(at, hit)));
    }
    items.extend((0..finder.cut().len()).map(Item::Cut));
    items
}

struct Rows {
    pane: PaneId,
    key: String,
    items: Vec<Item>,
}

pub(super) fn list(pane: &PaneCx<'_>, key: &str, finder: &Finder) -> El {
    let tokens = pane.tokens();
    let rows = std::rc::Rc::new(Rows {
        pane: pane.pane,
        key: key.to_owned(),
        items: items(finder),
    });
    let (keyed, built) = (rows.clone(), rows.clone());
    let stack = col()
        .key(format!("{key}.stack"))
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            rows.items.len(),
            tokens.row,
            move |win: &Win, at| Cow::Owned(keyed.key_at(win, at)),
            move |win: &Win, at| built.row_at(win, at),
        );
    let scroll = a11y::list(col(), "Lines found")
        .key(format!("{key}.rows"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(stack);
    soft_edges(tokens, scroll)
}

impl Rows {
    fn read<R>(
        &self,
        win: &Win,
        at: usize,
        show: impl FnOnce(&Hub, &Finder, Item) -> R,
    ) -> Option<R> {
        let hub = win.hub.try_borrow().ok()?;
        let finder = finder_of(&hub, self.pane)?;
        Some(show(&hub, finder, *self.items.get(at)?))
    }

    fn key_at(&self, win: &Win, at: usize) -> String {
        let key = self.read(win, at, |_, finder, item| match item {
            Item::File(file) => Some(format!(
                "{}.file.{}",
                self.key,
                finder.files().get(file)?.path
            )),
            Item::Hit(file, hit) => {
                let file = finder.files().get(file)?;
                Some(hit_key(&self.key, &file.path, file.hits.get(hit)?.line))
            }
            Item::Cut(cut) => Some(format!("{}.cut.{cut}", self.key)),
        });
        key.flatten()
            .unwrap_or_else(|| format!("{}.gone.{at}", self.key))
    }

    fn row_at(&self, win: &Win, at: usize) -> El {
        let drawn = self.read(win, at, |hub, finder, item| {
            let tokens = &hub.model.tokens;
            match item {
                Item::File(file) => Some(self.file(tokens, finder, finder.files().get(file)?)),
                Item::Hit(at, hit) => {
                    let file = finder.files().get(at)?;
                    let picked = hub.panes.get::<State>(Some(self.pane));
                    let picked = picked.and_then(|state| state.picked.as_ref());
                    let hit = file.hits.get(hit)?;
                    let on =
                        picked.is_some_and(|(path, line)| *path == file.path && *line == hit.line);
                    Some(self.hit(tokens, finder, file, hit, on))
                }
                Item::Cut(cut) => {
                    let words = text(finder.cut().get(cut)?.as_str());
                    let words = words.font(META).color(colour(tokens.faint)).wrap();
                    Some(row().w_full().px(tokens.gutter).py(4.0).child(words))
                }
            }
        });
        drawn.flatten().unwrap_or_else(col)
    }

    fn file(&self, tokens: &Tokens, finder: &Finder, file: &SearchFile) -> El {
        let key = format!("{}.file.{}", self.key, file.path);
        let (pane, path) = (self.pane, file.path.clone());
        let tick = self.tick(tokens, &key, finder.tick(file), &file.path, None);
        let line = file_line(tokens, finder, file, tick).key(key);
        a11y::item(line, tokens, false)
            .label(file.path.clone())
            .cursor(Cursor::Pointer)
            .on_press(move |win: &mut Win| {
                act(win, pane, SearchAct::Toggle(path.clone(), None));
            })
    }

    fn hit(
        &self,
        tokens: &Tokens,
        finder: &Finder,
        file: &SearchFile,
        hit: &SearchHit,
        on: bool,
    ) -> El {
        let key = hit_key(&self.key, &file.path, hit.line);
        let kept = finder.keeps(&file.path, hit.line);
        let tick = if kept { Tick::All } else { Tick::None };
        let tick = self.tick(tokens, &key, tick, &file.path, Some(hit.line));
        let (pane, path, at) = (self.pane, file.path.clone(), hit.line);
        let line = hit_line(tokens, hit, kept, on, tick).key(key);
        let (keys, toggled) = (path.clone(), at);
        a11y::item(line, tokens, on)
            .label(format!("Line {at}: {}", hit.text))
            .cursor(Cursor::Pointer)
            .on_key(move |win: &mut Win, event: &KeyEvent, _: &mut Tx| {
                let held = event.mods.cmd || event.mods.ctrl || event.mods.alt;
                let does = match &event.key {
                    Key::Text(_) if held => return false,
                    Key::Text(typed) if typed == " " => {
                        SearchAct::Toggle(keys.clone(), Some(toggled))
                    }
                    Key::Enter if event.mods.cmd => SearchAct::Replace,
                    _ => return false,
                };
                act(win, pane, does);
                true
            })
            .on_press(move |win: &mut Win, tx: &mut Tx| look(win, tx, pane, &path, at))
    }

    /// The box that keeps or drops a line, or a whole file with none named.
    fn tick(&self, tokens: &Tokens, key: &str, tick: Tick, path: &str, line: Option<usize>) -> El {
        let (on, square) = (tick != Tick::None, square(tokens, tick));
        let (pane, path) = (self.pane, path.to_owned());
        let name = match (line, on) {
            (Some(line), true) => format!("Leave line {line} out"),
            (Some(line), false) => format!("Keep line {line}"),
            (None, true) => format!("Leave {path} out"),
            (None, false) => format!("Keep {path}"),
        };
        let hit = row()
            .key(format!("{key}.tick"))
            .role("checkbox")
            .label(name)
            .center_y()
            .cursor(Cursor::Pointer)
            .child(square)
            .on_press(move |win: &mut Win| {
                act(win, pane, SearchAct::Toggle(path.clone(), line));
            });
        finger(hit, tokens)
    }
}

pub(super) fn hit_key(key: &str, path: &str, line: usize) -> String {
    format!("{key}.hit.{path}:{line}")
}

/// The box of a line or a file that can be left out.
pub(crate) fn square(tokens: &Tokens, tick: Tick) -> El {
    let drawing = match tick {
        Tick::All => Some(&CHECK),
        Tick::Some => Some(&DASH),
        Tick::None => None,
    };
    let (fill, edge) = match drawing {
        Some(_) => (tokens.accent, tokens.accent),
        None => (NONE, LINE_TREE.of(tokens)),
    };
    row()
        .size(13.0, 13.0)
        .center()
        .radius(RADIUS_BADGE.of(tokens))
        .fill(colour(fill))
        .border(1.0, colour(edge))
        .children(drawing.map(|drawing| glyph(drawing, 9.0, ON_ACCENT.of(tokens))))
}

/// A file over its lines, behind its box `tick`: here, and over a change of several files.
pub(crate) fn file_line(tokens: &Tokens, finder: &Finder, file: &SearchFile, tick: El) -> El {
    let short = phone(tokens);
    let count: usize = file.hits.iter().map(|hit| hit.ranges.len()).sum();
    let count = text(count.to_string())
        .font(META)
        .color(colour(tokens.faint));
    let changed = finder.changed_since(&file.path);
    let state = match (changed, file.unsaved, short) {
        (true, ..) => Some("changed · tick again"),
        (false, true, true) => Some("unsaved text"),
        (false, true, false) => Some("unsaved text included"),
        (false, false, _) => None,
    };
    let ink = if changed { tokens.warn } else { tokens.faint };
    let state = state.map(|words| text(words).font(META).color(colour(ink)));
    let name = text(file.path.as_str())
        .font(CODE_LINE)
        .color(colour(tokens.fg))
        .truncate()
        .min_w(0.0)
        .shrink();
    let line = row()
        .w_full()
        .min_h(tokens.row)
        .px(tokens.gutter)
        .gap(6.0)
        .center_y()
        .fill(colour(FILE_HEAD.of(tokens)))
        .child(tick)
        .child(name);
    let line = match short {
        true => line.child(spacer()).children(state),
        false => line.children(state).child(spacer()),
    };
    line.child(count)
}

/// A line of a file as it is, and what it becomes where it is `kept`, behind its box `tick`.
pub(crate) fn hit_line(tokens: &Tokens, hit: &SearchHit, kept: bool, on: bool, tick: El) -> El {
    let number = text(hit.line.to_string())
        .font(code_line(tokens))
        .color(colour(tokens.faint));
    let pieces = hit.pieces();
    let swaps = kept && pieces.iter().any(|piece| matches!(piece, Piece::Put(_)));
    let ink = if on || kept { tokens.fg } else { tokens.dim };
    let words = match (swaps, phone(tokens)) {
        (false, _) => shown(tokens, &pieces, Shown::Found).color(colour(ink)),
        (true, false) => shown(tokens, &pieces, Shown::Both).color(colour(ink)),
        (true, true) => col()
            .child(shown(tokens, &pieces, Shown::Before).color(colour(tokens.faint)))
            .child(shown(tokens, &pieces, Shown::After).color(colour(ink))),
    };
    let cut = hit.cut.as_deref().map(|cut| {
        let cut = text(cut.to_owned()).font(META).color(colour(tokens.faint));
        cut.truncate().min_w(0.0)
    });
    let line = row()
        .w_full()
        .min_h(tokens.row)
        .pl(tokens.gutter + 14.0)
        .pr(tokens.gutter)
        .gap(7.0)
        .center_y()
        .fill(colour(if on { tokens.selected } else { NONE }))
        .child(tick)
        .child(row().w(26.0).justify_end().child(number))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .py(2.0)
                .child(words)
                .children(cut),
        );
    if kept { line } else { line.opacity(0.55) }
}

/// Which of a line's two readings is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// As it is, its matches lit.
    Found,
    /// Each match struck, what it becomes after it.
    Both,
    Before,
    After,
}

fn shown(tokens: &Tokens, pieces: &[Piece<'_>], shown: Shown) -> El {
    let mut words = String::new();
    let mut spans = Vec::new();
    let mut struck = Vec::new();
    for piece in pieces {
        let from = words.len();
        match piece {
            Piece::Plain(plain) => words.push_str(&one_row(plain)),
            Piece::Match(_) if shown == Shown::After => {}
            Piece::Match(found) => {
                words.push_str(&one_row(found));
                let span = Span::new(from, words.len());
                spans.push(match shown {
                    Shown::Found => span.bg(colour(CODE_MATCH.of(tokens).alpha(0.32)), 2.0),
                    _ => span
                        .bg(colour(tokens.bad.alpha(MARK)), 2.0)
                        .color(colour(tokens.bad)),
                });
                if shown == Shown::Both {
                    struck.push((from, words.len(), Some(colour(tokens.bad))));
                    words.push(' ');
                }
            }
            Piece::Put(put) if matches!(shown, Shown::Both | Shown::After) => {
                words.push_str(&one_row(put));
                let span = Span::new(from, words.len());
                spans.push(
                    span.bg(colour(tokens.ok.alpha(MARK)), 2.0)
                        .color(colour(tokens.ok)),
                );
            }
            Piece::Put(_) => {}
        }
    }
    rich(words, spans)
        .strikes(struck)
        .font(code_line(tokens))
        .truncate_fade_width(0.0)
}

/// `words` on one row: a change can hold whole lines.
fn one_row(words: &str) -> String {
    words.replace('\n', "⏎")
}
