use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::ops::Range;
use std::time::Duration;
use yi_types::agent_row::{Facts, Run, Standing, sentence, split};

use crate::cell::{TaskCell, TaskStatus, elapsed_label};
use crate::colors::Theme;
use crate::planrow::width_of;
use crate::popup::clip;
use crate::wrap::wrap_line;

pub const REPLY_HINT: &str = "Alt-↓ to answer it";

const MARK: usize = 3;
const NAME: usize = 22;
const STATE: usize = 8;
const TIME: usize = 8;
/// Six borders and a blank each side of five cells, after the one-cell left margin.
const CHROME: usize = 17;
const MIN_NOW: usize = 16;
/// Under this the name column stops giving way and a narrow screen clips the row instead.
const MIN_NAME: usize = 8;
const QUESTION_ROWS: usize = 3;

pub struct Child<'a> {
    pub cell: &'a TaskCell,
    pub elapsed_ms: u64,
    pub leaves_in: Option<Duration>,
    pub held: bool,
}

impl Child<'_> {
    fn facts(&self) -> Facts<'_> {
        let cell = self.cell;
        Facts {
            name: &cell.description,
            run: match cell.status {
                TaskStatus::Running => Run::Running,
                TaskStatus::Done => Run::Done,
                TaskStatus::Failed => Run::Failed,
            },
            flag: cell.flag.as_ref(),
            activity: &cell.activity,
            begun: cell.toolcalls > 0 || cell.tokens > 0,
            last_call: cell.last_tool.as_deref(),
            answer: cell.answer.as_deref(),
            error: cell.error.as_deref(),
            outcome: self.cell.outcome,
        }
    }
}

fn tone(standing: Standing, theme: &Theme) -> Color {
    match standing {
        Standing::Asks | Standing::Stuck => theme.warning,
        Standing::Failed => theme.error,
        Standing::Working => theme.accent,
        Standing::Starting => theme.muted,
        Standing::Done => theme.success,
    }
}

fn mark(standing: Standing, theme: &Theme) -> Span<'static> {
    let style = Style::default().fg(tone(standing, theme));
    Span::styled(standing.mark().glyph(), style.add_modifier(Modifier::BOLD))
}

fn padded(mut spans: Vec<Span<'static>>, width: usize, right: bool) -> Vec<Span<'static>> {
    let gap = " ".repeat(width.saturating_sub(width_of(&spans)));
    if right {
        spans.insert(0, Span::raw(gap));
    } else {
        spans.push(Span::raw(gap));
    }
    spans
}

/// The table's widths and whether it is framed: a single child draws no lines.
struct Grid<'a> {
    name: usize,
    now: usize,
    framed: bool,
    theme: &'a Theme,
}

impl Grid<'_> {
    /// The cell the dots share: name, state and now, with the two borders between them.
    fn wide(&self) -> usize {
        let cells = self.name.saturating_add(STATE).saturating_add(self.now);
        cells.saturating_add(6)
    }

    fn bar(&self) -> Span<'static> {
        let bar = if self.framed { "│" } else { " " };
        Span::styled(bar, self.theme.dim_style())
    }

    /// One row: five cells, or three when the middle ones are merged for the dots.
    fn row(&self, cells: Vec<Vec<Span<'static>>>) -> Line<'static> {
        let widths: &[usize] = match cells.len() {
            3 => &[MARK, self.wide(), TIME],
            _ => &[MARK, self.name, STATE, self.now, TIME],
        };
        let last = widths.len().saturating_sub(1);
        let mut spans = vec![Span::raw(" "), self.bar()];
        for (index, (cell, width)) in cells.into_iter().zip(widths).enumerate() {
            spans.push(Span::raw(" "));
            spans.extend(padded(cell, *width, index == last));
            spans.push(Span::raw(" "));
            spans.push(self.bar());
        }
        Line::from(spans)
    }

    fn rule(&self, ends: (char, char), joints: [char; 4]) -> Line<'static> {
        let widths = [MARK, self.name, STATE, self.now, TIME];
        let mut text = String::from(" ");
        text.push(ends.0);
        for (index, width) in widths.iter().enumerate() {
            text.push_str(&"─".repeat(width.saturating_add(2)));
            text.push(joints.get(index).copied().unwrap_or(ends.1));
        }
        Line::from(Span::styled(text, self.theme.dim_style()))
    }

    /// A question is wrapped whole inside the Now column, up to three rows; anything else is cut.
    fn said(&self, facts: &Facts<'_>, standing: Standing) -> Vec<String> {
        let said = facts.now();
        if standing != Standing::Asks {
            return vec![clip(&said, self.now)];
        }
        let wrapped = wrap_line(&Line::from(said), self.now, "");
        let text = |line: &Line<'_>| line.spans.iter().map(|s| s.content.as_ref()).collect();
        let mut rows: Vec<String> = wrapped.iter().map(text).collect();
        if rows.len() > QUESTION_ROWS {
            rows.truncate(QUESTION_ROWS);
            if let Some(last) = rows.last_mut() {
                *last = clip(&format!("{last} …"), self.now);
            }
        }
        rows
    }

    /// A record from a host older than the elapsed field carries no time; the cell stays empty.
    fn took(&self, child: &Child<'_>, standing: Standing) -> String {
        let ended = matches!(standing, Standing::Done | Standing::Failed);
        if ended && child.elapsed_ms == 0 {
            return String::new();
        }
        elapsed_label(child.elapsed_ms)
    }

    fn child(
        &self,
        child: &Child<'_>,
        letter: Option<char>,
        picked: bool,
        hovered: bool,
    ) -> Vec<Line<'static>> {
        let (theme, facts) = (self.theme, child.facts());
        let standing = Standing::of(&facts);
        let loud = if standing.loud() {
            Modifier::BOLD
        } else {
            Modifier::empty()
        };
        let grey = theme.quiet_style();
        let text = Style::default().fg(theme.text);
        let word = if standing.loud() || standing == Standing::Done {
            Style::default()
                .fg(tone(standing, theme))
                .add_modifier(loud)
        } else {
            grey
        };
        let body = match standing {
            Standing::Asks | Standing::Failed => text,
            _ => grey,
        };
        let mut said = self.said(&facts, standing).into_iter();
        let mut lines = vec![self.row(vec![
            vec![self.letter(letter), Span::raw(" "), mark(standing, theme)],
            vec![Span::styled(
                clip(&sentence(facts.name), self.name),
                if hovered {
                    self.theme.accent_style().add_modifier(Modifier::UNDERLINED)
                } else {
                    text.add_modifier(loud)
                },
            )],
            vec![Span::styled(clip(&facts.state(), STATE), word)],
            vec![Span::styled(said.next().unwrap_or_default(), body)],
            vec![Span::styled(self.took(child, standing), grey)],
        ])];
        lines.extend(said.map(|more| {
            let blank = Vec::new;
            let said = vec![Span::styled(more, body)];
            self.row(vec![blank(), blank(), blank(), said, blank()])
        }));
        if picked {
            let lit = Style::default().bg(theme.selection_bg());
            for line in &mut lines {
                for span in line.spans.iter_mut().skip(1) {
                    span.style = span.style.patch(lit);
                }
            }
        }
        lines
    }

    fn letter(&self, letter: Option<char>) -> Span<'static> {
        let style = Style::default().fg(self.theme.accent);
        let letter = letter.map_or(' ', |c| c.to_ascii_uppercase());
        Span::styled(letter.to_string(), style.add_modifier(Modifier::BOLD))
    }

    fn dots(
        &self,
        rest: &[(Standing, &Child<'_>)],
        letter: Option<char>,
        picked: Option<usize>,
    ) -> Vec<Line<'static>> {
        let mut rows: Vec<Vec<Span<'static>>> = vec![Vec::new()];
        let mut used = 0_usize;
        for (index, (standing, _)) in rest.iter().enumerate() {
            let opens = index % 10 == 0;
            let gap = usize::from(used > 0 && opens);
            let group = rest.len().saturating_sub(index).min(10);
            let needs = if opens { gap.saturating_add(group) } else { 1 };
            if used.saturating_add(needs) > self.wide() && used > 0 {
                rows.push(Vec::new());
                used = 0;
            }
            let Some(row) = rows.last_mut() else { continue };
            if used > 0 && gap == 1 {
                row.push(Span::raw(" "));
                used = used.saturating_add(1);
            }
            let mut dot = mark(*standing, self.theme);
            if picked == Some(index) {
                dot.style = dot.style.add_modifier(Modifier::REVERSED);
            }
            row.push(dot);
            used = used.saturating_add(1);
        }
        let count = format!("{} more", rest.len());
        let mut count = Some(Span::styled(count, self.theme.quiet_style()));
        let mut letter = letter;
        let rows = rows.into_iter().map(|row| {
            let time = count.take().map_or_else(Vec::new, |count| vec![count]);
            let lead = letter
                .take()
                .map_or_else(Vec::new, |c| vec![self.letter(Some(c))]);
            self.row(vec![lead, row, time])
        });
        rows.collect()
    }
}

/// The line over the table: how many, what needs the reader as filled chips, and the clock.
/// A narrow screen drops the calm counts first, then the chips.
fn headline(
    children: &[&Child<'_>],
    standings: &[Standing],
    width: usize,
    theme: &Theme,
    step: Option<&(usize, String)>,
    close_hovered: bool,
) -> (Line<'static>, Option<Range<usize>>) {
    let count = |standing: Standing| standings.iter().filter(|s| **s == standing).count();
    let mut chips: Vec<Span<'static>> = Vec::new();
    for standing in [Standing::Asks, Standing::Failed, Standing::Stuck] {
        let n = count(standing);
        if n > 0 {
            let chip = Style::default().fg(Color::Black).bg(tone(standing, theme));
            let words = format!(" {} {n} ", standing.word());
            chips.push(Span::styled(words, chip.add_modifier(Modifier::BOLD)));
            chips.push(Span::raw(" "));
        }
    }
    let ended_all = standings
        .iter()
        .all(|s| matches!(s, Standing::Done | Standing::Failed));
    let working = count(Standing::Working).saturating_add(count(Standing::Starting));
    let calm = [("Working", working), ("Done", count(Standing::Done))];
    let calm = calm.iter().filter(|(_, n)| *n > 0);
    let mut calm: Vec<String> = calm.map(|(word, n)| format!("{word} {n}")).collect();
    if ended_all {
        let tokens = children.iter().map(|c| c.cell.tokens);
        let tokens = tokens.fold(0_u64, u64::saturating_add);
        calm.push(format!("{} tokens", crate::status::fmt_tokens(tokens)));
        let cost: f64 = children.iter().filter_map(|c| c.cell.cost).sum();
        if cost > 0.0 {
            calm.push(yi_types::message::fmt_cost(cost, false));
        }
    }
    let finished: Vec<&Child<'_>> = children
        .iter()
        .copied()
        .zip(standings.iter())
        .filter(|(child, standing)| {
            matches!(standing, Standing::Done | Standing::Failed) && child.leaves_in.is_some()
        })
        .map(|(child, _)| child)
        .collect();
    let any_finished = !finished.is_empty();
    let next = finished
        .iter()
        .filter(|child| !child.held)
        .filter_map(|child| child.leaves_in)
        .min();
    let held = finished.iter().any(|child| child.held);
    if let Some(left) = next {
        let secs = left
            .as_secs()
            .saturating_add(u64::from(left.subsec_nanos() > 0));
        calm.push(if ended_all {
            format!("leaves in {secs}s")
        } else {
            format!("next leaves in {secs}s")
        });
    } else if held {
        calm.push("held".to_owned());
    }
    let clock = children.iter().map(|c| c.elapsed_ms).max().unwrap_or(0);
    let clock = format!("{:>TIME$}", elapsed_label(clock));
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let mut spans = match step {
        Some((number, name)) => vec![
            Span::styled(format!("  {number}  "), bold.fg(theme.accent)),
            Span::styled(clip(name, width / 2), bold.fg(theme.text)),
        ],
        None => {
            let title = format!("  {} Agents", children.len());
            vec![Span::styled(title, bold.fg(theme.text))]
        }
    };
    let reserve = usize::from(any_finished).saturating_mul(2);
    let room = width
        .saturating_sub(4)
        .saturating_sub(width_of(&spans))
        .saturating_sub(reserve);
    let quiet = theme.quiet_style();
    let full = Span::styled(format!(" {}  {clock}", calm.join(" · ")), quiet);
    let mut right = chips.clone();
    right.push(full);
    if width_of(&right) > room {
        right = chips;
        right.push(Span::styled(format!(" {clock}"), quiet));
    }
    if width_of(&right) > room {
        right = vec![Span::styled(clock, quiet)];
    }
    let gap = room.saturating_sub(width_of(&right));
    spans.push(Span::raw(" ".repeat(gap)));
    spans.extend(right);
    let mut close = None;
    if any_finished {
        spans.push(Span::raw(" "));
        let col = width_of(&spans);
        let style = if close_hovered {
            Style::default().fg(theme.error)
        } else {
            quiet
        };
        spans.push(Span::styled("✕".to_owned(), style));
        close = Some(col..col.saturating_add(1));
    }
    (Line::from(spans), close)
}

/// The cursor agent mode holds: its place in the table's own order, and the name filter.
pub struct Pick<'a> {
    pub at: usize,
    pub filter: &'a str,
}

/// What a live table carries beyond its children.
#[derive(Default)]
pub struct Over<'a> {
    pub pick: Option<Pick<'a>>,
    /// The plan as a row of phases, drawn above the table.
    pub chain: Option<Line<'static>>,
    /// The step every listed child works for: its number in the list and its name.
    pub step: Option<(usize, String)>,
    /// The child row the pointer is over: tinted so the row answers the mouse.
    pub hover: Option<String>,
    pub close_hovered: bool,
}

#[derive(Default)]
pub struct RosterHits {
    pub rows: Vec<(usize, String)>,
    pub close: Option<(usize, Range<usize>)>,
}

/// The children a table lists, as indexes in the order it draws them, and how many get a row.
pub fn order(children: &[Child<'_>], filter: &str) -> (Vec<usize>, usize) {
    let wanted = filter.to_lowercase();
    let named = |child: &Child<'_>| sentence(&child.cell.description).to_lowercase();
    let kept = children.iter().enumerate();
    let kept = kept.filter(|(_, child)| wanted.is_empty() || named(child).contains(&wanted));
    let kept: Vec<usize> = kept.map(|(index, _)| index).collect();
    let standing = |index: &usize| children.get(*index).map(|c| Standing::of(&c.facts()));
    let standings: Vec<Standing> = kept.iter().filter_map(standing).collect();
    let (rows, marks) = split(&standings);
    let listed = rows.iter().chain(&marks);
    (
        listed.filter_map(|at| kept.get(*at).copied()).collect(),
        rows.len(),
    )
}

/// Every live child as one block: a single child is a plain row, more are a framed table.
/// Invariant: a block leads and trails one blank row, as the cards beside it do.
pub fn lines(children: &[Child<'_>], width: usize, theme: &Theme) -> Vec<Line<'static>> {
    lines_with(children, width, theme, &Over::default()).0
}

/// [`lines`] in agent mode: a jump letter a row, the cursor's row lit, the filter applied; and
/// for each child row drawn, where it starts and the child it stands for.
pub fn lines_with(
    children: &[Child<'_>],
    width: usize,
    theme: &Theme,
    over: &Over<'_>,
) -> (Vec<Line<'static>>, RosterHits) {
    if children.is_empty() {
        return (Vec::new(), RosterHits::default());
    }
    let pick = over.pick.as_ref();
    let (order, row_count) = order(children, pick.map_or("", |pick| pick.filter));
    let listed: Vec<&Child<'_>> = order.iter().filter_map(|at| children.get(*at)).collect();
    let quiet = theme.quiet_style();
    if listed.is_empty() {
        let none = Span::styled("  No agent has that name", quiet);
        return (
            vec![Line::default(), Line::from(none), Line::default()],
            RosterHits::default(),
        );
    }
    let fixed = MARK.saturating_add(STATE).saturating_add(TIME);
    let standings: Vec<Standing> = listed.iter().map(|c| Standing::of(&c.facts())).collect();
    let has_finished = listed.iter().any(|child| child.leaves_in.is_some());
    let room = width
        .saturating_sub(fixed.saturating_add(CHROME).saturating_add(1))
        .saturating_sub(usize::from(has_finished).saturating_mul(2));
    let name = room.saturating_sub(MIN_NOW).clamp(MIN_NAME, NAME);
    let framed = listed.len() > 1;
    let grid = Grid {
        name,
        now: room.saturating_sub(name).max(MIN_NAME),
        framed,
        theme,
    };
    let ended = standings
        .iter()
        .all(|s| matches!(s, Standing::Done | Standing::Failed));
    let letter = |at: usize| pick.and_then(|_| crate::pick::LETTERS.chars().nth(at));
    let mut out = vec![Line::default()];
    let mut close = None;
    if let Some(chain) = &over.chain {
        out.extend([chain.clone(), Line::default()]);
    }
    if framed {
        let close_line = out.len();
        let (line, close_range) = headline(
            &listed,
            &standings,
            width,
            theme,
            over.step.as_ref(),
            over.close_hovered,
        );
        out.push(line);
        if let Some(range) = close_range {
            close = Some((close_line, range));
        }
        out.push(grid.rule(('┌', '┐'), ['┬'; 4]));
        let head = [
            "",
            "Name",
            "State",
            if ended { "Result" } else { "Now" },
            "Time",
        ];
        out.push(grid.row(head.map(|word| vec![Span::styled(word, quiet)]).to_vec()));
        out.push(grid.rule(('├', '┤'), ['┼'; 4]));
    }
    let mut rows: Vec<(usize, String)> = Vec::new();
    for (at, child) in listed.iter().take(row_count).enumerate() {
        let hovered = over.hover.as_deref() == Some(child.cell.child_id.as_str());
        rows.push((out.len(), child.cell.child_id.clone()));
        out.extend(grid.child(
            child,
            letter(at),
            pick.is_some_and(|pick| pick.at == at),
            hovered,
        ));
    }
    if !framed
        && has_finished
        && let Some(line) = out.last_mut()
    {
        line.spans.push(Span::raw(" "));
        let col = width_of(&line.spans);
        let style = if over.close_hovered {
            Style::default().fg(theme.error)
        } else {
            quiet
        };
        line.spans.push(Span::styled("✕".to_owned(), style));
        close = Some((out.len().saturating_sub(1), col..col.saturating_add(1)));
    }
    let rest = standings.iter().copied().zip(listed.iter().copied());
    let rest: Vec<(Standing, &Child<'_>)> = rest.skip(row_count).collect();
    let dot = pick.and_then(|pick| pick.at.checked_sub(row_count));
    if !rest.is_empty() {
        if framed {
            out.push(grid.rule(('├', '┤'), ['┼', '┴', '┴', '┼']));
        }
        out.extend(grid.dots(&rest, letter(row_count), dot));
    }
    if framed {
        let joints = if rest.is_empty() {
            ['┴'; 4]
        } else {
            ['┴', '─', '─', '┴']
        };
        out.push(grid.rule(('└', '┘'), joints));
    }
    if let Some((standing, child)) = dot.and_then(|at| rest.get(at)) {
        let facts = child.facts();
        let name = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
        out.push(Line::from(vec![
            Span::raw("  "),
            mark(*standing, theme),
            Span::styled(format!(" {}  ", sentence(facts.name)), name),
            Span::styled(clip(&facts.now(), grid.now), quiet),
        ]));
    }
    if pick.is_none() && standings.contains(&Standing::Asks) {
        out.push(Line::from(Span::styled(format!("  {REPLY_HINT}"), quiet)));
    }
    out.push(Line::default());
    (out, RosterHits { rows, close })
}
