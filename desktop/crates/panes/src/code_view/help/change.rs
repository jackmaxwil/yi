//! A change that reaches several files, shown over the file that asked for it: every line it
//! touches, each to keep or leave out, before any of it is made.

use std::borrow::Cow;
use std::rc::Rc;

use rune::{
    Cursor, El, GrowthSpec, Icon, KeyEvent, ScrollSpec, Span, Tx, col, rich, row, spacer, text,
};
use yd_core::ids::PaneId;
use yd_core::reduce::langs::{LangAct, rows};
use yd_core::reduce::searches::{Finder, Piece, SearchFile, SearchHit, Tick};
use yd_core::tokens::Tokens;
use yd_ui::a11y;
use yd_ui::kit::button::{Button, button, finger};
use yd_ui::kit::icons::glyph;
use yd_ui::line_icon;
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{CODE_LINE, LABEL, META, NONE, colour, white};
use yd_ui::theme::scale::{LINE_TREE, ON_ACCENT, RADIUS_BADGE, touch};
use yd_ui::win::Win;

use super::view::{LIST_HIGH, list_key};
use super::{Shows, close, help_of, list_keys, tell};

static CHECK: Icon = line_icon!("check", r#"<path d="M5 12.5l4.5 4.5L19 7"/>"#);
static DASH: Icon = line_icon!("dash", r#"<path d="M6 12h12"/>"#);

/// How strong the red under what goes and the green under what comes are.
const MARK: f32 = 0.22;

pub(super) fn listed(pane: &PaneCx<'_>, key: &str, change: &Finder) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let own = list_key(key);
    let name: Rc<str> = own.as_str().into();
    let keyed = name.clone();
    let stack = col()
        .key(format!("{own}.stack"))
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            rows(change).count(),
            tokens.row,
            move |_: &Win, at| Cow::Owned(format!("{keyed}.{at}")),
            move |win: &Win, at| line(win, id, &name, at).unwrap_or_else(col),
        );
    let list = a11y::list(col(), "Lines that change")
        .key(format!("{own}.rows"))
        .w_full()
        .max_h(LIST_HIGH)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(stack);
    let does = |name: &str, kind, label, hint, act: LangAct| {
        button(tokens, kind, label, hint)
            .key(format!("{own}.{name}"))
            .on_press(move |win: &mut Win, tx: &mut Tx| tell(win, id, act.clone(), tx))
    };
    let (make, back) = (LangAct::Make { back: false }, LangAct::Make { back: true });
    let make = (change.replaces().is_some())
        .then(|| does("make", Button::Primary, "Change them", Some("↵"), make));
    let back = (change.can_undo()).then(|| does("undo", Button::Plain, "Undo", None, back));
    let (chosen, found) = (change.chosen(), change.found());
    let (said, ink) = match change.said() {
        _ if change.changing() => ("Changing them…".to_owned(), tokens.faint),
        Some(said) if said.failed => (said.text.clone(), tokens.bad),
        Some(said) => (said.text.clone(), tokens.dim),
        None => {
            let s = if chosen.files == 1 { "" } else { "s" };
            let (some, all) = (chosen.matches, found.matches);
            (
                format!("{some} of {all} in {} file{s}", chosen.files),
                tokens.faint,
            )
        }
    };
    let titled = row()
        .w_full()
        .px(6.0)
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(text("Changes").font(LABEL).color(colour(tokens.dim)))
        .child(
            text(said)
                .font(META)
                .color(colour(ink))
                .wrap()
                .min_w(0.0)
                .shrink(),
        )
        .child(spacer())
        .children(back)
        .children(make)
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
}

/// Row `at`: a file, or one of its lines with what goes struck and what comes beside it.
fn line(win: &Win, pane: PaneId, own: &str, at: usize) -> Option<El> {
    let hub = win.hub.try_borrow().ok()?;
    let change = help_of(&hub, pane)?.change()?;
    let on = hub
        .panes
        .get::<Shows>(Some(pane))
        .is_some_and(|shows| shows.at == at);
    let tokens = &hub.model.tokens;
    let (file, hit) = rows(change).nth(at)?;
    let tick = match hit {
        Some(hit) if change.keeps(&file.path, hit.line) => Tick::All,
        Some(_) => Tick::None,
        None => change.tick(file),
    };
    let what = match hit {
        Some(hit) => format!("line {} of {}", hit.line, file.path),
        None => file.path.clone(),
    };
    let verb = if tick == Tick::None {
        "Keep"
    } else {
        "Leave out"
    };
    let press = move |win: &mut Win, tx: &mut Tx| {
        if let Ok(mut hub) = win.hub.try_borrow_mut()
            && let Some(shows) = hub.panes.get_mut::<Shows>(Some(pane))
        {
            shows.at = at;
        }
        tell(win, pane, LangAct::Tick(at), tx);
    };
    let shown = row()
        .key(format!("{own}.{at}"))
        .role("checkbox")
        .label(format!("{verb} {what}"))
        .w_full()
        .min_h(tokens.row)
        .pl(if hit.is_some() { 20.0 } else { 6.0 })
        .pr(6.0)
        .gap(7.0)
        .center_y()
        .radius(RADIUS_BADGE.of(tokens))
        .cursor(Cursor::Pointer)
        .child(ticked(tokens, tick))
        .children(hit.map(|hit| {
            let number = text(hit.line.to_string()).font(META);
            row()
                .w(26.0)
                .justify_end()
                .child(number.color(colour(tokens.faint)))
        }))
        .child(match hit {
            Some(hit) => hit_words(tokens, hit, tick == Tick::All),
            None => file_words(tokens, file),
        })
        .on_press(press);
    let shown = match on {
        true => shown.fill(colour(tokens.accent.alpha(0.18))),
        false => shown,
    };
    let shown = if tick == Tick::None {
        shown.opacity(0.55)
    } else {
        shown
    };
    Some(finger(shown, tokens))
}

fn ticked(tokens: &Tokens, tick: Tick) -> El {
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

fn file_words(tokens: &Tokens, file: &SearchFile) -> El {
    let name = text(file.path.as_str())
        .font(CODE_LINE)
        .color(colour(tokens.fg));
    let unsaved = file.unsaved.then(|| {
        text("its unsaved text")
            .font(META)
            .color(colour(tokens.faint))
    });
    row()
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .child(name.truncate().min_w(0.0).shrink())
        .children(unsaved)
}

fn hit_words(tokens: &Tokens, hit: &SearchHit, kept: bool) -> El {
    let pieces = hit.pieces();
    let part = |before: bool, after: bool| {
        let (mut words, mut spans, mut struck) = (String::new(), Vec::new(), Vec::new());
        for piece in &pieces {
            let from = words.len();
            let (said, ink) = match piece {
                Piece::Plain(said) => (*said, None),
                Piece::Match(said) if before => (*said, Some(tokens.bad)),
                Piece::Put(said) if after => (*said, Some(tokens.ok)),
                Piece::Match(_) | Piece::Put(_) => continue,
            };
            words.push_str(&said.replace('\n', "⏎"));
            let Some(ink) = ink.filter(|_| kept) else {
                continue;
            };
            let span = Span::new(from, words.len());
            spans.push(span.bg(colour(ink.alpha(MARK)), 2.0).color(colour(ink)));
            if matches!(piece, Piece::Match(_)) && after {
                struck.push((from, words.len(), Some(colour(ink))));
            }
        }
        rich(words, spans)
            .strikes(struck)
            .font(CODE_LINE)
            .color(colour(tokens.fg))
            .truncate_fade_width(0.0)
    };
    // A finger's screen has no room for both beside each other.
    let words = match (kept, touch(tokens)) {
        (false, _) => vec![part(true, false)],
        (true, false) => vec![part(true, true)],
        (true, true) => vec![
            part(true, false).color(colour(tokens.faint)),
            part(false, true),
        ],
    };
    let cut = hit.cut.as_deref();
    let cut = cut.map(|cut| {
        text(cut)
            .font(META)
            .color(colour(tokens.faint))
            .truncate()
            .min_w(0.0)
    });
    col()
        .grow(1.0)
        .min_w(0.0)
        .py(2.0)
        .children(words)
        .children(cut)
}
