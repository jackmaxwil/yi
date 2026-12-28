//! The Tests pane: its buttons, the tests by file with their signs, what the picked one said, and
//! where the last draw put each of them.

use std::borrow::Cow;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use yi_tui::colors::Theme;
use yi_tui::wrap::{fit, wrap_line};
use yi_types::testing::{Bench, Row, RunState, TestFile, TestState, TestsAsk, TestsOf};

use crate::model::SessionId;

/// The least a pane has to be to show what the picked test said under the list.
const DETAIL_FROM: u16 = 16;

/// What a key or a button of the pane does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    RunAll,
    RunFailed,
    /// Runs the picked test, or the picked file.
    RunPicked,
    /// Runs the picked test under the debugger.
    Debug,
    List,
    Stop,
    OnlyFailed,
    Open,
    AddToChat,
    /// Folds or unfolds the picked file.
    Fold,
    /// What the picked test said takes the list's place, or gives it back.
    Whole,
}

/// What a press landed on; a row by its place in the list as it was drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Act(Act),
    Row(usize),
    /// The sign before a row, whose press runs it.
    Run(usize),
}

pub struct TestsPane {
    pub(crate) session: SessionId,
    /// The folder the tests are in, as this machine names it.
    pub(crate) root: String,
    top: usize,
    whole: bool,
    /// Rows scrolled off the top of what the picked test said, while that is all there is.
    past: usize,
    room: usize,
    /// What the picked test said as rows, with the bench's stamp, the width and the ink they are of.
    wrapped: Option<((u64, usize, Color), Vec<Line<'static>>)>,
    pub(crate) drawn: Vec<(Rect, Spot)>,
}

/// The sign and colour of a state; each reads without its colour, and one of an earlier text has
/// none.
pub(crate) fn sign(state: &TestState, old: bool, theme: &Theme) -> (&'static str, Color) {
    let (sign, ink) = match state {
        TestState::Idle | TestState::Other(_) => ("▷", theme.muted),
        TestState::Queued => ("◌", theme.muted),
        TestState::Running => ("◐", theme.accent),
        TestState::Passed => ("✓", theme.success),
        TestState::Failed => ("✕", theme.error),
        TestState::Skipped => ("–", theme.muted),
    };
    (sign, if old { theme.muted } else { ink })
}

impl TestsPane {
    pub(crate) fn new(session: SessionId, root: String) -> Self {
        Self {
            session,
            root,
            top: 0,
            whole: false,
            past: 0,
            room: 0,
            wrapped: None,
            drawn: Vec::new(),
        }
    }

    /// What a key asks for; walking and scrolling are done here. A letter with Ctrl, Alt or Cmd
    /// held is another command, and none of the pane's.
    pub(crate) fn key(&mut self, bench: &mut Bench, key: KeyEvent) -> Option<Act> {
        if !(key.modifiers - KeyModifiers::SHIFT).is_empty() {
            return None;
        }
        let page = isize::try_from(self.room.max(2))
            .unwrap_or(isize::MAX)
            .saturating_sub(1);
        match key.code {
            KeyCode::Up => self.walk(bench, -1),
            KeyCode::Down => self.walk(bench, 1),
            KeyCode::PageUp => self.walk(bench, page.saturating_neg()),
            KeyCode::PageDown => self.walk(bench, page),
            KeyCode::Home => self.walk(bench, isize::MIN),
            KeyCode::End => self.walk(bench, isize::MAX),
            KeyCode::Left | KeyCode::Right => return Some(Act::Fold),
            KeyCode::Enter => return Some(Act::Open),
            KeyCode::Esc if self.whole => return Some(Act::Whole),
            KeyCode::Char(' ') => return Some(Act::Whole),
            KeyCode::Char('a') => return Some(Act::RunAll),
            KeyCode::Char('f') => return Some(Act::RunFailed),
            KeyCode::Char('r') => return Some(Act::RunPicked),
            KeyCode::Char('d') => return Some(Act::Debug),
            KeyCode::Char('l') => return Some(Act::List),
            KeyCode::Char('s') => return Some(Act::Stop),
            KeyCode::Char('v') => return Some(Act::OnlyFailed),
            KeyCode::Char('@') => return Some(Act::AddToChat),
            _ => {}
        }
        None
    }

    pub(crate) fn walk(&mut self, bench: &mut Bench, by: isize) {
        if self.whole {
            self.past = self.past.saturating_add_signed(by);
        } else {
            self.past = 0;
            bench.walk(by);
        }
    }

    pub(crate) fn toggle_whole(&mut self) {
        (self.whole, self.past) = (!self.whole, 0);
    }
}

/// The ask an act comes to, or why it comes to none.
pub(crate) fn asked(bench: &Bench, act: Act) -> Option<Result<TestsAsk, &'static str>> {
    let row = bench.picked().map(|(_, row)| row);
    Some(match act {
        Act::RunAll => Ok(TestsAsk::Run(TestsOf::All)),
        Act::RunFailed if bench.any_failed() => Ok(TestsAsk::Run(TestsOf::Failed)),
        Act::RunFailed => Err("no test has failed"),
        Act::List => Ok(TestsAsk::List),
        Act::Stop => match bench.run().filter(|run| run.going()) {
            Some(run) => Ok(TestsAsk::Stop { run: run.id }),
            None => Err("no tests are running"),
        },
        Act::Debug => (row.and_then(|row| bench.debug(row)))
            .ok_or("pick a Rust, Python or JavaScript test to debug it"),
        Act::RunPicked => {
            let test = row
                .and_then(|row| bench.test(row))
                .map(|(file, test)| TestsOf::One {
                    path: file.path.clone(),
                    name: test.name.clone(),
                });
            let file = || {
                let path = bench.file(row?)?.path.clone();
                Some(TestsOf::File { path })
            };
            (test.or_else(file).map(TestsAsk::Run)).ok_or("pick a test or a file to run it")
        }
        _ => return None,
    })
}

type Drawn = (String, Vec<Line<'static>>, Option<(usize, usize)>);

struct Page<'a> {
    pane: &'a mut TestsPane,
    area: Rect,
    theme: &'a Theme,
    /// There is a host to carry out a press; without one nothing offers to run.
    up: bool,
    out: Vec<Line<'static>>,
}

impl Page<'_> {
    fn width(&self) -> usize {
        usize::from(self.area.width).max(1)
    }

    fn y(&self) -> u16 {
        let row = u16::try_from(self.out.len()).unwrap_or(u16::MAX);
        self.area.y.saturating_add(row)
    }

    fn put(&mut self, text: &str, style: Style) {
        let rows = wrap_line(&Line::styled(text.to_owned(), style), self.width(), "  ");
        self.out.extend(rows);
    }

    fn rule(&mut self) {
        let rule = "─".repeat(self.width());
        self.out.push(Line::styled(rule, self.theme.dim_style()));
    }

    /// The runs a press starts, flowed over as many rows as they need.
    fn buttons(&mut self, bench: &Bench) {
        let (theme, going) = (self.theme, bench.going());
        let failed = bench.any_failed();
        let debug = bench
            .picked()
            .is_some_and(|(_, row)| bench.debug(row).is_some());
        let list = format!(" ≡ {} ", bench.asks());
        let buttons: &[(&str, Act, bool)] = &[
            (" ▷ Run all ", Act::RunAll, !going),
            (" ↻ Run failed ", Act::RunFailed, !going && failed),
            (&list, Act::List, !going),
            (" ◉ Debug test ", Act::Debug, !going && debug),
            (" ■ Stop ", Act::Stop, going),
        ];
        let mut line = Line::default();
        for (text, act, on) in buttons
            .iter()
            .filter(|(_, act, _)| *act != Act::Stop || going)
        {
            let wide = Span::raw(*text).width();
            if line.width() > 0 && line.width().saturating_add(wide) > self.width() {
                self.out.push(std::mem::take(&mut line));
            }
            let x = u16::try_from(line.width()).unwrap_or(u16::MAX);
            let rect = Rect::new(
                self.area.x.saturating_add(x),
                self.y(),
                u16::try_from(wide).unwrap_or(u16::MAX),
                1,
            );
            let style = match (*on && self.up, act) {
                (false, _) => theme.dim_style(),
                (true, Act::Stop) => Style::default().fg(theme.error),
                (true, _) => Style::default().fg(theme.accent),
            };
            if *on && self.up {
                self.pane
                    .drawn
                    .push((rect.intersection(self.area), Spot::Act(*act)));
            }
            line.push_span(Span::styled((*text).to_owned(), style));
            line.push_span(" ");
        }
        self.out.push(line);
    }

    /// How it stands, what was refused, and what the person should know before believing it.
    fn standing(&mut self, bench: &Bench) {
        let theme = self.theme;
        let warning = Style::default().fg(theme.warning);
        let counts = bench.counts();
        let ink = match bench.run().map(|run| &run.state) {
            Some(RunState::Done) if counts.failed > 0 => theme.error,
            _ if bench.passed() => theme.success,
            _ => theme.text,
        };
        let head = Style::default().fg(ink).add_modifier(Modifier::BOLD);
        let mut line = Line::styled(bench.headline(), head);
        if let Some(run) = bench.run() {
            line.push_span(Span::styled(format!("  {}", run.what), theme.muted_style()));
        }
        self.out.push(fit(line, self.width()));
        if let Some(command) = bench.command() {
            let line = Line::styled(command.to_owned(), theme.muted_style());
            self.out.push(fit(line, self.width()));
        }
        if let Some(said) = bench.said() {
            self.put(said, warning);
        }
        if let Some(said) = bench.unsaved() {
            self.put(&said, warning);
        }
        for said in bench.wanting() {
            self.put(&said, theme.muted_style());
        }
    }

    /// The window of the list that keeps the picked row in sight, the `[…]` rows at its end.
    fn list(&mut self, bench: &Bench, height: usize) -> Option<(usize, usize)> {
        let (width, theme) = (self.width(), self.theme);
        let end = self.out.len().saturating_add(height);
        let cut =
            |cut: &String| wrap_line(&Line::styled(cut.clone(), theme.muted_style()), width, "  ");
        let cuts: Vec<Line<'static>> = bench.cut().iter().flat_map(cut).collect();
        let rows = bench.rows().len();
        let total = rows.saturating_add(cuts.len());
        let picked = bench.picked().map(|(at, _)| at);
        let mut top = self.pane.top.min(total.saturating_sub(height));
        if let Some(at) = picked {
            top = top.min(at).max(at.saturating_add(1).saturating_sub(height));
        }
        (self.pane.top, self.pane.room) = (top, height);
        for at in top..total.min(top.saturating_add(height)) {
            let Some(row) = bench.rows().get(at) else {
                let cut = at.checked_sub(rows).and_then(|at| cuts.get(at));
                self.out.extend(cut.cloned());
                continue;
            };
            let y = self.y();
            let (line, sign) = self.row(bench, *row);
            if let Some(x) = sign.filter(|_| self.up) {
                let x = self.area.x.saturating_add(x);
                let sign = Rect::new(x, y, 2, 1).intersection(self.area);
                self.pane.drawn.push((sign, Spot::Run(at)));
            }
            let whole = Rect {
                y,
                height: 1,
                ..self.area
            };
            self.pane.drawn.push((whole, Spot::Row(at)));
            self.out.push(match picked == Some(at) {
                true => picked_row(line, width, theme),
                false => line,
            });
        }
        self.out.resize(end, Line::default());
        (total > height).then_some((total, top))
    }

    /// A row, and the column of its sign when a press there runs it.
    fn row(&self, bench: &Bench, row: Row) -> (Line<'static>, Option<u16>) {
        let (theme, width) = (self.theme, self.width());
        let bold = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
        if let Some(problem) = bench.problem(row) {
            let text = problem.text.lines().next().unwrap_or_default().to_owned();
            let error = Style::default().fg(theme.error);
            let at = problem.place();
            let left = Line::from(vec![Span::styled("! ", error), Span::styled(text, bold)]);
            return (beside(left, at, width, theme), None);
        }
        let signed = |state: &TestState, old: bool| {
            let (sign, ink) = sign(state, old, theme);
            Span::styled(format!("{sign} "), Style::default().fg(ink))
        };
        if let Some(file) = bench.file(row) {
            let fold = if bench.open(file) { "▾ " } else { "▸ " };
            let left = Line::from(vec![
                Span::styled(fold, theme.muted_style()),
                signed(&file.worst(), file.old()),
                Span::styled(file.path.clone(), bold),
            ]);
            return (beside(left, counted(file), width, theme), Some(2));
        }
        let Some((_, test)) = bench.test(row) else {
            return (Line::default(), None);
        };
        let indent = if test.of.is_some() { 6 } else { 4 };
        let ink = match test.state {
            TestState::Failed | TestState::Running => theme.text,
            TestState::Skipped => theme.muted,
            _ => theme.text,
        };
        let left = Line::from(vec![
            Span::raw(" ".repeat(indent)),
            signed(&test.state, test.old),
            Span::styled(test.name.clone(), Style::default().fg(ink)),
        ]);
        let indent = u16::try_from(indent).ok();
        (beside(left, test.aside(), width, theme), indent)
    }
}

/// `left` with `right` at the pane's edge, `left` cut before `right` is.
fn beside(left: Line<'static>, right: String, width: usize, theme: &Theme) -> Line<'static> {
    let right = fit(Line::styled(right, theme.muted_style()), width / 2);
    if right.width() == 0 {
        return fit(left, width);
    }
    let room = width.saturating_sub(right.width().saturating_add(1));
    let mut line = fit(left, room);
    line.push_span(" ".repeat(room.saturating_sub(line.width()).saturating_add(1)));
    line.spans.extend(
        right
            .spans
            .into_iter()
            .map(|span| span.style(theme.muted_style())),
    );
    line
}

fn counted(file: &TestFile) -> String {
    match file.counts().words() {
        words if words.is_empty() => file.tests.len().to_string(),
        words => words,
    }
}

/// The row the keys act on, its ground across the pane.
fn picked_row(mut line: Line<'static>, width: usize, theme: &Theme) -> Line<'static> {
    let ground = theme.selection_bg();
    for span in &mut line.spans {
        if span.style.fg == Some(ground) {
            span.style = span.style.fg(theme.text);
        }
    }
    line.push_span(" ".repeat(width.saturating_sub(line.width())));
    line.patch_style(Style::default().bg(ground))
}

/// A title, what is under it, and whether its end is the part to show.
type Said<'a> = (&'a str, Vec<Cow<'a, str>>, bool);

/// What the picked row said, or for a file or none the end of what the run printed.
fn told(bench: &Bench) -> Option<Said<'_>> {
    let row = bench.picked().map(|(_, row)| row);
    if let Some(problem) = row.and_then(|row| bench.problem(row)) {
        return Some(("problem", vec![Cow::Borrowed(problem.text.as_str())], false));
    }
    if let Some((_, test)) = row.and_then(|row| bench.test(row)) {
        let place = test.at.as_ref().map(|at| Cow::Owned(at.failed_at()));
        let parts: Vec<Cow<'_, str>> = [
            place,
            test.message.as_deref().map(Cow::Borrowed),
            test.output.as_deref().map(Cow::Borrowed),
        ]
        .into_iter()
        .flatten()
        .filter(|text| !text.is_empty())
        .collect();
        return (!parts.is_empty()).then_some((test.name.as_str(), parts, false));
    }
    let run = bench.run().filter(|run| !run.log.is_empty())?;
    Some(("output", vec![Cow::Borrowed(run.log.as_str())], true))
}

fn wrap_said(parts: &[Cow<'_, str>], width: usize, ink: Color) -> Vec<Line<'static>> {
    let mut rows: Vec<Line<'static>> = Vec::new();
    for (at, part) in parts.iter().enumerate() {
        if at > 0 {
            rows.push(Line::default());
        }
        for line in part.lines() {
            let line: String = line
                .chars()
                .filter(|c| *c == '\t' || !c.is_control())
                .collect();
            let line = yi_tui::markdown::expand_tabs_at(&line, 0);
            let line = Line::styled(line, Style::default().fg(ink));
            rows.extend(wrap_line(&line, width, ""));
        }
    }
    rows
}

pub(crate) fn view(
    pane: &mut TestsPane,
    bench: Option<&Bench>,
    area: Rect,
    theme: &Theme,
    up: bool,
) -> Drawn {
    pane.drawn.clear();
    let title = "▷ Tests".to_owned();
    let Some(bench) = bench else {
        return (title, Vec::new(), None);
    };
    let mut page = Page {
        pane,
        area,
        theme,
        up,
        out: Vec::new(),
    };
    page.buttons(bench);
    page.standing(bench);
    let height = usize::from(area.height);
    let foot = foot(page.pane, bench, page.width(), theme);
    let room = height
        .saturating_sub(page.out.len())
        .saturating_sub(foot.len());
    let said = told(bench).filter(|_| page.pane.whole || area.height >= DETAIL_FROM);
    let extent = match said {
        Some(said) if page.pane.whole => {
            page.rule();
            page.detail(bench, &said, room.saturating_sub(1), true)
        }
        said => {
            page.rule();
            let below = said.as_ref().map_or(0, |_| (room / 5).saturating_mul(2));
            let extent = page.list(bench, room.saturating_sub(below).saturating_sub(1));
            if let Some(said) = said {
                page.detail(bench, &said, below, false);
            }
            extent
        }
    };
    page.out.extend(foot);
    // A test may print or be named with a character that moves the cursor or rings the bell.
    for span in page.out.iter_mut().flat_map(|line| &mut line.spans) {
        if span.content.contains(char::is_control) {
            let kept: String = (span.content.chars().filter(|c| !c.is_control())).collect();
            span.content = kept.into();
        }
    }
    (title, page.out, extent)
}

impl Page<'_> {
    /// What was said under a rule that names whose it is; all of it in reach when `whole`, else
    /// as much as fits with a row for the rest.
    fn detail(
        &mut self,
        bench: &Bench,
        (name, parts, ends): &Said<'_>,
        height: usize,
        whole: bool,
    ) -> Option<(usize, usize)> {
        let (width, theme) = (self.width(), self.theme);
        let end = self.out.len().saturating_add(height);
        let mut head = fit(
            Line::styled(format!("─ {name} "), theme.muted_style()),
            width,
        );
        let rest = width.saturating_sub(head.width());
        head.push_span(Span::styled("─".repeat(rest), theme.dim_style()));
        self.out.push(head);
        let room = end.saturating_sub(self.out.len());
        // Kept from one draw to the next: a run draws often, and its output moves with the stamp alone.
        let key = (bench.stamp(), width, theme.text);
        let rows = match self.pane.wrapped.take() {
            Some((of, rows)) if of == key => rows,
            _ => wrap_said(parts, width, theme.text),
        };
        let total = rows.len();
        if whole {
            let last = total.saturating_sub(room);
            self.pane.room = room;
            self.pane.past = self.pane.past.min(last);
            let past = self.pane.past;
            self.out.extend(rows.iter().skip(past).take(room).cloned());
            self.pane.wrapped = Some((key, rows));
            self.out.resize(end, Line::default());
            return (total > room).then_some((total, past));
        }
        if total <= room {
            self.out.extend(rows.iter().cloned());
        } else {
            let notice = |kept: usize| {
                let said =
                    format!("[… {kept} of {total} rows (pane height {room}); space shows all]");
                wrap_line(&Line::styled(said, theme.muted_style()), width, "  ")
            };
            let kept = room.saturating_sub(notice(room).len());
            let notice = notice(kept);
            let skip = if *ends { total.saturating_sub(kept) } else { 0 };
            let shown = rows.iter().skip(skip).take(kept).cloned();
            if *ends {
                self.out.extend(notice);
                self.out.extend(shown);
            } else {
                self.out.extend(shown);
                self.out.extend(notice);
            }
        }
        self.pane.wrapped = Some((key, rows));
        self.out.truncate(end);
        self.out.resize(end, Line::default());
        None
    }
}

/// The keys that do something now, under a rule.
fn foot(pane: &TestsPane, bench: &Bench, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let row = bench.picked().map(|(_, row)| row);
    let mut keys = Vec::new();
    if bench.going() {
        keys.push(("s", "stop"));
    } else {
        if row.is_some_and(|row| bench.problem(row).is_none()) {
            keys.push(("r", "run this"));
        }
        if row.is_some_and(|row| bench.debug(row).is_some()) {
            keys.push(("d", "debug this"));
        }
        keys.push(("a", "run all"));
        if bench.any_failed() {
            keys.push(("f", "run failed"));
        }
        keys.push(("l", "ask for the list"));
    }
    if row.is_some() {
        keys.push(("↵", "open"));
    }
    if row.is_some_and(|row| bench.file(row).is_some()) {
        keys.push(("←→", "fold"));
    }
    if row.is_some_and(|row| bench.for_chat(row).is_some()) {
        keys.push(("@", "add to chat"));
    }
    if bench.any_failed() || bench.failed_only() {
        let what = if bench.failed_only() {
            "show all"
        } else {
            "only failed"
        };
        keys.push(("v", what));
    }
    if told(bench).is_some() {
        let what = if pane.whole {
            "back to the list"
        } else {
            "all it said"
        };
        keys.push(("space", what));
    }
    let mut rows = vec![Line::styled("─".repeat(width), theme.dim_style())];
    rows.extend(crate::editor_view::hints(&keys, width, theme));
    rows
}

/// Each button, row and sign the panes on screen drew is a control, and so is the sign of each
/// test in an open file.
pub(crate) fn offer(app: &mut crate::app::App) {
    let mut found = Vec::new();
    for id in crate::hit::drawn(app) {
        match app.state.panes.get(&id).map(|pane| &pane.content) {
            Some(crate::model::PaneContent::Tests(pane)) => {
                let spots = pane.drawn.iter();
                found.extend(spots.map(|(rect, spot)| (*rect, crate::hit::Hit::Tests(id, *spot))));
            }
            Some(crate::model::PaneContent::Editor(tabs)) => {
                let signs = tabs.signs_drawn().into_iter();
                found.extend(signs.map(|(rect, at)| (rect, crate::hit::Hit::Sign(id, at))));
            }
            _ => {}
        }
    }
    crate::hit::offer(app, found);
}

#[cfg(test)]
mod tests {
    use super::*;
    use yi_types::testing::{AcpTestsChanged, Test};

    /// Dies with a character of a test's output or name that moves the cursor or rings the bell,
    /// or with the notice of a cut cut off itself in a narrow pane.
    #[test]
    fn a_narrow_pane_shows_loud_output_and_all_of_its_notice() {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut bench = Bench::default();
        bench.want();
        let said = "ring \u{7} \u{85} \u{1b}[2J\n".repeat(40);
        let list = AcpTestsChanged {
            rev: 1,
            full: true,
            run: Some(yi_types::testing::TestRun {
                id: 1,
                state: RunState::Done,
                problems: vec![yi_types::testing::TestProblem {
                    text: "rang\u{7} once".to_owned(),
                    at: None,
                }],
                log: said,
                ..Default::default()
            }),
            ..AcpTestsChanged::default()
        };
        if let Some((ask, _)) = bench.ask("s") {
            bench.answered(ask, Ok(list));
        }
        let mut pane = TestsPane::new(SessionId("s".to_owned()), "/repo".to_owned());
        let area = Rect::new(0, 0, 30, 30);
        let (_, lines, _) = view(&mut pane, Some(&bench), area, &theme, true);
        let lines: Vec<String> = lines.iter().map(ToString::to_string).collect();
        assert_eq!(lines.len(), 30);
        assert!(!lines.iter().any(|line| line.contains(char::is_control)));
        assert!(
            lines.iter().any(|line| line.contains("rang once")),
            "{lines:#?}"
        );
        let from = lines.iter().position(|line| line.starts_with("─ output ─"));
        let below: Vec<&str> = lines
            .iter()
            .skip(from.unwrap_or(0) + 1)
            .map(String::as_str)
            .collect();
        assert_eq!(
            below.get(..4),
            Some(
                [
                    "[… 5 of 40 rows (pane height ",
                    "  7); space shows all]",
                    "ring   [2J",
                    "ring   [2J"
                ]
                .as_slice()
            ),
            "{lines:#?}"
        );
    }

    /// Dies with a result of an earlier text drawn as one of the text on the disk, in its row or in
    /// its file's.
    #[test]
    fn a_result_from_before_an_edit_is_drawn_without_its_colour() {
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let drawn = |old: bool| -> Vec<(String, Option<Color>)> {
            let test = Test {
                name: "été".to_owned(),
                state: TestState::Passed,
                run: 1,
                ms: Some(400),
                old,
                ..Test::default()
            };
            let mut bench = Bench::default();
            bench.want();
            let list = AcpTestsChanged {
                rev: 1,
                full: true,
                files: vec![TestFile {
                    path: "src/a.rs".to_owned(),
                    tests: vec![test],
                    ..TestFile::default()
                }],
                ..AcpTestsChanged::default()
            };
            if let Some((ask, _)) = bench.ask("s") {
                bench.answered(ask, Ok(list));
            }
            let mut pane = TestsPane::new(SessionId("s".to_owned()), "/repo".to_owned());
            let area = Rect::new(0, 0, 60, 30);
            let (_, lines, _) = view(&mut pane, Some(&bench), area, &theme, true);
            let runs = |pane: &TestsPane| {
                let runs = |spot: &Spot| matches!(spot, Spot::Act(_) | Spot::Run(_));
                pane.drawn.iter().filter(|(_, spot)| runs(spot)).count()
            };
            assert!(runs(&pane) > 2);
            // With no host to carry it out, nothing offers a run.
            view(&mut pane, Some(&bench), area, &theme, false);
            assert_eq!(runs(&pane), 0);
            let rows = lines.into_iter().filter_map(|line| {
                let sign = line.spans.iter().find(|span| span.content == "✓ ")?;
                Some((line.to_string(), sign.style.fg))
            });
            rows.collect()
        };
        let row = |left: &str, right: &str| {
            let gap = 60_usize.saturating_sub(left.chars().count() + right.len());
            format!("{left}{}{right}", " ".repeat(gap))
        };
        let green = Some(theme.success);
        let wanted = [
            (row("▾ ✓ src/a.rs", "1 passed"), green),
            (row("    ✓ été", "0.4 s"), green),
        ];
        assert_eq!(drawn(false), wanted);
        let grey = Some(theme.muted);
        let wanted = [
            (row("▾ ✓ src/a.rs", "1 passed"), grey),
            (row("    ✓ été", "edited since"), grey),
        ];
        assert_eq!(drawn(true), wanted);
    }

    /// Dies with rows of an earlier output, width, theme or pick drawn for the ones there are now.
    #[test]
    fn what_was_said_is_drawn_as_it_stands_now() -> Result<(), Box<dyn std::error::Error>> {
        let dark = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let red = Theme {
            text: Color::Red,
            ..dark
        };
        let mut bench = Bench::default();
        bench.want();
        let mut kept = TestsPane::new(SessionId("s".to_owned()), "/repo".to_owned());
        let mut rev = 0;
        // A list again is of another host, whose first run has the number of the last one's.
        let mut tell = |bench: &mut Bench, log: &str, again: bool| {
            rev += 1;
            let test = |name: &str| Test {
                name: name.to_owned(),
                state: TestState::Failed,
                output: Some(format!("{name} \u{1b}[31mfailed")),
                ..Test::default()
            };
            let list = AcpTestsChanged {
                rev,
                full: again,
                files: vec![TestFile {
                    path: "src/a.rs".to_owned(),
                    tests: vec![test("one"), test("two")],
                    ..TestFile::default()
                }],
                run: Some(yi_types::testing::TestRun {
                    id: 1,
                    log: log.to_owned(),
                    ..Default::default()
                }),
                ..AcpTestsChanged::default()
            };
            if again {
                bench.lost();
                let asked = bench.ask("s").map(|(ask, _)| ask).unwrap_or_default();
                bench.answered(asked, Ok(list));
            } else {
                bench.changed(list);
            }
        };
        let mut same = |bench: &Bench, wide: u16, theme: &Theme, last: &str| {
            for whole in [false, true, false] {
                kept.whole = whole;
                let mut fresh = TestsPane::new(SessionId("s".to_owned()), "/repo".to_owned());
                fresh.whole = whole;
                let area = Rect::new(0, 0, wide, 40);
                let (_, drawn, _) = view(&mut kept, Some(bench), area, theme, true);
                let (_, wanted, _) = view(&mut fresh, Some(bench), area, theme, true);
                assert_eq!(drawn, wanted, "{last:?} at {wide}");
                let mut rows = drawn.iter().map(ToString::to_string);
                assert!(rows.any(|row| row == last), "no {last:?} in {drawn:#?}");
            }
            // What is kept is what goes to the cells: nothing else has to look at it again.
            let rows = kept.wrapped.iter().flat_map(|(_, rows)| rows);
            let mut spans = rows.flat_map(|row| &row.spans);
            assert!(!spans.any(|span| span.content.contains(char::is_control)));
        };
        for (log, again, last) in [
            ("one\n日本", true, "日本"),
            // It grows after a wide character, by a tab, and in the middle of an escape sequence.
            ("one\n日本\tnext \u{1b}", false, "日本    next"),
            (
                "one\n日本\tnext \u{1b}[31mred",
                false,
                "日本    next [31mred",
            ),
            // Cut at its front, and as long as it was.
            (
                "\n[… 5 of 9 lines, and the rest is on the disk]\nnext \u{1b}[31mred",
                false,
                "next [31mred",
            ),
            (
                "\n[… 6 of 9 lines, and the rest is on the disk]\nnext \u{1b}[32mred",
                false,
                "next [32mred",
            ),
            (
                "\n[… 6 of 9 lines, and the rest is on the disk]\nnext \u{1b}[33mred",
                true,
                "next [33mred",
            ),
        ] {
            tell(&mut bench, log, again);
            same(&bench, 60, &dark, last);
        }
        same(&bench, 60, &red, "next [33mred");
        same(&bench, 31, &red, "next [33mred");
        for (at, last) in [(1, "one [31mfailed"), (2, "two [31mfailed")] {
            bench.pick(at);
            same(&bench, 31, &red, last);
        }
        Ok(())
    }

    /// Dies with the place of a failure told in one way here and in another in the chat.
    #[test]
    fn failure_place_matches_chat() {
        use yi_types::testing::TestPlace;
        let theme = Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let test = Test {
            name: "broken".to_owned(),
            state: TestState::Failed,
            at: Some(TestPlace {
                path: "src/été.rs".to_owned(),
                line: 21,
            }),
            ..Test::default()
        };
        let mut bench = Bench::default();
        bench.want();
        if let Some((ask, _)) = bench.ask("s") {
            let files = vec![TestFile {
                path: "src/a.rs".to_owned(),
                tests: vec![test],
                ..TestFile::default()
            }];
            bench.answered(
                ask,
                Ok(AcpTestsChanged {
                    rev: 1,
                    full: true,
                    files,
                    ..AcpTestsChanged::default()
                }),
            );
        }
        bench.go("src/a.rs", "broken");
        let mut pane = TestsPane::new(SessionId("s".to_owned()), "/repo".to_owned());
        let (_, lines, _) = view(
            &mut pane,
            Some(&bench),
            Rect::new(0, 0, 60, 30),
            &theme,
            true,
        );
        let wanted = "failed at src/été.rs#L21";
        assert!(
            lines.iter().any(|line| line.to_string() == wanted),
            "failure place missing from pane: {lines:?}"
        );
        let chat = bench.picked().and_then(|(_, row)| bench.for_chat(row));
        assert!(
            chat.as_deref()
                .is_some_and(|text| text.lines().any(|line| line == wanted))
        );
    }
}
