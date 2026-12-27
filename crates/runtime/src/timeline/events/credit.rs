//! Which record a change is credited to, where several saw it.
use std::cmp::Reverse;

use super::{Found, Sure, Version, id};

/// How far apart two records of one moment may be stamped: a save lands on disk before its
/// record is written, so a snapshot between the two is already past it.
const SLACK: u64 = 2_000;

/// Each change credited once, surest record first: two chats in one folder each saw the other's
/// edits, and a save during a turn read as its own. A person's record is exact and kept whole.
pub(super) fn credited(mut found: Vec<Found<'_>>) -> Vec<Found<'_>> {
    found.sort_by_key(|found| {
        (
            Reverse(found.sure),
            found.at.saturating_sub(found.event.since),
        )
    });
    let mut kept: Vec<Found<'_>> = Vec::new();
    for one in found {
        let left = match one.sure {
            Sure::Person => vec![one],
            _ => left(one, &mut kept),
        };
        kept.extend(left);
    }
    kept
}

/// What is left of a change seen over a stretch of time once the surer ones made in that stretch
/// have theirs, each part standing before the change it came before.
fn left<'a>(one: Found<'a>, kept: &mut [Found<'a>]) -> Vec<Found<'a>> {
    let (since, until) = (one.event.since, one.at);
    let mut inside: Vec<&mut Found<'a>> = (kept.iter_mut())
        .filter(|other| other.event.folder.top == one.event.folder.top)
        .filter(|other| other.event.since < until.saturating_add(SLACK))
        .filter(|other| other.at.saturating_add(SLACK) > since)
        .collect();
    inside.sort_by_key(|other| other.at);
    // One stamped just outside the stretch is part of it only where the two contents meet.
    let (was, now) = (id(&one.was), id(&one.now));
    let ends = inside.partition_point(|other| other.at <= until);
    let after = inside.get(ends..).unwrap_or_default();
    let later = after.first().is_some_and(|other| id(&other.was) == now);
    let late = after.iter().position(|it| !later && id(&it.now) == now);
    inside.truncate(late.map_or(ends, |late| ends.saturating_add(late).saturating_add(1)));
    let starts = inside.partition_point(|other| other.at <= since);
    let before = inside.get(..starts).unwrap_or_default();
    let sooner = before.last().is_some_and(|other| id(&other.now) == was);
    let early = before.iter().position(|it| !sooner && id(&it.was) == was);
    let early = early.unwrap_or(starts);
    let mut parts: Vec<Found<'a>> = Vec::new();
    let mut part = |was: &Option<Version>, now: &Option<Version>, before: Option<u64>| {
        if id(was) != id(now) {
            parts.push(Found {
                was: was.clone(),
                now: now.clone(),
                at: before.map_or(until, |at| at.saturating_sub(1).min(until)),
                part: before.map(|_| parts.len()),
                ..one.clone()
            });
        }
    };
    let mut on = one.was.clone();
    for other in inside.into_iter().skip(early) {
        // The stretch began with it already made.
        if id(&other.now) == id(&on) && other.event.since <= since.saturating_add(SLACK) {
            continue;
        }
        if other.event.since >= since {
            part(&on, &other.was, Some(other.at));
        }
        let as_sure = other.sure == one.sure && one.sure < Sure::Named;
        other.shared |= as_sure && other.event.chat.id != one.event.chat.id;
        on.clone_from(&other.now);
    }
    part(&on, &one.now, None);
    parts
}
