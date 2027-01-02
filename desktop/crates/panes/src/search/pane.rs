//! Search pane: the fields and switches, and what they do. The lines found are in [`rows`]; what
//! was found, ticked and replaced is the wire's own [`Finder`], one a session.

pub(crate) mod rows;
pub(crate) mod scenes;
#[cfg(test)]
mod tests;

use std::time::Duration;

use rune::{Cursor, Cx, El, Icon, Key, KeyEvent, TextEdit, Tx, col, row, spacer, text};
use yd_core::address::attach::{AttachMsg, MAX_ATTACHED};
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::ids::{CommandId, Millis, PaneId, ThreadId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::searches::{Count, Finder, Query, SearchAct, SearchMsg};
use yd_core::tokens::Tokens;
use yd_ui::a11y;
use yd_ui::chrome::tabs::{Tab, Tabs};
use yd_ui::code::edit::code_input;
use yd_ui::grid_view::picker;
use yd_ui::grid_view::view::{focused, preview_file};
use yd_ui::kit::button::{Button, WORDS, button, finger};
use yd_ui::kit::icons::{SEARCH, glyph};
use yd_ui::line_icon;
use yd_ui::pane::{PaneCx, PaneDef, SCENE_PANE, Stage};
use yd_ui::shown;
use yd_ui::states::status;
use yd_ui::theme::look::{BODY, LABEL, META, NONE, colour, white};
use yd_ui::theme::scale::{HIT, PRESS, RADIUS_BUTTON, RADIUS_CHIP, SOFT, WELL, touch, zoom};
use yd_ui::win::{Edits, Field, Hub, Win, dispatch, field};

use crate::copy::empty::{SERVER, down, threadless};

pub const DEF: PaneDef = PaneDef {
    kind: PaneKind::Search,
    view,
    scenes: scenes::SCENES,
    commands: &[],
    settings: &[],
    tabs: Some(tab),
    on_tab: None,
    finder: None,
};

static ARROW: Icon = line_icon!(
    "into",
    r#"<path d="M4 17v-3a4 4 0 0 1 4-4h12M16 6l4 4-4 4"/>"#
);

const FIND: &str = "find";
const REPLACE: &str = "replace";
const IN: &str = "in";
const SKIP: &str = "skip";

/// The pane's own state; what was searched for and found is the wire's.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// Whose words the fields hold, so a session's own come back with it.
    of: Option<(ThreadId, Query)>,
    /// The line shown in the viewer.
    pub(super) picked: Option<(String, usize)>,
    /// What the last press said, until the next one.
    note: Option<String>,
    /// A phone shows the fields under the first.
    more: bool,
}

pub(super) fn key_of(pane: PaneId) -> String {
    format!("{}-{}", PaneKind::Search.slug(), pane.0)
}

fn with(win: &Win, pane: PaneId, change: impl FnOnce(&mut State)) {
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(state) = hub.panes.get_mut::<State>(Some(pane))
    {
        change(state);
    }
}

pub(super) fn finder_of(hub: &Hub, pane: PaneId) -> Option<&Finder> {
    hub.model.wire.searches.get(&shown::of_pane(hub, pane)?.id)
}

fn query_of(hub: &Hub, pane: PaneId) -> Query {
    finder_of(hub, pane).map_or_else(Query::default, |finder| finder.query().clone())
}

/// What the fields say, with the switches `now` has.
fn typed(edits: &Edits, pane: PaneId, now: &Query) -> Query {
    let words = |name| {
        let edit = edits.get(&field(pane, name));
        edit.map(|edit| edit.text.clone()).unwrap_or_default()
    };
    Query {
        query: words(FIND),
        include: words(IN),
        exclude: words(SKIP),
        replace: Some(words(REPLACE)).filter(|put| !put.is_empty()),
        ..now.clone()
    }
}

/// Sends the fields as they are now, with what `switch` changes.
fn want(win: &mut Win, pane: PaneId, switch: impl FnOnce(&mut Query)) {
    let read = win.hub.try_borrow().ok().and_then(|hub| {
        let thread = shown::of_pane(&hub, pane)?.id.clone();
        Some((thread, typed(&win.edits, pane, &query_of(&hub, pane))))
    });
    let Some((thread, mut query)) = read else {
        return;
    };
    switch(&mut query);
    with(win, pane, |state| {
        (state.of, state.note) = (Some((thread.clone(), query.clone())), None);
    });
    let act = SearchAct::Want(query);
    dispatch(win, Msg::Search(SearchMsg::Act(thread, act)));
}

pub(super) fn act(win: &mut Win, pane: PaneId, act: SearchAct) {
    let thread = win.hub.try_borrow().ok();
    let thread = thread.and_then(|hub| Some(shown::of_pane(&hub, pane)?.id.clone()));
    if let Some(thread) = thread {
        with(win, pane, |state| state.note = None);
        dispatch(win, Msg::Search(SearchMsg::Act(thread, act)));
    }
}

/// Shows a line in the viewer, which the next line shown takes over.
pub fn look(win: &mut Win, tx: &mut Tx, pane: PaneId, path: &str, line: usize) {
    with(win, pane, |state| {
        state.picked = Some((path.to_owned(), line))
    });
    let (Ok(file), Ok(line)) = (Address::new(Kind::File, path), u32::try_from(line)) else {
        return;
    };
    preview_file(win, tx, file);
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let viewer = focused(&hub, win.window);
    if let Some(viewer) = viewer.filter(|id| hub.model.grid.kind(*id) == Some(PaneKind::Code)) {
        hub.model.reveal(viewer, line);
        drop(hub);
        crate::code_view::past::leave(win, viewer);
    }
}

/// Puts the ticked lines on the next prompt, as a file attached to it is, up to what one holds.
fn add(win: &mut Win, pane: PaneId) {
    let read = win.hub.try_borrow().ok().and_then(|hub| {
        let attached = &hub.model.attached;
        let mut new = Vec::new();
        for (file, hit) in finder_of(&hub, pane)?.picked() {
            let Ok(address) = Address::new(Kind::Lines, file.path.as_str()) else {
                continue;
            };
            let address = address.part(format!("L{}", hit.line));
            if attached.number(&address).is_none() {
                let name = file.path.rsplit('/').next().unwrap_or(&file.path);
                new.push(Thing {
                    label: format!("{name}:{}", hit.line),
                    address,
                    excerpt: Some(hit.text.clone()),
                    image: None,
                });
            }
        }
        let room = MAX_ATTACHED.saturating_sub(attached.things.len());
        let left = new.len().saturating_sub(room);
        new.truncate(room);
        Some((new, left))
    });
    let Some((new, left)) = read else {
        return;
    };
    // What was added shows under the prompt, so only lines left out are told.
    let all = new.len().saturating_add(left);
    let note = (left > 0).then(|| {
        let n = new.len();
        format!("{n} of {all} attached: a message holds {MAX_ATTACHED} things")
    });
    for thing in new {
        dispatch(win, Msg::Attach(AttachMsg::Toggle(thing)));
    }
    with(win, pane, |state| state.note = note);
}

fn files(n: usize) -> String {
    format!("{n} {}", if n == 1 { "file" } else { "files" })
}

/// Search's own command: the pane in front and the caret in its field. `show` brings a panel to
/// the front as this window does.
pub fn carry(
    win: &mut Win,
    tx: &mut Tx,
    command: CommandId,
    show: impl FnOnce(&mut Win, &mut Tx, PaneKind),
) -> bool {
    if picker::pane_of(command) != Some(PaneKind::Search) {
        return false;
    }
    show(win, tx, PaneKind::Search);
    for (pane, _) in panes(win) {
        tx.focus_when_shown(format!("{}.{FIND}", key_of(pane)), true);
    }
    true
}

/// Looks for `words` by these switches and no others, as the find bar of a file has them.
pub fn seek(win: &mut Win, words: &str, case: bool, word: bool) {
    for (pane, _) in panes(win) {
        for (name, words) in [(FIND, words), (IN, ""), (SKIP, "")] {
            win.edits.insert(field(pane, name), TextEdit::new(words));
        }
        want(win, pane, |query| {
            (query.case, query.word, query.regex) = (case, word, false);
        });
    }
}

/// The Search panes this window draws, and the session each is in.
fn panes(win: &Win) -> Vec<(PaneId, Option<ThreadId>)> {
    let Ok(hub) = win.hub.try_borrow() else {
        return Vec::new();
    };
    let grid = &hub.model.grid;
    let window = grid.window(win.window);
    if window.is_none() && matches!(hub.stage, Stage::Pane(PaneKind::Search)) {
        // A pane drawn alone, as a scene's is.
        let of = shown::of_pane(&hub, SCENE_PANE).map(|thread| thread.id.clone());
        return vec![(SCENE_PANE, of)];
    }
    let docked = window.map(|window| window.layout.docked());
    let ids = docked.into_iter().flatten().map(|(pane, _)| pane);
    ids.filter(|pane| grid.kind(*pane) == Some(PaneKind::Search))
        .map(|pane| {
            (
                pane,
                shown::of_pane(&hub, pane).map(|thread| thread.id.clone()),
            )
        })
        .collect()
}

/// Puts a session's own words in the fields when it is the one shown, and sends what is due.
/// Called from the window's `poll`; the view runs again when it returns true.
pub fn follow(win: &mut Win, tx: &mut Tx, now: Millis) -> bool {
    let mut changed = false;
    for (pane, thread) in panes(win) {
        let read = win.hub.try_borrow().ok().and_then(|hub| {
            let of = Some((thread?, query_of(&hub, pane)));
            let held = hub.panes.get::<State>(Some(pane)).map(|state| &state.of);
            (held != Some(&of)).then_some(of?)
        });
        let Some((thread, query)) = read else {
            continue;
        };
        let words = [
            (FIND, query.query.as_str()),
            (REPLACE, query.replace.as_deref().unwrap_or_default()),
            (IN, &query.include),
            (SKIP, &query.exclude),
        ];
        for (name, words) in words {
            let edit = win.edits.entry(field(pane, name)).or_default();
            if edit.text != words {
                *edit = TextEdit::new(words);
            }
        }
        with(win, pane, |state| {
            *state = State {
                of: Some((thread.clone(), query.clone())),
                ..State::default()
            };
        });
        changed = true;
    }
    let due = win.hub.try_borrow_mut().ok().and_then(|mut hub| {
        let searches = &mut hub.model.wire.searches;
        if searches.app.is_empty() {
            searches.app = format!("app-{}-{}", std::process::id(), now.0);
        }
        hub.model.wire.searches_due(now)
    });
    match due {
        Some(Millis(0)) => {
            dispatch(win, Msg::Search(SearchMsg::Now(now)));
            // A pause after the last key starts now, so its end is asked for at once.
            let hub = win.hub.try_borrow().ok();
            if let Some(wait) = hub.and_then(|hub| hub.model.wire.searches_due(now)) {
                tx.wake_after(Duration::from_millis(wait.0));
            }
            changed = true;
        }
        Some(wait) => tx.wake_after(Duration::from_millis(wait.0)),
        None => {}
    }
    changed
}

/// The tab, with what was found and how long it took as its meta.
fn tab(pane: &PaneCx<'_>) -> Tabs {
    let meta = finder_of(pane.hub, pane.pane).map(meta).unwrap_or_default();
    let tab = Tab {
        meta,
        ..Tab::of(PaneKind::Search)
    };
    Tabs {
        tabs: vec![tab],
        ..Tabs::default()
    }
}

fn meta(finder: &Finder) -> String {
    let Count { matches, files: of } = finder.found();
    if finder.query().query.is_empty() || finder.refused().is_some() {
        return String::new();
    }
    if matches == 0 && finder.searching() {
        return "Searching…".to_owned();
    }
    let matches = format!(
        "{matches} {}",
        if matches == 1 { "match" } else { "matches" }
    );
    let took = match finder.searching() {
        true => "searching…".to_owned(),
        false => format!("{}.{:02} s", finder.ms() / 1000, finder.ms() % 1000 / 10),
    };
    format!("{matches} in {} · {took}", files(of))
}

fn view(pane: &PaneCx<'_>, _: &mut Cx<Win>) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let key = pane.key(PaneKind::Search);
    let shell = col()
        .key(key.clone())
        .w_full()
        .h_full()
        .fill(colour(tokens.pane_tint.alpha(tokens.glass_pane)));
    if let Some((status, words)) = threadless(pane) {
        return shell.child(status::view(pane, &key, &status, words));
    }
    let blank = Finder::default();
    let finder = finder_of(pane.hub, id).unwrap_or(&blank);
    let outcome = outcome(pane, &key, finder);
    // With nothing ticked, what was just done stands alone.
    let foot = !finder.files().is_empty() && (finder.chosen().matches > 0 || outcome.is_none());
    shell
        .child(fields(pane, &key, finder.query()))
        .children(down(pane).map(|down| status::bar(pane, &key, &down, &SERVER)))
        .child(match word(finder, down(pane).is_some()) {
            Some(why) => said(tokens, &why).grow(1.0),
            None => rows::list(pane, &key, finder),
        })
        .children(outcome)
        .children(foot.then(|| self::foot(pane, &key, finder)))
}

/// What stands in place of the lines while there are none.
fn word(finder: &Finder, down: bool) -> Option<String> {
    if let Some(why) = finder.refused() {
        return Some(why.to_owned());
    }
    if !finder.files().is_empty() || !finder.cut().is_empty() {
        return None;
    }
    let word = match (finder.query().query.is_empty(), finder.searching()) {
        (true, _) => return None,
        (_, true) if down => return None,
        (_, true) => "Searching…",
        (_, false) => "No match",
    };
    Some(word.to_owned())
}

fn said(tokens: &Tokens, words: &str) -> El {
    let words = text(words).font(BODY).color(colour(tokens.dim)).wrap();
    row().w_full().px(tokens.gutter).py(8.0).child(words)
}

fn phone(tokens: &Tokens) -> bool {
    touch(tokens) && zoom(tokens) > 1.0
}

fn fields(pane: &PaneCx<'_>, key: &str, query: &Query) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let switch = |name: &'static str, words: &'static str, on: bool, flip: fn(&mut Query)| {
        let ink = if on { tokens.accent } else { tokens.dim };
        let fill = if on { tokens.accent.alpha(0.18) } else { NONE };
        let chip = row()
            .h(16.0)
            .min_w(18.0)
            .px(5.0)
            .center()
            .radius(RADIUS_CHIP.of(tokens))
            .fill(colour(fill))
            .child(text(words).font(LABEL).color(colour(ink)));
        let chip = row()
            .key(format!("{key}.switch.{words}"))
            .role("button")
            .label(name)
            .center()
            .cursor(Cursor::Pointer)
            .press(colour(PRESS.of(tokens)))
            .preserve_focus_on_press(true)
            .child(chip)
            .on_press(move |win: &mut Win| want(win, id, flip));
        finger(chip, tokens)
    };
    let field = |name, icon: El, hint: &'static str, blank: &'static str, held: &str| {
        let boxed = row()
            .key(format!("{key}.{name}.box"))
            .min_h(if touch(tokens) { tokens.row } else { 24.0 })
            .px(8.0)
            .gap(6.0)
            .center_y()
            .radius(RADIUS_BUTTON.of(tokens))
            .fill(colour(WELL.of(tokens)))
            .border(1.0, colour(tokens.control_line));
        boxed
            .child(icon)
            .child(words_field(pane, key, name, (hint, blank), held))
    };
    let word = |words: &'static str| text(words).font(LABEL).color(colour(tokens.faint));
    let held = [
        query.replace.as_deref(),
        Some(&query.include),
        Some(&query.exclude),
    ];
    let held = held.into_iter().flatten().any(|words| !words.is_empty());
    let open = pane.state::<State>().is_some_and(|state| state.more);
    let (short, shown) = (phone(tokens), held || open || !phone(tokens));
    let ink = if short && shown {
        tokens.accent
    } else {
        tokens.faint
    };
    let magnifier = glyph(&SEARCH, 11.0, ink);
    // On a phone it opens the rows that stand over the first line found.
    let magnifier = match short {
        true => finger(row().key(format!("{key}.more")), tokens)
            .center()
            .mx((11.0 - HIT.of(tokens)) / 2.0)
            .child(magnifier)
            .role("button")
            .label("Replace and filter")
            .on_press(move |win: &mut Win| with(win, id, |state| state.more = !state.more)),
        false => magnifier,
    };
    let find = field(FIND, magnifier, "Find", "Find", &query.query)
        .child(switch("Match case", "Aa", query.case, |q| q.case = !q.case))
        .child(switch("Whole word", "Word", query.word, |q| {
            q.word = !q.word
        }))
        .child(switch("Regular expression", ".*", query.regex, |q| {
            q.regex = !q.regex;
        }));
    let put = field(
        REPLACE,
        glyph(&ARROW, 11.0, tokens.faint),
        "Replace",
        "Replace",
        query.replace.as_deref().unwrap_or_default(),
    );
    let only = row()
        .w_full()
        .gap(6.0)
        .child(
            field(IN, word("In"), "Files to search", "", &query.include)
                .grow(1.0)
                .flex_basis(0.0),
        )
        .child(
            field(SKIP, word("Skip"), "Files to skip", "", &query.exclude)
                .grow(1.0)
                .flex_basis(0.0),
        );
    col()
        .key(format!("{key}.fields"))
        .w_full()
        .px(8.0)
        .py(8.0)
        .gap(5.0)
        .child(find.w_full())
        .children(shown.then(|| put.w_full()))
        .children(shown.then_some(only))
}

fn words_field(
    pane: &PaneCx<'_>,
    key: &str,
    name: &'static str,
    (label, hint): (&'static str, &'static str),
    held: &str,
) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let at: Field = field(id, name);
    // Drawn before the window's first poll, the field already holds the session's words.
    let blank = TextEdit::new(held);
    let edit = pane.edits.and_then(|edits| edits.get(&at));
    let (rows, touch) = (key.to_owned(), touch(tokens));
    code_input(edit.unwrap_or(&blank))
        .key(format!("{key}.{name}"))
        .label(label)
        .placeholder(hint, colour(tokens.faint))
        .grow(1.0)
        .min_w(0.0)
        .color(colour(tokens.fg))
        .caret(colour(tokens.accent), a11y::selection(tokens))
        .on_edit(move |win: &mut Win| win.edits.entry(at).or_default())
        .on_input_change(move |win: &mut Win, _: &mut Tx| {
            // One typed in stays as its last letter goes.
            if name != FIND {
                with(win, id, |state| state.more = true);
            }
            want(win, id, |_| {});
        })
        .on_input_key(move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| {
            match event.key {
                Key::Enter if event.mods.cmd => act(win, id, SearchAct::Replace),
                Key::Enter => {
                    act(win, id, SearchAct::Again);
                    // A finger's keyboard covers the lines it found.
                    if touch {
                        tx.blur();
                    }
                }
                // The next thing typed is what to put there; Shift-Tab goes to the switches.
                Key::Tab if name == FIND && !event.mods.shift => {
                    tx.focus(format!("{rows}.{REPLACE}"), true);
                }
                Key::Down => match first(win, id) {
                    Some((path, line)) => tx.focus(rows::hit_key(&rows, &path, line), true),
                    None => return false,
                },
                _ => return false,
            }
            true
        })
}

/// The first line found, where Down goes from a field.
fn first(win: &Win, pane: PaneId) -> Option<(String, usize)> {
    let hub = win.hub.try_borrow().ok()?;
    let file = finder_of(&hub, pane)?.files().first()?;
    Some((file.path.clone(), file.hits.first()?.line))
}

/// What the last replace, undo or press came to, with the way back from a replace.
fn outcome(pane: &PaneCx<'_>, key: &str, finder: &Finder) -> Option<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let note = pane
        .state::<State>()
        .and_then(|state| state.note.as_deref());
    let (words, failed) = match (note, finder.said()) {
        (Some(note), _) => (note, false),
        (None, Some(said)) => (said.text.as_str(), said.failed),
        (None, None) => return None,
    };
    let undo = (finder.can_undo() && down(pane).is_none()).then(|| {
        button(tokens, Button::Plain, "Undo", None)
            .key(format!("{key}.undo"))
            .on_press(move |win: &mut Win| act(win, id, SearchAct::Undo))
    });
    let fill = if failed { tokens.removed } else { tokens.added };
    let fill = if note.is_some() {
        SOFT.of(tokens)
    } else {
        fill
    };
    let card = row()
        .key(format!("{key}.outcome"))
        .role("status")
        .mx(8.0)
        .mb(6.0)
        .px(8.0)
        .py(5.0)
        .gap(8.0)
        .center_y()
        .radius(RADIUS_BUTTON.of(tokens))
        .fill(colour(fill))
        .child(
            text(words.to_owned())
                .font(LABEL)
                .color(colour(tokens.fg))
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(undo);
    Some(card)
}

/// How many are ticked, and what can be done with them.
fn foot(pane: &PaneCx<'_>, key: &str, finder: &Finder) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let (chosen, found) = (finder.chosen(), finder.found());
    let count = text(format!("{} of {}", chosen.matches, found.matches));
    let count = count.font(WORDS).color(colour(tokens.fg));
    let chat = button(tokens, Button::Plain, "Attach", None)
        .key(format!("{key}.add"))
        .on_press(move |win: &mut Win| add(win, id));
    // With no server a press would change nothing, so none is offered.
    let ready = finder.replaces().filter(|_| down(pane).is_none());
    let replace = ready.map(|_| {
        button(tokens, Button::Primary, "Replace", Some("⌘↵"))
            .key(format!("{key}.replace.press"))
            .on_press(move |win: &mut Win| act(win, id, SearchAct::Replace))
    });
    row()
        .key(format!("{key}.foot"))
        .w_full()
        .min_h(if touch(tokens) {
            tokens.row + 8.0
        } else {
            34.0
        })
        .px(tokens.gutter)
        .gap(6.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], colour(white(tokens.inner_lines)))
        .child(count)
        .child(spacer())
        .children((chosen.matches > 0 && !finder.old()).then_some(chat))
        .children(replace)
        .children(finder.changing().then(|| {
            let words = text("Replacing…").font(META);
            words.color(colour(tokens.faint))
        }))
}
