//! What stands over a file that is typed into: how safe its words are, the file having changed
//! under them, both texts side by side, the find bar and a phone's row of keys.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use rune::{Cursor, El, Icon, Key, KeyEvent, TextEdit, Tx, col, el, row, text, text_input};
use yd_core::command::run::shown_path;
use yd_core::command::table::Target;
use yd_core::command::tools::lsp;
use yd_core::ids::{CommandId, Millis};
use yd_core::pane::PaneKind;
use yd_core::reduce::drafts::{Clash, Draft, DraftAct, changed_lines};
use yd_core::reduce::langs::{Help, LangAct};
use yd_core::reduce::state::Link;
use yd_core::tokens::Tokens;
use yd_ui::a11y;
use yd_ui::code::colour::load;
use yd_ui::code::doc::{Lang, LineNo};
use yd_ui::code::edit;
use yd_ui::code::marks::{Marks, Tint};
use yd_ui::code::view::CodeView;
use yd_ui::kit::button::{Button, WORDS, button, finger, hides_keyboard};
use yd_ui::kit::icons::{SEARCH, glyph};
use yd_ui::kit::segmented::segmented;
use yd_ui::line_icon;
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{CODE_LINE, LABEL, META, colour, white};
use yd_ui::theme::scale::{PRESS, RADIUS_CHIP, touch};
use yd_ui::win::{Field, Win};

use super::edit::{Editor, act, begin, draft_of, editing, insert, typing, undo, with};
use super::find::{self, Find, MOST, query_of, swap_of};
use super::help::{self, help_of};
use yd_ui::chrome::tabs::X;

static BACK: Icon = line_icon!("back", r#"<path d="m15 6-6 6 6 6"/>"#);
static NEXT: Icon = line_icon!("chev", r#"<path d="m9 6 6 6-6 6"/>"#);

/// Both texts fit side by side from this width.
const TWO_FROM: f32 = 560.0;
const SIDES: [&str; 2] = ["Yours", "The file"];

/// The keys a phone's keyboard hides two layers down.
/// Tab types what the file's own lines begin with.
const KEYS: [(&str, &str); 8] = [
    ("tab", "\t"),
    ("open", "{"),
    ("close", "}"),
    ("paren", "("),
    ("unparen", ")"),
    ("semi", ";"),
    ("equal", "="),
    ("quote", "\""),
];

/// What a finger asks of language help there, by the words on its key.
const HELPS: [(&str, &str, &str, CommandId); 7] = [
    ("complete", "Show completions", "Complete", lsp::COMPLETE),
    ("define", "Go to definition", "Definition", lsp::DEFINITION),
    ("rename", "Rename", "Rename", lsp::RENAME),
    ("fix", "Quick fix", "Fix", lsp::QUICK_FIX),
    ("outline", "Outline of the file", "Outline", lsp::OUTLINE),
    ("symbols", "Go to symbol", "Symbols", lsp::SYMBOLS),
    (
        "problems",
        "Problems in the file",
        "Problems",
        lsp::PROBLEMS,
    ),
];

/// `2 s ago`, and by the minute once it is that old.
fn ago(then: Millis, now: Millis) -> String {
    match now.0.saturating_sub(then.0) / 1000 {
        0 => "just now".to_owned(),
        seconds @ 1..60 => format!("{seconds} s ago"),
        seconds => format!("{} min ago", seconds / 60),
    }
}

/// How the person's words stand, for the row over the file; nothing for a file at rest. `up` is
/// whether the server is there to keep them.
fn standing(now: Millis, draft: &Draft, up: bool) -> Option<String> {
    if !draft.dirty() {
        return None;
    }
    if let Some(why) = &draft.refused {
        return Some(format!("Not saved: {why}"));
    }
    Some(match draft.kept.filter(|_| draft.safe()) {
        Some(at) => format!("Unsaved · kept safe {}", ago(at, now)),
        // Kept before this app looked: how long ago is not known.
        None if draft.safe() => "Unsaved · kept safe".to_owned(),
        None if up => "Unsaved".to_owned(),
        None => "Unsaved · not kept, no connection".to_owned(),
    })
}

/// The right of the row over the file: how safe the words are, Undo and Save. A touch screen
/// begins with Edit.
pub(super) fn standing_part(pane: &PaneCx<'_>, key: &str) -> Vec<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let Some(draft) = draft_of(pane.hub, id) else {
        return Vec::new();
    };
    let now = pane
        .state::<Editor>()
        .map_or(Millis(0), |editor| editor.now);
    let mut part = Vec::new();
    let ink = match draft.refused {
        Some(_) => tokens.warn,
        None => tokens.faint,
    };
    let up = matches!(pane.model().wire.link, Link::Up { .. });
    part.extend(standing(now, draft, up).map(|said| {
        text(said)
            .key(format!("{key}.standing"))
            .font(META)
            .color(colour(ink))
            .truncate()
            .min_w(0.0)
            .shrink()
    }));
    if draft.dirty() {
        if !touch(tokens) {
            part.push(
                button(tokens, Button::Plain, "Undo", None)
                    .key(format!("{key}.undo"))
                    .preserve_focus_on_press(true)
                    .on_press(move |win: &mut Win, tx: &mut Tx| undo(win, id, false, tx)),
            );
        }
        let kind = match draft.clash() {
            None => Button::Primary,
            Some(_) => Button::Plain,
        };
        part.push(
            button(tokens, kind, "Save", (!touch(tokens)).then_some("⌘S"))
                .key(format!("{key}.save"))
                .preserve_focus_on_press(true)
                .on_press(move |win: &mut Win, tx: &mut Tx| act(win, id, DraftAct::Save, tx)),
        );
    } else if touch(tokens) && draft.writable() && !editing(pane) {
        part.push(
            button(tokens, Button::Plain, "Edit", None)
                .key(format!("{key}.begin"))
                .on_press(move |win: &mut Win, tx: &mut Tx| begin(win, id, None, tx)),
        );
    }
    part
}

pub(super) fn bar(tokens: &Tokens, key: String) -> El {
    row()
        .key(key)
        .w_full()
        .px(tokens.gutter)
        .py(5.0)
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .fill(colour(tokens.raised))
        .border_sides([0.0, 0.0, 1.0, 0.0], colour(white(tokens.inner_lines)))
}

/// Why the file only shows, once a press asked to type into it.
pub(super) fn why_not(pane: &PaneCx<'_>, key: &str) -> Option<El> {
    let tokens = pane.tokens();
    pane.state::<Editor>().filter(|editor| editor.asked)?;
    let draft = draft_of(pane.hub, pane.pane)?;
    let why = draft.read_only().or(draft.refused.as_deref())?;
    let said = text(format!("This file only shows here: {why}"));
    let said = said
        .font(LABEL)
        .color(colour(tokens.fg))
        .wrap()
        .min_w(0.0)
        .shrink();
    Some(bar(tokens, format!("{key}.why-not")).child(said))
}

/// The file changed under words not saved: what happened, and what the person can do.
pub(super) fn clash(pane: &PaneCx<'_>, key: &str) -> Option<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let draft = draft_of(pane.hub, id)?;
    let clash = draft.clash()?;
    let (what, take) = match (&clash.disk, draft.by_yi) {
        (None, _) => (
            "This file is gone from disk, or no longer text.",
            "Drop mine",
        ),
        (Some(_), true) => ("Yi changed this file while you were typing.", "Take Yi’s"),
        (Some(_), false) => (
            "This file changed on disk while you were typing.",
            "Take the file’s",
        ),
    };
    let comparing = pane
        .state::<Editor>()
        .is_some_and(|editor| editor.compare.is_some());
    let compare = if comparing {
        "Back to the text"
    } else {
        "Compare"
    };
    let words = text(what).font(WORDS);
    let safe = text("Your text is safe and nothing was overwritten.").font(LABEL);
    let dot = el().size(6.0, 6.0).radius(3.0).fill(colour(tokens.need));
    let told = col()
        .grow(1.0)
        .min_w(0.0)
        .child(words.color(colour(tokens.fg)).wrap())
        .child(safe.color(colour(tokens.dim)).wrap());
    // Beside the answers where all fit, else over them.
    let words = row().grow(1.0).min_w(300.0).gap(8.0).center_y();
    let words = words.child(dot).child(told);
    // Typing goes on after a press here; on a touch screen that would open the keyboard.
    let types = !touch(tokens);
    let answer = |name: &str, kind, label, ask: DraftAct| {
        button(tokens, kind, label, None)
            .key(format!("{key}.{name}"))
            .on_press(move |win: &mut Win, tx: &mut Tx| {
                act(win, id, ask.clone(), tx);
                if types {
                    edit::focus(tx, &key_of(id));
                }
            })
    };
    let look = button(tokens, Button::Primary, compare, None)
        .key(format!("{key}.compare"))
        .on_press(move |win: &mut Win, tx: &mut Tx| {
            with(win, id, |editor| {
                editor.compare = (!comparing).then_some(0);
            });
            if comparing && types {
                edit::focus(tx, &key_of(id));
            }
        });
    let shows = clash.disk.is_some().then_some(look);
    let answers = row()
        .gap(8.0)
        .center_y()
        .children(shows)
        .child(answer("keep", Button::Plain, "Keep mine", DraftAct::Keep))
        .child(answer("take", Button::Ghost, take, DraftAct::Take));
    Some(
        bar(tokens, format!("{key}.clash"))
            .child(words)
            .child(answers),
    )
}

/// One of the two texts, its lines that the other does not have marked.
fn side(pane: &PaneCx<'_>, key: &str, path: &str, both: (&str, &str), tint: Tint) -> El {
    let (own, other) = both;
    // Either text changes without the other, and a pane shows many files: the text names itself.
    let mut stamp = DefaultHasher::new();
    own.hash(&mut stamp);
    let lang = Lang::for_path(path);
    let loaded = load(&format!("{key} {path}"), stamp.finish(), own, lang, None);
    let mut marks = Marks::new();
    for line in changed_lines(other, own).into_iter().flatten() {
        marks = marks.tint(LineNo::from_index(line), tint);
    }
    CodeView::new(key, pane.tokens(), loaded.doc, loaded.colours)
        .marks(Rc::new(marks))
        .build()
}

/// Both texts in place of the editor: side by side where the pane has room, else one at a time.
pub(super) fn compare(pane: &PaneCx<'_>, key: &str, wide: Option<f32>) -> Option<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let at = pane.state::<Editor>()?.compare?;
    let path = shown_path(pane.model(), id)?;
    let draft = draft_of(pane.hub, id)?;
    let Clash { text: theirs, .. } = draft.clash()?;
    let theirs = theirs.as_deref()?;
    let of = |n: usize| {
        let (both, tint) = match n {
            0 => ((draft.text.as_str(), theirs), Tint::Added),
            _ => ((theirs, draft.text.as_str()), Tint::Removed),
        };
        side(pane, &format!("{key}.side-{n}"), path, both, tint)
    };
    let theirs_name = if draft.by_yi { "Yi’s" } else { SIDES[1] };
    let named = |n: usize, name: &str| {
        let name = text(name).font(LABEL).color(colour(tokens.dim));
        let head = row().h(20.0).px(tokens.gutter).center_y().child(name);
        col()
            .grow(1.0)
            .flex_basis(0.0)
            .min_w(0.0)
            .h_full()
            .child(head)
            .child(of(n))
    };
    let body = if wide.is_some_and(|wide| wide >= TWO_FROM) {
        let line = el().w(1.0).h_full().fill(colour(white(tokens.inner_lines)));
        row()
            .w_full()
            .child(named(0, SIDES[0]))
            .child(line)
            .child(named(1, theirs_name))
    } else {
        let pick = move |win: &mut Win, n: usize| {
            with(win, id, |editor| editor.compare = Some(n));
        };
        let names = [SIDES[0], theirs_name];
        let which = segmented(tokens, &format!("{key}.which"), &names, at, pick);
        let head = row().w_full().px(tokens.gutter).py(4.0).child(which);
        col().w_full().child(head).child(of(at))
    };
    Some(body.key(format!("{key}.both")).grow(1.0).min_h(0.0))
}

/// A small press named for what it does; `on` fills it, for one that is a switch.
fn press(tokens: &Tokens, key: String, name: &'static str, on: bool, shown: El) -> El {
    let fill = if on {
        tokens.accent.alpha(0.18)
    } else {
        yd_ui::theme::look::NONE
    };
    let shown = row()
        .key(key)
        .role("button")
        .label(name)
        .h(18.0)
        .min_w(18.0)
        .px(4.0)
        .center()
        .radius(RADIUS_CHIP.of(tokens))
        .fill(colour(fill))
        .cursor(Cursor::Pointer)
        .press(colour(PRESS.of(tokens)))
        .preserve_focus_on_press(true)
        .child(shown);
    finger(shown, tokens)
}

pub(super) fn words_field(pane: &PaneCx<'_>, key: String, field: Field, hint: &'static str) -> El {
    let tokens = pane.tokens();
    let blank = TextEdit::new("");
    let edit = pane
        .edits
        .and_then(|edits| edits.get(&field))
        .unwrap_or(&blank);
    text_input(edit, CODE_LINE)
        .key(key)
        .single_line()
        .label(hint)
        .placeholder(hint, colour(tokens.faint))
        .grow(1.0)
        .min_w(60.0)
        .color(colour(tokens.fg))
        .caret(colour(tokens.accent), a11y::selection(tokens))
        .on_edit(move |win: &mut Win| win.edits.entry(field).or_default())
}

/// The find bar, and its second row once Replace is pressed.
pub(super) fn find_bar(pane: &PaneCx<'_>, key: &str) -> Option<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let editor = pane.state::<Editor>().filter(|_| editing(pane))?;
    let find = editor.find?;
    let writable = draft_of(pane.hub, id).is_some_and(Draft::writable);
    let all = editor.found.try_borrow().map_or(0, |found| found.count());
    let asked = pane.edits.and_then(|edits| edits.get(&query_of(id)));
    let count = match all {
        0 if asked.is_none_or(|asked| asked.text.is_empty()) => String::new(),
        0 => "No matches".to_owned(),
        // One more than the most is found only to know that there are more.
        n if n > MOST => format!("{} of first {MOST}", find.at.saturating_add(1).min(MOST)),
        n => format!("{} of {n}", find.at.saturating_add(1).min(n)),
    };
    let query = words_field(
        pane,
        format!("{key}.find.query"),
        query_of(id),
        "Find in this file",
    )
    .on_input_change(move |win: &mut Win, tx: &mut Tx| find::near(win, id, tx))
    .on_input_key(
        move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| match event.key {
            Key::Enter => {
                find::turn(win, id, event.mods.shift, tx);
                true
            }
            Key::Escape => find::close(win, id, tx),
            _ => false,
        },
    );
    let label = |words: &'static str, on: bool| {
        let ink = if on { tokens.accent } else { tokens.dim };
        text(words).font(LABEL).color(colour(ink))
    };
    let switch = |name, words, on, flip: fn(&mut Find)| {
        press(
            tokens,
            format!("{key}.find.{words}"),
            name,
            on,
            label(words, on),
        )
        .on_press(move |win: &mut Win, tx: &mut Tx| {
            with(win, id, |editor| editor.find.as_mut().map(flip));
            find::near(win, id, tx);
        })
    };
    let turn = |name, part: &str, icon, back| {
        let shown = glyph(icon, 11.0, tokens.dim);
        press(tokens, format!("{key}.find.{part}"), name, false, shown)
            .on_press(move |win: &mut Win, tx: &mut Tx| find::turn(win, id, back, tx))
    };
    let shut = press(
        tokens,
        format!("{key}.find.close"),
        "Close find",
        false,
        glyph(&X, 10.0, tokens.dim),
    )
    .on_press(move |win: &mut Win, tx: &mut Tx| _ = find::close(win, id, tx));
    let swap = press(
        tokens,
        format!("{key}.find.swap"),
        "Replace in this file",
        find.swap,
        label("Replace…", find.swap),
    )
    .on_press(move |win: &mut Win| {
        with(win, id, |editor| {
            editor.find.as_mut().map(|find| find.swap = !find.swap)
        });
    });
    let first = row()
        .w_full()
        .gap(4.0)
        .center_y()
        .wrap()
        .child(glyph(&SEARCH, 11.0, tokens.faint))
        .child(query)
        .child(
            text(count)
                .key(format!("{key}.find.count"))
                .font(META)
                .color(colour(tokens.faint)),
        )
        .child(turn("Previous match", "back", &BACK, true))
        .child(turn("Next match", "next", &NEXT, false))
        .child(switch("Match case", "Aa", find.case, |find| {
            find.case = !find.case
        }))
        .child(switch("Whole words", "Word", find.word, |find| {
            find.word = !find.word
        }))
        .children(writable.then_some(swap))
        .child(shut);
    let second = (find.swap && writable).then(|| {
        let with_words = words_field(
            pane,
            format!("{key}.find.with"),
            swap_of(id),
            "Replace with",
        )
        .on_input_key(
            move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| match event.key {
                Key::Enter => {
                    find::swap(win, id, event.mods.cmd, tx);
                    true
                }
                Key::Escape => find::close(win, id, tx),
                _ => false,
            },
        );
        let does = |part: &str, words, every| {
            button(tokens, Button::Plain, words, None)
                .key(format!("{key}.find.{part}"))
                .preserve_focus_on_press(true)
                .on_press(move |win: &mut Win, tx: &mut Tx| find::swap(win, id, every, tx))
        };
        row()
            .w_full()
            .pl(15.0)
            .gap(6.0)
            .center_y()
            .child(with_words)
            .child(does("one", "Replace", false))
            .child(does("all", "Replace all", true))
    });
    Some(
        col()
            .key(format!("{key}.find"))
            .w_full()
            .px(tokens.gutter)
            .py(3.0)
            .gap(3.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], colour(white(tokens.inner_lines)))
            .child(first)
            .children(second),
    )
}

/// The row of keys over a touch screen's keyboard while the file has it.
pub(super) fn keys(pane: &PaneCx<'_>, key: &str) -> Option<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let comparing = pane.state::<Editor>().is_some_and(|e| e.compare.is_some());
    if !touch(tokens) || !typing(pane) || comparing {
        return None;
    }
    let cap = |part: &str, name: &'static str, shown: &str| {
        let shown = text(shown.to_owned())
            .font(CODE_LINE)
            .color(colour(tokens.fg));
        press(tokens, format!("{key}.keys.{part}"), name, false, shown).fill(colour(tokens.raised))
    };
    // What fits the word being typed takes the place of the keys: a touch takes it.
    let about = help_of(pane.hub, id).filter(|help| help.ready());
    let offer = about.and_then(Help::offer);
    let asks = HELPS.iter().filter(|_| about.is_some());
    let asks = asks.map(|(part, name, shown, command)| {
        cap(part, name, shown).on_press(move |win: &mut Win, tx: &mut Tx| {
            _ = help::carry(win, tx, *command, &Target::App);
        })
    });
    let shut = offer.map(|_| {
        cap("shut", "Close the completions", "✕").on_press(move |win: &mut Win, tx: &mut Tx| {
            _ = help::close(win, id, tx);
        })
    });
    let fits = offer.map(|offer| {
        let rows = offer.rows().take(help::view::CHIPS).enumerate();
        let caps = rows.map(|(row, item)| {
            let key = format!("{key}.keys.offer-{row}");
            let shown = text(item.text.clone()).font(CODE_LINE);
            press(
                tokens,
                key,
                "Put this in",
                false,
                shown.color(colour(tokens.fg)),
            )
            .fill(colour(tokens.accent.alpha(0.18)))
            .on_press(move |win: &mut Win, tx: &mut Tx| {
                help::tell(win, id, LangAct::Take(Some(row)), tx);
            })
        });
        let left = offer.cut(help::view::CHIPS);
        let left = left.map(|left| text(left).font(META).color(colour(tokens.faint)));
        caps.chain(left).collect::<Vec<El>>()
    });
    let typed = KEYS.iter().map(|(part, words)| {
        let shown = if *words == "\t" { "Tab" } else { words };
        cap(part, shown, shown)
            .on_press(move |win: &mut Win, tx: &mut Tx| insert(win, id, words, tx))
    });
    let step = |part, name, shown, again| {
        cap(part, name, shown).on_press(move |win: &mut Win, tx: &mut Tx| undo(win, id, again, tx))
    };
    let scrolls = row()
        .key(format!("{key}.keys"))
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .preserve_focus_on_press(true)
        .scroll_x()
        .children(match fits {
            Some(fits) => fits,
            None => typed
                .chain([
                    step("undo", "Undo", "↶", false),
                    step("redo", "Redo", "↷", true),
                ])
                .chain(asks)
                .collect(),
        });
    // Outside the row that scrolls, so it is always in reach.
    let hide = hides_keyboard(cap("hide", "Hide the keyboard", "⌄"));
    Some(
        row()
            .w_full()
            .gap(6.0)
            .px(8.0)
            .py(6.0)
            .child(scrolls)
            .children(shut)
            .child(hide),
    )
}

/// The key the surface of the code pane `pane` starts with.
pub(super) fn key_of(pane: yd_core::ids::PaneId) -> String {
    format!("{}-{}", PaneKind::Code.slug(), pane.0)
}
