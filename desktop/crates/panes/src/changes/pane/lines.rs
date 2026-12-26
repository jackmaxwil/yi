//! The diff as rows: a header per file, a row per line, comments under their lines.

use std::path::PathBuf;
use std::rc::Rc;

use rune::{Cursor, El, Key, KeyEvent, TextStyle, Tx, col, row, spacer, text};
use rune_kit::diff::LineKind;
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::feed::SourceCmd;
use yd_core::ids::PaneId;
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::row::Row;
use yd_core::tokens::Tokens;
use yd_ui::grid_view::view::open_file;
use yd_ui::theme::look::{CODE, CODE_LINE, LABEL, META, NONE, colour, white};
use yd_ui::theme::scale::{FILE_HEAD, NOTE, SEMIBOLD, code_line};
use yd_ui::win::{Win, dispatch};

use super::foot::act;
use super::pieces::{OFF, Ticked, coloured};
use super::{Commit, Draft, FEED, File, State, change, faint};
use crate::chat_doc::view::ago;
use yd_core::command::table::Run;
use yd_core::command::tools::changes::{COMMIT_OPEN, COMMITS_MORE};
use yd_core::ids::Millis;
use yd_core::reduce::commits::CommitAct;
use yd_ui::theme::scale::HIT;

/// One drawn row. Lines are found by file, hunk and index in the hunk.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Item {
    /// A section's heading: 0 the chat's own edits, 1 its commits, 2 the rest.
    Section(u8),
    /// A commit, by its place in the commits listed.
    Commit(usize),
    /// The row that lists the next page of commits.
    More,
    Header(usize),
    Line {
        file: usize,
        hunk: usize,
        line: usize,
    },
    /// A hunk's revert question, under its first line.
    Asked {
        file: usize,
        hunk: usize,
    },
    /// A comment, by its place in the pane's comments.
    Comment(usize),
    Draft,
    /// One piece of a file with several: its box, and what can be done to it.
    Piece {
        file: usize,
        hunk: usize,
    },
    /// The lines of a piece that wait for a press, and how many.
    Rest {
        file: usize,
        hunk: usize,
        left: usize,
    },
    /// What a person is told about a file under its name.
    Note(usize),
    /// The host's word that its list of files is cut.
    Cut,
}

/// How the files split into sections: the chat's own edits come first, then the files of the
/// commit open under its row, then what is uncommitted.
#[derive(Debug, Clone, Copy)]
pub struct Parts {
    pub ours: usize,
    pub commits: usize,
    /// The open commit, by its place in the commits, and how many files its patch holds.
    pub open: Option<(usize, usize)>,
    pub more: bool,
}

impl Parts {
    /// The files no comment or revert reaches: the chat's edits and the open commit's.
    pub fn fixed(&self) -> usize {
        self.ours
            .saturating_add(self.open.map_or(0, |(_, files)| files))
    }
}

/// The files alone, under no heading: one turn's edits.
pub fn bare(files: &[Rc<File>], state: &State) -> Vec<Item> {
    let mut items = Vec::new();
    for f in 0..files.len() {
        file_items(&mut items, files, f, state, files.len());
    }
    items
}

/// A file's header row under the pane's `.row.`: its path, after the section it is listed in. One
/// path the chat edited in two trees is two files, so an edit in another tree has that too.
pub fn row_of(files: &[Rc<File>], f: usize, (ours, fixed, open): (usize, usize, &str)) -> String {
    let file = files.get(f);
    let path = file.map_or("", |file| file.path.as_str());
    let tree = file.and_then(|file| file.folder.as_deref());
    match (f, tree) {
        (f, Some(tree)) if f < ours => format!("tree:{}:{path}", tree.replace(':', " ")),
        (f, None) if f < ours => format!("edit:{path}"),
        (f, _) if f < fixed => format!("commit:{open}:{path}"),
        _ => path.to_owned(),
    }
}

/// The rows in order, by section: each file's header, its lines, and after a line its comments;
/// a commit's row, and under it its files when it is open.
pub fn items(files: &[Rc<File>], state: &State, parts: &Parts) -> Vec<Item> {
    let (fixed, mut items) = (parts.fixed(), Vec::new());
    if parts.ours > 0 {
        items.push(Item::Section(0));
    }
    for f in 0..parts.ours {
        file_items(&mut items, files, f, state, fixed);
    }
    if parts.commits > 0 {
        items.push(Item::Section(1));
    }
    for c in 0..parts.commits {
        items.push(Item::Commit(c));
        if let Some((_, n)) = parts.open.filter(|(open, _)| *open == c) {
            for f in parts.ours..parts.ours.saturating_add(n) {
                file_items(&mut items, files, f, state, fixed);
            }
        }
    }
    if parts.more {
        items.push(Item::More);
    }
    if (parts.ours > 0 || parts.commits > 0) && files.len() > fixed {
        items.push(Item::Section(2));
    }
    for f in fixed..files.len() {
        file_items(&mut items, files, f, state, fixed);
    }
    items
}

/// One file's header and lines, and under its own lines the comments and the revert's question;
/// the first `fixed` files take neither.
fn file_items(items: &mut Vec<Item>, files: &[Rc<File>], f: usize, state: &State, fixed: usize) {
    let Some(file) = files.get(f) else {
        return;
    };
    items.push(Item::Header(f));
    let hunks = file.diff.as_ref().map_or(0, |diff| diff.hunks.len());
    for h in 0..hunks {
        let asks = state.confirm.as_ref() == Some(&(file.path.clone(), h));
        let talk = (f >= fixed).then_some((state, asks));
        hunk_items(items, file, (f, h), usize::MAX, talk);
    }
}

/// The first `most` lines of a hunk; with `talk`, the pane's comments under theirs, and under its
/// first line the question its put back waits on.
pub fn hunk_items(
    items: &mut Vec<Item>,
    file: &File,
    (f, h): (usize, usize),
    most: usize,
    talk: Option<(&State, bool)>,
) {
    let hunk = file.diff.as_ref().and_then(|diff| diff.hunks.get(h));
    let lines = hunk.map_or(&[][..], |hunk| &hunk.lines);
    for (l, line) in lines.iter().take(most).enumerate() {
        items.push(Item::Line {
            file: f,
            hunk: h,
            line: l,
        });
        let Some((state, asks)) = talk else {
            continue;
        };
        if l == 0 && asks {
            items.push(Item::Asked { file: f, hunk: h });
        }
        let Some(at) = number(line.kind, line.old, line.new) else {
            continue;
        };
        let here =
            |path: &str, n: u32| path == file.path && n == at && line.kind != LineKind::Removed;
        for (c, comment) in state.comments.iter().enumerate() {
            let n = comment.words("line").and_then(|n| n.parse().ok());
            if n.is_some_and(|n| here(comment.words("path").unwrap_or(""), n)) {
                items.push(Item::Comment(c));
            }
        }
        if state.draft.as_ref().is_some_and(|d| here(&d.path, d.line)) {
            items.push(Item::Draft);
        }
    }
}

/// The one number a line shows: a removed line its old number, any other its new one.
fn number(kind: LineKind, old: Option<u32>, new: Option<u32>) -> Option<u32> {
    if kind == LineKind::Removed { old } else { new }
}

/// What the row closures read: they run after the view has returned.
pub struct Draw {
    pub tokens: Tokens,
    pub key: String,
    pub pane: PaneId,
    pub files: Vec<Rc<File>>,
    pub items: Vec<Item>,
    pub comments: Vec<Row>,
    pub draft: Option<Draft>,
    /// How many of [`Draw::files`] lead as history, the chat's edits and an open commit's:
    /// no comment or revert reaches them.
    pub fixed: usize,
    /// How many of the fixed files are the chat's edits; the rest are the open commit's.
    pub ours: usize,
    pub commits: Vec<Commit>,
    /// What the commits are: the chat's own, or the folder's recent ones when it made none.
    pub heading: String,
    /// What the files past the chat's edits and commits are.
    pub rest: String,
    /// The open commit's hash, which its files' keys carry.
    pub open: String,
    /// The row of the file whose chip was pressed: a short file near the end cannot come to the
    /// top, so its header is marked too.
    pub on: Option<String>,
    pub now: Millis,
    /// What is ticked of each file, when these are the uncommitted ones; none otherwise.
    pub ticked: Vec<Ticked>,
    /// The `[…]` row of a list the host cut.
    pub cut: String,
    pub narrow: bool,
}

impl Draw {
    pub fn key_at(&self, at: usize) -> String {
        let key = &self.key;
        let row = |f| row_of(&self.files, f, (self.ours, self.fixed, &self.open));
        match self.items.get(at) {
            Some(Item::Section(n)) => format!("{key}.section.{n}"),
            Some(Item::Commit(c)) => {
                let sha = self.commits.get(*c).map_or("", |c| c.sha.as_str());
                format!("{key}.commit.{sha}")
            }
            Some(Item::More) => format!("{key}.commits.more"),
            Some(Item::Header(f)) => format!("{key}.row.{}", row(*f)),
            Some(Item::Line { file, hunk, line }) => {
                let n = self
                    .line(*file, *hunk, *line)
                    .and_then(|l| number(l.kind, l.old, l.new));
                format!("{key}.row.{}:{hunk}:{line}.L{}", row(*file), n.unwrap_or(0))
            }
            Some(Item::Asked { file, hunk }) => format!("{key}.ask.{}:{hunk}", self.path(*file)),
            Some(Item::Comment(c)) => format!("{key}.comment.{c}"),
            Some(Item::Piece { file, hunk }) => format!("{key}.piece.{}:{hunk}", self.path(*file)),
            Some(Item::Rest { file, hunk, .. }) => {
                format!("{key}.rest.{}:{hunk}", self.path(*file))
            }
            Some(Item::Note(f)) => format!("{key}.note.{}", self.path(*f)),
            Some(Item::Cut) => format!("{key}.cut"),
            Some(Item::Draft) | None => format!("{key}.draft"),
        }
    }

    pub(super) fn path(&self, file: usize) -> &str {
        self.files.get(file).map_or("", |f| f.path.as_str())
    }

    fn line(&self, file: usize, hunk: usize, line: usize) -> Option<&rune_kit::diff::Line> {
        self.files
            .get(file)?
            .diff
            .as_ref()?
            .hunks
            .get(hunk)?
            .lines
            .get(line)
    }

    pub fn row_at(&self, at: usize) -> El {
        let key = self.key_at(at);
        match self.items.get(at) {
            Some(Item::Section(n)) => self.section(key, *n),
            Some(Item::Commit(c)) => self.commit(key, *c),
            Some(Item::More) => self.more(key),
            Some(Item::Header(f)) if self.ticked.is_empty() => self.header(key, *f),
            Some(Item::Header(f)) => self.ticked_header(key, *f),
            Some(Item::Piece { file, hunk }) => self.piece(key, *file, *hunk),
            Some(Item::Rest { file, hunk, left }) => self.rest(key, (*file, *hunk), *left),
            Some(Item::Note(f)) => self.said_of(key, *f),
            Some(Item::Cut) => self.said(key, &self.cut),
            Some(Item::Line { file, hunk, line }) => self.code(key, *file, *hunk, *line),
            Some(Item::Asked { file, hunk }) => self.asked(key, *file, *hunk),
            Some(Item::Comment(c)) => self.comment(key, *c),
            Some(Item::Draft) | None => self.drafting(key),
        }
    }

    fn section(&self, key: String, n: u8) -> El {
        let words = match n {
            0 => "This chat's edits",
            1 => self.heading.as_str(),
            _ => self.rest.as_str(),
        };
        row()
            .key(key)
            .w_full()
            .h(24.0)
            .px(8.0)
            .center_y()
            .child(faint(&self.tokens, words).truncate().min_w(0.0))
    }

    /// A commit: its subject, then its hash, files and age; a press opens its diff under it, or
    /// shuts it, and asks the source for its patch the first time.
    fn commit(&self, key: String, c: usize) -> El {
        let tokens = &self.tokens;
        let Some(commit) = self.commits.get(c) else {
            return col();
        };
        let at = Millis(commit.at.saturating_mul(1000));
        let files = format!("{} {}", commit.files, super::noun(commit.files as u64));
        let said = format!("{} · {files} · {}", commit.sha, ago(at, self.now));
        let (pane, sha, read) = (self.pane, commit.sha.clone(), commit.patch.is_some());
        row()
            .key(key)
            .w_full()
            .min_h(HIT.of(tokens).max(22.0))
            .px(8.0)
            .gap(8.0)
            .center_y()
            .cursor(Cursor::Pointer)
            .child(
                text(commit.subject.as_str())
                    .font(LABEL)
                    .color(colour(tokens.fg))
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            )
            .child(spacer())
            .child(faint(tokens, &said))
            .on_press(move |win: &mut Win| {
                let mut opens = false;
                change(win, pane, |s| {
                    opens = s.commit.as_ref() != Some(&sha);
                    s.commit = opens.then(|| sha.clone());
                });
                if opens && !read {
                    let mut run = Run::new(COMMIT_OPEN);
                    run.text = Some(sha.clone());
                    dispatch(win, Msg::Source(FEED, SourceCmd::Run(run)));
                }
            })
    }

    /// Lists the next page of commits.
    fn more(&self, key: String) -> El {
        let tokens = &self.tokens;
        row()
            .key(key)
            .w_full()
            .min_h(HIT.of(tokens).max(22.0))
            .px(8.0)
            .center_y()
            .cursor(Cursor::Pointer)
            .child(text("Show more").font(LABEL).color(colour(tokens.accent)))
            .on_press(|win: &mut Win| {
                let run = Run::new(COMMITS_MORE);
                dispatch(win, Msg::Source(FEED, SourceCmd::Run(run)));
            })
    }

    fn header(&self, key: String, f: usize) -> El {
        let tokens = &self.tokens;
        let Some(file) = self.files.get(f) else {
            return col();
        };
        let fresh = file.status == "A";
        let named = row_of(&self.files, f, (self.ours, self.fixed, &self.open));
        let fill = match self.on.as_ref() == Some(&named) {
            true => tokens.selected,
            false => FILE_HEAD.of(tokens),
        };
        let (path, name) = (file.path.clone(), format!("{key}.path"));
        let counts = match (file.added.as_str(), file.removed.as_str()) {
            (added, "0") => format!("+{added}"),
            (added, removed) => format!("+{added} −{removed}"),
        };
        row()
            .key(key)
            .w_full()
            .h(20.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .fill(colour(fill))
            .child(
                text(file.path.as_str())
                    .key(name)
                    .font(CODE_LINE)
                    .color(colour(tokens.fg))
                    .cursor(Cursor::Pointer)
                    .on_press(move |win: &mut Win, tx: &mut Tx| {
                        if let Ok(file) = Address::new(Kind::File, path.as_str()) {
                            open_file(win, tx, file);
                        }
                    }),
            )
            .children(fresh.then(|| faint(tokens, "new file")))
            .children(
                file.folder
                    .as_deref()
                    .map(|folder| faint(tokens, &format!("in {folder}"))),
            )
            .child(spacer())
            .child(
                text(counts)
                    .font(META.family(CODE))
                    .color(colour(tokens.dim)),
            )
    }

    /// A line: its number (press it to comment), its sign, its text, and on a hunk's first
    /// line the revert and its question.
    fn code(&self, key: String, file: usize, hunk: usize, at: usize) -> El {
        let (tokens, face) = (&self.tokens, code_line(&self.tokens));
        let Some(line) = self.line(file, hunk, at) else {
            return col();
        };
        let (sign, fill) = match line.kind {
            LineKind::Added => ("+", tokens.added),
            LineKind::Removed => ("-", tokens.removed),
            LineKind::Context => ("", NONE),
        };
        let n = number(line.kind, line.old, line.new);
        let (pane, path) = (self.pane, self.path(file).to_owned());
        let commentable = n.filter(|_| line.kind != LineKind::Removed && file >= self.fixed);
        // The number is a pointer's way to a comment; a keyboard stop on every line would bury
        // the pane's own.
        let gutter = row()
            .focusable(false)
            .w(28.0)
            .pr(8.0)
            .justify_end()
            .cursor(Cursor::Pointer)
            .child(faint(tokens, &n.map(|n| n.to_string()).unwrap_or_default()).font(face))
            .on_press(move |win: &mut Win| {
                if let Some(line) = commentable {
                    change(win, pane, |s| {
                        s.draft = Some(Draft {
                            path: path.clone(),
                            line,
                            words: String::new(),
                            hunk: None,
                        })
                    });
                }
            });
        // A piece with a row of its own has its actions there.
        let acts = file >= self.fixed && self.ticked.get(file).is_none_or(|t| t.ids.len() < 2);
        let words = match self.ticked.is_empty() {
            true => text(line.text.as_str()),
            false => coloured(tokens, self.path(file), &line.text),
        };
        // A long line wraps: the pane never hides code past its edge, and a hunk's actions go
        // under its first line before that line is squeezed under 60 points.
        row()
            .key(key)
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .justify_end()
            .min_h(face.line_px())
            .fill(colour(fill))
            .child(gutter)
            .child(row().w(11.0).child(faint(tokens, sign).font(face)))
            .child(
                words
                    .font(face)
                    .color(colour(tokens.fg))
                    .wrap_anywhere()
                    .grow(1.0)
                    .min_w(60.0_f32.min(rune::text::advance(&line.text, face))),
            )
            .children((at == 0 && acts).then(|| self.controls(file, hunk)))
            .opacity(if self.off(file, hunk) { OFF } else { 1.0 })
    }

    /// Invariant: a new file is never offered a revert: putting it back deletes it, and git
    /// keeps no copy.
    fn fresh(&self, file: usize) -> bool {
        self.files.get(file).is_none_or(|f| f.status == "A")
    }

    /// The hunk's lines as the source's `body` spells them, so it reverts only what was shown.
    fn shown(&self, file: usize, hunk: usize) -> Option<String> {
        let hunk = self.files.get(file)?.diff.as_ref()?.hunks.get(hunk)?;
        let lines = hunk.lines.iter().map(|line| {
            let sign = match line.kind {
                LineKind::Added => "+",
                LineKind::Removed => "-",
                LineKind::Context => " ",
            };
            [sign, line.text.as_str()].concat()
        });
        Some(lines.collect::<Vec<_>>().join("\n"))
    }

    /// The lines a hunk spans in the file as it is now, as an address part: `L3-L9`.
    fn span(&self, file: usize, hunk: usize) -> Option<(u32, u32)> {
        let hunk = self.files.get(file)?.diff.as_ref()?.hunks.get(hunk)?;
        let kept = hunk
            .lines
            .iter()
            .filter(|line| line.kind != LineKind::Removed);
        let numbers: Vec<u32> = kept.filter_map(|line| line.new).collect();
        Some((*numbers.iter().min()?, *numbers.iter().max()?))
    }

    /// A hunk's first line ends in its two actions (plan default 17): comment, and revert.
    pub(super) fn controls(&self, file: usize, hunk: usize) -> El {
        let tokens = &self.tokens;
        let (pane, path) = (self.pane, self.path(file).to_owned());
        let shown = self.shown(file, hunk).unwrap_or_default();
        let draft = format!("{}.draft", self.key);
        let comment = self.span(file, hunk).map(|(first, last)| {
            let part = match first == last {
                true => format!("L{first}"),
                false => format!("L{first}-L{last}"),
            };
            let (path, hunk) = (path.clone(), Some((part, shown)));
            control("Comment", tokens.faint).on_press(move |win: &mut Win, tx: &mut Tx| {
                let draft_of = Draft {
                    path: path.clone(),
                    line: first,
                    words: String::new(),
                    hunk: hunk.clone(),
                };
                change(win, pane, |s| s.draft = Some(draft_of));
                tx.focus_when_shown(draft.clone(), false);
            })
        });
        let piece = self.ticked.get(file).map(|t| t.ids.get(hunk).cloned());
        let words = match piece {
            Some(_) => "Put back",
            None => "Revert",
        };
        // A file ticked only whole has no piece to put back.
        let revert = (!self.fresh(file) && piece != Some(None)).then(|| {
            control(words, tokens.faint).on_press(move |win: &mut Win| {
                change(win, pane, |s| match piece.clone().flatten() {
                    Some(id) => s.put_back = Some(id),
                    None => s.confirm = Some((path.clone(), hunk)),
                });
            })
        });
        row()
            .pl(6.0)
            .pr(8.0)
            .gap(8.0)
            .children(comment)
            .children(revert)
    }

    /// The question a pressed Revert waits on, on a row of its own so it wraps.
    fn asked(&self, key: String, file: usize, hunk: usize) -> El {
        let tokens = &self.tokens;
        let (pane, path) = (self.pane, self.path(file).to_owned());
        let shown = self.shown(file, hunk);
        let piece = self.ticked.get(file);
        let whole = piece.and_then(|t| t.whole.clone());
        let words = match &whole {
            Some(_) => "Put this file back as it was?",
            None => "Put these lines back as they were?",
        };
        let piece = whole.or_else(|| piece?.ids.get(hunk).cloned());
        let button = control;
        let quiet = |s: &mut State| (s.confirm, s.put_back) = (None, None);
        let yes = button("Put back", tokens.bad).on_press(move |win: &mut Win, tx: &mut Tx| {
            change(win, pane, quiet);
            if let Some(id) = &piece {
                act(win, pane, CommitAct::PutBack(path.clone(), id.clone()), tx);
            } else if let Some(hunk) = shown.clone() {
                let file = PathBuf::from(&path);
                dispatch(win, Msg::Source(FEED, SourceCmd::Revert { file, hunk }));
            }
        });
        let no = button("Keep", tokens.dim).on_press(move |win: &mut Win| change(win, pane, quiet));
        let question = faint(tokens, words);
        row()
            .key(key)
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .pl(39.0)
            .pr(8.0)
            .py(2.0)
            .gaps(2.0, 8.0)
            .child(question.wrap().shrink().min_w(0.0))
            .child(yes)
            .child(no)
    }

    fn note(&self, key: String) -> El {
        row()
            .key(key)
            .mt(2.0)
            .mb(2.0)
            .ml(36.0)
            .mr(6.0)
            .px(6.0)
            .py(2.0)
            .radius(7.0)
            .fill(colour(NOTE.of(&self.tokens)))
            .border(1.0, colour(white(self.tokens.lines)))
    }

    /// A comment box: who and when on the first line, the words under it with `code` set off.
    fn comment(&self, key: String, c: usize) -> El {
        let tokens = &self.tokens;
        let Some(comment) = self.comments.get(c) else {
            return col();
        };
        let cell = |field| comment.words(field).unwrap_or("");
        let about = [
            format!("on line {}", cell("line")),
            cell("at").to_owned(),
            cell("status").to_owned(),
            cell("finding").to_owned(),
        ];
        let about: Vec<String> = about.into_iter().filter(|w| !w.is_empty()).collect();
        let who = row()
            .gap(4.0)
            .child(
                text(cell("author"))
                    .font(TextStyle {
                        weight: SEMIBOLD,
                        ..LABEL
                    })
                    .color(colour(tokens.fg)),
            )
            .child(
                text(about.join(" · "))
                    .font(LABEL)
                    .color(colour(tokens.faint))
                    .wrap()
                    .shrink(),
            );
        let words = cell("body").split('`').enumerate().map(|(i, part)| {
            if i % 2 == 0 {
                text(part)
                    .font(LABEL)
                    .color(colour(tokens.dim))
                    .wrap()
                    .shrink()
            } else {
                text(part)
                    .font(TextStyle {
                        size: 9.7,
                        ..CODE_LINE
                    })
                    .color(colour(tokens.dim))
                    .fill(colour(tokens.raised))
                    .radius(4.0)
                    .px(5.0)
                    .wrap_anywhere()
                    .shrink()
            }
        });
        self.note(key).child(
            col()
                .gap(1.0)
                .shrink()
                .child(who)
                .child(row().children(words)),
        )
    }

    /// The comment being written: typed here, Return keeps it and attaches it to the next
    /// prompt, Esc drops it.
    fn drafting(&self, key: String) -> El {
        let tokens = &self.tokens;
        let words = self.draft.as_ref().map_or("", |d| d.words.as_str());
        let shown = if words.is_empty() {
            faint(tokens, "Comment on this line; ↵ adds it to the next prompt")
        } else {
            text(words).font(LABEL).color(colour(tokens.fg))
        };
        let shown = shown.wrap().shrink();
        let pane = self.pane;
        self.note(key)
            .focusable(true)
            .on_key(move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| typed(win, pane, event, tx))
            .child(shown)
            .child(col().w(1.0).h(12.0).fill(colour(tokens.accent)))
    }
}

/// A word a person presses: faint 9.5 with a pointer.
pub(super) fn control(words: &str, ink: yd_core::tokens::Rgba) -> El {
    text(words)
        .font(META)
        .color(colour(ink))
        .cursor(Cursor::Pointer)
}

/// A key in the comment box.
fn typed(win: &mut Win, pane: PaneId, event: &KeyEvent, _tx: &mut Tx) -> bool {
    let mut kept = None;
    match &event.key {
        Key::Text(words) if !event.mods.cmd && !event.mods.ctrl => {
            change(win, pane, |s| {
                s.draft.iter_mut().for_each(|d| d.words.push_str(words))
            });
        }
        Key::Backspace => change(win, pane, |s| {
            s.draft.iter_mut().for_each(|d| {
                d.words.pop();
            });
        }),
        Key::Escape => change(win, pane, |s| s.draft = None),
        Key::Enter => change(win, pane, |s| {
            // A hunk is sent with no note too: its lines say what is asked about.
            let said = |d: &Draft| !d.words.is_empty() || d.hunk.is_some();
            if let Some(draft) = s.draft.take().filter(said) {
                let id = format!("comment-{}", s.comments.len().saturating_add(1));
                let row = Row::new(id)
                    .text("path", draft.path.as_str())
                    .text("line", draft.line.to_string())
                    .text("author", "You")
                    .text("status", "open")
                    .text("body", draft.words.as_str());
                if !draft.words.is_empty() {
                    s.comments.push(row);
                }
                kept = Some(draft);
            }
        }),
        _ => return false,
    }
    if let Some(draft) = kept {
        attach(win, &draft);
    }
    true
}

/// Sends a kept comment with the next prompt: the lines it is about, its words as the excerpt.
fn attach(win: &mut Win, draft: &Draft) {
    let Ok(address) = Address::new(Kind::Lines, draft.path.as_str()) else {
        return;
    };
    let name = draft
        .path
        .rsplit_once('/')
        .map_or(draft.path.as_str(), |(_, name)| name);
    let (part, lines) = match &draft.hunk {
        Some((part, lines)) => (part.clone(), Some(lines)),
        None => (format!("L{}", draft.line), None),
    };
    let numbers = part.replace('L', "");
    let label = format!("{name}:{numbers}");
    // Incident: the words alone above the code read as part of it; the agent said only the
    // code reached it.
    let line = if numbers.contains('-') {
        "lines"
    } else {
        "line"
    };
    let mine = format!(
        "My review comment on {name} {line} {numbers}: \"{}\"",
        draft.words
    );
    let excerpt = match (draft.words.is_empty(), lines) {
        (false, Some(lines)) => format!("{mine}\nThe lines it is about, as they are now:\n{lines}"),
        (true, Some(lines)) => lines.clone(),
        (_, None) => mine,
    };
    let excerpt = Some(excerpt);
    let thing = Thing {
        label,
        address: address.part(part),
        excerpt,
        image: None,
    };
    dispatch(
        win,
        Msg::Attach(yd_core::address::attach::AttachMsg::Toggle(thing)),
    );
}
