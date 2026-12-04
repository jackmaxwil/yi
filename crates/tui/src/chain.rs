use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;
use yi_types::plan::doc::{Todo, TodoState};
use yi_types::status_mark::StatusMark;
use yi_types::todo::TodoList;

use crate::colors::Theme;
use crate::popup::clip;

const NAME: usize = 18;
const LINK: &str = " ━━ ";
/// Room kept for the two counts of phases a narrow screen leaves out, `+12 ━━ ` each side.
const HIDDEN: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    Done,
    Running,
    Waiting,
}

struct Node {
    text: String,
    at: At,
}

/// Invariant: a todo list keeps its phases in order and records no other edge between them,
/// so the plan is drawn as a chain, never a fork the data cannot back.
fn nodes(list: &TodoList) -> Vec<Node> {
    let closed = |todo: &&Todo| matches!(todo.state, TodoState::Done { .. } | TodoState::Abandoned);
    let active = |todo: &Todo| {
        matches!(
            todo.state,
            TodoState::Running { .. } | TodoState::Blocked { .. }
        )
    };
    let node = |phase: &yi_types::todo::TodoPhase| {
        let total = phase.items.len();
        let done = phase.items.iter().filter(closed).count();
        let at = match () {
            () if total > 0 && done == total => At::Done,
            () if phase.items.iter().any(active) => At::Running,
            () => At::Waiting,
        };
        let text = format!("{} {done}/{total}", clip(phase.name.as_str(), NAME));
        Node { text, at }
    };
    list.phases.iter().map(node).collect()
}

fn cost(node: &Node) -> usize {
    UnicodeWidthStr::width(node.text.as_str()).saturating_add(2)
}

/// The plan as one row of phases, the running one lit; `None` for a list with a single phase.
/// A screen too narrow for every phase keeps the ones round the running phase and counts the rest.
pub fn line(list: &TodoList, width: usize, theme: &Theme) -> Option<Line<'static>> {
    let nodes = nodes(list);
    if nodes.len() < 2 {
        return None;
    }
    let last = nodes.len().saturating_sub(1);
    let running = nodes.iter().position(|node| node.at == At::Running);
    let waiting = nodes.iter().position(|node| node.at == At::Waiting);
    let lit = running.or(waiting).unwrap_or(last);
    let link = UnicodeWidthStr::width(LINK);
    let whole = nodes.iter().map(cost).fold(0, usize::saturating_add);
    let whole = whole.saturating_add(link.saturating_mul(last));
    let room = width.saturating_sub(4);
    let room = if whole <= room {
        room
    } else {
        room.saturating_sub(HIDDEN)
    };
    let (mut lo, mut hi) = (lit, lit);
    let mut used = nodes.get(lit).map_or(0, cost);
    loop {
        let fits = |at: usize, used: usize| {
            let more = nodes.get(at).map_or(0, cost).saturating_add(link);
            (used.saturating_add(more) <= room).then(|| used.saturating_add(more))
        };
        let right = (hi < last)
            .then(|| fits(hi.saturating_add(1), used))
            .flatten();
        if let Some(now) = right {
            (hi, used) = (hi.saturating_add(1), now);
        }
        let left = (lo > 0).then(|| fits(lo.saturating_sub(1), used)).flatten();
        if let Some(now) = left {
            (lo, used) = (lo.saturating_sub(1), now);
        }
        if right.is_none() && left.is_none() {
            break;
        }
    }
    let quiet = theme.quiet_style();
    let dim = theme.dim_style();
    let mut spans = vec![Span::raw("  ")];
    if lo > 0 {
        spans.push(Span::styled(format!("+{lo}"), quiet));
        spans.push(Span::styled(LINK, dim));
    }
    let shown = nodes
        .iter()
        .enumerate()
        .skip(lo)
        .take(hi.saturating_sub(lo).saturating_add(1));
    for (at, node) in shown {
        if at > lo {
            spans.push(Span::styled(LINK, dim));
        }
        let lit = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
        let (mark, tone, words) = match node.at {
            At::Done => (StatusMark::DoneUnseen, theme.success, quiet),
            At::Running => (StatusMark::Working, theme.accent, lit),
            At::Waiting => (StatusMark::Idle, theme.muted, quiet),
        };
        let tone = Style::default().fg(tone).add_modifier(Modifier::BOLD);
        spans.push(Span::styled(format!("{} ", mark.glyph()), tone));
        spans.push(Span::styled(
            clip(&node.text, room.saturating_sub(2)),
            words,
        ));
    }
    if hi < last {
        spans.push(Span::styled(LINK, dim));
        spans.push(Span::styled(format!("+{}", last.saturating_sub(hi)), quiet));
    }
    Some(Line::from(spans))
}
