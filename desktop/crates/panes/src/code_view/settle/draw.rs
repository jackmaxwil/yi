//! The clashes on screen: a row a note, a clash, a line of the result.

use std::borrow::Cow;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use rune::{
    Cursor, El, GrowthSpec, Icon, KeyEvent, ScrollSpec, Span, Tx, col, el, rich, row, spacer, text,
};
use yd_core::command::run::shown_path;
use yd_core::ids::PaneId;
use yd_core::reduce::drafts::SettleAct;
use yd_core::reduce::drafts::clashes::{
    Row, Screen, Side, Spot, Tint, ago, flush, held_text, lines_of, spots, text_of,
};
use yd_core::tokens::Tokens;
use yd_ui::code::colour::{Loaded, load};
use yd_ui::code::doc::{Lang, LineNo};
use yd_ui::code::paint::{Read, paint};
use yd_ui::code::view::Look;
use yd_ui::kit::button::{Button, WORDS, button, finger};
use yd_ui::kit::icons::glyph;
use yd_ui::line_icon;
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{CODE_LINE, LABEL, META, NONE, colour};
use yd_ui::theme::scale::{ON_PRIMARY, PRESS, RADIUS_BUTTON, code_line, touch};
use yd_ui::win::Win;

use super::super::bars::{BACK, NEXT, TWO_FROM};
use super::super::edit::{Editor, draft_of, with};
use super::{Settling, ask_yi, close, focus, keys, neither, pick, shows, turn, write};

static CHECK: Icon = line_icon!("check", r#"<path d="M5 12.5l4.5 4.5L19 7.5"/>"#);

/// A row of the view.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Item {
    Note(String),
    Taken(String),
    /// Settling a clash is not a thing of one file's text here: each side stands whole.
    Whole,
    /// The clash at this place among them, over its two sides.
    Clash(usize),
    Choices,
    Done,
    Result,
    Legend,
    Line(usize),
    Foot,
}

struct Draw {
    tokens: Tokens,
    key: String,
    pane: PaneId,
    lang: Lang,
    screen: Screen,
    rows: Vec<Row>,
    loaded: Loaded,
    items: Vec<Item>,
    narrow: bool,
    look: Settling,
    now: u64,
}

/// The clashes, in place of the file's text.
pub(in crate::code_view) fn view(pane: &PaneCx<'_>, key: &str, wide: Option<f32>) -> Option<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let draft = draft_of(pane.hub, id).filter(|_| shows(pane))?;
    let path = shown_path(pane.model(), id)?;
    let look = pane.state::<Editor>();
    let look = look.map_or_else(Settling::default, |editor| editor.settle);
    let body = col()
        .key(format!("{key}.settle"))
        .w_full()
        .grow(1.0)
        .min_h(0.0);
    let Some(screen) = draft.settling()?.screen.clone() else {
        let said = text("Reading the clashes…").font(LABEL);
        let said = said.color(colour(tokens.faint));
        return Some(body.px(tokens.gutter).py(8.0).child(said));
    };
    let narrow = wide.is_none_or(|wide| wide < TWO_FROM);
    let rows = screen.rows();
    let whole = text_of(screen.pieces());
    let mut stamp = DefaultHasher::new();
    screen.result().hash.hash(&mut stamp);
    let lang = Lang::for_path(path);
    let loaded = load(
        &format!("{key}.settle {path}"),
        stamp.finish(),
        &whole,
        lang,
        None,
    );
    let draw = Rc::new(Draw {
        items: items(&screen, rows.len(), narrow, look.back),
        tokens: tokens.clone(),
        key: key.to_owned(),
        pane: id,
        lang,
        screen,
        rows,
        loaded,
        narrow,
        look,
        now: pane.model().now.0,
    });
    let mut version = DefaultHasher::new();
    let minute = draw.now / 60_000;
    (&draw.items, look, draw.screen.at(), minute, stamp.finish()).hash(&mut version);
    for spot in spots(draw.screen.pieces()) {
        (
            &spot.sides,
            spot.piece.answer.as_ref().map(|a| format!("{a:?}")),
        )
            .hash(&mut version);
    }
    let (keyed, built) = (draw.clone(), draw.clone());
    let stack = col()
        .key(format!("{key}.settle.stack"))
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            draw.items.len(),
            code_line(tokens).line_px(),
            move |_: &Win, at| Cow::Owned(keyed.key_at(at)),
            move |_: &Win, at| built.row_at(at),
        )
        .virtual_rows_version(version.finish());
    let body = body
        .focusable(true)
        .on_press(move |_: &mut Win, tx: &mut Tx| focus(id, tx))
        // Said after the press, which alone would make a screen reader call all of it a button.
        .role("group")
        .label("Clashes")
        .on_key(move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| keys(win, id, event, tx));
    let scrolls = col()
        .key(format!("{key}.settle.rows"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(stack);
    Some(body.child(scrolls))
}

fn items(screen: &Screen, rows: usize, narrow: bool, back: bool) -> Vec<Item> {
    let mut items: Vec<Item> = screen.notes().into_iter().map(Item::Note).collect();
    if screen.whole().is_some() {
        items.extend([Item::Whole, Item::Foot]);
        return items;
    }
    let (left, all) = (screen.left(), screen.clashes().len());
    // A narrow pane shows one clash, then, once none is left, what is saved.
    let one = narrow && (left > 0 || back);
    items.extend(screen.taken().map(Item::Taken));
    for at in 0..all {
        if narrow && !(one && at == screen.at()) {
            continue;
        }
        items.push(Item::Clash(at));
        if at == screen.at() && (left > 0 || back) {
            items.push(Item::Choices);
        }
    }
    if left == 0 && !back {
        items.push(Item::Done);
    }
    if !one {
        items.push(if narrow { Item::Legend } else { Item::Result });
        items.extend((0..rows).map(Item::Line));
        items.push(Item::Foot);
    }
    items
}

impl Draw {
    fn key_at(&self, at: usize) -> String {
        let key = &self.key;
        match self.items.get(at) {
            Some(Item::Note(_)) => format!("{key}.settle.note-{at}"),
            Some(Item::Taken(_)) => format!("{key}.settle.taken"),
            Some(Item::Whole) => format!("{key}.settle.whole"),
            Some(Item::Clash(n)) => format!("{key}.settle.clash-{n}"),
            Some(Item::Choices) => format!("{key}.settle.choices"),
            Some(Item::Done) => format!("{key}.settle.done"),
            Some(Item::Result | Item::Legend) => format!("{key}.settle.result"),
            Some(Item::Line(n)) => format!("{key}.settle.line-{n}"),
            Some(Item::Foot) | None => format!("{key}.settle.foot"),
        }
    }

    fn row_at(&self, at: usize) -> El {
        let row = match self.items.get(at) {
            Some(Item::Note(said)) => self.said(said, false),
            Some(Item::Taken(said)) => self.said(said, true),
            Some(Item::Whole) => self.whole(),
            Some(Item::Clash(n)) => self.clash(*n),
            Some(Item::Choices) => self.choices(),
            Some(Item::Done) => self.done(),
            Some(Item::Result) => self.result(),
            Some(Item::Legend) => self.legend(),
            Some(Item::Line(n)) => self.line(*n),
            Some(Item::Foot) => self.foot(),
            None => col(),
        };
        col()
            .w_full()
            .px(self.tokens.gutter)
            .key(format!("{}.at", self.key_at(at)))
            .child(row)
    }

    fn said(&self, said: &str, good: bool) -> El {
        let t = &self.tokens;
        let ink = if good { t.ok } else { t.dim };
        row()
            .w_full()
            .pt(8.0)
            .gap(6.0)
            .center_y()
            .children(good.then(|| glyph(&CHECK, 11.0, t.ok)))
            .child(
                text(said.replace('\'', "’"))
                    .font(WORDS)
                    .color(colour(ink))
                    .wrap()
                    .shrink(),
            )
    }

    fn whole(&self) -> El {
        let Some(whole) = self.screen.whole() else {
            return col();
        };
        let taken = |side: Side| whole.answer.as_ref().map(|answer| *answer == side);
        let sides = [
            self.card(
                "whole",
                &held_text(&whole.yours),
                Side::Yours,
                taken(Side::Yours),
                true,
            ),
            self.card(
                "whole",
                &held_text(&whole.theirs),
                Side::Theirs,
                taken(Side::Theirs),
                true,
            ),
        ];
        self.beside(sides).pt(8.0)
    }

    fn beside(&self, cards: [El; 2]) -> El {
        let sides = if self.narrow { col() } else { row() };
        sides.w_full().gap(8.0).children(cards)
    }

    fn clash(&self, n: usize) -> El {
        let clashes = self.screen.clashes();
        let (all, Some(spot)) = (clashes.len(), clashes.get(n)) else {
            return col();
        };
        let here = n == self.screen.at();
        let answer = spot.piece.answer.as_ref();
        let used = |side: Side| answer.map(|answer| *answer == side || *answer == Side::Both);
        let name = n.to_string();
        let live = here || !self.narrow;
        let cards = [
            self.card(
                &name,
                &spot.sides.yours,
                Side::Yours,
                used(Side::Yours),
                live,
            ),
            self.card(
                &name,
                &spot.sides.theirs,
                Side::Theirs,
                used(Side::Theirs),
                live,
            ),
        ];
        // Beside both sides a narrow pane shows no result, where these would be read.
        let own = answer == Some(&Side::Own) && !spot.piece.now.is_empty() && self.narrow;
        let own = own.then(|| self.card(&name, &spot.piece.now, Side::Own, Some(true), live));
        let head = match self.narrow {
            true => self.one_of(n, spot, all),
            false => self.head(n, spot, here && all > 1),
        };
        col()
            .w_full()
            .pt(10.0)
            .gap(8.0)
            .child(head)
            .children(own)
            .child(self.beside(cards))
    }

    fn was(&self, spot: &Spot<'_>) -> El {
        let was = spot.sides.was.lines().next().unwrap_or_default().trim();
        let more = spot.sides.was.lines().count().saturating_sub(1);
        let (word, more) = match (was.is_empty() && more == 0, more) {
            (true, _) => ("new lines on both sides", String::new()),
            (_, 0) => ("was", String::new()),
            (_, more) => ("was", format!("and {more} more")),
        };
        let said = |said: &str| text(said).font(META).color(colour(self.tokens.faint));
        let code = text(was).font(CODE_LINE).color(colour(self.tokens.faint));
        let code = code.truncate().min_w(0.0).shrink();
        let line = row().gap(5.0).center_y().min_w(0.0).shrink();
        line.child(said(word))
            .child(code)
            .children((!more.is_empty()).then(|| said(&more)))
    }

    fn step(&self, by: isize) -> El {
        let (t, pane) = (&self.tokens, self.pane);
        let (part, name, icon) = match by {
            1.. => ("next", "The next clash", &NEXT),
            _ => ("before", "The clash before", &BACK),
        };
        let step = row()
            .key(format!("{}.settle.{part}", self.key))
            .role("button")
            .label(name)
            .size(18.0, 18.0)
            .center()
            .cursor(Cursor::Pointer)
            .press(colour(PRESS.of(t)))
            .child(glyph(icon, 12.0, t.fg))
            .on_press(move |win: &mut Win, tx: &mut Tx| turn(win, pane, SettleAct::Step(by), tx));
        finger(step, t)
    }

    /// The numbered row over a clash's sides; a press shows the keys there.
    fn head(&self, n: usize, spot: &Spot<'_>, steps: bool) -> El {
        let (t, pane) = (&self.tokens, self.pane);
        let fill = match spot.piece.answer {
            Some(_) => t.ok,
            None => t.fg,
        };
        let mark = row()
            .size(16.0, 16.0)
            .radius(8.0)
            .center()
            .fill(colour(fill))
            .child(
                text(n.saturating_add(1).to_string())
                    .font(META)
                    .color(colour(ON_PRIMARY.of(t))),
            );
        let line = text(title(spot)).font(WORDS).color(colour(t.fg));
        let settled = self.screen.row(spot);
        let settled = settled.0.then(|| {
            let said = text(settled.1.replace('\'', "’")).font(META);
            said.color(colour(t.ok))
        });
        let steps = steps.then(|| row().gap(4.0).child(self.step(-1)).child(self.step(1)));
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .cursor(Cursor::Pointer)
            .on_press(move |win: &mut Win, tx: &mut Tx| {
                turn(win, pane, SettleAct::Go(n), tx);
            })
            .child(mark)
            .child(line)
            .child(self.was(spot))
            .child(spacer())
            .children(settled)
            .children(steps)
    }

    /// Over the one clash a narrow pane shows.
    fn one_of(&self, n: usize, spot: &Spot<'_>, all: usize) -> El {
        let t = &self.tokens;
        let at = format!("{} of {all}", n.saturating_add(1));
        let named = col()
            .grow(1.0)
            .child(middle(text(title(spot)).font(WORDS).color(colour(t.fg))))
            .child(middle(text(at).font(META).color(colour(t.faint))));
        let steps = |by| match all {
            0 | 1 => el(),
            _ => self.step(by),
        };
        let head = row().w_full().center_y().child(steps(-1)).child(named);
        let was = middle(self.was(spot));
        col()
            .w_full()
            .gap(6.0)
            .child(head.child(steps(1)))
            .child(was)
    }

    /// One side: whose it is and since when, what it says, and the press that takes it.
    fn card(&self, clash: &str, said: &str, side: Side, used: Option<bool>, live: bool) -> El {
        let (t, pane) = (&self.tokens, self.pane);
        let result = self.screen.result();
        let (part, name, at, hint) = match side {
            Side::Yours => ("yours", "Yours".to_owned(), result.yours_at, "1"),
            Side::Own => ("words", "Your own words".to_owned(), None, ""),
            _ => ("theirs", self.screen.whose().name(), result.theirs_at, "2"),
        };
        let key = format!("{}.settle.{part}-{clash}", self.key);
        let taken = used == Some(true);
        let name = name.replace('\'', "’");
        let at = at.map(|at| text(ago(at, self.now)).font(META).color(colour(t.faint)));
        let end = match taken {
            true => row()
                .gap(4.0)
                .center_y()
                .child(glyph(&CHECK, 10.0, t.ok))
                .child(text("used").font(META).color(colour(t.ok))),
            false => {
                let here = clash == self.screen.at().to_string() || clash == "whole";
                let go = clash.parse::<usize>().ok();
                button(t, Button::Plain, "Use this", None)
                    .children(own_key(t, hint).filter(|_| here))
                    .key(format!("{key}.use"))
                    .on_press(move |win: &mut Win, tx: &mut Tx| {
                        if let Some(go) = go {
                            turn(win, pane, SettleAct::Go(go), tx);
                        }
                        pick(win, pane, side.clone(), tx);
                    })
            }
        };
        let head = row()
            .w_full()
            .min_h(20.0)
            .gap(6.0)
            .center_y()
            .child(text(name).font(WORDS).color(colour(t.fg)))
            .children(at)
            .child(spacer())
            .children(live.then_some(end));
        let code = match said.trim_end_matches('\n') {
            "" => text("Nothing here: these lines are gone.")
                .font(LABEL)
                .color(colour(t.faint)),
            said => paint(&flush(said), Read::Code(self.lang))
                .draw(t, &format!("{key}.code"), code_line(t), colour(t.fg))
                .wrap_anywhere(),
        };
        let line = if taken { t.ok } else { t.control_line };
        let card = col()
            .key(key)
            .min_w(0.0)
            .px(8.0)
            .py(8.0)
            .gap(6.0)
            .radius(RADIUS_BUTTON.of(t))
            .fill(colour(t.panel))
            .border(1.0, colour(line))
            .child(head)
            .child(code.w_full());
        match self.narrow {
            true => card.w_full(),
            false => card.grow(1.0).flex_basis(0.0),
        }
    }

    fn does(
        &self,
        part: &str,
        words: &str,
        hint: Option<&'static str>,
        go: fn(&mut Win, PaneId, &mut Tx),
    ) -> El {
        let pane = self.pane;
        button(&self.tokens, Button::Plain, words, None)
            .children(hint.and_then(|key| own_key(&self.tokens, key)))
            .key(format!("{}.settle.{part}", self.key))
            .on_press(move |win: &mut Win, tx: &mut Tx| go(win, pane, tx))
    }

    fn choices(&self) -> El {
        let both = if self.narrow {
            "Use both"
        } else {
            "Use both, yours first"
        };
        let small = touch(&self.tokens) || self.narrow;
        row()
            .w_full()
            .pt(8.0)
            .gap(8.0)
            .flex_wrap()
            .child(self.does("both", both, Some("3"), |win, pane, tx| {
                pick(win, pane, Side::Both, tx);
            }))
            .child(
                self.does("own", "Write my own", Some("E"), |win, pane, tx| {
                    pick(win, pane, Side::Own, tx);
                }),
            )
            .child(self.does("neither", "Use neither", Some("4"), neither))
            .children(
                small.then(|| ask_yi(&self.tokens, &format!("{}.settle", self.key), self.pane)),
            )
            .children(self.look.back.then(|| {
                self.does("see", "See the result", None, |win, pane, _| {
                    with(win, pane, |editor| editor.settle.back = false);
                })
            }))
    }

    fn done(&self) -> El {
        let t = &self.tokens;
        let next = match &self.screen.result().merging {
            None => "Check the result, then save.".to_owned(),
            Some(from) => format!("Bring {from} in from Changes once every file is settled."),
        };
        let words = col()
            .min_w(0.0)
            .shrink()
            .child(
                text("Nothing left to settle")
                    .font(WORDS)
                    .color(colour(t.fg)),
            )
            .child(text(next).font(LABEL).color(colour(t.dim)).wrap());
        let box_ = row()
            .key(format!("{}.settle.done", self.key))
            .w_full()
            .px(8.0)
            .py(8.0)
            .gap(8.0)
            .center_y()
            .radius(RADIUS_BUTTON.of(t))
            .fill(colour(t.ok.alpha(0.12)))
            .child(glyph(&CHECK, 12.0, t.ok))
            .child(words);
        col().w_full().pt(10.0).child(box_)
    }

    fn result(&self) -> El {
        let t = &self.tokens;
        row()
            .w_full()
            .pt(12.0)
            .pb(4.0)
            .gap(8.0)
            .center_y()
            .child(text("Result").font(WORDS).color(colour(t.fg)))
            .child(
                text("what gets saved · you can type here")
                    .font(META)
                    .color(colour(t.faint)),
            )
    }

    fn legend(&self) -> El {
        let t = &self.tokens;
        let one = |ink, name: String| {
            row()
                .gap(5.0)
                .center_y()
                .child(el().size(2.0, 11.0).radius(1.0).fill(colour(ink)))
                .child(text(name).font(LABEL).color(colour(t.dim)))
        };
        let theirs = self.screen.whose().name().replace('\'', "’");
        let theirs = theirs.replacen("The", "the", 1);
        row()
            .w_full()
            .pt(10.0)
            .pb(4.0)
            .gap(12.0)
            .child(one(t.ok, "yours".to_owned()))
            .child(one(t.model, theirs))
    }

    /// One row of the result; a press types there.
    fn line(&self, n: usize) -> El {
        let (t, pane, face) = (&self.tokens, self.pane, code_line(&self.tokens));
        let Some(shown) = self.rows.get(n) else {
            return col();
        };
        let last = n.saturating_add(1) == self.rows.len();
        let [top, foot] = [n == 0, last].map(|edge| if edge { 1.0 } else { 0.0 });
        let line = row().w_full().min_h(face.line_px());
        let line = line.fill(colour(t.pane_tint.alpha(0.6)));
        let line = line.border_sides([top, 1.0, foot, 1.0], colour(t.control_line));
        let numbered = |number: usize, ink| {
            let number = text(number.to_string()).font(face).color(colour(t.faint));
            let bar = el().w(2.0).h_full().fill(colour(ink));
            row()
                .w(38.0)
                .child(bar)
                .child(row().grow(1.0).pr(10.0).justify_end().child(number))
        };
        match shown {
            Row::Fold(lines) => {
                let said = match lines {
                    1 => "1 line".to_owned(),
                    lines => format!("{lines} lines"),
                };
                line.child(el().w(38.0))
                    .child(text(said).font(META).color(colour(t.faint)))
            }
            Row::Open { number, at } => {
                let said = match *at == self.screen.at() {
                    true => "pick a side above",
                    false => "not settled yet",
                };
                line.fill(colour(t.selected))
                    .child(numbered(*number, NONE))
                    .child(text(said).font(LABEL).color(colour(t.fg)))
            }
            Row::Line {
                number,
                tint,
                text: words,
            } => {
                let ink = match tint {
                    Some(Tint::Yours | Tint::Own) => t.ok,
                    Some(Tint::Theirs) => t.model,
                    None => NONE,
                };
                let at = number.saturating_sub(1);
                let look = Look::of(t);
                let toks = self.loaded.colours.get();
                let toks = toks.map_or(&[][..], |c| c.line(LineNo::from_index(at)));
                let spans = toks.iter().filter_map(|tok| {
                    let bytes = tok.cols.within(words)?;
                    Some(Span::new(bytes.start, bytes.end).color(look.syntax.color(tok.kind)))
                });
                let code = rich(words.as_str(), spans.collect::<Vec<_>>())
                    .font(face)
                    .color(colour(t.fg))
                    .wrap_anywhere()
                    .grow(1.0)
                    .min_w(0.0);
                line.child(numbered(*number, ink))
                    .child(code)
                    .cursor(Cursor::Text)
                    .on_press(move |win: &mut Win, tx: &mut Tx| write(win, pane, at, tx))
            }
        }
    }

    /// Under the result: back over the clashes, and every answer dropped after a second press.
    fn foot(&self) -> El {
        let (t, pane) = (&self.tokens, self.pane);
        let ghost = |part: &str, words: &str| {
            button(t, Button::Ghost, words, None).key(format!("{}.settle.{part}", self.key))
        };
        let settled = self.screen.left() == 0 && self.screen.whole().is_none();
        let back = (settled && self.narrow).then(|| {
            self.does("over", "Go back over them", None, |win, pane, tx| {
                turn(win, pane, SettleAct::Go(0), tx);
                with(win, pane, |editor| editor.settle.back = true);
            })
        });
        let foot = row()
            .w_full()
            .pt(12.0)
            .pb(12.0)
            .gap(8.0)
            .center_y()
            .flex_wrap();
        let text_ = touch(t).then(|| {
            ghost("text", "Back to the text")
                .on_press(move |win: &mut Win, tx: &mut Tx| close(win, pane, tx))
        });
        if !self.look.armed {
            let again = ghost("again", "Start again").on_press(move |win: &mut Win| {
                with(win, pane, |editor| editor.settle.armed = true);
            });
            return foot.children(back).child(again).children(text_);
        }
        let said = text("Every answer for this file is dropped.").font(LABEL);
        foot.child(said.color(colour(t.fg)))
            .child(
                self.does("again-yes", "Start again", None, |win, pane, tx| {
                    turn(win, pane, SettleAct::StartOver, tx);
                }),
            )
            .child(
                ghost("again-no", "Keep them").on_press(move |win: &mut Win| {
                    with(win, pane, |editor| editor.settle.armed = false);
                }),
            )
    }
}

fn middle(el: El) -> El {
    row().w_full().justify_center().child(el)
}

/// `Line 20`, `Lines 3–5`.
fn title(spot: &Spot<'_>) -> String {
    let line = lines_of(&spot.lines);
    let mut chars = line.chars();
    let first = chars.next().map(|first| first.to_ascii_uppercase());
    first.into_iter().chain(chars).collect()
}

/// A key that works only among the clashes: a letter and no keycap, which is for the map's keys.
fn own_key(t: &Tokens, key: &'static str) -> Option<El> {
    (!touch(t)).then(|| text(key).font(META).color(colour(t.faint)))
}
