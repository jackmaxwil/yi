//! The uncommitted files as a person picks them: a box on every file, one on every piece of a
//! file with several, and long pieces cut to their first lines until one is pressed.

use std::rc::Rc;

use rune::{Cursor, El, Icon, Tx, row, spacer, text};
use yd_core::address::uri::Address;
use yd_core::kind::Kind;
use yd_core::reduce::commits::{ChangedFile, CommitAct, FileState, Tick, Uncommitted};
use yd_core::tokens::Tokens;
use yd_ui::code::doc::Lang;
use yd_ui::code::paint;
use yd_ui::grid_view::view::open_file;
use yd_ui::kit::button::finger;
use yd_ui::kit::icons::glyph;
use yd_ui::line_icon;
use yd_ui::theme::look::{CODE, CODE_LINE, LABEL, META, NONE, colour};
use yd_ui::theme::scale::{FILE_HEAD, HIT, LINE_PICKED, ON_ACCENT, RADIUS_HINT};
use yd_ui::win::Win;

use super::foot::act;
use super::lines::{Draw, Item, control, hunk_items};
use super::{File, Files, State, change, faint, parsed};

/// How strongly what no commit will take is drawn.
pub const OFF: f32 = 0.45;

/// The lines a piece shows until its rest is pressed, on a Mac and in a narrow window.
const SHOWN: [usize; 2] = [9, 5];

static CHECK: Icon = line_icon!("check", r#"<path d="M5 12.5l4.5 4.5L19 7"/>"#);
static PART: Icon = line_icon!("part", r#"<path d="M6 12h12"/>"#);

/// How one uncommitted file stands: its box, its pieces and what is said about it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ticked {
    pub tick: Tick,
    /// Each piece's id, in the patch's order; none for a file ticked only whole.
    pub ids: Vec<String>,
    /// Whether each piece of `ids` is ticked.
    pub on: Vec<bool>,
    pub label: String,
    pub note: String,
    /// The id a file ticked only whole is put back by.
    pub whole: Option<String>,
    /// It cannot be ticked.
    fixed: bool,
    editing: bool,
}

impl Ticked {
    fn of(file: &ChangedFile, commit: &Uncommitted) -> Ticked {
        let on: Vec<bool> = (file.hunks.iter())
            .map(|id| commit.picks.has(file, id))
            .collect();
        let tick = commit.picks.file(file);
        let label = match (&file.state, &file.from) {
            _ if file.editing => "Yi is still editing".to_owned(),
            _ if tick == Tick::Part => {
                let ticked = on.iter().filter(|on| **on).count();
                format!("{ticked} of {} pieces", on.len())
            }
            (FileState::Renamed, Some(from)) => format!("renamed from {from}"),
            _ => file.label().to_owned(),
        };
        let unsaved = "Has unsaved words. A commit takes the file as it was last saved.";
        let unsaved = file.unsaved.then_some(unsaved);
        let notes: Vec<&str> = file.note.as_deref().into_iter().chain(unsaved).collect();
        // Putting a new file back would delete it, and git keeps no copy.
        let kept = file.hunks.is_empty() && file.state != FileState::New;
        let whole = kept && !file.fixed && !file.editing;
        Ticked {
            tick,
            ids: file.hunks.clone(),
            on,
            label,
            note: notes.join(" "),
            whole: whole.then(|| file.id.clone()),
            fixed: file.fixed,
            editing: file.editing,
        }
    }
}

/// The host's files as the pane draws them, parsed once an answer.
pub fn files(commit: &Uncommitted) -> Files {
    let id = commit.shown.as_ref().map(|shown| &shown.id);
    let file = |file: &ChangedFile| File {
        path: file.path.clone(),
        status: match file.state {
            FileState::New => "A".to_owned(),
            _ => String::new(),
        },
        added: file.added.to_string(),
        removed: file.removed.to_string(),
        diff: rune_kit::diff::parse(&file.patch).into_iter().next(),
        folder: None,
    };
    parsed(("uncommitted", id), || {
        commit.files().iter().map(file).collect()
    })
}

/// How each file stands, in the order of [`files`].
pub fn ticked(commit: &Uncommitted) -> Vec<Ticked> {
    let of = |file| Ticked::of(file, commit);
    commit.files().iter().map(of).collect()
}

/// The rows of the uncommitted files.
pub fn items(
    files: &[Rc<File>],
    ticked: &[Ticked],
    state: &State,
    (narrow, cut): (bool, bool),
) -> Vec<Item> {
    let mut items = Vec::new();
    let most = SHOWN[usize::from(narrow)];
    for (f, (file, of)) in files.iter().zip(ticked).enumerate() {
        items.push(Item::Header(f));
        if !of.note.is_empty() {
            items.push(Item::Note(f));
        }
        if of.whole.is_some() && of.whole == state.put_back {
            items.push(Item::Asked { file: f, hunk: 0 });
        }
        let hunks = file.diff.as_ref().map_or(&[][..], |diff| &diff.hunks);
        for (h, hunk) in hunks.iter().enumerate() {
            if of.ids.len() > 1 {
                items.push(Item::Piece { file: f, hunk: h });
            }
            let id = of.ids.get(h);
            let open = state.open.contains(&(file.path.clone(), h));
            let most = match open {
                true => usize::MAX,
                // What Yi is still writing would scroll what can be committed away.
                false if of.editing => 0,
                false => most,
            };
            let asks = id.is_some() && state.put_back.as_ref() == id;
            hunk_items(&mut items, file, (f, h), most, Some((state, asks)));
            let left = hunk.lines.len().saturating_sub(most);
            if left > 0 {
                items.push(Item::Rest {
                    file: f,
                    hunk: h,
                    left,
                });
            }
        }
    }
    if cut {
        items.push(Item::Cut);
    }
    items
}

/// A line of the file at `path` in its language's colours.
pub fn coloured(tokens: &Tokens, path: &str, line: &str) -> El {
    paint::line(line, Lang::for_path(path), tokens)
}

/// A box as a finger or a pointer presses it: `name` is what it ticks.
fn tick_box(tokens: &Tokens, key: String, tick: Tick, name: &str) -> El {
    let size = if HIT.of(tokens) > 0.0 { 18.0 } else { 13.0 };
    let (fill, line, shape) = match tick {
        Tick::On => (tokens.accent, tokens.accent, Some(&CHECK)),
        Tick::Part => (tokens.accent, tokens.accent, Some(&PART)),
        Tick::Off => (NONE, LINE_PICKED.of(tokens), None),
    };
    let square = row()
        .size(size, size)
        .center()
        .radius(RADIUS_HINT.of(tokens))
        .fill(colour(fill))
        .border(1.0, colour(line))
        .children(shape.map(|shape| glyph(shape, size - 2.0, ON_ACCENT.of(tokens))));
    let words = match tick {
        Tick::On => format!("Leave {name} out"),
        Tick::Part | Tick::Off => format!("Tick {name}"),
    };
    let pressed = row()
        .key(key)
        .role("checkbox")
        .label(words)
        .center()
        .cursor(Cursor::Pointer)
        .child(square);
    finger(pressed, tokens)
}

/// The last two parts of a path, which is what a narrow window has room for.
pub fn short(path: &str) -> &str {
    let mut slashes = path.rmatch_indices('/');
    let second = slashes.nth(1).map(|(at, _)| at.saturating_add(1));
    second.and_then(|at| path.get(at..)).unwrap_or(path)
}

/// "+23 −4" in the added and removed colours, a side with none left out.
pub fn sums(tokens: &Tokens, added: &str, removed: &str) -> El {
    let count = |sign: &str, n: &str, ink| {
        let shown = text([sign, n].concat()).font(META.family(CODE));
        (n != "0").then(|| shown.color(colour(ink)))
    };
    row()
        .gap(5.0)
        .children(count("+", added, tokens.ok))
        .children(count("−", removed, tokens.bad))
}

impl Draw {
    /// Whether a line is drawn as left out: its piece has no tick.
    pub(super) fn off(&self, file: usize, hunk: usize) -> bool {
        self.ticked
            .get(file)
            .is_some_and(|of| match of.on.get(hunk) {
                Some(on) => !on,
                None => of.tick == Tick::Off,
            })
    }

    pub(super) fn ticked_header(&self, key: String, f: usize) -> El {
        let tokens = &self.tokens;
        let (Some(file), Some(of)) = (self.files.get(f), self.ticked.get(f)) else {
            return row();
        };
        let (pane, path) = (self.pane, file.path.clone());
        let ticks = path.clone();
        let square = tick_box(tokens, format!("{}.tick.{path}", self.key), of.tick, &path);
        let square = match of.fixed {
            true => square.opacity(OFF),
            false => square.on_press(move |win: &mut Win, tx: &mut Tx| {
                act(win, pane, CommitAct::Tick(ticks.clone(), None), tx)
            }),
        };
        let shown = if self.narrow { short(&path) } else { &path };
        let name = text(shown)
            .key(format!("{key}.path"))
            .font(CODE_LINE)
            .color(colour(tokens.fg))
            .cursor(Cursor::Pointer)
            .truncate()
            .shrink()
            .min_w(0.0);
        let opens = path.clone();
        let name = name.on_press(move |win: &mut Win, tx: &mut Tx| {
            if let Ok(file) = Address::new(Kind::File, opens.as_str()) {
                open_file(win, tx, file);
            }
        });
        // A finger's box brings its own room.
        let touch = HIT.of(tokens) > 0.0;
        let label = (!of.label.is_empty())
            .then(|| faint(tokens, &of.label).pl(if touch { 6.0 } else { 0.0 }));
        let back = of.whole.clone().map(|id| {
            let words = format!("Put {path} back");
            let back = control("Put back", tokens.faint).label(words);
            back.on_press(move |win: &mut Win| {
                change(win, pane, |s| s.put_back = Some(id.clone()));
            })
        });
        row()
            .key(key)
            .w_full()
            .min_h(HIT.of(tokens).max(22.0))
            .pl(if touch { 0.0 } else { 8.0 })
            .pr(8.0)
            .gap(if touch { 2.0 } else { 8.0 })
            .center_y()
            .fill(colour(FILE_HEAD.of(tokens)))
            .child(square)
            .child(name)
            .children(label)
            .child(spacer())
            .children(back)
            .child(sums(tokens, &file.added, &file.removed))
            .opacity(if of.tick == Tick::Off { OFF } else { 1.0 })
    }

    pub(super) fn piece(&self, key: String, file: usize, hunk: usize) -> El {
        let tokens = &self.tokens;
        let of = self.ticked.get(file);
        let Some(id) = of.and_then(|of| of.ids.get(hunk).cloned()) else {
            return row();
        };
        let on = of.and_then(|of| of.on.get(hunk)) == Some(&true);
        let number = hunk.saturating_add(1);
        let line = self.starts(file, hunk).unwrap_or(0);
        let (pane, path) = (self.pane, self.path(file).to_owned());
        let name = format!("piece {number} of {path}");
        let tick = if on { Tick::On } else { Tick::Off };
        let square = tick_box(
            tokens,
            format!("{}.tick.{path}:{hunk}", self.key),
            tick,
            &name,
        );
        let ink = if on { tokens.dim } else { tokens.faint };
        let words = text(format!("Piece {number} · line {line}"));
        let touch = HIT.of(tokens) > 0.0;
        row()
            .key(key)
            .w_full()
            .min_h(HIT.of(tokens).max(20.0))
            .pl(if touch { 14.0 } else { 23.0 })
            .gap(if touch { 2.0 } else { 7.0 })
            .center_y()
            .child(square.on_press(move |win: &mut Win, tx: &mut Tx| {
                let id = Some(id.clone());
                act(win, pane, CommitAct::Tick(path.clone(), id), tx)
            }))
            .child(words.font(LABEL).color(colour(ink)))
            .child(spacer())
            .child(self.controls(file, hunk))
    }

    /// The first changed line of a hunk, by the file as it is now.
    fn starts(&self, file: usize, hunk: usize) -> Option<u32> {
        let hunk = self.files.get(file)?.diff.as_ref()?.hunks.get(hunk)?;
        let kept = rune_kit::diff::LineKind::Context;
        let before = hunk.lines.iter().take_while(|line| line.kind == kept);
        let before = u32::try_from(before.count()).unwrap_or(u32::MAX);
        Some(hunk.new_start.saturating_add(before))
    }

    /// "14 more lines", which a press opens.
    pub(super) fn rest(&self, key: String, (file, hunk): (usize, usize), left: usize) -> El {
        let tokens = &self.tokens;
        let (pane, path) = (self.pane, self.path(file).to_owned());
        let noun = if left == 1 { "line" } else { "lines" };
        row()
            .key(key)
            .role("button")
            .w_full()
            .min_h(HIT.of(tokens).max(20.0))
            .pl(39.0)
            .center_y()
            .cursor(Cursor::Pointer)
            .child(faint(tokens, &format!("{left} more {noun}")))
            .on_press(move |win: &mut Win| {
                change(win, pane, |s| {
                    s.open.insert((path.clone(), hunk));
                });
            })
    }

    pub(super) fn said_of(&self, key: String, f: usize) -> El {
        let note = self.ticked.get(f).map_or("", |of| of.note.as_str());
        self.said(key, note)
    }

    pub(super) fn said(&self, key: String, words: &str) -> El {
        let words = faint(&self.tokens, words);
        row()
            .key(key)
            .w_full()
            .pl(29.0)
            .pr(8.0)
            .py(3.0)
            .child(words.wrap().shrink().min_w(0.0))
    }
}
