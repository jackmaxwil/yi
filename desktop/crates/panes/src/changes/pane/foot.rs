//! Under the uncommitted files: the message, what a commit would take, and how the last one went.
//! A Mac draws it all in the pane; a phone draws a bar there, and the message in a sheet over it.

#[cfg(test)]
mod tests;

use std::time::Duration;

use rune::{
    Cursor, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, auto_grow, col, el, row, spacer, text,
    text_input,
};
use yd_core::ids::{Millis, PaneId};
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::commits::{CommitAct, Doing, Uncommitted};
use yd_core::row::Dot;
use yd_core::tokens::Tokens;
use yd_ui::a11y;
use yd_ui::grid_view::view::narrow;
use yd_ui::kit::button::{Button, button, off};
use yd_ui::kit::status::thread_dot;
use yd_ui::pane::{PaneCx, SCENE_PANE};
use yd_ui::theme::look::{BODY, CODE_LINE, LABEL, TITLE, colour, white};
use yd_ui::theme::scale::{HANDLE, NOTE, POPOVER, RADIUS_COMPOSER, SHADOW_NEAR, WELL};
use yd_ui::win::{Field, Hub, Win, dispatch, field};

use super::{Scope, State, change, faint};

/// The sheet over everything a narrow window draws, as the bell's panel is.
const OVER: i16 = 60;

const fn message_of(pane: PaneId) -> Field {
    field(pane, "message")
}

/// Does `act` to the uncommitted work of the thread `pane` shows.
pub fn act(win: &mut Win, pane: PaneId, act: CommitAct, tx: &mut Tx) {
    let hub = win.hub.try_borrow().ok();
    let thread = hub.and_then(|hub| Some(yd_ui::shown::of_pane(&hub, pane)?.id.clone()));
    if let Some(thread) = thread {
        dispatch(win, Msg::Commit(thread, act));
        // The poll asks what changed, and brings the message up.
        tx.wake_after(Duration::ZERO);
    }
}

/// The Changes panes in front in this window, the filling one alone where one fills it.
pub(super) fn panes(win: &Win) -> Vec<PaneId> {
    let Ok(hub) = win.hub.try_borrow() else {
        return Vec::new();
    };
    let grid = &hub.model.grid;
    let Some(window) = grid.window(win.window) else {
        // A pane drawn alone, as a scene's is.
        return vec![SCENE_PANE];
    };
    if narrow::of(&hub, win.window).is_some_and(|one| one.screen != narrow::Screen::Pane) {
        return Vec::new();
    }
    let fills = grid.fills(win.window);
    let docked = window.layout.docked().map(|(pane, _)| pane);
    let front = |pane: &PaneId| window.layout.front(*pane) == Some(*pane);
    docked
        .filter(|pane| grid.kind(*pane) == Some(PaneKind::Changes))
        .filter(|pane| fills.map_or_else(|| front(pane), |fills| fills == *pane))
        .collect()
}

/// Keeps the Changes panes a window shows with their folders: asks what changed once a look is
/// due, and brings up a message another app, a draft or a commit changed. A window's poll calls it.
pub fn follow(win: &mut Win, tx: &mut Tx, now: Millis) -> bool {
    let mut changed = false;
    for pane in panes(win) {
        let Ok(hub) = win.hub.try_borrow() else {
            return changed;
        };
        let Some(id) = yd_ui::shown::of_pane(&hub, pane).map(|thread| thread.id.clone()) else {
            continue;
        };
        let wire = &hub.model.wire;
        let due = wire.look_due(&id, now);
        let commit = wire.commits.get(&id);
        let text = commit.map_or_else(String::new, |commit| commit.message.clone());
        let leads = commit.is_some_and(Uncommitted::leads);
        let idle = commit.is_none_or(|commit| commit.run.is_none());
        let said = commit.and_then(|commit| commit.said.as_ref());
        let state = hub.panes.get::<State>(Some(pane));
        let picked = state.and_then(|state| state.scope.as_ref());
        let fresh = leads && picked.is_none_or(|(of, _)| *of != id);
        let moved = state.is_none_or(|state| state.writes.as_ref() != Some(&id));
        // A line that was there when the sheet came up is an earlier commit's.
        let news = state.and_then(|state| state.sheet.as_ref());
        let news = news.is_some_and(|(_, before)| before.as_ref() != said);
        let shuts = idle && news && said.is_some_and(|(well, _)| *well);
        drop(hub);
        match due {
            Some(Millis(0)) => dispatch(win, Msg::Commit(id.clone(), CommitAct::Look(now))),
            Some(wait) => tx.wake_after(Duration::from_millis(wait.0)),
            None => {}
        }
        if fresh || moved || shuts {
            changed = true;
            change(win, pane, |state| {
                if fresh {
                    // Later work of Yi's moves no view a person is reading.
                    (state.scope, state.put_back) = (Some((id.clone(), Scope::Uncommitted)), None);
                }
                state.writes = Some(id.clone());
                if shuts {
                    state.sheet = None;
                }
            });
        }
        if shuts {
            tx.blur();
        }
        let edit = win.edits.entry(message_of(pane)).or_insert_with(blank);
        if edit.text != text {
            crate::code_view::edit::put(edit, &text);
            changed = true;
        }
    }
    changed
}

/// The phone's keyboard else shows "send" where a line ends.
fn blank() -> TextEdit {
    TextEdit::new("").with_return_inserts_newline(true)
}

/// Invariant: the field may hold another thread's words until the next poll, which are never told
/// as this one's.
fn typed(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    let own = win.hub.try_borrow().ok().and_then(|hub| {
        let thread = yd_ui::shown::of_pane(&hub, pane)?.id.clone();
        let state = hub.panes.get::<State>(Some(pane))?;
        Some(state.writes.as_ref() == Some(&thread))
    });
    let text = win
        .edits
        .get(&message_of(pane))
        .map(|edit| edit.text.clone());
    if let Some(text) = text.filter(|_| own == Some(true)) {
        act(win, pane, CommitAct::Write(text), tx);
    }
}

/// What the foot and the sheet are drawn from.
pub struct Foot<'a> {
    pub pane: &'a PaneCx<'a>,
    pub key: &'a str,
    pub commit: &'a Uncommitted,
}

impl Foot<'_> {
    fn tokens(&self) -> &Tokens {
        self.pane.tokens()
    }

    fn press(&self, part: &str, kind: Button, words: &str, act_of: CommitAct) -> El {
        let pane = self.pane.pane;
        button(self.tokens(), kind, words, None)
            .key(format!("{}.{part}", self.key))
            .label(words.to_owned())
            .on_press(move |win: &mut Win, tx: &mut Tx| act(win, pane, act_of.clone(), tx))
    }

    /// The message as it is typed. ⌘↵ commits it, and Esc gives the keys back.
    fn message(&self) -> El {
        let (tokens, pane) = (self.tokens(), self.pane.pane);
        let edit = self
            .pane
            .edits
            .and_then(|edits| edits.get(&message_of(pane)));
        let kept = TextEdit::new(self.commit.message.as_str());
        let style = BODY.lh(18.0);
        let field = text_input(edit.unwrap_or(&kept), style)
            .key(format!("{}.message", self.key))
            .w_full()
            .label("Commit message")
            .placeholder("Message", colour(tokens.faint))
            .color(colour(tokens.fg))
            .caret(colour(tokens.accent), a11y::selection(tokens))
            .spellcheck(true)
            .on_edit(move |win: &mut Win| win.edits.entry(message_of(pane)).or_insert_with(blank))
            .on_input_change(move |win: &mut Win, tx: &mut Tx| typed(win, pane, tx))
            .on_input_key(move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| {
                match event.key {
                    Key::Enter if event.mods.cmd => {
                        act(win, pane, CommitAct::Commit { push: false }, tx);
                    }
                    Key::Escape => tx.blur(),
                    _ => return false,
                }
                true
            });
        let field = auto_grow(field, 1, 8);
        let drafts = self.commit.drafting().then(|| {
            let turning = thread_dot(tokens, Dot::Work, 9.0, false);
            turning
                .key(format!("{}.drafting", self.key))
                .label("Yi is drafting")
        });
        row()
            .key(format!("{}.box", self.key))
            .w_full()
            .px(10.0)
            .py(8.0)
            .gap(8.0)
            .radius(yd_ui::theme::scale::RADIUS_MESSAGE.of(tokens))
            .fill(colour(NOTE.of(tokens)))
            .border(1.0, colour(tokens.control_line))
            .child(field.grow(1.0).min_w(0.0))
            .children(drafts)
    }

    /// The commit or push running with its hook's words and Stop, or how the last one ended.
    fn standing(&self) -> Vec<El> {
        let (tokens, commit) = (self.tokens(), self.commit);
        let said = |words: &str, ink| {
            let words = text(words.to_owned()).font(LABEL).color(colour(ink));
            words.wrap_anywhere().min_w(0.0).shrink()
        };
        let mut rows = Vec::new();
        let printed = match &commit.run {
            Some(run) => &run.output,
            None => &commit.output,
        };
        let ended = commit.said.as_ref();
        if let Some(run) = &commit.run {
            let words = match run.doing {
                Doing::Push => "Pushing…",
                Doing::Commit | Doing::Other(_) => "Committing…",
            };
            let words = said(words, tokens.fg).key(format!("{}.running", self.key));
            let stop = self.press("stop", Button::Plain, "Stop", CommitAct::Stop);
            let line = row().w_full().gap(8.0).center_y();
            rows.push(line.child(words).child(spacer()).child(stop));
        } else if let Some((well, words)) = ended {
            let ink = if *well { tokens.ok } else { tokens.refused };
            rows.push(said(words, ink).key(format!("{}.said", self.key)));
        } else if let Some(why) = commit.shown.as_ref().and_then(|s| s.refused.as_ref()) {
            rows.push(said(why, tokens.refused).key(format!("{}.refused", self.key)));
        }
        // A hook that let the commit through has nothing left to say.
        if commit.run.is_some() || ended.is_some_and(|(well, _)| !well) {
            let printed = printed.trim_end();
            let lines = text(printed.to_owned()).font(CODE_LINE);
            let lines = lines.color(colour(tokens.dim)).wrap_anywhere();
            let shown = col()
                .key(format!("{}.output", self.key))
                .w_full()
                .max_h(120.0)
                .px(8.0)
                .py(4.0)
                .radius(yd_ui::theme::scale::RADIUS_CHIP.of(tokens))
                .fill(colour(WELL.of(tokens)))
                .scroll(ScrollSpec { stick_bottom: true })
                .child(lines.min_w(0.0));
            rows.extend((!printed.is_empty()).then_some(shown));
        }
        rows
    }

    /// Nothing is ticked.
    fn none(&self) -> bool {
        self.commit.tally().picked == 0
    }

    fn clean(&self) -> bool {
        self.commit.files().is_empty()
    }

    /// "2 of 4" or, with all of it committed, the commits that wait to be pushed.
    fn counted(&self) -> Option<String> {
        if self.clean() {
            let ahead = self.commit.to().map_or(0, |to| to.ahead);
            return (ahead > 0).then(|| format!("↑{ahead}"));
        }
        let tally = self.commit.tally();
        Some(format!("{} of {}", tally.picked, tally.pieces))
    }

    /// Where a push goes, when that is not the branch's own name on `origin`.
    fn elsewhere(&self) -> Option<String> {
        let (shown, to) = (self.commit.shown.as_ref()?, self.commit.to()?);
        let own = shown.branch.as_ref() == Some(&to.branch) && to.remote == "origin";
        (!own).then(|| to.name())
    }

    /// What the host says of the whole list.
    fn note(&self) -> Option<El> {
        let note = self.commit.shown.as_ref()?.note.as_deref()?;
        let words = faint(self.tokens(), note).wrap_anywhere();
        let words = words.min_w(0.0).shrink();
        Some(words.key(format!("{}.note", self.key)))
    }

    /// The branch a commit lands on.
    fn branch(&self) -> Option<El> {
        let branch = self.commit.shown.as_ref()?.branch.as_deref()?;
        let words = match self.elsewhere() {
            Some(to) => format!("{branch} → {to}"),
            None => branch.to_owned(),
        };
        let words = faint(self.tokens(), &words).wrap_anywhere();
        let words = words.min_w(0.0).shrink();
        Some(words.key(format!("{}.branch", self.key)))
    }

    /// The push of what is committed, with what is ticked when something is.
    fn push(&self, part: &str) -> El {
        let act = CommitAct::Commit { push: true };
        let push = self.press(part, Button::Plain, "Push", act);
        match self.commit.to() {
            Some(to) => push.help(to.name()),
            None => push,
        }
    }

    /// Asks for a message, or stops the one on its way. Words the person wrote are not Yi's to
    /// replace, so over them there is no such button.
    fn draft(&self) -> Option<El> {
        let free = self.commit.drafting() || (self.commit.draftable() && !self.none());
        let (words, act) = match self.commit.drafting() {
            true => ("Stop", CommitAct::Stop),
            false => ("Draft", CommitAct::Draft),
        };
        free.then(|| self.press("draft", Button::Ghost, words, act))
    }

    /// The push alone, once all that is ticked is committed.
    fn push_only(&self) -> Option<El> {
        let ahead = self.commit.to().is_some_and(|to| to.ahead > 0);
        let free = self.commit.run.is_none();
        (self.none() && ahead && free).then(|| self.push("push"))
    }

    /// Whether a commit can be asked for now.
    fn free(&self) -> bool {
        let shown = self.commit.shown.as_ref();
        let refused = shown.is_some_and(|shown| shown.refused.is_some());
        self.commit.run.is_none() && !refused && !self.clean()
    }

    /// The button named Commit, which nothing ticked leaves off.
    fn commits(&self, part: &str) -> El {
        let commit = button(self.tokens(), Button::Primary, "Commit", None);
        let commit = commit.key(format!("{}.{part}", self.key)).label("Commit");
        match self.none() {
            true => off(commit, "Commit", "nothing is ticked"),
            false => commit,
        }
    }

    /// Commits what is ticked, and with a place to push to pushes it too.
    fn presses(&self) -> Vec<El> {
        if !self.free() {
            return Vec::new();
        }
        let pane = self.pane.pane;
        let commit = self
            .commits("commit")
            .on_press(move |win: &mut Win, tx: &mut Tx| {
                act(win, pane, CommitAct::Commit { push: false }, tx)
            });
        let push = (self.commit.to().is_some() && !self.none()).then(|| self.push("commit-push"));
        [self.draft(), push, Some(commit)]
            .into_iter()
            .flatten()
            .collect()
    }

    /// The Mac's: the message and the presses, or nothing once all is committed and pushed.
    pub fn wide(&self) -> Option<El> {
        let presses = self.presses().into_iter().chain(self.push_only());
        let presses: Vec<El> = presses.collect();
        let line = (!presses.is_empty()).then(|| {
            let line = row().w_full().flex_wrap().gaps(6.0, 8.0).justify_end();
            line.children(presses)
        });
        let message = (!self.clean()).then(|| self.message());
        let parts = self.standing().into_iter().chain(message);
        self.held(parts.chain(line).chain(self.note()).collect())
    }

    fn held(&self, parts: Vec<El>) -> Option<El> {
        if parts.is_empty() {
            return None;
        }
        let tokens = self.tokens();
        let held = col()
            .key(self.key.to_owned())
            .w_full()
            .px(10.0)
            .py(8.0)
            .gap(8.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], colour(white(tokens.lines)));
        Some(held.children(parts))
    }

    /// The phone's bar: what is ticked, and the button that opens the sheet.
    pub fn bar(&self) -> Option<El> {
        let (tokens, pane) = (self.tokens(), self.pane.pane);
        let count = self.counted().map(|count| {
            let count = text(count).key(format!("{}.count", self.key));
            count.font(TITLE).color(colour(tokens.fg))
        });
        let thread = self.pane.thread().map(|thread| thread.id.clone());
        let of = thread.map(|id| (id, self.commit.said.clone()));
        let opens = self.free().then(|| {
            self.commits("open").on_press(move |win: &mut Win| {
                let of = of.clone();
                change(win, pane, |state| state.sheet = of);
            })
        });
        let presses: Vec<El> = opens.into_iter().chain(self.push_only()).collect();
        let line = (count.is_some() || !presses.is_empty()).then(|| {
            let line = row().w_full().gap(8.0).center_y();
            line.children(count).child(spacer()).children(presses)
        });
        let parts = self.standing().into_iter().chain(line);
        self.held(parts.chain(self.note()).collect())
    }

    /// The phone's sheet: where the commit goes, the message and the presses.
    fn sheet(&self, under: f32, room: f32) -> El {
        let tokens = self.tokens();
        let presses = self.presses();
        let presses = (!presses.is_empty()).then(|| {
            let even = |part: El| part.grow(1.0).justify_center();
            row()
                .w_full()
                .gap(8.0)
                .children(presses.into_iter().map(even))
        });
        let corner = RADIUS_COMPOSER.of(tokens);
        // Less than a finger tall: the shade over the rest of the window closes it too.
        let grab = row()
            .key(format!("{}.shut", self.key))
            .role("button")
            .label("Close")
            .w_full()
            .h(24.0)
            .center()
            .cursor(Cursor::Pointer);
        let handle = colour(HANDLE.of(tokens).alpha(0.3));
        let grab = grab.child(el().w(32.0).h(4.0).radius(2.0).fill(handle));
        let pane = self.pane.pane;
        // What is under the handle but the presses scrolls, so they never leave the window.
        let fixed = 60.0 + if presses.is_some() { 60.0 } else { 0.0 };
        let body = col()
            .w_full()
            .gap(10.0)
            .children(self.branch())
            .children(self.note())
            .children(self.standing())
            .child(self.message());
        let body = col()
            .key(format!("{}.body", self.key))
            .w_full()
            .max_h((room - fixed).max(120.0))
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(body);
        col()
            .key(format!("{}.sheet", self.key))
            .pin(Some(0.0), None, Some(0.0), Some(0.0))
            .paint_order(OVER)
            .px(12.0)
            .pb(under + 10.0)
            .gap(10.0)
            .corners([corner, corner, 0.0, 0.0])
            .fill(colour(POPOVER.of(tokens)))
            .child(grab.on_press(move |win: &mut Win, tx: &mut Tx| shut(win, pane, tx)))
            .child(body)
            .children(presses)
    }
}

fn shut(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    tx.blur();
    change(win, pane, |state| state.sheet = None);
}

/// Whether the commit sheet of `pane` is up.
pub(crate) fn up(hub: &Hub, pane: PaneId) -> bool {
    let state = hub.panes.get::<State>(Some(pane));
    state.is_some_and(|state| state.sheet.is_some())
}

/// The commit sheet over a narrow window's Changes pane and the shade that closes it, or nothing.
/// The keyboard or the home bar takes `under`, and `room` is left over it.
pub fn sheet(win: &Win, hub: &Hub, pane: PaneId, (under, room): (f32, f32)) -> Vec<El> {
    let cx = PaneCx {
        hub,
        pane,
        focused: true,
        edits: Some(&win.edits),
    };
    let open = cx.state::<State>().and_then(|state| state.sheet.as_ref());
    let commit = open.and_then(|(id, _)| {
        let own = cx.thread().is_some_and(|thread| thread.id == *id);
        hub.model.wire.commits.get(id).filter(|_| own)
    });
    let Some(commit) = commit else {
        return Vec::new();
    };
    let (tokens, key) = (cx.tokens(), format!("{}.foot", cx.key(PaneKind::Changes)));
    let shade = el()
        .key(format!("{key}.shade"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .paint_order(OVER)
        .fill(colour(SHADOW_NEAR.of(tokens)))
        .on_background_press(move |win: &mut Win, tx: &mut Tx| shut(win, pane, tx));
    let foot = Foot {
        pane: &cx,
        key: &key,
        commit,
    };
    vec![shade, foot.sheet(under, room)]
}
