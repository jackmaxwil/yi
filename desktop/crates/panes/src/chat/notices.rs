//! Notices in the chat: one row for each, drawn by its kind, with words to the model folded.

use rune::{Cursor, El, Icon, col, el, row, text};
use yd_core::reduce::said::{Level, Notice};
use yd_core::reduce::turns::CallId;
use yd_core::tokens::{Rgba, Tokens};
use yd_ui::chrome::tabs::X;
use yd_ui::kit::icons::glyph;
use yd_ui::line_icon;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::win::Win;

use crate::chat::messages::Frame;
use crate::chat::pane::chat_mut;

static REFUSED: Icon = line_icon!(
    "refused",
    r#"<circle cx="12" cy="12" r="8.5"/><path d="M6 6l12 12"/>"#
);
static WARNING: Icon = line_icon!(
    "warning",
    r#"<path d="M12 4.5l8.5 15h-17z"/><path d="M12 10.5v4"/>"#
);
static ASKS: Icon = line_icon!(
    "asks",
    r#"<path d="M9 9.2a3 3 0 1 1 4.4 2.6c-.9.5-1.4 1.1-1.4 2.2M12 17.6v.2"/>"#
);
static NOTE: Icon = line_icon!("note", r#"<circle cx="12" cy="12" r="1.6"/>"#);
static MODEL: Icon = line_icon!("model", r#"<path d="M6 7l5 5-5 5M13 7l5 5-5 5"/>"#);

/// The word column: the widest kind, `Needs you`, in the body face.
const WORD: f32 = 74.0;

/// The one table of how a kind looks here: its icon, its word and its colour.
fn look(level: Level, tokens: &Tokens) -> (&'static Icon, &'static str, Rgba) {
    match level {
        Level::Failed => (&X, "Failed", tokens.bad),
        Level::Refused => (&REFUSED, "Refused", tokens.refused),
        Level::Warning => (&WARNING, "Warning", tokens.warn),
        Level::NeedsYou => (&ASKS, "Needs you", tokens.need),
        Level::Note => (&NOTE, "Note", tokens.dim),
        Level::Model => (&MODEL, "", tokens.faint),
    }
}

/// One notice: its kind's icon and word, what was said, its tag at the right, and any further
/// lines under the first. A notice for the person carries a bar in its kind's colour.
pub(super) fn one(frame: &Frame, key: &str, notice: &Notice) -> El {
    let tokens = frame.tokens;
    let (icon, kind, hue) = look(notice.level, tokens);
    let yours = notice.level.yours();
    let first = notice.lines.first().map_or("", String::as_str);
    let (word, said) = match (kind, notice.source.as_str()) {
        ("", source) => (source, first.to_owned()),
        (kind, "") => (kind, first.to_owned()),
        (kind, source) => (kind, format!("{source} {first}")),
    };
    let named = if kind.is_empty() {
        "To the model"
    } else {
        kind
    };
    let tag = notice.tag.as_deref().unwrap_or_default();
    let label = format!("{named}: {said} {tag}");
    let ink = if yours { tokens.fg } else { hue };
    let faint = colour(tokens.faint);
    let bar = yours.then(|| el().size(2.0, 14.0).fill(colour(hue)));
    let head = row()
        .w_full()
        .gap(6.0)
        .children(bar)
        .child(glyph(icon, 13.0, hue))
        .child(text(word).font(BODY).color(colour(hue)).min_w(WORD))
        .child(
            text(said)
                .font(BODY)
                .color(colour(ink))
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(
            notice
                .tag
                .as_ref()
                .map(|tag| text(tag.clone()).font(META).color(faint)),
        );
    let indent = if yours { WORD + 33.0 } else { WORD + 25.0 };
    let rest = notice.lines.iter().skip(1).map(|line| {
        row()
            .w_full()
            .child(el().size(indent, 1.0))
            .child(text(line.clone()).font(META).color(faint).wrap().grow(1.0))
    });
    col()
        .key(key)
        .label(label.trim_end())
        .w_full()
        .gap(2.0)
        .child(head)
        .children(rest)
}

/// Words the host said to the model, folded to one line a press opens: they are most of a long
/// turn's notices and none is addressed to the reader.
pub(super) fn fold(frame: &Frame, at: usize, run: &[(String, Notice)]) -> Vec<El> {
    let id = CallId::new(format!("notes.{at}"));
    let open = frame.steps.contains(&id);
    let mut sources: Vec<&str> = run
        .iter()
        .filter_map(|(_, notice)| notice.source.split(' ').next())
        .collect();
    sources.dedup();
    let many = if run.len() == 1 { "" } else { "s" };
    let words = format!(
        "{} message{many} to the model · {}",
        run.len(),
        sources.join(" · ")
    );
    let faint = colour(frame.tokens.faint);
    let pane = frame.pane;
    let line = row()
        .key(format!("{}.notes.{at}", frame.key))
        .w_full()
        .h(18.0)
        .gap(5.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .label(format!("{} {words}", if open { "Close" } else { "Open" }))
        .on_press(move |win: &mut Win| {
            chat_mut(win, pane, |chat| {
                match chat.steps.iter().position(|step| *step == id) {
                    Some(at) => {
                        chat.steps.remove(at);
                    }
                    None => chat.steps.push(id.clone()),
                }
            });
        })
        .child(text(if open { "▾" } else { "▸" }).font(META).color(faint))
        .child(
            text(words)
                .font(BODY)
                .color(faint)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
    let mut out = vec![line];
    if open {
        out.extend(run.iter().map(|(key, notice)| one(frame, key, notice)));
    }
    out
}
