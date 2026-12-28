//! Under the uncommitted files: the message, what a commit would take, and how the last one went.
//! A Mac draws it all in the pane; a phone draws a bar there, and the message in a sheet over it.

#[cfg(test)]
mod tests;

use std::time::Duration;

use rune::{
    Cursor, El, Key, KeyEvent, ScrollSpec, TextEdit, TextStyle, Tx, auto_grow, col, el, row,
    spacer, text, text_input,
};
use yd_core::ids::{Millis, PaneId};
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::commits::{CommitAct, Doing, PushTo, Tick, Uncommitted};
use yd_core::tokens::Tokens;
use yd_ui::a11y;
use yd_ui::grid_view::view::narrow;
use yd_ui::kit::button::{Button, button};
use yd_ui::kit::icons::glyph;
use yd_ui::pane::{PaneCx, SCENE_PANE};
use yd_ui::theme::look::{BODY, CODE_LINE, LABEL, META, TITLE, colour, white};
use yd_ui::theme::scale::{
    HANDLE, HIT, NOTE, POPOVER, RADIUS_COMPOSER, SEMIBOLD, SHADOW_NEAR, WELL,
};
use yd_ui::win::{Field, Hub, Win, dispatch, field};

use super::pieces::{short, sums};
use super::{Scope, State, change, faint};
use crate::chat_doc::steps::FILE;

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
                    state.scope = Some((id.clone(), Scope::Uncommitted));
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
            .placeholder("What this changes, and why", colour(tokens.faint))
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
        let touch = HIT.of(tokens) > 0.0;
        let whose = match (self.commit.drafting(), self.commit.drafted()) {
            (true, _) => Some("Yi is drafting…"),
            (_, true) if touch => Some("Drafted by Yi · tap to edit"),
            (_, true) => Some("Drafted by Yi · edit freely"),
            _ => None,
        };
        let whose = whose.map(|words| text(words).font(META).color(colour(tokens.model)));
        col()
            .key(format!("{}.box", self.key))
            .w_full()
            .px(10.0)
            .py(8.0)
            .gap(4.0)
            .radius(yd_ui::theme::scale::RADIUS_MESSAGE.of(tokens))
            .fill(colour(NOTE.of(tokens)))
            .border(1.0, colour(tokens.control_line))
            .child(field)
            .children(whose)
    }

    /// The commit or push running with its hook's words and Stop, or how the last one ended, or the
    /// question a push to the main branch waits on.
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
        if let (Some(branch), Some(to)) = (&commit.confirm, commit.to()) {
            // The host may ask for another branch than the last look showed.
            let asked = PushTo {
                branch: branch.clone(),
                ..to.clone()
            };
            let words = asked.question();
            let yes = format!("Push to {branch}");
            let line = row().w_full().flex_wrap().gaps(6.0, 8.0).center_y();
            let line = line.child(said(&words, tokens.fg));
            rows.push(
                line.key(format!("{}.confirm", self.key))
                    .child(self.press("push-yes", Button::Primary, &yes, CommitAct::Confirm(true)))
                    .child(self.press(
                        "push-no",
                        Button::Ghost,
                        "Not now",
                        CommitAct::Confirm(false),
                    )),
            );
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

    /// "2 of 4 pieces" or, with all of it committed, what waits to be pushed.
    fn counted(&self) -> (String, El) {
        let tokens = self.tokens();
        if self.clean() {
            let ahead = self.commit.to().map_or(0, |to| to.ahead);
            let noun = if ahead == 1 { "commit" } else { "commits" };
            let words = match ahead {
                0 => "Nothing to commit".to_owned(),
                _ => format!("{ahead} {noun} to push"),
            };
            return (words, row());
        }
        let tally = self.commit.tally();
        let rest = row()
            .gap(5.0)
            .center_y()
            .child(faint(tokens, &tally.files_line()))
            .child(sums(
                tokens,
                &tally.added.to_string(),
                &tally.removed.to_string(),
            ));
        (tally.pieces_line(), rest)
    }

    /// The branch, where a push of it goes and what waits to be pushed; and what else holds of the
    /// whole list.
    fn goes(&self) -> Option<El> {
        let shown = self.commit.shown.as_ref()?;
        let place = shown.branch.is_some() || shown.refused.is_none();
        let place = place.then(|| shown.place());
        let words: Vec<String> = place.into_iter().chain(shown.note.clone()).collect();
        let words = faint(self.tokens(), &words.join(". "));
        let words = words.wrap_anywhere().min_w(0.0).shrink();
        Some(words.key(format!("{}.goes", self.key)))
    }

    /// Asks for a message, or stops the one on its way. Words the person wrote are not Yi's to
    /// replace, so over them there is no such button.
    fn draft(&self) -> Option<El> {
        let free = self.commit.drafting() || self.commit.draftable();
        let (words, act) = match (self.commit.drafting(), self.commit.message.is_empty()) {
            (true, _) => ("Stop drafting", CommitAct::Stop),
            (_, true) => ("Draft message", CommitAct::Draft),
            _ => ("Draft again", CommitAct::Draft),
        };
        free.then(|| self.press("draft", Button::Ghost, words, act))
    }

    /// The push alone, once all that is ticked is committed.
    fn push_only(&self) -> Option<El> {
        let ahead = self.commit.to().is_some_and(|to| to.ahead > 0);
        let free = self.commit.run.is_none() && self.commit.confirm.is_none();
        (self.none() && ahead && free).then(|| {
            self.press(
                "push",
                Button::Plain,
                "Push",
                CommitAct::Commit { push: true },
            )
        })
    }

    /// Whether a commit can be asked for now.
    fn free(&self) -> bool {
        let shown = self.commit.shown.as_ref();
        let refused = shown.is_some_and(|shown| shown.refused.is_some());
        self.commit.run.is_none() && !refused && !self.clean()
    }

    /// The Mac's: the message, and a row that counts and commits.
    pub fn wide(&self) -> El {
        let tokens = self.tokens();
        let (count, rest) = self.counted();
        let strong = TextStyle {
            weight: SEMIBOLD,
            ..LABEL
        };
        let count = text(count).font(strong).color(colour(tokens.fg));
        let buttons = self.free().then(|| {
            let push = (self.commit.to().is_some() && !self.none()).then(|| {
                let push = CommitAct::Commit { push: true };
                self.press("commit-push", Button::Plain, "Commit and push", push)
            });
            let pane = self.pane.pane;
            let commit = button(tokens, Button::Primary, "Commit", Some("⌘↵"))
                .key(format!("{}.commit", self.key))
                .label("Commit")
                .on_press(move |win: &mut Win, tx: &mut Tx| {
                    act(win, pane, CommitAct::Commit { push: false }, tx)
                });
            vec![self.draft(), push, Some(commit)]
        });
        let buttons = buttons.into_iter().flatten().flatten();
        let line = row()
            .w_full()
            .flex_wrap()
            .gaps(6.0, 8.0)
            .center_y()
            .child(count)
            .children((!self.clean()).then(|| faint(tokens, "·")))
            .child(rest)
            .child(spacer())
            .children(buttons)
            .children(self.push_only());
        self.held()
            .children(self.standing())
            .children((!self.clean()).then(|| self.message()))
            .child(line)
            .children(self.goes())
    }

    fn held(&self) -> El {
        let tokens = self.tokens();
        col()
            .key(self.key.to_owned())
            .w_full()
            .px(10.0)
            .py(8.0)
            .gap(8.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], colour(white(tokens.lines)))
    }

    /// The phone's bar: what is ticked, and the button that opens the sheet.
    pub fn bar(&self) -> El {
        let (tokens, pane) = (self.tokens(), self.pane.pane);
        let (count, rest) = self.counted();
        let count = text(count).font(TITLE).color(colour(tokens.fg));
        let thread = self.pane.thread().map(|thread| thread.id.clone());
        let of = thread.map(|id| (id, self.commit.said.clone()));
        let opens = self.free().then(|| {
            button(tokens, Button::Primary, "Commit…", None)
                .key(format!("{}.open", self.key))
                .label("Commit…")
                .on_press(move |win: &mut Win| {
                    let of = of.clone();
                    change(win, pane, |state| state.sheet = of);
                })
        });
        let line = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(col().gap(1.0).child(count).child(rest))
            .child(spacer())
            .children(opens)
            .children(self.push_only());
        self.held()
            .children(self.standing())
            .child(line)
            .children(self.goes())
    }

    /// The phone's sheet: the message, the files the commit takes, and the presses.
    fn sheet(&self, under: f32, room: f32) -> El {
        let (tokens, commit) = (self.tokens(), self.commit);
        let head = text("Commit").font(TITLE).color(colour(tokens.fg));
        let head = head.key(format!("{}.title", self.key));
        let files = commit.files().iter().filter_map(|file| {
            let tick = commit.picks.file(file);
            let on = file.hunks.iter().filter(|id| commit.picks.has(file, id));
            let said = match tick {
                Tick::Off => return None,
                Tick::Part => format!("{} of {} pieces", on.count(), file.pieces()),
                Tick::On => file.label().to_owned(),
            };
            let name = text(short(&file.path)).font(CODE_LINE);
            Some(
                row()
                    .key(format!("{}.takes.{}", self.key, file.path))
                    .w_full()
                    .gap(7.0)
                    .center_y()
                    .child(glyph(&FILE, 12.0, tokens.faint))
                    .child(name.color(colour(tokens.fg)).truncate().shrink().min_w(0.0))
                    .child(spacer())
                    .child(faint(tokens, &said)),
            )
        });
        let files = col().w_full().gap(9.0).children(files);
        let tall = |part: El| part.w_full();
        let presses = self.free().then(|| {
            let commits = CommitAct::Commit { push: false };
            let both = CommitAct::Commit { push: true };
            let push = || self.press("commit-push", Button::Plain, "Commit and push", both);
            let presses = [
                Some(self.press("commit", Button::Primary, "Commit", commits)),
                (commit.to().is_some() && !self.none()).then(push),
                self.draft(),
            ];
            col()
                .w_full()
                .gap(8.0)
                .children(presses.into_iter().flatten().map(tall))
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
        let fixed = 60.0 + if presses.is_some() { 190.0 } else { 30.0 };
        let body = col()
            .w_full()
            .gap(10.0)
            .child(head)
            .children(self.goes())
            .children(self.standing())
            .child(self.message())
            .child(files);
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
