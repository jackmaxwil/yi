//! Comments on a review's changed lines: each rides the chat's next prompt as one mark.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use yi_tui::colors::{Theme, leaf_name};
use yi_tui::composer::attach::MAX_THING;
use yi_tui::diffview::{self, DiffBudget};
use yi_types::same_file;

use crate::client::Outbound;
use crate::layout::PaneId;
use crate::model::{PaneContent, ReviewScope, SessionDiff, SessionId, SessionRow};
use crate::panes::ReviewPick;

use super::App;
use super::diffs::SideKind;

/// A line of a reviewed file that is still there, by its number in the file that results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    pub path: String,
    pub line: u64,
}

pub struct Placed {
    pub spot: Spot,
    /// What the line said: an edit moves its number, and may give it to another line.
    text: String,
    pub words: String,
    /// Its mark in the chat's draft: once the draft no longer holds it, the comment is gone.
    mark: String,
}

#[derive(Default)]
pub struct Comments {
    /// The line the cursor is on.
    pub at: Option<Spot>,
    /// The comment being typed under that line.
    pub draft: Option<String>,
    /// What that line said when the comment was opened.
    about: String,
    pub placed: Vec<Placed>,
}

/// Every line a comment can go on, in the order the review draws them, its text, and whether the
/// change put it there.
fn spots(diff: &SessionDiff, scope: ReviewScope) -> Vec<(Spot, String, bool)> {
    let files = crate::render::review_files(diff, scope).into_iter();
    files
        .flat_map(|(path, patch)| {
            let kept = yi_tui::diffview::kept(&patch).into_iter();
            kept.map(move |(line, text, added)| {
                let path = path.clone();
                (Spot { path, line }, text, added)
            })
        })
        .collect()
}

/// What the next prompt says for a comment: the place, the words and the line they are about.
fn said(spot: &Spot, text: &str, words: &str) -> String {
    let Spot { path, line } = spot;
    let name = leaf_name(path);
    format!(
        "{path}#L{line}\nMy review comment on {name} line {line}: \"{words}\"\n\
         The line it is about, as the review shows it:\n{text}"
    )
}

impl Comments {
    /// Each comment, the one being typed last: where it is, the text its line had, and its row.
    fn rows(&self, theme: &Theme) -> Vec<(&Spot, &str, Line<'static>)> {
        let you = Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD);
        let plain = Style::default().fg(theme.text);
        let row = |mark: &str, words| {
            Line::from(vec![Span::styled(format!("      {mark} "), you), words])
        };
        let placed = self.placed.iter().map(|placed| {
            let words = Span::styled(placed.words.clone(), plain);
            (&placed.spot, placed.text.as_str(), row("You ·", words))
        });
        let open = self
            .at
            .as_ref()
            .zip(self.draft.as_ref())
            .map(|(at, draft)| {
                let hint = "▌Comment on this line; ↵ adds it to the next prompt · esc drops it";
                let words = match draft.as_str() {
                    "" => Span::styled(hint, theme.dim_style()),
                    draft => Span::styled(format!("{draft}▌"), plain),
                };
                (at, self.about.as_str(), row("›", words))
            });
        placed.chain(open).collect()
    }

    /// The review's key row, and how many comments the chat's draft holds.
    pub(crate) fn keys(
        comments: Option<&Self>,
        bring: Option<&super::draft::settle::Bring>,
    ) -> String {
        let on_line = comments.is_some_and(|comments| comments.at.is_some());
        let keys = if on_line {
            "↑/↓ line · ↵ comment on it · esc back to the files".to_owned()
        } else {
            super::draft::settle::review_keys(bring).replace("↑/↓ file", "↑/↓ file · ↵ comment")
        };
        match comments.map_or(0, |comments| comments.placed.len()) {
            0 => keys,
            count => format!(
                "{} in the draft · {keys}",
                yi_tui::cell::count_label(count, "comment")
            ),
        }
    }
}

/// Lines an edit may have moved a line by for it to be known again by its text.
const NEAR: u64 = 50;

/// The number a line has now: the nearest one to `was` with the text it had.
fn now_at(patch: &str, was: u64, text: &str) -> Option<u64> {
    let lines = diffview::kept(patch).into_iter();
    lines
        .filter(|(at, now, _)| now == text && at.abs_diff(was) <= NEAR)
        .map(|(at, ..)| at)
        .min_by_key(|at| at.abs_diff(was))
}

/// Draws `row` whole; one whose line is not there says which line it was.
fn boxed(row: &Line<'static>, lost: Option<&Spot>, width: usize) -> Vec<Line<'static>> {
    let mut row = row.clone();
    if let Some(Spot { path, line }) = lost {
        let was = format!("{}:{line}, not here now · ", leaf_name(path));
        row.spans.insert(1, Span::raw(was));
    }
    yi_tui::wrap::wrap_line(&row, width, "        ")
}

/// Draws the comments on files that are not among `files`; hands back the row of the open one.
pub(crate) fn strays(
    comments: Option<&Comments>,
    files: &[(String, String)],
    width: usize,
    theme: &Theme,
    body: &mut Vec<Line<'static>>,
) -> Option<usize> {
    let rows = comments.map(|comments| comments.rows(theme));
    let shown = |spot: &Spot| home(files, &spot.path).is_some();
    let mut last = None;
    for (spot, _, row) in rows.into_iter().flatten().filter(|(spot, ..)| !shown(spot)) {
        last = Some((body.len(), spot));
        body.extend(boxed(&row, Some(spot), width));
    }
    let comments = comments.filter(|comments| comments.draft.is_some());
    let (row, spot) = last?;
    (comments?.at.as_ref() == Some(spot)).then_some(row)
}

/// The one file of `files` a comment is on: a name that fits two is the nearest in length.
fn home<'a>(files: &'a [(String, String)], on: &str) -> Option<&'a (String, String)> {
    let rooted = |path: &str| std::path::Path::new(path).is_absolute();
    let same = files
        .iter()
        .filter(|(path, _)| path == on || (rooted(path) != rooted(on) && same_file(path, on)));
    same.min_by_key(|(path, _)| path.len().abs_diff(on.len()))
}

/// Draws one file's patch into `body`, its comments under their lines and those whose line is gone
/// above them all; hands back the row each line starts at with its number, and the cursor's row.
pub(crate) fn draw(
    comments: Option<&Comments>,
    (files, path, patch): (&[(String, String)], &str, &str),
    width: usize,
    theme: &Theme,
    body: &mut Vec<Line<'static>>,
) -> (Vec<(usize, u64)>, Option<usize>) {
    let (mut lines, mut cursor) = (Vec::new(), None);
    let here = |on: &str| home(files, on).is_some_and(|(at, _)| at == path);
    let rows = comments.map(|comments| comments.rows(theme));
    let rows: Vec<_> = (rows.into_iter().flatten())
        .filter(|(spot, ..)| here(&spot.path))
        .map(|(spot, text, row)| (now_at(patch, spot.line, text), spot, row))
        .collect();
    let at = comments.and_then(|comments| {
        let at = comments.at.as_ref().filter(|at| here(&at.path))?;
        match comments.draft {
            Some(_) => Some(rows.last()?.0),
            None => Some(Some(at.line)),
        }
    });
    for (_, spot, row) in rows.iter().filter(|(now, ..)| now.is_none()) {
        cursor = (at == Some(None)).then_some(body.len());
        body.extend(boxed(row, Some(spot), width));
    }
    for (line, drawn) in diffview::numbered(patch, width, theme, DiffBudget::FULL) {
        let Some(line) = line else {
            body.extend(drawn);
            continue;
        };
        lines.push((body.len(), line));
        if at == Some(Some(line)) {
            cursor = Some(body.len());
            body.extend(lit(drawn, theme));
        } else {
            body.extend(drawn);
        }
        for (_, _, row) in rows.iter().filter(|(now, ..)| *now == Some(line)) {
            body.extend(boxed(row, None, width));
        }
    }
    (lines, cursor)
}

/// Cells a press on a line's number takes: the diff's indent, sign and three digits.
const NUMBER: u16 = 8;

/// Where each chip, file row and line number of a drawn review sits in a pane whose text starts at
/// `inner`, its body scrolled to `top`.
pub(crate) fn review_hits(
    review: &crate::panes::Review,
    inner: ratatui::layout::Rect,
    top: usize,
) -> Vec<(ratatui::layout::Rect, ReviewPick)> {
    use ratatui::layout::Rect;
    let chips = review.scopes.iter().map(|(x, w, scope)| {
        let at = inner.x.saturating_add(*x);
        (Rect::new(at, inner.y, *w, 1), ReviewPick::Scope(*scope))
    });
    let rows = review.files.iter().map(|(row, index)| {
        let y = inner.y.saturating_add(u16::try_from(*row).unwrap_or(0));
        (
            Rect::new(inner.x, y, inner.width, 1),
            ReviewPick::File(*index),
        )
    });
    let numbers = review.lines.iter().filter_map(|(row, file, line)| {
        let down = row.checked_sub(top)?.checked_add(review.head.len())?;
        let y = inner.y.saturating_add(u16::try_from(down).ok()?);
        let at = Rect::new(inner.x, y, inner.width.min(NUMBER), 1);
        Some((at, ReviewPick::Line(*file, *line)))
    });
    let all = chips.chain(rows).chain(numbers);
    all.filter(|(at, _)| at.bottom() <= inner.bottom())
        .collect()
}

/// A line's rows with the cursor on them.
fn lit(rows: Vec<Line<'static>>, theme: &Theme) -> Vec<Line<'static>> {
    let band = Style::default().bg(theme.selection_bg());
    let mark = |(at, mut row): (usize, Line<'static>)| {
        for span in &mut row.spans {
            span.style = span.style.patch(band);
        }
        if let Some(indent) = row.spans.first_mut().filter(|_| at == 0) {
            *indent = Span::styled("  ▸ ", band.fg(theme.text));
        }
        row
    };
    rows.into_iter().enumerate().map(mark).collect()
}

impl App {
    /// The palette's and the menu's way in: the focused chat's Review with a line picked.
    pub(super) fn comment_on_review(&mut self, outbound: &Outbound) {
        if self.on_review().is_none() {
            let session = self.state.focused_session();
            let here = self.state.tab().map(|tab| tab.layout.pane_ids());
            let open = here.unwrap_or_default().into_iter().find(|id| {
                let pane = self.state.panes.get(id).map(|pane| &pane.content);
                matches!(pane, Some(PaneContent::SessionDiff { session: shown, .. })
                    if Some(shown) == session.as_ref())
            });
            match open {
                Some(pane) => self.focus_pane(pane),
                None => self.toggle_side(outbound, SideKind::Diff),
            }
        }
        if let Some(session) = self.on_review() {
            // The uncommitted view draws its pieces to tick, and no comments.
            if let Some(PaneContent::SessionDiff { scope, .. }) =
                self.state.focused_pane_mut().map(|pane| &mut pane.content)
                && *scope == ReviewScope::Uncommitted
            {
                *scope = ReviewScope::default();
            }
            self.start_comment(&session);
        }
    }

    fn scope_here(&self) -> ReviewScope {
        match self.state.focused_pane().map(|pane| &pane.content) {
            Some(PaneContent::SessionDiff { scope, .. }) => *scope,
            _ => ReviewScope::default(),
        }
    }

    /// True when the box holds words, which nothing but its own keys may move or drop.
    fn busy(&mut self, session: &SessionId) -> bool {
        let draft = self.diff_mut(session).comments.draft.as_ref();
        let busy = draft.is_some_and(|words| !words.trim().is_empty());
        if busy {
            self.note("a comment is open: ↵ adds it, esc drops it");
            self.follow_comment();
        }
        busy
    }

    /// Opens the box on the line the cursor is on; false when an edit took that line away.
    fn open_comment(&mut self, session: &SessionId, scope: ReviewScope) -> bool {
        let diff = self.diff_mut(session);
        let mut all = spots(diff, scope).into_iter();
        let text = all.find(|(spot, ..)| Some(spot) == diff.comments.at.as_ref());
        diff.comments.draft = text.is_some().then(String::new);
        diff.comments.about = text.map(|(_, text, _)| text).unwrap_or_default();
        diff.comments.draft.is_some()
    }

    /// Puts the cursor on the selected file's first line the change put there.
    fn start_comment(&mut self, session: &SessionId) {
        if self.busy(session) {
            return;
        }
        let scope = self.scope_here();
        let diff = self.diff_mut(session);
        let files = crate::render::review_files(diff, scope);
        let path = files.get(diff.selected).map(|(path, _)| path.as_str());
        let all = spots(diff, scope);
        let here = || all.iter().filter(|(spot, ..)| Some(&*spot.path) == path);
        let first = here().find(|(.., added)| *added).or_else(|| here().next());
        diff.comments.draft = None;
        diff.comments.at = first.map(|(spot, ..)| spot.clone());
        if first.is_none() {
            self.note("no line of this file is left to comment on");
        }
        self.follow_comment();
    }

    fn follow_comment(&mut self) {
        if let Some(pane) = self.state.focused_pane_mut()
            && let PaneContent::SessionDiff { ui, .. } = &mut pane.content
        {
            (ui.follow, ui.touched) = (true, true);
        }
        self.dirty = true;
    }

    /// True once the key was the comment's: with no cursor only Enter is, and with one a key that
    /// is not its own puts the cursor away and does what it does in the review.
    pub(super) fn comment_key(&mut self, session: &SessionId, key: KeyEvent) -> bool {
        let scope = self.scope_here();
        if scope == ReviewScope::Uncommitted {
            return false;
        }
        let typed = !key.modifiers.contains(KeyModifiers::CONTROL);
        let comments = &mut self.diff_mut(session).comments;
        let taken = match (&mut comments.draft, key.code) {
            (Some(draft), KeyCode::Char(c)) if typed => {
                draft.push(c);
                true
            }
            (Some(draft), KeyCode::Backspace) => {
                draft.pop();
                true
            }
            (Some(_), KeyCode::Enter) => {
                self.place_comment(session, scope);
                true
            }
            (Some(_), KeyCode::Esc) => {
                comments.draft = None;
                true
            }
            (Some(_), _) => true,
            (None, KeyCode::Enter) => {
                if comments.at.is_none() || !self.open_comment(session, scope) {
                    self.start_comment(session);
                }
                true
            }
            (None, KeyCode::Up | KeyCode::Down) if comments.at.is_some() => {
                self.step_comment(session, scope, key.code == KeyCode::Down);
                true
            }
            (None, KeyCode::Esc) => comments.at.take().is_some(),
            (None, _) => {
                comments.at = None;
                false
            }
        };
        if taken {
            self.follow_comment();
        }
        taken
    }

    fn step_comment(&mut self, session: &SessionId, scope: ReviewScope, down: bool) {
        let diff = self.diff_mut(session);
        let all = spots(diff, scope);
        let on = (all.iter()).position(|(spot, ..)| Some(spot) == diff.comments.at.as_ref());
        let next = match (on, down) {
            (Some(on), true) => on.saturating_add(1).min(all.len().saturating_sub(1)),
            (Some(on), false) => on.saturating_sub(1),
            (None, _) => 0,
        };
        let spot = all.into_iter().nth(next).map(|(spot, ..)| spot);
        let files = crate::render::review_files(diff, scope);
        let file = spot
            .as_ref()
            .and_then(|spot| files.iter().position(|(path, _)| *path == spot.path));
        diff.selected = file.unwrap_or(diff.selected);
        diff.comments.at = spot;
    }

    /// Hands the typed comment to the chat's draft; refused, it stays under its line.
    fn place_comment(&mut self, session: &SessionId, scope: ReviewScope) {
        let diff = self.diff_mut(session);
        let words = diff.comments.draft.take().unwrap_or_default();
        let words = words.trim().to_owned();
        let Some(mut spot) = diff.comments.at.clone().filter(|_| !words.is_empty()) else {
            return;
        };
        let text = diff.comments.about.clone();
        let files = crate::render::review_files(diff, scope);
        let patch = home(&files, &spot.path);
        if let Some(line) = patch.and_then(|(_, patch)| now_at(patch, spot.line, &text)) {
            spot.line = line;
            diff.comments.at = Some(spot.clone());
        }
        let own = said(&spot, "", &words).len();
        let sent = said(&spot, &text, &words);
        let label = format!("{}:{}", leaf_name(&spot.path), spot.line);
        let mark = if own > MAX_THING {
            Err(format!(
                "this comment is {own} bytes with its place, over the cap of {MAX_THING} (MAX_THING): shorten it, or esc drops it"
            ))
        } else {
            self.attach(session, &label, &sent)
        };
        match mark {
            Ok(mark) => {
                let placed = Placed {
                    spot,
                    text,
                    words,
                    mark,
                };
                self.diff_mut(session).comments.placed.push(placed);
                // A review stays on its chat when the pane beside it goes to another one.
                if self.state.parked.contains_key(session) {
                    let row = self.state.sessions.get(session);
                    let name = row.map_or_else(|| session.0.clone(), SessionRow::label);
                    self.note(&format!("in the draft of {name}, not of the chat shown"));
                }
            }
            Err(why) => {
                self.diff_mut(session).comments.draft = Some(words);
                self.note(&why);
            }
        }
    }

    pub(super) fn comment_paste(&mut self, text: &str) -> bool {
        let Some(session) = self.on_review() else {
            return false;
        };
        if let Some(draft) = &mut self.diff_mut(&session).comments.draft {
            let line = text.replace("\r\n", " ").replace(['\r', '\n', '\t'], " ");
            let shown = |c: &char| !c.is_control() && !yi_types::encoding::invisible(*c);
            draft.extend(line.chars().filter(shown));
            self.follow_comment();
        }
        true
    }

    /// A press on a line's number opens a comment under it.
    pub(super) fn comment_press(&mut self, pane: PaneId, file: usize, line: u64) {
        self.focus_pane(pane);
        let Some(session) = self.on_review() else {
            return;
        };
        if self.busy(&session) {
            return;
        }
        let scope = self.scope_here();
        let diff = self.diff_mut(&session);
        let Some((path, _)) = crate::render::review_files(diff, scope)
            .into_iter()
            .nth(file)
        else {
            return;
        };
        diff.selected = file;
        diff.comments.at = Some(Spot { path, line });
        self.open_comment(&session, scope);
        self.dirty = true;
    }

    /// Invariant: a review shows the comments its chat's draft still holds, so one taken out of the
    /// draft or sent is not shown as waiting.
    pub(crate) fn settle_comments(&mut self) {
        let waiting = |(id, diff): (&SessionId, &SessionDiff)| {
            (!diff.comments.placed.is_empty()).then(|| id.clone())
        };
        let sessions: Vec<SessionId> = self.state.diffs.iter().filter_map(waiting).collect();
        for session in sessions {
            let drafts: Vec<String> = (self.state.chats_mut(&session).iter())
                .map(|chat| chat.app.composer_text())
                .collect();
            let held = |placed: &Placed| drafts.iter().any(|draft| draft.contains(&placed.mark));
            let gone = (self.state.diffs.get(&session))
                .is_some_and(|diff| !diff.comments.placed.iter().all(held));
            if gone {
                self.diff_mut(&session).comments.placed.retain(held);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with a comment on a name two files end in put on the other: git names a file from the
    /// root, an edit from the disk.
    #[test]
    fn a_comment_is_on_one_file_however_the_others_end() {
        let files = |paths: &[&str]| -> Vec<(String, String)> {
            let whole = |path: &&str| ((*path).to_owned(), String::new());
            paths.iter().map(whole).collect()
        };
        let (from_git, on_disk) = (["app/ü.json", "ü.json"], ["/r/app/ü.json", "/r/ü.json"]);
        for (listed, on, want) in [
            (from_git, "ü.json", Some("ü.json")),
            (from_git, "/r/ü.json", Some("ü.json")),
            (from_git, "/r/app/ü.json", Some("app/ü.json")),
            (on_disk, "ü.json", Some("/r/ü.json")),
            (on_disk, "app/ü.json", Some("/r/app/ü.json")),
            (["app/ü.json", "b.rs"], "ü.json", None),
        ] {
            let listed = files(&listed);
            let found = home(&listed, on).map(|(path, _)| path.as_str());
            assert_eq!(found, want, "{on} in {listed:?}");
        }
    }

    /// Dies with a comment drawn under another line that happens to read the same, further off than
    /// an edit moves one, or under the first such line and not the nearest.
    #[test]
    fn a_line_is_known_again_by_its_text_near_its_number() {
        let patch = |first: u64| {
            let far = first + 90;
            format!(
                "--- a/x.rs\n+++ b/x.rs\n@@ -{first},1 +{first},1 @@\n naïve }}\n@@ -{far},1 +{far},1 @@\n naïve }}\n"
            )
        };
        assert_eq!(now_at(&patch(10), 60, "naïve }"), Some(100));
        assert_eq!(now_at(&patch(10), 10 + NEAR, "naive }"), None);
        assert_eq!(now_at(&patch(110), 60, "naïve }"), Some(110));
        assert_eq!(now_at(&patch(111), 60, "naïve }"), None);
    }
}
