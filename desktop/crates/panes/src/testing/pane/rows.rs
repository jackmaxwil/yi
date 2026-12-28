//! The list: what kept a run from running, then each file and its tests, a sign before each whose
//! press runs it.

use std::borrow::Cow;

use rune::{Cursor, El, GrowthSpec, ScrollSpec, Tx, col, row, spacer, text};
use yd_core::ids::PaneId;
use yd_core::reduce::benches::{Bench, Row, TestsAct, TestsAsk};
use yd_core::tokens::Tokens;
use yd_ui::a11y;
use yd_ui::kit::button::finger;
use yd_ui::kit::icons::glyph;
use yd_ui::kit::signs::Sign;
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{CODE_LINE, META, NONE, colour, tone};
use yd_ui::theme::scale::{FILE_HEAD, soft_edges};
use yd_ui::win::{Hub, Win};

use super::{act, bench_of, quiet, run_of};
use crate::copy::empty::down;

struct Rows {
    pane: PaneId,
    key: String,
    /// A press of a sign starts a run: the server is there and none goes.
    ready: bool,
}

pub(super) fn list(pane: &PaneCx<'_>, key: &str, bench: &Bench) -> El {
    let tokens = pane.tokens();
    let rows = std::rc::Rc::new(Rows {
        pane: pane.pane,
        key: key.to_owned(),
        ready: !bench.going() && down(pane).is_none(),
    });
    let total = bench.rows().len().saturating_add(bench.cut().len());
    if total == 0 && bench.synced() {
        let words = "Tests in Rust, Python, JavaScript, TypeScript and Go files show here.";
        return col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(quiet(tokens, words));
    }
    let (keyed, built) = (rows.clone(), rows);
    let version = (pane.thread().map(|thread| thread.id.clone()), bench.stamp());
    let stack = col()
        .key(format!("{key}.stack"))
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            total,
            tokens.row,
            move |win: &Win, at| Cow::Owned(keyed.key_at(win, at)),
            move |win: &Win, at| built.row_at(win, at),
        )
        .virtual_rows_version(version);
    let scroll = a11y::list(col(), "Tests")
        .key(format!("{key}.rows"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(stack);
    soft_edges(tokens, scroll)
}

/// A test's row, named by its file and its name, so a list that grows keeps each row's own.
pub(super) fn test_key(key: &str, path: &str, name: &str) -> String {
    format!("{key}.test.{path}.{name}")
}

impl Rows {
    fn read<R>(&self, win: &Win, show: impl FnOnce(&Hub, &Bench) -> R) -> Option<R> {
        let hub = win.hub.try_borrow().ok()?;
        let bench = bench_of(&hub, self.pane)?;
        Some(show(&hub, bench))
    }

    fn named(&self, bench: &Bench, at: usize) -> Option<String> {
        let key = &self.key;
        let row = *bench.rows().get(at)?;
        if let Some((file, test)) = bench.test(row) {
            return Some(test_key(key, &file.path, &test.name));
        }
        let file = bench.file(row).map(|file| &file.path);
        Some(file.map_or_else(
            || format!("{key}.problem.{at}"),
            |path| format!("{key}.file.{path}"),
        ))
    }

    fn key_at(&self, win: &Win, at: usize) -> String {
        let named = self.read(win, |_, bench| self.named(bench, at)).flatten();
        named.unwrap_or_else(|| format!("{}.cut.{at}", self.key))
    }

    fn row_at(&self, win: &Win, at: usize) -> El {
        let drawn = self.read(win, |hub, bench| self.drawn(&hub.model.tokens, bench, at));
        drawn.flatten().unwrap_or_else(col)
    }

    fn drawn(&self, tokens: &Tokens, bench: &Bench, at: usize) -> Option<El> {
        let rows = bench.rows();
        let Some(row) = rows.get(at).copied() else {
            let cut = bench.cut().get(at.checked_sub(rows.len())?)?;
            let words = text(cut.as_str()).font(META).color(colour(tokens.faint));
            let words = words.wrap();
            return Some(self::row().w_full().px(tokens.gutter).py(4.0).child(words));
        };
        let key = self.named(bench, at)?;
        let on = bench.picked().is_some_and(|(picked, _)| picked == at);
        let pane = self.pane;
        let line = self::row()
            .key(key.clone())
            .w_full()
            .min_h(tokens.row)
            .pr(tokens.gutter)
            .gap(6.0)
            .center_y();
        let side = |words: String| text(words).font(META).color(colour(tokens.faint));
        let name = |words: &str| {
            let words = text(words.to_owned()).font(CODE_LINE);
            words
                .color(colour(tokens.fg))
                .truncate()
                .min_w(0.0)
                .shrink()
        };
        if let Some(problem) = bench.problem(row) {
            let first = problem.text.lines().next().unwrap_or_default();
            let place = problem.at.as_ref();
            let place = place.map(|at| side(format!("{}:{}", at.path, at.line)).truncate());
            let mark = text("!").font(CODE_LINE).color(colour(tokens.bad));
            let line = line
                .pl(tokens.gutter)
                .fill(colour(if on { tokens.selected } else { NONE }))
                .child(self::row().w(12.0).center().child(mark))
                .child(name(first))
                .child(spacer())
                .children(place.map(|place| place.min_w(0.0)));
            let line = a11y::item(line, tokens, on).label(first.to_owned());
            return Some(self.picks(line, pane, at));
        }
        if let Some(file) = bench.file(row) {
            let (open, state) = (bench.open(file), file.worst());
            let words = match file.counts().words() {
                words if words.is_empty() => file.tests.len().to_string(),
                words => words,
            };
            let fold = text(if open { "▾" } else { "▸" }).font(META);
            let ground = if on {
                tokens.selected
            } else {
                FILE_HEAD.of(tokens)
            };
            let line = line
                .pl(tokens.gutter)
                .fill(colour(ground))
                .child(fold.color(colour(tokens.faint)))
                .child(self.sign(
                    tokens,
                    &key,
                    Sign::of(&state, file.old()),
                    bench,
                    row,
                    &file.path,
                ))
                .child(name(&file.path))
                .child(spacer())
                .child(side(words));
            let path = file.path.clone();
            let line = a11y::item(line, tokens, on)
                .label(format!("{path}, {}", file.stood()))
                .cursor(Cursor::Pointer)
                .on_press(move |win: &mut Win, _: &mut Tx| {
                    act(win, pane, TestsAct::Pick(at));
                    act(win, pane, TestsAct::Turn(path.clone()));
                });
            return Some(line);
        }
        let (_, test) = bench.test(row)?;
        let deep = if test.of.is_some() { 32.0 } else { 18.0 };
        let line = line
            .pl(tokens.gutter + deep)
            .fill(colour(if on { tokens.selected } else { NONE }))
            .child(self.sign(
                tokens,
                &key,
                Sign::of(&test.state, test.old),
                bench,
                row,
                &test.name,
            ))
            .child(name(&test.name))
            .child(spacer())
            .child(side(test.aside()));
        let label = format!("{}, {}", test.name, test.stood());
        let line = a11y::item(line, tokens, on).label(label);
        Some(self.picks(line, pane, at))
    }

    fn picks(&self, line: El, pane: PaneId, at: usize) -> El {
        line.cursor(Cursor::Pointer)
            .on_press(move |win: &mut Win, _: &mut Tx| act(win, pane, TestsAct::Pick(at)))
    }

    fn sign(
        &self,
        tokens: &Tokens,
        key: &str,
        sign: Sign,
        bench: &Bench,
        row: Row,
        name: &str,
    ) -> El {
        let mark = self::row()
            .key(format!("{key}.run"))
            .w(14.0)
            .center()
            .child(glyph(sign.icon(), 11.0, tone(tokens, sign.tone())));
        let Some(of) = run_of(bench, row).filter(|_| self.ready) else {
            return mark;
        };
        let (pane, run) = (self.pane, TestsAct::Press(TestsAsk::Run(of)));
        let mark = mark
            .role("button")
            .label(format!("Run {name}"))
            .cursor(Cursor::Pointer)
            .on_press(move |win: &mut Win| act(win, pane, run.clone()));
        finger(mark, tokens)
    }
}
