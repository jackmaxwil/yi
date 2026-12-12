//! The plan panel above the composer: a row a group, so a long plan keeps its shape, with the
//! step in hand and any trouble on it spelled out under its group.

use std::collections::HashSet;
use std::time::Duration;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;
use yi_runtime::todo::mirror;
use yi_types::plan::doc::{BlockedOn, Todo, TodoLabel, TodoState, TodoStateName};
use yi_types::plan_row::{Change, Standing};
use yi_types::todo::{TodoId, TodoList};

use crate::colors::Theme;
use crate::planrow::{chip, fit, loud_tone, options_rows, place, right, sub, width_of};

const MARK: usize = 2;
const NAME: usize = 4;
const NAME_MAX: usize = 18;
/// Past this many steps the beads would crowd the name they sit beside, so the count stands alone.
const BEADS_MAX: usize = 16;
const LATER_SHOWN: usize = 2;
/// At most this many dropped steps are drawn at once; the count row carries the rest.
const DROPS_SHOWN: usize = 2;
/// How long a drop keeps its rows: a bulk drop is the model closing steps, not news to the
/// person, so the panel gives the place back on its own.
pub const DROPS_FOR: Duration = Duration::from_secs(5);

/// What the panel owes a dropped step: its rows while the drop is news, one count once the
/// window is out.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum Drops {
    #[default]
    Fresh,
    Closed,
    Selected(HashSet<DropKey>),
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum DropKey {
    Id(TodoId),
    Label(TodoLabel),
}

impl From<&Todo> for DropKey {
    fn from(item: &Todo) -> Self {
        item.id
            .clone()
            .map_or_else(|| Self::Label(item.label.clone()), Self::Id)
    }
}

pub fn drops_state(age: Option<Duration>) -> Drops {
    match age {
        Some(age) if age < DROPS_FOR => Drops::Fresh,
        _ => Drops::Closed,
    }
}

struct Group<'a> {
    name: String,
    rows: Vec<&'a Todo>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stand {
    Finished,
    InHand,
    Later,
}

fn dropped(item: &Todo) -> bool {
    matches!(item.state, TodoState::Abandoned)
}

fn done(item: &Todo) -> bool {
    matches!(item.state, TodoState::Done { .. })
}

fn humanised(name: &str) -> String {
    let slug = name.contains('-')
        && (name.chars()).all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !slug {
        return name.to_owned();
    }
    crate::cell::label(&name.replace('-', " "))
}

fn rows(phase: &yi_types::todo::TodoPhase) -> Vec<&Todo> {
    (phase.items.iter())
        .flat_map(|item| std::iter::once(item).chain(item.children.iter()))
        .collect()
}

fn groups(list: &TodoList) -> Vec<Group<'_>> {
    (list.phases.iter())
        .map(|phase| Group {
            name: humanised(phase.name.as_str()),
            rows: rows(phase),
        })
        .filter(|group| !group.rows.is_empty())
        .collect()
}

fn stands(groups: &[Group<'_>]) -> Vec<Stand> {
    let finished = |g: &Group<'_>| g.rows.iter().all(|item| done(item) || dropped(item));
    let busy = |g: &Group<'_>| {
        (g.rows.iter()).any(|item| {
            matches!(
                item.state,
                TodoState::Running { .. } | TodoState::Blocked { .. }
            )
        })
    };
    let first = groups.iter().position(|g| !finished(g));
    (groups.iter().enumerate())
        .map(
            |(at, g)| match (finished(g), busy(g) || Some(at) == first) {
                (true, _) => Stand::Finished,
                (false, true) => Stand::InHand,
                (false, false) => Stand::Later,
            },
        )
        .collect()
}

fn asks(item: &Todo) -> Option<&str> {
    match &item.state {
        TodoState::Blocked {
            on: BlockedOn::User,
            note,
        } => Some(note.as_str()),
        _ => None,
    }
}

/// The refusal still standing on `item`: the same step, in the state the refusal left it.
fn refused<'a>(item: &Todo, refusal: Option<&'a Change>) -> Option<&'a Change> {
    refusal.filter(|change| {
        change.label.as_str() == item.label.as_str()
            && change.to == TodoStateName::of(&item.state)
            && change.standing() == Standing::Refused
    })
}

/// The step a group is on: a question to the user first, then a refused move, then running.
fn in_hand<'a>(rows: &[&'a Todo], refusal: Option<&Change>) -> Option<&'a Todo> {
    let first = |test: &dyn Fn(&Todo) -> bool| rows.iter().copied().find(|item| test(item));
    first(&|item| asks(item).is_some())
        .or_else(|| first(&|item| refused(item, refusal).is_some()))
        .or_else(|| first(&|item| matches!(item.state, TodoState::Running { .. })))
        .or_else(|| first(&|item| matches!(item.state, TodoState::Blocked { .. })))
}

fn beads(rows: &[&Todo], theme: &Theme) -> Vec<Span<'static>> {
    let shown: Vec<&&Todo> = rows.iter().filter(|item| !dropped(item)).collect();
    if shown.len() > BEADS_MAX {
        return Vec::new();
    }
    let bead = |item: &Todo| match item.state {
        TodoState::Done { .. } => Span::styled("●", Style::default().fg(theme.success)),
        TodoState::Running { .. } | TodoState::Blocked { .. } => {
            Span::styled("◉", Style::default().fg(theme.accent))
        }
        _ => Span::styled("○", theme.quiet_style()),
    };
    // Incident: the engine lists a row a call named first, so beads in list order read ◉●○○○.
    let rank = |item: &&&Todo| match item.state {
        TodoState::Done { .. } => 0_u8,
        TodoState::Running { .. } | TodoState::Blocked { .. } => 1,
        _ => 2,
    };
    let mut shown = shown;
    shown.sort_by_key(rank);
    shown.into_iter().map(|item| bead(item)).collect()
}

fn tally<'a>(rows: impl IntoIterator<Item = &'a Todo>) -> (usize, usize) {
    rows.into_iter()
        .filter(|item| !dropped(item))
        .fold((0, 0), |(d, t), item| {
            (
                d.saturating_add(usize::from(done(item))),
                t.saturating_add(1),
            )
        })
}

fn step_spans(
    item: &Todo,
    refusal: Option<&Change>,
    arrow: bool,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let strong = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
    let mut spans = Vec::new();
    if asks(item).is_some() {
        spans.extend([
            chip("? Needs you", loud_tone(Standing::Asks, theme)),
            Span::raw(" "),
        ]);
    } else if let Some(change) = refused(item, refusal) {
        let words = format!("✕ {}", change.verb());
        spans.extend([
            chip(&words, loud_tone(Standing::Refused, theme)),
            Span::raw(" "),
        ]);
    } else if arrow && matches!(item.state, TodoState::Running { .. }) {
        spans.push(Span::styled(
            "▶ ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ));
    }
    spans.push(Span::styled(item.label.as_str().to_owned(), strong));
    spans
}

/// The step goes on the row when it fits whole, three blanks after it, else on rows of its own
/// hung at `hang`; a chip's own blank counts as one of the three, so its mark keeps the column.
fn attach(
    row: &mut Vec<Span<'static>>,
    step: Vec<Span<'static>>,
    hang: usize,
    width: usize,
) -> Vec<Line<'static>> {
    let chip = step.first().is_some_and(|span| span.style.bg.is_some());
    let gap = if chip { 2 } else { 3 };
    if width_of(row)
        .saturating_add(gap)
        .saturating_add(width_of(&step))
        <= width
    {
        row.push(Span::raw(" ".repeat(gap)));
        row.extend(step);
        return Vec::new();
    }
    sub(step, hang.saturating_sub(usize::from(chip)), width)
}

fn trouble(
    item: &Todo,
    refusal: Option<&Change>,
    width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let text = Style::default().fg(theme.text);
    let mut out = Vec::new();
    if let Some(question) = asks(item).filter(|q| !q.is_empty() && *q != item.label.as_str()) {
        out.extend(sub(
            vec![Span::styled(question.to_owned(), text)],
            NAME,
            width,
        ));
    }
    if asks(item).is_some() {
        let options = item
            .ask
            .as_ref()
            .map(|ask| ask.options.as_slice())
            .unwrap_or_default();
        let bold = text.add_modifier(Modifier::BOLD);
        let numbered = |(n, option): (usize, &yi_types::plan::ask::AskOption)| {
            format!("{n} {}", option.label.as_str())
        };
        // An option that carries a preview gets a row of its own: its first line and what it hides.
        if options.iter().any(|option| option.preview.is_some()) {
            for (n, option) in (1_usize..).zip(options) {
                let mut row = vec![Span::styled(numbered((n, option)), bold)];
                if let Some(preview) = option.preview.as_deref() {
                    let first = preview.lines().next().unwrap_or_default();
                    let said = match preview.lines().count().saturating_sub(1) {
                        0 => format!(" · {first}"),
                        more => format!(" · {first} (+{more} lines)"),
                    };
                    row.push(Span::styled(said, theme.quiet_style()));
                }
                out.extend(sub(row, NAME, width));
            }
        } else {
            let options: Vec<String> = (1_usize..).zip(options).map(numbered).collect();
            out.extend(options_rows(&options, NAME, width, bold));
        }
    } else if let Some(change) = refused(item, refusal) {
        let said = change
            .refused
            .as_ref()
            .map(|no| no.sentence())
            .unwrap_or_default();
        out.extend(sub(vec![Span::styled(said, text)], NAME, width));
    }
    out
}

fn drops(rows: &[&Todo], state: &Drops, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let quiet = theme.quiet_style();
    let gone: Vec<&Todo> = (rows.iter().copied()).filter(|row| dropped(row)).collect();
    let total = gone.len();
    if total == 0 {
        return Vec::new();
    }
    let fresh: Vec<&Todo> = gone
        .into_iter()
        .filter(|item| match state {
            Drops::Fresh => true,
            Drops::Closed => false,
            Drops::Selected(keys) => keys.contains(&DropKey::from(*item)),
        })
        .collect();
    let shown = fresh.len().min(DROPS_SHOWN);
    let mut out = Vec::new();
    for gone in fresh.iter().take(shown) {
        let mut row = Vec::new();
        place(&mut row, MARK, [Span::styled("–", quiet)]);
        place(
            &mut row,
            NAME,
            [Span::styled("Dropped", quiet.add_modifier(Modifier::BOLD))],
        );
        row.push(Span::styled(format!("  {}", gone.label.as_str()), quiet));
        out.extend(fit(row, width, NAME));
        let why = gone.note.as_ref().filter(|_| !gone.is_cut());
        if let Some(why) = why {
            out.extend(sub(
                vec![Span::styled(why.as_str().to_owned(), quiet)],
                NAME,
                width,
            ));
        }
    }
    if shown < total {
        let cap = if fresh.len() > DROPS_SHOWN {
            format!("drops cap {DROPS_SHOWN}")
        } else {
            format!("closed after {}s", DROPS_FOR.as_secs())
        };
        out.extend(sub(
            vec![Span::styled(
                format!("[…] {shown} of {total} dropped · {cap} · /plantree"),
                quiet,
            )],
            NAME,
            width,
        ));
    }
    out
}

pub fn lines(
    list: &TodoList,
    refusal: Option<&Change>,
    width: usize,
    theme: &Theme,
    state: Drops,
) -> Vec<Line<'static>> {
    let progress = list.progress();
    if progress.open.saturating_add(progress.blocked) == 0 {
        return Vec::new();
    }
    let groups = groups(list);
    // Incident: a session whose plan id no longer reads marked no row as the plan's: 0 of 0 done.
    let mirrored = mirror::plan_of(list).is_some()
        && list.items().any(|item| mirror::row_plan(item).is_some());
    let counted = list
        .items()
        .filter(|item| !mirrored || mirror::row_plan(item).is_some());
    let (done_rows, total) = tally(counted);
    let strong = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
    let quiet = theme.quiet_style();
    let mut head = vec![
        Span::raw(" "),
        Span::styled("Plan", strong),
        Span::styled(format!("  {done_rows} of {total} done"), quiet),
    ];
    if let [group] = groups.as_slice() {
        return single(head, group, refusal, width, theme, state);
    }
    let stands = stands(&groups);
    let mut out = fit(std::mem::take(&mut head), width, NAME);
    let with = |stand: Stand| (groups.iter().zip(&stands)).filter(move |(_, s)| **s == stand);
    let finished: Vec<&Group<'_>> = with(Stand::Finished).map(|(g, _)| g).collect();
    if !finished.is_empty() {
        let count = finished
            .iter()
            .flat_map(|g| g.rows.iter())
            .filter(|i| done(i))
            .count();
        out.push(folded(&finished, count, width, theme));
    }
    let later: Vec<&Group<'_>> = with(Stand::Later).map(|(g, _)| g).collect();
    let hand: Vec<&Group<'_>> = with(Stand::InHand).map(|(g, _)| g).collect();
    let shown = hand.iter().chain(later.iter().take(LATER_SHOWN));
    let column = shown
        .map(|g| g.name.width())
        .max()
        .unwrap_or(0)
        .min(NAME_MAX);
    for group in hand {
        let mut row = Vec::new();
        let mark = Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD);
        place(&mut row, MARK, [Span::styled("▶", mark)]);
        place(&mut row, NAME, [Span::styled(group.name.clone(), strong)]);
        let (d, t) = tally(group.rows.iter().copied());
        place(
            &mut row,
            column.saturating_add(NAME + 2),
            beads(&group.rows, theme),
        );
        row.push(Span::styled(format!("  {d} of {t}"), quiet));
        let item = in_hand(&group.rows, refusal);
        let step = item.map(|item| step_spans(item, refusal, false, theme));
        let under = step
            .map(|step| attach(&mut row, step, NAME, width))
            .unwrap_or_default();
        out.extend(fit(row, width, NAME));
        out.extend(under);
        if let Some(item) = item {
            out.extend(trouble(item, refusal, width, theme));
        }
        out.extend(drops(&group.rows, &state, width, theme));
    }
    for group in later.iter().take(LATER_SHOWN) {
        let mut row = Vec::new();
        place(&mut row, MARK, [Span::styled("○", quiet)]);
        place(&mut row, NAME, [Span::styled(group.name.clone(), quiet)]);
        let beads = beads(&group.rows, theme)
            .into_iter()
            .map(|s| s.style(quiet));
        place(&mut row, column.saturating_add(NAME + 2), beads);
        let (d, t) = tally(group.rows.iter().copied());
        row.push(Span::styled(format!("  {d} of {t}"), quiet));
        out.extend(fit(row, width, NAME));
    }
    let more = later.len().saturating_sub(LATER_SHOWN);
    if more > 0 {
        let said = crate::cell::count_label(more, "more group");
        out.extend(sub(vec![Span::styled(said, quiet)], NAME, width));
    }
    out
}

fn folded(groups: &[&Group<'_>], count: usize, width: usize, theme: &Theme) -> Line<'static> {
    let quiet = theme.quiet_style();
    let note = vec![Span::styled(format!("{count} finished"), quiet)];
    let room = width.saturating_sub(width_of(&note).saturating_add(NAME + 2));
    let mut said = String::new();
    for (at, group) in groups.iter().enumerate() {
        let rest = groups.len().saturating_sub(at);
        let next = match said.is_empty() {
            true => group.name.clone(),
            false => format!("{said} · {}", group.name),
        };
        let tail = if rest > 1 {
            format!(" +{}", rest.saturating_sub(1)).width()
        } else {
            0
        };
        if next.width().saturating_add(tail) > room {
            said = match said.is_empty() {
                true => format!("+{rest}"),
                false => format!("{said} +{rest}"),
            };
            break;
        }
        said = next;
    }
    let mut row = Vec::new();
    place(
        &mut row,
        MARK,
        [Span::styled("✓", Style::default().fg(theme.success))],
    );
    place(&mut row, NAME, [Span::styled(said, quiet)]);
    let _ = right(&mut row, note, width);
    Line::from(row)
}

fn single(
    mut head: Vec<Span<'static>>,
    group: &Group<'_>,
    refusal: Option<&Change>,
    width: usize,
    theme: &Theme,
    state: Drops,
) -> Vec<Line<'static>> {
    let quiet = theme.quiet_style();
    let beads = beads(&group.rows, theme);
    if !beads.is_empty() {
        head.push(Span::raw("  "));
        head.extend(beads);
    }
    let item = in_hand(&group.rows, refusal);
    let mut under = Vec::new();
    if let Some(item) = item {
        under = attach(
            &mut head,
            step_spans(item, refusal, true, theme),
            NAME,
            width,
        );
        let at = group.rows.iter().position(|row| std::ptr::eq(*row, item));
        let later = group
            .rows
            .iter()
            .skip(at.map_or(0, |at| at.saturating_add(1)));
        let next = later
            .into_iter()
            .find(|row| matches!(row.state, TodoState::Pending));
        if let (Some(next), true) = (next, under.is_empty()) {
            let said = vec![
                Span::styled("   next  ", quiet),
                Span::styled(next.label.as_str().to_owned(), quiet),
            ];
            if width_of(&head).saturating_add(width_of(&said)) <= width {
                head.extend(said);
            }
        }
    }
    let mut out = fit(head, width, NAME);
    out.extend(under);
    if let Some(item) = item {
        out.extend(trouble(item, refusal, width, theme));
    }
    out.extend(drops(&group.rows, &state, width, theme));
    out
}
