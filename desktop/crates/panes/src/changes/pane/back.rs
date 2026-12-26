//! Which change a line belongs to, and putting it back once a person said yes.

use std::path::PathBuf;
use std::rc::Rc;

use rune::{El, Tx, row};
use rune_kit::diff::{Hunk, LineKind};
use yd_core::address::uri::Address;
use yd_core::feed::SourceCmd;
use yd_core::ids::{PaneId, WindowId};
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::commits::{CommitAct, Uncommitted};
use yd_ui::pane::PaneCx;
use yd_ui::win::{Hub, Win, dispatch};

use super::foot::act;
use super::lines::{Draw, control, number, row_of};
use super::{FEED, File, Scope, State, change, edits, faint, files, picked, pieces, told};

const NOTHING: &str = "Nothing here changed";

/// One row as its key spells it: a diff line (`<pane key>.row.<path>:<hunk>:<index>.L<n>`), or a
/// file's header (`.row.<path>`).
pub(super) struct Pressed<'a> {
    pub path: &'a str,
    /// Whether it is of a commit or of an edit the chat made: a version since written over.
    pub past: bool,
    /// Its number, its hunk and its place there.
    pub line: Option<(u32, usize, usize)>,
}

pub(super) fn row_at(key: &str) -> Option<Pressed<'_>> {
    let (_, row) = key.split_once(".row.")?;
    // An unkeyed part inside a row, `<row>/#n`, is no thing: the row one key up is.
    if row.contains("/#") {
        return None;
    }
    let commit = ["commit:", "tree:"]
        .into_iter()
        .find_map(|section| row.strip_prefix(section))
        .and_then(|row| Some(row.split_once(':')?.1));
    let old = commit.or_else(|| row.strip_prefix("edit:"));
    let (path, past) = (old.unwrap_or(row), old.is_some());
    let line = path.rsplit_once(".L").and_then(|(at, n)| {
        let number = n.parse::<u32>().ok().filter(|n| *n > 0)?;
        let mut parts = at.rsplitn(3, ':');
        let (at, hunk) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        Some((parts.next()?, (number, hunk, at)))
    });
    let (path, line) = line.map_or((path, None), |(path, line)| (path, Some(line)));
    Some(Pressed { path, past, line })
}

/// A hunk a question is about: its file, its place among the file's hunks, and its lines.
/// Incident: with its place alone, a question moved to the next change as one before it left.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Asked {
    pub path: String,
    pub hunk: usize,
    pub lines: String,
}

impl Asked {
    /// The question about a hunk of `path` as the pane lists it now; none when there is none.
    pub(super) fn of(hub: &Hub, path: &str, hunk: usize) -> Option<Self> {
        let files = files(hub.model.tables.get(FEED));
        let file = files.iter().find(|file| file.path == path)?;
        let lines = written(file.diff.as_ref()?.hunks.get(hunk)?);
        let path = path.to_owned();
        Some(Self { path, hunk, lines })
    }
}

/// A hunk's lines as its diff writes them.
pub(super) fn written(hunk: &Hunk) -> String {
    let lines = hunk.lines.iter().map(|line| {
        let sign = match line.kind {
            LineKind::Added => "+",
            LineKind::Removed => "-",
            LineKind::Context => " ",
        };
        [sign, line.text.as_str()].concat()
    });
    lines.collect::<Vec<_>>().join("\n")
}

impl Draw {
    /// The question a pressed Revert waits on, on a row of its own so it wraps.
    pub(super) fn asked(&self, key: String, file: usize, hunk: usize) -> El {
        let tokens = &self.tokens;
        let (pane, path) = (self.pane, self.path(file).to_owned());
        let lines = self.shown(file, hunk).unwrap_or_default();
        let piece = self.ticked.get(file);
        let whole = piece.and_then(|t| t.whole.clone());
        let words = match &whole {
            Some(_) => "Put this file back as it was?",
            None => "Put these lines back as they were?",
        };
        let piece = whole.or_else(|| piece?.ids.get(hunk).cloned());
        let asked = Asked { path, hunk, lines };
        let button = control;
        let quiet = |s: &mut State| (s.confirm, s.put_back) = (None, None);
        let yes = button("Put back", tokens.bad).on_press(move |win: &mut Win, tx: &mut Tx| {
            change(win, pane, quiet);
            if let Some(id) = &piece {
                let put = CommitAct::PutBack(asked.path.clone(), id.clone());
                return act(win, pane, put, tx);
            }
            // The list may have changed since this was drawn.
            let hub = win.hub.try_borrow().ok();
            let now = hub.and_then(|hub| Asked::of(&hub, &asked.path, asked.hunk));
            if now.as_ref() == Some(&asked) {
                let (file, hunk) = (PathBuf::from(&asked.path), asked.lines.clone());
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
}

/// What a line's "Put these lines back" is about.
pub(crate) struct Back {
    path: String,
    hunk: usize,
    /// The host's id of the piece, for one it told is uncommitted.
    piece: Option<String>,
}

/// The Changes pane a menu was opened in, and the row it was opened on.
fn pressed(hub: &Hub, window: WindowId) -> Option<(PaneId, Option<Pressed<'_>>)> {
    let key = yd_ui::menu::context::pressed(hub, window)?;
    let rest = key.strip_prefix(PaneKind::Changes.slug())?;
    let (pane, _) = rest.strip_prefix('-')?.split_once('.')?;
    Some((PaneId(pane.parse().ok()?), row_at(key)))
}

/// The hunk that holds the line `at` names, or why that line cannot be put back: of what the pane
/// it was pressed in shows; elsewhere of what is uncommitted, else of the folder's changes.
pub(crate) fn hunk_at(hub: &Hub, window: WindowId, at: &Address) -> Result<Back, &'static str> {
    let part = at.part_text().and_then(|part| part.strip_prefix('L'));
    let first = part.and_then(|part| part.split(['-', ':']).next());
    let line: u32 = first.and_then(|n| n.parse().ok()).ok_or(NOTHING)?;
    let place = (at.id(), line);
    let on = pressed(hub, window);
    let told = match &on {
        Some((pane, _)) => {
            let cx = PaneCx {
                hub,
                pane: *pane,
                focused: false,
                edits: None,
            };
            let shown = picked(&cx).filter(|(_, scope)| *scope == Scope::Uncommitted);
            shown.map(|(commit, _)| commit)
        }
        None => yd_ui::shown::thread(hub, window).and_then(|thread| told(hub, &thread.id)),
    };
    let elsewhere = on.is_none();
    let row = on
        .and_then(|(_, row)| row)
        .filter(|row| row.path == at.id());
    let piece = told.map(|commit| piece(commit, row.as_ref(), place));
    match piece {
        Some(found) if !elsewhere || found.as_ref().err() != Some(&NOTHING) => found,
        _ => {
            let files = files(hub.model.tables.get(FEED));
            let (file, hunk) = found(&files, row.as_ref(), place)?;
            let path = file.path.clone();
            Ok(Back {
                path,
                hunk,
                piece: None,
            })
        }
    }
}

fn piece(
    commit: &Uncommitted,
    row: Option<&Pressed<'_>>,
    place: (&str, u32),
) -> Result<Back, &'static str> {
    let (files, ticked) = (pieces::files(commit), pieces::ticked(commit));
    let (file, hunk) = found(&files, row, place)?;
    let at = files.iter().position(|on| on.path == file.path);
    let of = at.and_then(|at| ticked.get(at));
    let id = of.and_then(|of| of.ids.get(hunk).or(of.whole.as_ref()));
    let piece = Some(id.ok_or("It cannot be put back just now")?.clone());
    let path = file.path.clone();
    Ok(Back { path, hunk, piece })
}

/// The file and the place of its hunk that changed `line`. The pressed `row` names its hunk.
fn found<'a>(
    files: &'a [Rc<File>],
    row: Option<&Pressed<'_>>,
    (path, line): (&str, u32),
) -> Result<(&'a File, usize), &'static str> {
    let file = files.iter().find(|file| file.path == path).ok_or(NOTHING)?;
    let hunks = file.diff.as_ref().map_or(&[][..], |diff| &diff.hunks);
    // Incident: a removed line's old number took the press on the new line of that number, and the
    // wrong change was put back.
    let hunk = match row {
        Some(row) if row.past => return Err("It is of an earlier version"),
        Some(Pressed {
            line: Some((n, hunk, l)),
            ..
        }) if *n == line => {
            let found = hunks.get(*hunk).and_then(|hunk| hunk.lines.get(*l));
            let changed = found.is_some_and(|l| {
                l.kind != LineKind::Context && number(l.kind, l.old, l.new) == Some(*n)
            });
            changed.then_some(*hunk)
        }
        _ => hunks.iter().position(|hunk| {
            let mut lines = hunk.lines.iter();
            lines.any(|l| l.kind == LineKind::Added && l.new == Some(line))
        }),
    };
    let hunk = hunk.ok_or(NOTHING)?;
    match file.status.as_str() {
        "A" => Err("A new file has no earlier version"),
        _ => Ok((file, hunk)),
    }
}

/// Shows `scope` in the pane in front, as pressing it does.
fn turn(win: &mut Win, pane: PaneId, scope: Scope) {
    let hub = win.hub.try_borrow().ok();
    let of = hub.and_then(|hub| Some(yd_ui::shown::of_pane(&hub, pane)?.id.clone()));
    change(win, pane, |state| state.scope = of.map(|of| (of, scope)));
}

/// Asks in the pane in front whether to put `back` back, as its own button does.
pub(crate) fn offer(win: &mut Win, tx: &mut Tx, back: Back) {
    let pane = crate::acts::front(win);
    let Back { path, hunk, piece } = back;
    let key = format!("{}-{}.ask.{path}:{hunk}", PaneKind::Changes.slug(), pane.0);
    let hub = win.hub.try_borrow().ok();
    let asked = hub.and_then(|hub| Asked::of(&hub, &path, hunk));
    turn(
        win,
        pane,
        match piece {
            Some(_) => Scope::Uncommitted,
            None => Scope::Branch,
        },
    );
    change(win, pane, |state| {
        if piece.is_some() {
            // What Yi is still writing shows no line for the question to stand under.
            state.open.insert((path, hunk));
            state.put_back = piece;
        } else {
            state.file = Some(path);
            state.confirm = asked;
        }
    });
    tx.scroll_key_to(key, 60.0);
}

/// Brings the changes of the file at `path` to the top of the pane in front: the chat's own edit
/// of it, else the file's in the folder. A path neither lists leaves the pane as it is.
pub(crate) fn of_file(win: &mut Win, tx: &mut Tx, path: &str) {
    let pane = crate::acts::front(win);
    let named = win.hub.try_borrow().ok().and_then(|hub| {
        let thread = yd_ui::shown::thread(&hub, win.window)?;
        let (ours, folder) = (edits::edits(thread), files(hub.model.tables.get(FEED)));
        let path = yd_core::address::in_folder(path, yd_ui::shown::works_in(&hub, thread));
        let on = |file: &Rc<File>| file.path == path;
        let own = ours.iter().position(on);
        own.map(|f| row_of(&ours, f, (ours.len(), 0, "")))
            .or_else(|| folder.iter().any(on).then(|| path.to_owned()))
    });
    if let Some(named) = named {
        let key = format!("{}-{}.row.{named}", PaneKind::Changes.slug(), pane.0);
        // The scope that lists the chat's own edits and the folder's files alike.
        turn(win, pane, Scope::Branch);
        change(win, pane, |state| state.file = Some(named));
        tx.scroll_key_to(key, 0.0);
    }
}
