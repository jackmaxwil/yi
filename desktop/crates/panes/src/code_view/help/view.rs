//! What language help draws over a file: what hangs from a word (completions, a card, a call's
//! parts), and the bars above the text (the folder's question, a name to fill in, what was found).

use std::ops::Range;
use std::rc::Rc;

use rune::{
    Align, Cursor, Cx, El, KeyEvent, PointerButton, PointerEvent, ScrollSpec, Side, Span, TextEdit,
    Tx, col, rich, row, spacer, text,
};
use yd_core::command::tools::lsp;
use yd_core::ids::PaneId;
use yd_core::reduce::langs::{Ask, Found, Help, Item, LangAct, MAY_IT_RUN, Offer, tone};
use yd_core::row::Tone;
use yd_core::tokens::Tokens;
use yd_ui::code::edit::mark as mark_key;
use yd_ui::code::hover::{Card, FADE, Link, Press, card, sheet};
use yd_ui::kit::button::{Button, WORDS, button, off};
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{CODE_LINE, LABEL, META, colour, white};
use yd_ui::theme::scale::{HIT, RADIUS_CHIP, SEMIBOLD, touch};
use yd_ui::win::{Hub, Win};

use super::super::bars::{bar, words_field};
use super::super::edit::{editing, id_of, text_of, typing};
use super::{
    Fill, Shows, ask, close, fill, filled, help_of, hold, list_keys, take, take_row, tell, with,
};
use crate::lsp::marks::{origin_of, wavy};

/// Rows of a list that are drawn; the row under them says when there are more.
pub(super) const MOST: usize = 200;
/// Completions over a phone's keyboard.
pub const CHIPS: usize = 12;

const OFFER_WIDE: f32 = 360.0;
const OFFER_ROW: f32 = 18.0;
/// Rows seen at once; the rest scroll.
const OFFER_SEEN: f32 = 8.0;
/// A chosen completion's notes; the rest scrolls.
const DOCS_HIGH: f32 = 90.0;

/// The room a list over the text may take of its pane, so the file is never pushed out of sight.
fn list_high(cx: &Cx<Win>, key: &str) -> f32 {
    let pane = cx.layout_size(key).map_or(460.0, |[_, high]| high);
    pane * 0.4
}

pub(super) fn list_key(key: &str) -> String {
    format!("{key}.found")
}

pub(super) fn field_key(key: &str) -> String {
    format!("{key}.help.field")
}

/// Brings the row the keys are on into sight, in the completions or the list.
pub(super) fn reveal(tx: &mut Tx, key: &str, at: usize) {
    for list in [format!("{key}.offer"), list_key(key)] {
        tx.scroll_center_in(format!("{list}.rows"), format!("{list}.{at}"));
    }
}

/// What hangs from a byte of the text; one thing at a time.
enum Hang<'a> {
    Offer(&'a Offer),
    Card(Option<&'a str>, Option<&'a Item>),
    Call(&'a Item),
}

/// The help of the pane's file, when it is about the text on screen.
fn help_here<'a>(pane: &PaneCx<'a>, edit: &TextEdit) -> Option<&'a Help> {
    help_of(pane.hub, pane.pane).filter(|help| help.text() == edit.text)
}

fn hang<'a>(pane: &PaneCx<'a>, help: &'a Help) -> Option<(Hang<'a>, usize)> {
    let keyed = typing(pane);
    if let Some(offer) = help.offer().filter(|_| keyed && !touch(pane.tokens())) {
        return Some((Hang::Offer(offer), offer.from));
    }
    if let Some(at) = pane.state::<Shows>().and_then(Shows::card) {
        let said = help.card().filter(|(about, _)| *about == at);
        let over = |bytes: &Range<usize>| {
            (bytes.start..bytes.end.max(bytes.start.saturating_add(1))).contains(&at)
        };
        let problem = help.problems().iter().find(|(bytes, _)| over(bytes));
        if said.is_some() || problem.is_some() {
            let card = Hang::Card(said.map(|(_, said)| said), problem.map(|(_, item)| item));
            return Some((card, at));
        }
    }
    let call = help.signature().filter(|_| keyed)?;
    Some((Hang::Call(call), help.caret()))
}

/// The byte something hangs from, or the one a person was taken to.
pub fn mark(pane: &PaneCx<'_>, edit: &TextEdit) -> Option<usize> {
    let hung = help_here(pane, edit).and_then(|help| hang(pane, help));
    let to = || pane.state::<Shows>().and_then(|shows| shows.to);
    hung.map(|(_, at)| at).or_else(to)
}

/// Whether a language server reads the pane's file, which keeps a place beside its lines for
/// problems: one that came and went with them would move the text under the person's hands.
pub fn served(hub: &Hub, pane: PaneId) -> bool {
    help_of(hub, pane).is_some_and(|help| help.server().is_some())
}

/// The language server's problems, by the bytes of the text now.
pub fn waves(pane: &PaneCx<'_>, edit: &TextEdit) -> Vec<(Range<usize>, Tone)> {
    let found = help_here(pane, edit).into_iter().flat_map(Help::problems);
    let found = found.map(|(bytes, item)| (bytes.clone(), wavy(tone(item.kind.as_deref()))));
    found.collect()
}

/// What hangs over the text now, at the word it is about and never on its line.
pub fn hanging(pane: &PaneCx<'_>, cx: &Cx<Win>, key: &str) -> Option<El> {
    let help = help_of(pane.hub, pane.pane)?;
    let edit = pane.edits.and_then(|edits| edits.get(&text_of(pane.pane)));
    let edit = edit.filter(|_| editing(pane));
    if edit.is_some_and(|edit| help.text() != edit.text) {
        return None;
    }
    let (hung, at) = hang(pane, help)?;
    let rect = match edit {
        Some(_) => cx.layout(&mark_key(key))?,
        // Where the file is only read its lines are rows of their own.
        None => {
            let head = help.text().get(..at)?;
            let line = head.matches('\n').count().saturating_add(1);
            let before = head.rsplit('\n').next().unwrap_or_default();
            let [x, y, _, high] = cx.layout(&format!("{key}.row.L{line}"))?;
            [x + rune::text::advance(before, CODE_LINE), y, 1.0, high]
        }
    };
    let room = cx.layout_size(key).map_or(f32::MAX, |[wide, _]| wide);
    let tokens = pane.tokens();
    let (shown, side) = match hung {
        Hang::Offer(offer) => (offered(tokens, pane.pane, key, offer), Side::Bottom),
        Hang::Card(said, problem) => (carded(pane, key, at, said, problem), Side::Bottom),
        Hang::Call(item) => (called(tokens, key, item), Side::Top),
    };
    let shown = shown.max_w((room - 16.0).max(120.0));
    Some(shown.anchored_rect(rect, side, Align::Start, 3.0))
}

/// The completions, none chosen until the person chooses one.
fn offered(tokens: &Tokens, id: PaneId, key: &str, offer: &Offer) -> El {
    let own = format!("{key}.offer");
    let rows = offer.rows().take(MOST).enumerate().map(|(n, item)| {
        let kind = item.kind.as_deref().unwrap_or_default();
        let detail = item.detail.as_deref().unwrap_or_default();
        let word = item.text.clone();
        let line = row()
            .key(format!("{own}.{n}"))
            .w_full()
            .h(OFFER_ROW)
            .px(6.0)
            .gap(8.0)
            .center_y()
            .radius(RADIUS_CHIP.of(tokens))
            .cursor(Cursor::Pointer)
            .preserve_focus_on_press(true)
            .child(
                text(item.text.as_str())
                    .font(CODE_LINE)
                    .color(colour(tokens.fg)),
            )
            .child(spacer())
            .child(
                text(if detail.is_empty() { kind } else { detail })
                    .font(META)
                    .color(colour(tokens.faint))
                    .truncate()
                    .min_w(0.0)
                    .shrink(),
            )
            .on_press(move |win: &mut Win, tx: &mut Tx| take_row(win, id, (n, &word), tx));
        match offer.chosen == Some(n) {
            true => line.fill(colour(tokens.accent.alpha(0.18))),
            false => line,
        }
    });
    let list = col()
        .key(format!("{own}.rows"))
        .w_full()
        .max_h(OFFER_ROW * OFFER_SEEN)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(col().w_full().children(rows));
    let chosen = offer.chosen.and_then(|at| offer.rows().nth(at));
    let docs = chosen.and_then(|item| item.docs.as_deref()).map(|docs| {
        let docs = text(docs).font(LABEL).color(colour(tokens.dim)).wrap();
        col()
            .key(format!("{own}.docs"))
            .w_full()
            .px(6.0)
            .py(2.0)
            .max_h(DOCS_HIGH)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .scroll_edge_fade(FADE)
            .child(docs)
    });
    let hint = match chosen {
        Some(_) => "Return or Tab puts it in",
        None => "↓ chooses, then Return",
    };
    let hint = offer.cut(MOST).unwrap_or_else(|| hint.to_owned());
    let hint = text(hint).font(META).color(colour(tokens.faint)).wrap();
    sheet(tokens)
        .key(own)
        .w(OFFER_WIDE)
        .px(3.0)
        .py(3.0)
        .child(list)
        .children(docs)
        .child(row().w_full().px(6.0).py(1.0).child(hint))
}

/// The card of the word at `at`: its problem first, then the server's words.
fn carded(
    pane: &PaneCx<'_>,
    key: &str,
    at: usize,
    said: Option<&str>,
    problem: Option<&Item>,
) -> El {
    let id = pane.pane;
    let (origin, markdown) = origin_of(said.unwrap_or_default());
    let does = |id_of, label: &str, command| {
        let press: Press = Rc::new(move |win: &mut Win, tx: &mut Tx| {
            _ = ask(win, id, command, at..at, tx);
        });
        Link {
            id: id_of,
            label: label.to_owned(),
            press: Some(press),
        }
    };
    let fix = problem.map(|_| does("fix", "Quick fix", lsp::QUICK_FIX));
    let known = said.map(|_| {
        [
            does("definition", "Go to definition", lsp::DEFINITION),
            does("references", "References", lsp::REFERENCES),
            does("rename", "Rename", lsp::RENAME),
        ]
    });
    let fixed = fix.is_some();
    let problem = problem.map(|item| {
        let words = item.kind.as_deref().unwrap_or("problem");
        (words, tone(item.kind.as_deref()), item.text.as_str())
    });
    let shown = Card {
        problem,
        markdown: &markdown,
        links: fix.into_iter().chain(known.into_iter().flatten()).collect(),
        // The fix link takes the room the origin had.
        origin: origin.as_deref().filter(|_| !fixed),
    };
    // The card stays while the pointer is on it, so its links can be reached.
    let stays = move |win: &mut Win, over: bool, tx: &mut Tx| {
        hold(win, id, over.then_some(at), tx);
    };
    // A card opened from a menu goes with the next press outside it; that press does its own too.
    let away = move |win: &mut Win, _: PointerButton, at: PointerEvent, _: &mut Tx| {
        let inside = (0.0..at.w).contains(&at.x) && (0.0..at.h).contains(&at.y);
        with(win, id, |shows| shows.card.take_if(|_| !inside));
    };
    card(pane.tokens(), &format!("{key}.hover"), &shown)
        .on_hover_change(stays)
        .on_any_press(away)
        // Its own words are not the line under it, where a tap begins typing.
        .on_background_press(|_: &mut Win, _: &mut Tx| {})
}

/// The call being typed, its next part in bright.
fn called(tokens: &Tokens, key: &str, item: &Item) -> El {
    let words = item.text.as_str();
    let byte = |n: u32| {
        let n = usize::try_from(n).unwrap_or(usize::MAX);
        words
            .char_indices()
            .nth(n)
            .map_or(words.len(), |(at, _)| at)
    };
    let next = item
        .mark
        .map_or(0..0, |[from, to]| byte(from)..byte(to).max(byte(from)));
    let next = Span::new(next.start, next.end)
        .color(colour(tokens.fg))
        .weight(SEMIBOLD);
    let line = rich(words, vec![next]).color(colour(tokens.dim));
    sheet(tokens)
        .key(format!("{key}.call"))
        .px(8.0)
        .py(4.0)
        .child(line.font(CODE_LINE).wrap())
}

/// What help says of itself after a question found nothing, or while it lacks something.
pub fn note(pane: &PaneCx<'_>, key: &str) -> Option<El> {
    let help = help_of(pane.hub, pane.pane)?;
    // What was asked, or has no answer, says so here. A server that starts says it only to one who
    // asked about this file; one that failed says why in the menu.
    let file = id_of(pane.hub, pane.pane);
    let asked = pane
        .state::<Shows>()
        .is_some_and(|shows| shows.asked == file);
    let starts = help.state() == "starting" && asked;
    let here = help.state() == "ready" || help.older() || help.refusal().is_some() || starts;
    let help = here.then_some(help)?;
    let said = text(help.note()?).key(format!("{key}.help.note"));
    Some(said.font(META).color(colour(pane.tokens().faint)))
}

/// The bars of help above the text.
pub fn bars(pane: &PaneCx<'_>, cx: &Cx<Win>, key: &str) -> Vec<El> {
    let Some(help) = help_of(pane.hub, pane.pane) else {
        return Vec::new();
    };
    let high = list_high(cx, key);
    let shows = pane.state::<Shows>();
    let trust = help.asks_trust().then(|| trust(pane, key, help.lacks()));
    let field = shows.and_then(|shows| shows.fill);
    let field = field.map(|fill| fill_bar(pane, key, fill));
    let found = help.finding().map(|found| {
        let at = shows.map_or(0, |shows| shows.at);
        listed(pane, key, found, at, high)
    });
    let change = help.change();
    let change = change.map(|it| super::change::listed(pane, key, it, high));
    let bars = trust.into_iter().chain(field).chain(found);
    bars.chain(change).collect()
}

/// The one question about a folder, answered for every app.
fn trust(pane: &PaneCx<'_>, key: &str, limits: Option<&str>) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let words = text(MAY_IT_RUN).font(WORDS).color(colour(tokens.fg)).wrap();
    // Where the machine cannot box the server the host says so, and the answer hangs on it.
    let limits = limits.map(|said| text(said).font(LABEL).color(colour(tokens.dim)).wrap());
    let answer = |name: &str, kind, label, yes| {
        button(tokens, kind, label, None)
            .key(format!("{key}.trust.{name}"))
            .preserve_focus_on_press(true)
            .on_press(move |win: &mut Win, tx: &mut Tx| {
                tell(win, id, LangAct::Ask(Ask::Trust(yes), 0), tx);
            })
    };
    // Together, so that where they do not fit beside the words both go under them.
    let answers = row()
        .gap(8.0)
        .child(answer("no", Button::Plain, "Keep it off", false))
        .child(answer("yes", Button::Plain, "Run it", true));
    bar(tokens, format!("{key}.trust"))
        .child(col().grow(1.0).min_w(200.0).child(words).children(limits))
        .child(answers)
}

/// The field a rename or a symbol's name is typed in.
fn fill_bar(pane: &PaneCx<'_>, key: &str, what: Fill) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let hint = match what {
        Fill::Rename(_) => "New name",
        Fill::Symbols => "Name of a symbol in the project",
    };
    let field = words_field(pane, field_key(key), filled(id), hint);
    let field = field.on_input_key(move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| {
        let list = matches!(what, Fill::Symbols) && has_list(win, id);
        if (list || event.key == rune::Key::Escape) && list_keys(win, id, event, tx) {
            return true;
        }
        let enter = event.key == rune::Key::Enter;
        if enter {
            fill(win, id, tx);
        }
        enter
    });
    let field = match what {
        Fill::Rename(_) => field,
        Fill::Symbols => field.on_input_change(move |win: &mut Win, tx: &mut Tx| fill(win, id, tx)),
    };
    let rename = matches!(what, Fill::Rename(_)).then(|| {
        let shown = button(tokens, Button::Primary, "Rename", Some("↵"));
        let shown = shown.key(format!("{key}.help.rename"));
        let named = pane.edits.and_then(|edits| edits.get(&filled(id)));
        match named.is_some_and(|edit| !edit.text.trim().is_empty()) {
            true => shown.on_press(move |win: &mut Win, tx: &mut Tx| fill(win, id, tx)),
            false => off(shown, "Rename", "Type a new name first"),
        }
    });
    let shut = button(tokens, Button::Ghost, "Close", None)
        .key(format!("{key}.help.close"))
        .on_press(move |win: &mut Win, tx: &mut Tx| _ = close(win, id, tx));
    bar(tokens, format!("{key}.help"))
        .child(field)
        .children(rename)
        .child(shut)
}

fn has_list(win: &Win, id: PaneId) -> bool {
    let hub = win.hub.try_borrow().ok();
    hub.is_some_and(|hub| help_of(&hub, id).is_some_and(|help| help.finding().is_some()))
}

/// The head over what was found, and each row's words and where it is.
fn told(found: &Found) -> (&'static str, bool) {
    match found.ask {
        Ask::Definition => ("Definitions", true),
        Ask::References => ("References", true),
        Ask::Symbols(_) => ("Symbols", true),
        Ask::Outline => ("Outline", false),
        Ask::Problems => ("Problems", false),
        Ask::Fixes => ("Quick fixes", false),
        _ => ("Changes", true),
    }
}

/// What was found, to pick from with the keys or a press.
fn listed(pane: &PaneCx<'_>, key: &str, found: &Found, at: usize, most: f32) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let own = list_key(key);
    let (head, places) = told(found);
    let all = found.items.len();
    let high = HIT.of(tokens).max(20.0);
    let rows = found.items.iter().take(MOST).enumerate().map(|(n, item)| {
        let deep = f32::from(u8::try_from(item.depth).unwrap_or(u8::MAX).min(12));
        let line = item.at.map(|at| at.line);
        let place = match (places, line) {
            (true, Some(line)) => format!("{}:{line}", item.path),
            (false, Some(line)) if found.ask != Ask::Fixes => line.to_string(),
            _ => String::new(),
        };
        let kind = item
            .kind
            .as_deref()
            .filter(|_| matches!(found.ask, Ask::Outline | Ask::Symbols(_) | Ask::Problems));
        let kind = kind.map(|kind| text(kind).font(META).color(colour(tokens.faint)));
        let place = text(place)
            .font(META)
            .color(colour(tokens.faint))
            .truncate();
        let line = row()
            .key(format!("{own}.{n}"))
            .w_full()
            .h(high)
            .pl(6.0 + deep * 12.0)
            .pr(6.0)
            .gap(8.0)
            .center_y()
            .radius(RADIUS_CHIP.of(tokens))
            .cursor(Cursor::Pointer)
            .child(
                text(item.text.trim().replace('\n', " "))
                    .font(CODE_LINE)
                    .color(colour(tokens.fg))
                    .truncate()
                    .min_w(60.0)
                    .shrink(),
            )
            .children(kind)
            .child(spacer())
            .child(place.min_w(0.0).shrink())
            .on_press(move |win: &mut Win, tx: &mut Tx| take(win, id, n, tx));
        match n == at {
            true => line.fill(colour(tokens.accent.alpha(0.18))),
            false => line,
        }
    });
    let list = col()
        .key(format!("{own}.rows"))
        .w_full()
        .max_h(most)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(col().w_full().children(rows));
    // The server's own limit, or else this list's.
    let known = found
        .total
        .and_then(|all| usize::try_from(all).ok())
        .unwrap_or(all);
    let left = found.cut(MOST).map(|left| {
        let left = text(left).font(META).color(colour(tokens.faint)).wrap();
        row().px(6.0).py(2.0).child(left)
    });
    let titled = row()
        .w_full()
        .px(6.0)
        .gap(8.0)
        .center_y()
        .child(text(head).font(LABEL).color(colour(tokens.dim)))
        .child(
            text(known.to_string())
                .font(META)
                .color(colour(tokens.faint)),
        )
        .child(spacer())
        .child(
            button(tokens, Button::Ghost, "Close", None)
                .key(format!("{own}.close"))
                .on_press(move |win: &mut Win, tx: &mut Tx| _ = close(win, id, tx)),
        );
    col()
        .key(own)
        .w_full()
        .px(tokens.gutter)
        .py(3.0)
        .gap(2.0)
        .fill(colour(tokens.raised))
        .border_sides([0.0, 0.0, 1.0, 0.0], colour(white(tokens.inner_lines)))
        .focusable(true)
        .on_key(move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| list_keys(win, id, event, tx))
        .child(titled)
        .child(list)
        .children(left)
}
