//! The plan panel above the composer: a row a group, so a long plan keeps its shape, with the
//! step in hand and any trouble on it spelled out under its group.

use rune::{Cursor, El, TextStyle, col, el, row, text};
use yd_core::ids::PaneId;
use yd_core::reduce::threads::Thread;
use yd_core::reduce::todos::{
    BlockedOn, Change, Group, PlanCall, Standing, Todo, TodoLabel, TodoState, TodoStateName, done,
};
use yd_core::row::Dot;
use yd_core::tokens::Tokens;
use yd_ui::kit::status::dot;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::theme::scale::{line_hit, zoom};
use yd_ui::win::Win;

use super::BEADS_MAX;
use super::rows::{BOLD, chip, options, state_mark};
use crate::chat::pane::chat_mut;

const LATER_SHOWN: usize = 2;
/// Where the lines under a group start: under its name.
const HANG: f32 = 20.0;
const NAME_MAX: f32 = 180.0;
const GAP: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stand {
    Finished,
    InHand,
    Later,
}

fn stands(groups: &[Group<'_>]) -> Vec<Stand> {
    let finished = |g: &Group<'_>| g.rows.iter().all(|item| done(item));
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

/// The last plan call's refusal; a call that refuses nothing forgets it.
pub fn refusal(thread: &Thread) -> Option<Change> {
    let calls = (thread.transcript.tools.values()).filter(|call| call.name == "plan");
    let last = calls.filter_map(|call| Some((call.started, PlanCall::read(&call.details)?)));
    let (_, record) = last.max_by_key(|(started, _)| *started)?;
    record
        .changes
        .into_iter()
        .find(|change| change.refused.is_some())
}

fn tally<'a>(rows: impl IntoIterator<Item = &'a Todo>) -> (usize, usize) {
    rows.into_iter().fold((0, 0), |(d, t), item| {
        (
            d.saturating_add(usize::from(done(item))),
            t.saturating_add(1),
        )
    })
}

/// A bead a step, finished first: the engine lists a row a call named first, so beads in list
/// order read ◉●○○○.
fn beads(tokens: &Tokens, key: &str, rows: &[&Todo], quiet: bool) -> Option<El> {
    if rows.len() > BEADS_MAX || rows.is_empty() {
        return None;
    }
    let mut shown: Vec<&&Todo> = rows.iter().collect();
    let rank = |item: &&&Todo| match item.state {
        TodoState::Done { .. } => 0_u8,
        TodoState::Running { .. } | TodoState::Blocked { .. } => 1,
        _ => 2,
    };
    shown.sort_by_key(rank);
    let bead = |item: &&&Todo| match (rank(item), quiet) {
        (0, false) => dot(tokens, Dot::Done),
        (1, false) => dot(tokens, Dot::Work),
        (0 | 1, true) => dot(tokens, Dot::Idle),
        _ => el()
            .size(7.0, 7.0)
            .radius(3.5)
            .border(1.2, colour(tokens.faint)),
    };
    let beads = shown.iter().map(bead);
    Some(
        row()
            .key(format!("{key}.beads"))
            .gap(3.0)
            .center_y()
            .children(beads),
    )
}

fn width(words: &str, style: TextStyle) -> f32 {
    rune::text::measure(words, &[], style, None).0
}

/// The step in hand: a chip for a question or a refusal, the running mark, and its title.
fn step(
    tokens: &Tokens,
    key: &str,
    item: &Todo,
    refusal: Option<&Change>,
    arrow: bool,
) -> (El, f32) {
    let title = item.label.as_str();
    let lead = if asks(item).is_some() {
        Some((
            chip(tokens, format!("{key}.chip"), Standing::Asks, "Needs you"),
            width("Needs you", BOLD) + 22.0,
        ))
    } else if let Some(change) = refused(item, refusal) {
        let words = change.verb();
        Some((
            chip(tokens, format!("{key}.chip"), Standing::Refused, words),
            width(words, BOLD) + 22.0,
        ))
    } else if arrow && matches!(item.state, TodoState::Running { .. }) {
        Some((state_mark(tokens, &TodoStateName::Running), 14.0))
    } else {
        None
    };
    let room = lead.as_ref().map_or(0.0, |(_, w)| w + 6.0) + width(title, BOLD);
    let named = text(title.to_owned())
        .key(format!("{key}.step"))
        .font(BOLD)
        .color(colour(tokens.fg));
    let mut out = row().gap(6.0).center_y().min_w(0.0).shrink();
    if let Some((lead, _)) = lead {
        out = out.child(lead);
    }
    (out.child(named.wrap().min_w(0.0).shrink()), room)
}

/// Under the group in hand: its question and options, else the refusal standing on its step.
fn trouble(
    tokens: &Tokens,
    key: &str,
    pane: Option<PaneId>,
    item: &Todo,
    refusal: Option<&Change>,
) -> Vec<El> {
    let words = |part: &str, said: String, ink| {
        let said = text(said)
            .key(format!("{key}.{part}"))
            .font(BODY)
            .color(colour(ink))
            .wrap();
        row().w_full().pl(HANG).child(said.grow(1.0).min_w(0.0))
    };
    let mut out = Vec::new();
    if let Some(question) = asks(item) {
        if !question.is_empty() && question != item.label.as_str() {
            out.push(words("question", question.to_owned(), tokens.fg));
        }
        let labels: Vec<TodoLabel> = (item.ask.iter())
            .flat_map(|ask| &ask.options)
            .map(|option| option.label.clone())
            .collect();
        out.extend(options(tokens, key, pane, &labels, HANG));
    } else if let Some(change) = refused(item, refusal) {
        let said = change
            .refused
            .as_ref()
            .map(|no| no.sentence())
            .unwrap_or_default();
        out.push(words("why", said, tokens.fg));
    }
    out
}

fn quiet(tokens: &Tokens, words: String) -> El {
    text(words).font(BODY).color(colour(tokens.dim))
}

/// The thread's goal over its plan, as the terminal heads its plan panel: the objective, its
/// state, and the tokens spent of a budget it has.
pub fn goal(tokens: &Tokens, key: &str, thread: &Thread) -> Option<El> {
    let goal = thread.work.goal.as_deref()?;
    let mut words = format!(
        "Goal {} · {}",
        crate::chat::messages::line(&goal.objective, 200),
        goal.status.as_str()
    );
    if let Some(budget) = goal.token_budget {
        words.push_str(&format!(
            " · {}k/{}k",
            goal.tokens_used / 1000,
            budget / 1000
        ));
    }
    Some(
        text(words)
            .key(format!("{key}.goal"))
            .font(BOLD)
            .color(colour(tokens.accent))
            .truncate(),
    )
}

/// A phone's plan: one line of how far it is and the step in hand, which a press opens over
/// [`view`]. Incident: a plan of two groups with a question each took a third of the screen.
pub fn folding(
    tokens: &Tokens,
    key: &str,
    thread: &Thread,
    pane: PaneId,
    open: bool,
) -> Option<El> {
    if zoom(tokens) <= 1.0 {
        return view(tokens, key, thread, pane);
    }
    thread.work.open()?;
    let (done_rows, total) = thread.work.count()?;
    let refusal = refusal(thread);
    let rows: Vec<&Todo> = (thread.work.groups().iter())
        .flat_map(|group| group.rows.iter().copied())
        .collect();
    let item = in_hand(&rows, refusal.as_ref()).filter(|_| !open);
    let key = format!("{key}.plan-fold");
    let asked = item.filter(|item| asks(item).is_some());
    let line = row()
        .key(key.clone())
        .w_full()
        .h(line_hit(tokens))
        .gap(6.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .label(format!(
            "{} the plan, {done_rows} of {total} done",
            if open { "Close" } else { "Open" }
        ))
        .child(quiet(tokens, if open { "▾" } else { "▸" }.to_owned()))
        .child(text("Plan").font(BOLD).color(colour(tokens.fg)))
        .child(quiet(tokens, format!("{done_rows}/{total}")))
        .children(asked.map(|_| {
            let named = format!("{key}.chip");
            chip(tokens, named, Standing::Asks, "Needs you")
        }))
        .children(item.map(|item| {
            quiet(tokens, item.label.as_str().to_owned())
                .key(format!("{key}.step"))
                .truncate()
                .grow(1.0)
                .min_w(0.0)
        }))
        .on_press(move |win: &mut Win| {
            chat_mut(win, pane, |chat| chat.plan_open = !chat.plan_open);
        });
    let whole = open.then(|| view(tokens, key.trim_end_matches(".plan-fold"), thread, pane));
    Some(col().w_full().child(line).children(whole.flatten()))
}

/// The panel over `thread`'s list while any of it is open; `pane` sends an option as a reply.
fn view(tokens: &Tokens, key: &str, thread: &Thread, pane: PaneId) -> Option<El> {
    thread.work.open()?;
    let groups = thread.work.groups();
    let (done_rows, total) = thread.work.count()?;
    let refusal = refusal(thread);
    let refusal = refusal.as_ref();
    let key = format!("{key}.plan-panel");
    let pane = Some(pane);
    let count = format!("{done_rows} of {total} done");
    let head = row()
        .gap(GAP)
        .center_y()
        .child(text("Plan").font(BOLD).color(colour(tokens.fg)))
        .child(quiet(tokens, count.clone()).key(format!("{key}.count")));
    let mut out = Vec::new();
    if let [group] = groups.as_slice() {
        let item = in_hand(&group.rows, refusal);
        let beads = beads(tokens, &key, &group.rows, false);
        let bead_room: f32 = if beads.is_some() {
            group.rows.iter().map(|_| 10.0).sum()
        } else {
            0.0
        };
        let mut used = width("Plan", BOLD) + GAP + width(&count, BODY) + GAP + bead_room + GAP;
        let mut line = head.flex_wrap().w_full().children(beads);
        if let Some(item) = item {
            let (step, room) = step(tokens, &key, item, refusal, true);
            used += room + GAP;
            line = line.child(step);
            let at = group.rows.iter().position(|row| std::ptr::eq(*row, item));
            let later = group
                .rows
                .iter()
                .skip(at.map_or(0, |at| at.saturating_add(1)));
            let next = later
                .into_iter()
                .find(|row| matches!(row.state, TodoState::Pending));
            let next = next.map(|next| format!("next  {}", next.label.as_str()));
            let fits = |words: &String| {
                let wide = rune::memo::layout_size(&key).map_or(0.0, |size| size[0]);
                used + width(words, BODY) + 4.0 <= wide
            };
            // The next step goes only where it fits whole, beside a step that kept the row.
            if let Some(next) = next.filter(fits) {
                line = line.child(quiet(tokens, next).key(format!("{key}.next")));
            }
            out.push(line);
            out.extend(trouble(tokens, &key, pane, item, refusal));
        } else {
            out.push(line);
        }
        return Some(col().key(key).w_full().gap(4.0).children(out));
    }
    out.push(head);
    let stands = stands(&groups);
    let with = |stand: Stand| (groups.iter().zip(&stands)).filter(move |(_, s)| **s == stand);
    let finished: Vec<&Group<'_>> = with(Stand::Finished).map(|(g, _)| g).collect();
    if !finished.is_empty() {
        let names: Vec<&str> = finished.iter().map(|g| g.name.as_str()).collect();
        let count = (finished.iter().flat_map(|g| &g.rows))
            .filter(|i| done(i))
            .count();
        out.push(
            row()
                .key(format!("{key}.finished"))
                .w_full()
                .gap(6.0)
                .center_y()
                .child(state_mark(tokens, &TodoStateName::Done))
                .child(
                    quiet(tokens, names.join(" · "))
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(quiet(tokens, format!("{count} finished"))),
        );
    }
    let later: Vec<&Group<'_>> = with(Stand::Later).map(|(g, _)| g).collect();
    let hand: Vec<&Group<'_>> = with(Stand::InHand).map(|(g, _)| g).collect();
    let shown = hand.iter().chain(later.iter().take(LATER_SHOWN));
    let column = shown
        .map(|g| width(&g.name, BOLD))
        .fold(0.0, f32::max)
        .min(NAME_MAX);
    for (n, group) in hand.iter().enumerate() {
        let gkey = format!("{key}.group.{n}");
        let (d, t) = tally(group.rows.iter().copied());
        let item = in_hand(&group.rows, refusal);
        let name = text(group.name.clone())
            .font(BOLD)
            .color(colour(tokens.fg))
            .truncate();
        let mut line = row()
            .key(gkey.clone())
            .w_full()
            .gap(GAP)
            .center_y()
            .flex_wrap()
            .child(state_mark(tokens, &TodoStateName::Running))
            .child(row().w(column).min_w(0.0).child(name))
            .children(beads(tokens, &gkey, &group.rows, false))
            .child(quiet(tokens, format!("{d} of {t}")));
        if let Some(item) = item {
            line = line.child(step(tokens, &gkey, item, refusal, false).0);
        }
        out.push(line);
        if let Some(item) = item {
            out.extend(trouble(tokens, &gkey, pane, item, refusal));
        }
    }
    for (n, group) in later.iter().take(LATER_SHOWN).enumerate() {
        let gkey = format!("{key}.later.{n}");
        let (d, t) = tally(group.rows.iter().copied());
        let name = text(group.name.clone())
            .font(BODY)
            .color(colour(tokens.dim))
            .truncate();
        out.push(
            row()
                .key(gkey.clone())
                .w_full()
                .gap(GAP)
                .center_y()
                .child(state_mark(tokens, &TodoStateName::Pending))
                .child(row().w(column).min_w(0.0).child(name))
                .children(beads(tokens, &gkey, &group.rows, true))
                .child(quiet(tokens, format!("{d} of {t}"))),
        );
    }
    let more = later.len().saturating_sub(LATER_SHOWN);
    if more > 0 {
        let said = match more {
            1 => "1 more group".to_owned(),
            n => format!("{n} more groups"),
        };
        out.push(
            row().pl(HANG).child(
                text(said)
                    .key(format!("{key}.more"))
                    .font(META)
                    .color(colour(tokens.dim)),
            ),
        );
    }
    Some(col().key(key).w_full().gap(4.0).children(out))
}
