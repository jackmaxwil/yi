//! A far host's folders a level at a time, from its home: how New chat reaches a folder on the
//! host that no recent one is, without typing its path.

use std::path::Path;

use rune::{Cursor, El, ScrollSpec, Tx, col, row, text};
use yd_core::feed::{FOLDERS, SourceCmd};
use yd_core::ids::RowId;
use yd_core::model::Model;
use yd_core::msg::Msg;
use yd_core::row::Rows;
use yd_core::tokens::Tokens;
use yd_ui::chrome::tabs::FOLDER;
use yd_ui::kit::button::{Button, button};
use yd_ui::kit::icons::glyph;
use yd_ui::line_icon;
use yd_ui::states::status::Status;
use yd_ui::theme::look::{BODY, LABEL, colour};
use yd_ui::theme::scale::{HIT, LINE_SOFT, SOFT};
use yd_ui::win::{Win, dispatch};

/// The browser, keyed so; its rows are `.up`, `.folder.<n>` and `.use`.
pub const KEY: &str = "new-chat.browse";
/// The chip that opens the browser when no folder is known yet.
pub const OPEN: &str = "new-chat.browse.open";
/// The list scrolls past this height, so the box and the chips stay on screen.
const LIST_MAX: f32 = 300.0;

static UP: rune::Icon = line_icon!("up", r#"<path d="M15 5l-7 7 7 7"/>"#);

/// Lists `path` on the host, its home when empty.
pub fn open(win: &mut Win, path: &str) {
    dispatch(win, Msg::Source(FOLDERS, SourceCmd::Root(path.into())));
}

/// The folder listed, and the names in it as the host sent them.
fn listed(model: &Model) -> Option<(String, Vec<String>, Option<String>)> {
    let table = model.tables.get(FOLDERS)?;
    let at = table.find(&RowId::new("at"))?;
    let path = at.words("path")?.to_owned();
    let more = at.words("more").map(str::to_owned);
    let rows = (0..table.len()).filter_map(|i| table.get(i));
    let names = rows.filter_map(|row| row.words("name").map(str::to_owned));
    Some((path, names.collect(), more))
}

fn line(tokens: &Tokens, key: String, icon: &'static rune::Icon, words: &str) -> El {
    row()
        .key(key.clone())
        .w_full()
        .h(HIT.of(tokens).max(28.0))
        .px(10.0)
        .gap(8.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .child(glyph(icon, 13.0, tokens.dim))
        .child(
            text(words.to_owned())
                .key(format!("{key}.name"))
                .font(BODY)
                .color(colour(tokens.fg))
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
}

/// The browser over `host`'s folders: where it is, the way up, each folder in it, and the
/// button that picks it. A host that cannot list says why in its own words.
pub fn view(model: &Model, tokens: &Tokens, host: &str, pick: fn(&mut Win, &mut Tx, String)) -> El {
    let status = (model.tables.get(FOLDERS)).map(|table| Status::of_feed(table.status()));
    let listing = listed(model);
    let said = match (&status, &listing) {
        (Some(Status::Error(why)), _) => Some((why.clone(), tokens.bad)),
        (_, None) => Some((format!("Reading the folders on {host}…"), tokens.faint)),
        (_, Some((_, names, _))) if names.is_empty() => {
            Some(("No folders in here".to_owned(), tokens.faint))
        }
        _ => None,
    };
    let mut list = col()
        .key(format!("{KEY}.list"))
        .w_full()
        .max_h(LIST_MAX)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    let mut head = None;
    if let Some((path, names, more)) = &listing {
        let at = Path::new(path);
        let name = at.file_name().and_then(|n| n.to_str()).unwrap_or(path);
        head = Some((name.to_owned(), path.clone()));
        if let Some(up) = at.parent().and_then(Path::to_str) {
            let up = up.to_owned();
            let named = Path::new(&up)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("/");
            let back = line(tokens, format!("{KEY}.up"), &UP, named);
            list = list.child(back.on_press(move |win: &mut Win| open(win, &up)));
        }
        for (n, folder) in names.iter().enumerate() {
            let into = at.join(folder).display().to_string();
            let entry = line(tokens, format!("{KEY}.folder.{n}"), &FOLDER, folder);
            list = list.child(entry.on_press(move |win: &mut Win| open(win, &into)));
        }
        if let Some(more) = more {
            let shown = names.len();
            let total = more
                .parse::<usize>()
                .map_or(0, |more| more.saturating_add(shown));
            let cut = format!(
                "[… {shown} of {total} folders: the host lists so many at most; type the path above]"
            );
            list = list.child(
                text(cut)
                    .font(LABEL)
                    .color(colour(tokens.faint))
                    .px(10.0)
                    .wrap(),
            );
        }
    }
    let chosen = head.as_ref().map(|(_, path)| path.clone());
    let pressed =
        button(tokens, Button::Primary, "Use this folder", None).key(format!("{KEY}.use"));
    let failed = matches!(status, Some(Status::Error(_)));
    let use_it = chosen.filter(|_| !failed).map(|path| {
        pressed.on_press_tx(move |win: &mut Win, tx: &mut Tx| pick(win, tx, path.clone()))
    });
    col()
        .key(KEY)
        .w_full()
        .py(6.0)
        .gap(2.0)
        .radius(11.0)
        .fill(colour(SOFT.of(tokens)))
        .border(1.0, colour(LINE_SOFT.of(tokens)))
        .children(head.map(|(name, path)| {
            col()
                .w_full()
                .px(10.0)
                .pb(4.0)
                .child(text(name).font(BODY).color(colour(tokens.fg)).truncate())
                .child(
                    text(path)
                        .font(LABEL)
                        .color(colour(tokens.faint))
                        .truncate(),
                )
        }))
        .children(said.map(|(words, ink)| {
            text(words)
                .key(format!("{KEY}.said"))
                .font(LABEL)
                .color(colour(ink))
                .px(10.0)
                .wrap()
        }))
        .child(list)
        .children(
            use_it.map(|pressed| row().w_full().px(10.0).pt(4.0).justify_end().child(pressed)),
        )
}
