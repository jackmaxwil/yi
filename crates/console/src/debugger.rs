//! The debugger pane: a line of controls, then threads, frames, variables, watches and
//! breakpoints, then what the program wrote. The host runs the debugger; this only draws it.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use yi_tui::colors::Theme;
use yi_tui::wrap::{fit, wrap_line};
use yi_types::debug::{
    Breakpoint, DebugAsk, DebugField, DebugHeld, DebugRole, DebugState, DebugStatus, DebugView,
    FEW_FRAMES, more,
};

use crate::model::{PaneContent, SessionId};
use crate::render::short_path;

fn label(field: &DebugField) -> &'static str {
    match field {
        DebugField::Start => "run",
        DebugField::Eval => "evaluate",
        DebugField::Watch(_) => "watch",
        DebugField::Condition(_) => "stop here only when",
        DebugField::Print(_) => "print and run on",
    }
}

/// What a row stands for: enter, space and the letters act on the picked one.
#[derive(Debug, Clone, PartialEq)]
pub enum At {
    Thread(String),
    Frame(usize),
    /// The rest of the frames that are here, to open or to put away.
    RestOfFrames,
    MoreFrames,
    /// `open` is absent for a plain value, which has nothing under it.
    Variable {
        id: String,
        open: Option<bool>,
    },
    MoreVariables(String),
    Watch(u64, String),
    Break(Breakpoint),
}

impl At {
    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Variable { id, .. }, Self::Variable { id: other, .. }) => id == other,
            (Self::Watch(n, _), Self::Watch(other, _)) => n == other,
            (Self::Break(at), Self::Break(other)) => {
                (&at.path, at.line) == (&other.path, other.line)
            }
            _ => self == other,
        }
    }

    /// Which of the lists the row is in.
    fn list(&self) -> u8 {
        match self {
            Self::Frame(_) | Self::RestOfFrames | Self::MoreFrames => 0,
            Self::Variable { .. } | Self::MoreVariables(_) => 1,
            Self::Watch(..) => 2,
            Self::Break(_) => 3,
            Self::Thread(_) => 4,
        }
    }
}

/// A control's key, or a row by its place among those that can be picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Key(char),
    Row(usize),
}

pub struct Debugger {
    pub session: SessionId,
    pub typing: Option<(DebugField, String)>,
    /// The picked row, counted over the lists and then the output lines.
    at: usize,
    /// What was picked, while no row shows it and so none is picked.
    lost: Option<At>,
    /// No program has paused yet, so there is no frame to lose and the first row is picked.
    fresh: bool,
    /// The line the editor panel was last moved to; none while the program runs.
    pub shown: Option<(String, u64)>,
    /// Every frame is listed, not only the first few.
    deep: bool,
    picks: Vec<At>,
    /// Lines of output under them.
    wrote: usize,
    top: usize,
    out_top: usize,
    drawn: Vec<(Rect, Press)>,
}

const CONTROLS: [(char, &str); 10] = [
    ('c', "continue"),
    ('n', "over"),
    ('s', "into"),
    ('o', "out"),
    ('p', "pause"),
    ('r', "restart"),
    ('x', "stop"),
    ('g', "run…"),
    ('a', "attach…"),
    ('e', "evaluate"),
];

/// The ask a control's letter makes while the program is as `status` says.
pub(crate) fn control(key: char, status: &DebugStatus) -> Option<DebugAsk> {
    let ask = match key {
        'c' => DebugAsk::Continue,
        'n' => DebugAsk::Over,
        's' => DebugAsk::Into,
        'o' => DebugAsk::Out,
        'p' => DebugAsk::Pause,
        'r' => DebugAsk::Restart,
        'x' => DebugAsk::Stop,
        _ => return None,
    };
    status.takes(&ask).then_some(ask)
}

/// Whether a key is held that makes a chord, which is never one of the debugger's.
pub(crate) fn chord(key: &KeyEvent) -> bool {
    let held = KeyModifiers::ALT | KeyModifiers::CONTROL | KeyModifiers::SUPER;
    key.modifiers.intersects(held)
}

/// The function keys other debuggers use, as the letters of the controls.
pub(crate) fn function_key(key: &KeyEvent) -> Option<char> {
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    match key.code {
        KeyCode::F(5) if shift => Some('x'),
        KeyCode::F(5) => Some('c'),
        KeyCode::F(10) => Some('n'),
        KeyCode::F(11) if shift => Some('o'),
        KeyCode::F(11) => Some('s'),
        _ => None,
    }
}

fn warned(theme: &Theme) -> Style {
    Style::default().fg(theme.warning)
}

struct Row {
    line: Line<'static>,
    at: Option<At>,
    /// The whole text, shown under the row while it is picked and `line` could not hold it.
    whole: Option<Line<'static>>,
}

struct Rows<'a> {
    rows: Vec<Row>,
    theme: &'a Theme,
}

impl Rows<'_> {
    fn heading(&mut self, words: &str) {
        self.rows.push(Row {
            line: Line::styled(words.to_owned(), self.theme.dim_style()),
            at: None,
            whole: None,
        });
    }

    fn row(&mut self, at: At, spans: Vec<Span<'static>>) {
        let line = Line::from(spans);
        self.rows.push(Row {
            whole: Some(line.clone()),
            line,
            at: Some(at),
        });
    }

    fn cut(&mut self, at: At, words: Option<String>, indent: usize) {
        if let Some(words) = words {
            let words = format!("{}{words}", " ".repeat(indent));
            self.row(at, vec![Span::styled(words, warned(self.theme))]);
        }
    }
}

/// The lists as rows, one per thing the program has.
fn lists<'a>(view: &DebugView, deep: bool, theme: &'a Theme) -> Vec<Row> {
    let state = &view.state;
    let text = Style::default().fg(theme.text);
    let (dim, muted) = (theme.dim_style(), theme.muted_style());
    let mark = |on: bool| Span::styled(if on { "▸ " } else { "  " }, theme.accent_style());
    let mut out: Rows<'a> = Rows {
        rows: Vec::new(),
        theme,
    };
    if !state.frames.is_empty() {
        out.heading("call stack");
        let (few, held) = (state.few_frames(), state.frames.len());
        let listed = if deep { held } else { few };
        for (n, frame) in state.frames.iter().enumerate().take(listed) {
            let line = frame.place().map(|(_, line)| format!(":{line}"));
            let place = match &frame.path {
                Some(path) => format!("  {}{}", short_path(path), line.unwrap_or_default()),
                None => "  no source".to_owned(),
            };
            let why = frame.unbound.iter().filter(|_| n == state.frame);
            let why = why.map(|why| Span::styled(format!("  {why}"), muted));
            let mut spans = vec![
                mark(n == state.frame),
                Span::styled(frame.name.clone(), text),
                Span::styled(place, muted),
            ];
            spans.extend(why);
            out.row(At::Frame(n), spans);
        }
        if listed == held {
            let next = "enter brings the next";
            let cut = more(held, state.frames_total, "frames", next);
            out.cut(At::MoreFrames, cut, 2);
        }
        let all = (state.frames_total).map_or_else(|| held.to_string(), |all| all.to_string());
        let rest = match deep {
            true => format!("enter shows the first {few} only"),
            false => {
                format!("[… {few} of {all} frames; enter shows more ({FEW_FRAMES} at first)]")
            }
        };
        out.cut(At::RestOfFrames, (few < held).then_some(rest), 2);
    }
    if !state.variables.is_empty() {
        out.heading("variables");
        variables(&mut out, view);
    }
    if !state.watches.is_empty() {
        out.heading("watch");
        for watch in &state.watches {
            let mut spans = vec![
                Span::raw("  "),
                Span::styled(watch.expression.clone(), text),
            ];
            spans.extend(valued(
                &watch.value,
                &watch.kind,
                watch.was.as_deref(),
                theme,
            ));
            out.row(At::Watch(watch.n, watch.expression.clone()), spans);
        }
    }
    if !state.breakpoints.is_empty() {
        out.heading("breakpoints");
        for held in &state.breakpoints {
            let (glyph, style) = glyph(held, theme);
            let mut spans = vec![
                Span::styled(format!("{glyph} "), style),
                Span::styled(format!("{}:{}", short_path(&held.path), held.line), text),
            ];
            let facts = [
                held.condition.as_ref().map(|when| format!("when {when}")),
                held.log.as_ref().map(|log| format!("prints {log}")),
                held.off.then(|| "off".to_owned()),
                (held.hits > 0).then(|| format!("hit {}", held.hits)),
                held.unbound.clone(),
            ];
            for fact in facts.into_iter().flatten() {
                spans.push(Span::styled(format!("  {fact}"), muted));
            }
            out.row(At::Break(held.clone()), spans);
        }
    }
    if state.threads.len() > 1 {
        out.heading("threads");
        for thread in &state.threads {
            let here = state.thread.as_ref() == Some(&thread.id);
            let stands = if thread.paused { "" } else { "  running" };
            let spans = vec![
                mark(here),
                Span::styled(thread.name.clone(), text),
                Span::styled(stands, dim),
            ];
            out.row(At::Thread(thread.id.clone()), spans);
        }
    }
    out.rows
}

fn valued(value: &str, kind: &str, was: Option<&str>, theme: &Theme) -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled(
        format!("  {}", value.replace('\n', " ")),
        Style::default().fg(if was.is_some() {
            theme.warning
        } else {
            theme.cyan
        }),
    )];
    if let Some(was) = was {
        let was = format!("  was {}", was.replace('\n', " "));
        spans.push(Span::styled(was, theme.muted_style()));
    }
    if !kind.is_empty() {
        spans.push(Span::styled(format!("  {kind}"), theme.dim_style()));
    }
    spans
}

/// A child is indented under its parent; a parent with more children than shown says so after them.
fn variables(out: &mut Rows<'_>, view: &DebugView) {
    let state = &view.state;
    let next = "enter brings the next";
    let mut held: Vec<(&str, Option<u64>, usize)> = vec![("", state.variables_total, 0)];
    let close = |out: &mut Rows<'_>, (id, total, shown): (&str, Option<u64>, usize), deep| {
        if shown > 0 {
            let cut = more(shown, total, "values", next);
            out.cut(At::MoreVariables(id.to_owned()), cut, deep);
        }
    };
    for (n, variable) in state.variables.iter().enumerate() {
        let parent = variable.parent.as_deref().unwrap_or("");
        while held.len() > 1 && held.last().is_some_and(|(id, ..)| *id != parent) {
            if let Some(done) = held.pop() {
                close(out, done, held.len().saturating_mul(2).saturating_add(2));
            }
        }
        if let Some((_, _, shown)) = held.last_mut() {
            *shown = shown.saturating_add(1);
        }
        let open = (state.variables.get(n.saturating_add(1)))
            .is_some_and(|next| next.parent.as_ref() == Some(&variable.id));
        let arrow = match (variable.expandable, open) {
            (false, _) => "  ",
            (true, false) => "▸ ",
            (true, true) => "▾ ",
        };
        let indent = "  ".repeat(held.len().saturating_sub(1));
        let mut spans = vec![
            Span::styled(format!("{indent}{arrow}"), out.theme.muted_style()),
            Span::styled(variable.name.clone(), Style::default().fg(out.theme.text)),
        ];
        let was = variable.was.as_deref();
        spans.extend(valued(&variable.value, &variable.kind, was, out.theme));
        let at = At::Variable {
            id: variable.id.clone(),
            open: variable.expandable.then_some(open),
        };
        out.row(at, spans);
        held.push((&variable.id, variable.total, 0));
    }
    while let Some(done) = held.pop() {
        close(out, done, held.len().saturating_mul(2).saturating_add(2));
    }
}

/// The mark a breakpoint has beside its line: `◆` prints and runs on, `○` is off.
pub(crate) fn glyph(held: &Breakpoint, theme: &Theme) -> (&'static str, Style) {
    let on = Style::default().fg(theme.error);
    match held {
        held if held.off => ("○", theme.muted_style()),
        held if held.log.is_some() => ("◆", on),
        held if held.condition.is_some() => ("◐", on),
        _ => ("●", on),
    }
}

/// The first row of a window of `room` rows that holds `at`, moved from `top` no more than needed.
fn keep(top: usize, at: usize, total: usize, room: usize) -> usize {
    let low = at.saturating_add(1).saturating_sub(room);
    top.clamp(low.min(at), at).min(total.saturating_sub(room))
}

/// How the program stands and, under it, why the last ask was refused.
fn head(held: Option<&DebugHeld>, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let blank = DebugHeld::default();
    let held = held.unwrap_or(&blank);
    let refused = held.refused.iter();
    let refused = refused.map(|why| Line::styled(why.clone(), Style::default().fg(theme.error)));
    let mut rows = match held.older {
        true => Vec::new(),
        false => stands(&held.view.state, width, theme),
    };
    rows.extend(refused.flat_map(|why| wrap_line(&why, width, "")));
    rows
}

fn stands(state: &DebugState, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let bold = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
    if state.status == DebugStatus::Idle {
        let words = "nothing runs yet · g runs a file or a program under the debugger";
        return wrap_line(&Line::styled(words, theme.muted_style()), width, "");
    }
    let ink = match state.status {
        DebugStatus::Paused => theme.warning,
        DebugStatus::Failed | DebugStatus::Missing => theme.error,
        _ => theme.muted,
    };
    let mut reason = state.reason.lines();
    let first = reason.next().unwrap_or_default();
    let mut spans = vec![
        Span::styled(short_path(&state.program).to_owned(), bold),
        Span::styled(
            format!("  {}", state.status.word()),
            Style::default().fg(ink),
        ),
    ];
    if !first.is_empty() {
        spans.push(Span::styled(
            format!(" · {first}"),
            Style::default().fg(theme.text),
        ));
    }
    let facts = [
        (!state.adapter.is_empty()).then(|| state.adapter.clone()),
        state.pid.map(|pid| format!("pid {pid}")),
    ];
    for fact in facts.into_iter().flatten() {
        spans.push(Span::styled(format!(" · {fact}"), theme.dim_style()));
    }
    let mut rows = wrap_line(&Line::from(spans), width, "");
    for line in reason {
        let line = Line::styled(line.to_owned(), Style::default().fg(theme.text));
        rows.extend(wrap_line(&line, width, "  "));
    }
    rows
}

impl Debugger {
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            typing: None,
            at: 0,
            lost: Some(At::Frame(0)),
            fresh: true,
            shown: None,
            deep: false,
            picks: Vec::new(),
            wrote: 0,
            top: 0,
            out_top: 0,
            drawn: Vec::new(),
        }
    }

    pub fn picked(&self) -> Option<&At> {
        self.picks.get(self.at)
    }

    pub(crate) fn step(&mut self, delta: isize) {
        let at = match self.at {
            usize::MAX if delta < 0 => self.picks.len().saturating_sub(1),
            usize::MAX => 0,
            at => at.saturating_add_signed(delta),
        };
        self.go(at);
    }

    /// Picks the row at `at`, or the last one, and says whether it was picked already.
    pub(crate) fn go(&mut self, at: usize) -> bool {
        self.lost = None;
        let last = self.picks.len().saturating_add(self.wrote);
        let at = at.min(last.saturating_sub(1));
        std::mem::replace(&mut self.at, at) == at
    }

    /// Opens the rest of the frames, or puts them away. The first one opened comes where the row
    /// that says so was; the rows under it move, so none can be picked before the next draw.
    pub(crate) fn unfold(&mut self) {
        self.deep = !self.deep;
        self.picks.truncate(self.at.saturating_add(1));
        self.wrote = 0;
        if let Some(row) = self.picks.get_mut(self.at).filter(|_| self.deep) {
            *row = At::Frame(self.at);
        }
    }

    /// Takes the rows of a new draw. The pick stays on what it points at; when that is gone it goes
    /// to the row now in its place in the same list, else to the frame shown, else to none.
    fn take(&mut self, picks: Vec<At>, wrote: usize, shown: usize) {
        let old = std::mem::replace(&mut self.picks, picks);
        self.wrote = wrote;
        self.fresh &= !self.picks.contains(&At::Frame(0));
        let was = self.lost.take().or_else(|| old.get(self.at).cloned());
        if let (None, Some(last)) = (&was, wrote.checked_sub(1)) {
            let line = self.at.saturating_sub(old.len()).min(last);
            self.at = self.picks.len().saturating_add(line);
            return;
        }
        let was = was.unwrap_or(At::Frame(shown));
        let find = |at: &At| self.picks.iter().position(|row| row.is(at));
        // A frame's place in its list is all that names it, so one that is gone has no neighbour.
        let beside = || {
            let list = was.list();
            let own = !matches!(was, At::Frame(_) | At::RestOfFrames);
            let before = old.get(..self.at).filter(|_| own)?;
            let n = before.iter().filter(|row| row.list() == list).count();
            let mut now = (0..).zip(&self.picks).filter(|(_, row)| row.list() == list);
            now.nth(n).map(|(at, _)| at)
        };
        let found = find(&was).or_else(beside);
        match found.or_else(|| find(&At::Frame(shown))) {
            Some(at) => self.at = at,
            None => {
                self.at = if self.fresh { 0 } else { usize::MAX };
                self.lost = Some(was);
            }
        }
    }

    fn controls(
        &mut self,
        held: Option<&DebugHeld>,
        (area, above): (Rect, usize),
        theme: &Theme,
    ) -> Vec<Line<'static>> {
        let idle = DebugStatus::Idle;
        let status = held.map_or(&idle, |held| &held.view.state.status);
        let mut rows = vec![Line::default()];
        for (key, what) in CONTROLS {
            let on = matches!(key, 'g' | 'a' | 'e') || control(key, status).is_some();
            let wide = what.chars().count().saturating_add(2);
            let full = |row: &Line| {
                let used = row.width().saturating_add(3).saturating_add(wide);
                row.width() > 0 && used > usize::from(area.width)
            };
            if rows.last().is_some_and(full) {
                rows.push(Line::default());
            }
            let down = above.saturating_add(rows.len().saturating_sub(1));
            let Some(row) = rows.last_mut() else { continue };
            if row.width() > 0 {
                row.push_span("   ");
            }
            let at = u16::try_from(row.width()).unwrap_or(u16::MAX);
            let y = area
                .y
                .saturating_add(u16::try_from(down).unwrap_or(u16::MAX));
            let rect = Rect::new(
                area.x.saturating_add(at),
                y,
                u16::try_from(wide).unwrap_or(u16::MAX),
                1,
            );
            let (cap, word) = match on {
                true => (
                    warned(theme).add_modifier(Modifier::BOLD),
                    Style::default().fg(theme.text),
                ),
                false => (theme.dim_style(), theme.dim_style()),
            };
            row.push_span(Span::styled(key.to_string(), cap));
            row.push_span(Span::styled(format!(" {what}"), word));
            if on {
                self.drawn.push((rect, Press::Key(key)));
            }
        }
        rows
    }

    /// The keys for the picked row, or the line being typed.
    fn foot(&self, width: usize, theme: &Theme) -> Vec<Line<'static>> {
        if let Some((field, typed)) = &self.typing {
            let line = Line::from(vec![
                Span::styled(format!("{} › ", label(field)), warned(theme)),
                Span::styled(typed.clone(), Style::default().fg(theme.text)),
                Span::styled("▌", warned(theme)),
            ]);
            return wrap_line(&line, width, "  ");
        }
        let keys = match self.picked() {
            Some(At::Thread(_)) => "enter shows this thread",
            Some(At::Frame(_)) => "enter opens the line · w watch",
            Some(At::RestOfFrames) if self.deep => "enter puts the rest away",
            Some(At::RestOfFrames) => "enter shows more frames",
            Some(At::MoreFrames | At::MoreVariables(_)) => "enter brings the next",
            Some(At::Variable { open, .. }) => match open {
                Some(true) => "enter closes it · w watch it",
                Some(false) => "enter opens it · w watch it",
                None => "w watch it",
            },
            Some(At::Watch(..)) => "enter edits it · d removes it · w another",
            Some(At::Break(_)) => {
                "enter opens the line · space on or off · i only when · l print · d removes it"
            }
            None => "w watch · F9 in a file sets a breakpoint",
        };
        wrap_line(&Line::styled(keys, theme.dim_style()), width, "")
    }

    pub(crate) fn view(
        &mut self,
        held: Option<&DebugHeld>,
        area: Rect,
        theme: &Theme,
    ) -> (String, Vec<Line<'static>>) {
        let (width, height) = (usize::from(area.width), usize::from(area.height));
        self.drawn.clear();
        let mut out = head(held, width, theme);
        out.extend(self.controls(held, (area, out.len()), theme));
        out.push(Line::default());
        let blank = DebugHeld::default();
        let view = &held.unwrap_or(&blank).view;
        let typing = self.typing.take();
        self.typing = typing.and_then(|(field, typed)| Some((field.now(view)?, typed)));
        let rows = lists(view, self.deep, theme);
        let picks = rows.iter().filter_map(|row| row.at.clone()).collect();
        let wrote = output(view, width, theme);
        self.take(picks, wrote.len(), view.state.frame);
        let foot = self.foot(width, theme);
        let room = height.saturating_sub(out.len()).saturating_sub(foot.len());

        let (body, picked) = self.body(rows, width, theme);
        let keep_out = match wrote.len() {
            0 => 0,
            lines => lines.saturating_add(1).min(room / 3),
        };
        let for_lists = body.len().min(room.saturating_sub(keep_out));
        self.top = keep(self.top, picked.unwrap_or(self.top), body.len(), for_lists);
        let above = out.len();
        for (down, (line, pick)) in body.into_iter().skip(self.top).take(for_lists).enumerate() {
            if let Some(pick) = pick {
                let y = u16::try_from(above.saturating_add(down)).unwrap_or(u16::MAX);
                let rect = Rect::new(area.x, area.y.saturating_add(y), area.width, 1);
                self.drawn.push((rect, Press::Row(pick)));
            }
            out.push(line);
        }
        let left = room.saturating_sub(for_lists);
        if !wrote.is_empty() && left > 0 {
            out.push(Line::styled("output", theme.dim_style()));
            let left = left.saturating_sub(1);
            let line = self.at.checked_sub(self.picks.len());
            let line = line.filter(|_| self.lost.is_none());
            self.out_top = match line {
                Some(line) => keep(self.out_top, line, wrote.len(), left),
                None => wrote.len().saturating_sub(left),
            };
            let shown = wrote.into_iter().enumerate().skip(self.out_top).take(left);
            out.extend(shown.map(|(n, row)| match line == Some(n) {
                true => row.style(Style::default().bg(theme.selection_bg())),
                false => row,
            }));
        }
        let above = height.saturating_sub(foot.len());
        out.resize(above, Line::default());
        // The keys stand over whatever does not fit above them, and nothing under them is pressed.
        let low = area
            .y
            .saturating_add(u16::try_from(above).unwrap_or(u16::MAX));
        self.drawn.retain(|(rect, _)| rect.y < low);
        out.extend(foot);
        let program = short_path(&view.state.program);
        (format!("◉ debugger {program}").trim_end().to_owned(), out)
    }

    /// The lists cut to `width`, each with its place among the picks, and where the picked one is.
    fn body(
        &self,
        rows: Vec<Row>,
        width: usize,
        theme: &Theme,
    ) -> (Vec<(Line<'static>, Option<usize>)>, Option<usize>) {
        let (mut out, mut picked, mut n) = (Vec::new(), None, 0_usize);
        for row in rows {
            if row.at.is_none() {
                let line = wrap_line(&row.line, width, "  ");
                out.extend(line.into_iter().map(|line| (line, None)));
                continue;
            }
            let here = n == self.at;
            let long = row.line.width() > width;
            let mut line = fit(row.line, width);
            if here {
                picked = Some(out.len());
                let pad = width.saturating_sub(line.width());
                line.push_span(" ".repeat(pad));
                line = line.style(Style::default().bg(theme.selection_bg()));
            }
            out.push((line, Some(n)));
            if let (true, true, Some(whole)) = (here, long, row.whole) {
                let whole = wrap_line(&whole, width.saturating_sub(4), "");
                out.extend(whole.into_iter().map(|mut line| {
                    line.spans.insert(0, Span::raw("    "));
                    (line, None)
                }));
            }
            n = n.saturating_add(1);
        }
        (out, picked)
    }
}

/// What the program and its debugger wrote, wrapped, under the row that names what is gone.
fn output(view: &DebugView, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let mut rows = Vec::new();
    if let Some(cut) = view.cut() {
        rows.extend(wrap_line(&Line::styled(cut, warned(theme)), width, ""));
    }
    for line in view.lines() {
        let (lead, style) = match line.role {
            DebugRole::Input => ("› ", theme.muted_style()),
            DebugRole::Error => ("", Style::default().fg(theme.error)),
            DebugRole::Output | DebugRole::Other(_) => ("", Style::default().fg(theme.text)),
        };
        for part in line.text.split('\n') {
            let part = part.replace('\t', "    ").replace('\r', "");
            let part = Line::styled(format!("{lead}{part}"), style);
            rows.extend(wrap_line(&part, width, ""));
        }
    }
    rows
}

/// Moves the picked row of a debugger's pane by a scroll, which moves no window there.
pub(crate) fn moved(content: &mut PaneContent, delta: isize) -> bool {
    let PaneContent::Debugger(pane) = content else {
        return false;
    };
    pane.step(delta.saturating_neg());
    true
}

/// Each control and row the last draw laid out is one the press walks.
pub(crate) fn offer(app: &mut crate::app::App) {
    let mut found = Vec::new();
    for id in crate::hit::drawn(app) {
        let content = app.state.panes.get(&id).map(|pane| &pane.content);
        if let Some(crate::model::PaneContent::Debugger(pane)) = content {
            let hits = pane.drawn.iter();
            found.extend(hits.map(|(rect, press)| (*rect, crate::hit::Hit::Debug(id, *press))));
        }
    }
    crate::hit::offer(app, found);
}

#[cfg(test)]
impl Debugger {
    pub(crate) fn pressed(&self) -> impl Iterator<Item = Rect> + '_ {
        self.drawn.iter().map(|(rect, _)| *rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with the picked row scrolled out of sight, one row past what the pane holds.
    #[test]
    fn the_window_moves_only_when_the_picked_row_would_leave_it() {
        for (top, at, total, room, want) in [
            (0, 9, 10, 10, 0),
            (0, 9, 11, 10, 0),
            (0, 10, 11, 10, 1),
            (5, 6, 40, 10, 5),
            (5, 4, 40, 10, 4),
            (30, 2, 3, 10, 0),
            (0, 7, 8, 0, 7),
        ] {
            let got = keep(top, at, total, room);
            assert_eq!(got, want, "{at} of {total} in {room} from {top}");
        }
    }
}
