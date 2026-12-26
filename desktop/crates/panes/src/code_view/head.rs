//! The row over a file: its whole path, find or Save, and the file's menu. What is wrong stands
//! under it; a file with nothing wrong has the one row.

use rune::{Cursor, Cx, El, Icon, LiveRegion, PointerEvent, Span, Tx, rich, row, spacer, text};
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::command::by_kind::REVEAL;
use yd_core::command::table::{Run, Target};
use yd_core::command::tools::lsp::RESTART;
use yd_core::ids::PaneId;
use yd_core::kind::Kind;
use yd_core::reduce::drafts::{Draft, DraftAct};
use yd_core::reduce::state::Link;
use yd_core::row::{Dot, Value};
use yd_core::tokens::Tokens;
use yd_ui::chrome::tabs::X;
use yd_ui::kit::button::{Button, WORDS, button, finger};
use yd_ui::kit::icons::{SEARCH, glyph};
use yd_ui::kit::status::dot;
use yd_ui::line_icon;
use yd_ui::menu::{command_box, context, file as menu};
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{CODE_LINE, LABEL, META, colour, white};
use yd_ui::theme::scale::{HIT, PRESS, touch};
use yd_ui::win::{Hub, Win};

use super::bars::bar;
use super::edit::{Editor, act, draft_of, undo, with};
use super::{find, help, past, settle};
use crate::files::pane::menu::project;
use crate::lsp::marks::ask;

static MORE: Icon = line_icon!(
    "more",
    r#"<g fill="currentColor" stroke="none"><circle cx="5" cy="12" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="19" cy="12" r="1.7"/></g>"#
);

static TREE: Icon = line_icon!(
    "tree",
    r#"<path d="M4 4h6v5H4zM14 10h6v4h-6zM14 17h6v4h-6z"/><path d="M7 9v10h7M7 12h7"/>"#
);

/// Seconds the row says that its path was copied.
const COPIED: u8 = 2;

/// `parts` as lines that `fits` passes, a part whole on one line where any line holds it.
fn wrapped(parts: &[&str], fits: &impl Fn(&str) -> bool) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut put = |piece: &str| {
        let joined = lines.last().map(|line| [line, piece].concat());
        match (joined, lines.last_mut()) {
            (Some(joined), Some(last)) if last.is_empty() || fits(&joined) => *last = joined,
            _ => lines.push(piece.trim_start().to_owned()),
        }
    };
    for part in parts {
        if fits(part) {
            put(part);
        } else {
            part.chars().for_each(|c| put(c.encode_utf8(&mut [0; 4])));
        }
    }
    lines
}

/// `path` in at most `most` lines, broken after a `/`: past them the folders in its middle give
/// way to one `…`, those by the root and by the name last.
fn lines(path: &str, most: usize, fits: impl Fn(&str) -> bool) -> Vec<String> {
    let mut parts: Vec<&str> = path.split_inclusive('/').collect();
    let mut cut = None;
    loop {
        let mut lines = wrapped(&parts, &fits);
        let folders = parts.len().saturating_sub(1);
        if lines.len() <= most {
            return lines;
        }
        let at = match cut {
            None if folders > 0 => {
                let middle = folders / 2;
                if let Some(part) = parts.get_mut(middle) {
                    *part = "…/";
                }
                middle
            }
            Some(at) if folders > 1 => {
                let after = folders.saturating_sub(at).saturating_sub(1);
                let gone = if at >= after {
                    at.saturating_sub(1)
                } else {
                    at.saturating_add(1)
                };
                parts.remove(gone);
                gone.min(at)
            }
            // The name alone is longer than the room: its end is cut where it is drawn.
            _ => {
                let rest = lines.split_off(most.saturating_sub(1).min(lines.len()));
                lines.push(rest.concat());
                return lines;
            }
        };
        cut = Some(at);
    }
}

/// The path of the open file from the root of the folder shown, its name in bright. A long press
/// copies it.
fn path(pane: &PaneCx<'_>, key: &str, path: &str, wide: Option<f32>) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let key = format!("{key}.path");
    let held = rune::col()
        .key(key)
        .label(path)
        .grow(1.0)
        .min_w(0.0)
        .on_long_press({
            let path = path.to_owned();
            move |win: &mut Win, _: PointerEvent, tx: &mut Tx| {
                tx.copy(path.clone());
                tx.announce("Path copied", LiveRegion::Polite);
                with(win, id, |editor| editor.copied = COPIED);
                tx.wake_after(std::time::Duration::from_secs(1));
            }
        });
    if pane
        .state::<Editor>()
        .is_some_and(|editor| editor.copied > 0)
    {
        let said = text("Path copied").font(CODE_LINE);
        return held.child(said.color(colour(tokens.dim)));
    }
    let most = if touch(tokens) { 2 } else { 1 };
    let fits = |words: &str| wide.is_none_or(|wide| rune::text::advance(words, CODE_LINE) <= wide);
    let name = path.rsplit('/').next().unwrap_or(path);
    let lines = lines(path, most, fits);
    // What is before the name, over all the lines: they hold every byte of what is shown.
    let shown: usize = lines.iter().map(String::len).sum();
    let mut folders = shown.saturating_sub(name.len());
    let lines = lines.into_iter().map(|line| {
        let dim = folders.min(line.len());
        folders = folders.saturating_sub(dim);
        let name = Span::new(dim, line.len()).color(colour(tokens.fg));
        let words = rich(line, vec![name]).font(CODE_LINE);
        words.color(colour(tokens.faint)).truncate().min_w(0.0)
    });
    held.children(lines)
}

/// One press of the row, an icon named for what it does.
fn sign(tokens: &Tokens, key: String, name: &'static str, icon: &'static Icon) -> El {
    let shown = row()
        .key(key)
        .role("button")
        .label(name)
        .help(name)
        .h(18.0)
        .px(4.0)
        .center()
        .cursor(Cursor::Pointer)
        .press(colour(PRESS.of(tokens)))
        .preserve_focus_on_press(true)
        .child(glyph(
            icon,
            if touch(tokens) { 15.0 } else { 12.0 },
            tokens.dim,
        ));
    finger(shown, tokens)
}

/// Save, bright unless something is to be settled first.
pub(super) fn save(tokens: &Tokens, key: &str, primary: bool) -> El {
    let kind = if primary {
        Button::Primary
    } else {
        Button::Plain
    };
    let key = format!("{key}.save");
    if !touch(tokens) {
        let save = button(tokens, kind, "Save", Some("⌘S")).key(key);
        return save.preserve_focus_on_press(true);
    }
    // As tall as a word needs, in a press as tall as a finger does.
    let shown = button(tokens, kind, "Save", None).h(HIT.of(tokens) * 0.7);
    finger(row().center_y().child(shown), tokens)
        .key(key)
        .role("button")
        .label("Save")
        .cursor(Cursor::Pointer)
        .preserve_focus_on_press(true)
}

pub(super) fn saves(save: El, id: PaneId) -> El {
    save.on_press(move |win: &mut Win, tx: &mut Tx| act(win, id, DraftAct::Save, tx))
}

/// The way from a file to its place in the tree, where no list of files is beside it.
fn tree(tokens: &Tokens, key: &str, path: &str) -> Option<El> {
    let file = Address::new(Kind::File, path).ok()?;
    let sign = sign(
        tokens,
        format!("{key}.tree"),
        "Show in the file tree",
        &TREE,
    );
    Some(sign.on_press(move |win: &mut Win, tx: &mut Tx| {
        tx.blur();
        let run = Run::new(REVEAL).on(Target::Thing(file.clone()));
        command_box::run(win, tx, run);
    }))
}

/// The three dots: the menu of the file at `path`, open under them.
fn more(pane: &PaneCx<'_>, cx: &mut Cx<Win>, key: &str, path: &str) -> El {
    let key = format!("{key}.menu");
    let at = cx.window_layout_with(&key, |[x, y, wide, high]| [x + wide, y + high]);
    let thing = Address::new(Kind::File, path).ok();
    let thing = thing.map(|address| Thing::at(pane.model(), address));
    let finger = touch(pane.tokens());
    sign(pane.tokens(), key, "File menu", &MORE).on_press(move |win: &mut Win, tx: &mut Tx| {
        // The menu would lie under the keyboard.
        if finger {
            tx.blur();
        }
        let window = win.window;
        if let (Some(at), Some(thing), Ok(mut hub)) = (at, thing.clone(), win.hub.try_borrow_mut())
        {
            context::open_in(&mut hub, window, at, thing);
        }
    })
}

/// What is wrong with the person's words, and nothing for words that are only not saved yet: the
/// tab's dot and Save say that.
fn wrong(draft: &Draft, up: bool) -> Option<String> {
    let kept = draft.safe() || up;
    match &draft.refused {
        _ if !draft.dirty() => None,
        Some(why) => Some(format!("Not saved: {why}")),
        None => (!kept).then(|| "Not kept: no connection".to_owned()),
    }
}

/// A server that failed: why, and the press that starts it again.
fn failed(hub: &Hub, key: &str, path: &str) -> Option<El> {
    let server = menu::server(hub, path)?;
    if server.get("state") != Some(&Value::Dot(Dot::Fail)) {
        return None;
    }
    let tokens = &hub.model.tokens;
    let words = |cell: &str| server.words(cell).unwrap_or_default();
    let said = format!("{}: {}", words("server"), words("status"));
    let said = text(said).font(LABEL).color(colour(tokens.fg));
    let at = Address::new(Kind::LanguageServer, server.id.as_str()).ok()?;
    let again = button(tokens, Button::Plain, "Restart", None)
        .key(format!("{key}.server.restart"))
        .label("Restart the language server")
        .on_press(move |win: &mut Win, _: &mut Tx| ask(win, RESTART, at.clone()));
    let bar = bar(tokens, format!("{key}.server"));
    Some(
        bar.child(dot(tokens, Dot::Fail))
            .child(said.wrap().min_w(0.0).grow(1.0).flex_basis(0.0))
            .child(again),
    )
}

/// The row over the file at `file`, and under it a line for each thing that is wrong.
pub(super) fn view(pane: &PaneCx<'_>, cx: &mut Cx<Win>, key: &str, file: &str) -> Vec<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let finger = touch(tokens);
    let draft = draft_of(pane.hub, id);
    let settles = draft.filter(|_| settle::shows(pane));
    let dirty = draft.filter(|draft| draft.dirty());
    let up = matches!(pane.model().wire.link, Link::Up { .. });
    let (said, ink, mut presses) = match settles {
        Some(draft) => {
            let (said, presses) = settle::standing_part(pane, key, draft);
            (said, tokens.faint, presses)
        }
        None => {
            let undoes = dirty.filter(|_| !finger).map(|_| {
                button(tokens, Button::Plain, "Undo", None)
                    .key(format!("{key}.undo"))
                    .preserve_focus_on_press(true)
                    .on_press(move |win: &mut Win, tx: &mut Tx| undo(win, id, false, tx))
            });
            let saves = dirty.map(|draft| saves(save(tokens, key, draft.clash().is_none()), id));
            let said = dirty.and_then(|draft| wrong(draft, up));
            (said, tokens.warn, undoes.into_iter().chain(saves).collect())
        }
    };
    if past::shows(pane) {
        let back = sign(tokens, format!("{key}.past-close"), "Back to the text", &X);
        let back = back.on_press(move |win: &mut Win, _: &mut Tx| past::leave(win, id));
        presses = if finger {
            vec![back]
        } else {
            presses.into_iter().chain([back]).collect()
        };
    } else if finger && presses.is_empty() {
        let finds = sign(tokens, format!("{key}.finds"), "Find", &SEARCH);
        presses.push(finds.on_press(move |win: &mut Win, tx: &mut Tx| find::open(win, id, tx)));
    }
    // Save's own width from the start, so the path is not broken anew when typing begins.
    let slot = if finger {
        rune::text::advance("Save", WORDS) + 18.0
    } else {
        0.0
    };
    let said = said.map(|said| {
        let said = text(said).key(format!("{key}.standing")).font(META);
        said.color(colour(ink))
    });
    let note = help::view::note(pane, key);
    let (beside, under): (Vec<El>, Vec<El>) = match finger {
        true => (
            Vec::new(),
            said.into_iter().chain(note).map(El::wrap).collect(),
        ),
        false => {
            let shown = said.into_iter().chain(note);
            (
                shown
                    .map(|said| said.truncate().min_w(0.0).shrink())
                    .collect(),
                Vec::new(),
            )
        }
    };
    let wide = cx.layout_size(&format!("{key}.path")).map(|[wide, _]| wide);
    let writable = draft.is_some_and(Draft::writable);
    let head = row()
        .key(format!("{key}.breadcrumb"))
        .w_full()
        // Room for Save before a word is typed, so the text never moves under the finger.
        .min_h(HIT.of(tokens).max(if writable { 26.0 } else { 20.0 }))
        .mb(2.0)
        .pl(if finger { 0.0 } else { tokens.gutter })
        .pr(if finger { 0.0 } else { tokens.gutter })
        .gap(if finger { 0.0 } else { 6.0 })
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], colour(white(tokens.inner_lines)))
        .children(finger.then(|| tree(tokens, key, file)).flatten())
        .child(path(pane, key, file, wide))
        .children(project(pane))
        .children(beside)
        .child(
            row()
                .min_w(slot)
                .gap(6.0)
                .justify_center()
                .children(presses),
        )
        .child(more(pane, cx, key, file));
    let under = (!under.is_empty()).then(|| {
        let line = row()
            .key(format!("{key}.wrong"))
            .w_full()
            .px(tokens.gutter)
            .pb(4.0);
        line.gap(8.0).flex_wrap().children(under).child(spacer())
    });
    let server = failed(pane.hub, key, file);
    [Some(head), under, server].into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines of ten letters.
    fn ten(path: &str) -> Vec<String> {
        lines(path, 2, |words| words.chars().count() <= 10)
    }

    #[test]
    fn a_path_breaks_at_a_slash_and_loses_its_middle_only_past_two_lines() {
        assert_eq!(ten("src/a.rs"), ["src/a.rs"]);
        assert_eq!(ten("src/panes/a.rs"), ["src/panes/", "a.rs"]);
        assert_eq!(ten("src/é/panes/ui/kit/a.rs"), ["src/…/ui/", "kit/a.rs"]);
        assert_eq!(ten("crates/panels/a.rs"), ["crates/…/", "a.rs"]);
    }

    #[test]
    fn a_name_longer_than_the_room_is_on_screen_to_the_last_line() {
        assert_eq!(
            ten("src/abcdefghijklmnopqrstuvwxyz"),
            ["…/abcdefgh", "ijklmnopqrstuvwxyz"]
        );
    }
}
