//! The model's hand-off: a line typed into a shell of the person's, and its end told once.

use serde_json::{Value, json};
use yi_types::acp::{HANDOFF_DONE_METHOD, HANDOFF_METHOD};

use super::pointed::{THREAD, drawn, window};
use super::{Check, feed, sent};
use crate::feed::{FeedEvent, FeedStatus, SourceCmd};
use crate::grid::step::GridMsg;
use crate::ids::{FeedId, PaneId, ThreadId};
use crate::model::Model;
use crate::msg::{Effect, Msg, step};
use crate::pane::PaneKind;
use crate::reduce::pointed::handoff;
use crate::row::Row;

const LINE: &str = "gh auth login; exit";

/// Hands `number` of `session` over; gives the answer and every effect the step asked for.
fn hand(model: &mut Model, session: &str, number: u64) -> Result<(Value, Vec<Effect>), String> {
    let params = json!({"sessionId": session, "handoff": number, "line": LINE,
        "cwd": "/work/app"});
    let frame = json!({"jsonrpc": "2.0", "id": "handoff_1", "method": HANDOFF_METHOD,
        "params": params});
    let effects = feed(model, 60_000, &frame);
    let frames = sent(&effects).map_err(|error| error.to_string())?;
    let [answer] = frames.as_slice() else {
        return Err(format!("{} frames answered one hand-off", frames.len()));
    };
    if answer["id"] != "handoff_1" {
        return Err(format!("answered under another id: {answer}"));
    }
    Ok((answer["result"].clone(), effects))
}

fn panes(model: &Model, number: u64) -> Vec<PaneId> {
    let thing = handoff::thing(&ThreadId::new(THREAD), number);
    let found = thing.map(|thing| model.grid.panes_about(PaneKind::Terminal, &thing).collect());
    found.unwrap_or_default()
}

/// The shell each effect types into, with what it types.
fn typed(effects: &[Effect]) -> Vec<(FeedId, Vec<u8>)> {
    let typed = effects.iter().filter_map(|effect| match effect {
        Effect::Source(feed, SourceCmd::Input(bytes)) => Some((*feed, bytes.clone())),
        _ => None,
    });
    typed.collect()
}

/// The `_yi/handoff_done` calls among `effects`, by their params.
fn told(effects: &[Effect]) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let frames = sent(effects)?.into_iter();
    let done = frames.filter(|frame| frame["method"] == HANDOFF_DONE_METHOD);
    Ok(done.map(|frame| frame["params"].clone()).collect())
}

fn ended(model: &mut Model, feed: FeedId, exit: &str, output: &str) -> Vec<Effect> {
    let row = Row::new("shell").text("exit", exit).text("output", output);
    step(model, Msg::Feed(feed, FeedEvent::Upsert(row)))
}

/// Dies with a hand-off that runs the line (a carriage return), lands behind the person's
/// tab, opens two shells, or says it opened for a session no window shows.
#[test]
fn a_handoff_types_its_line_into_one_shell_in_front_and_only_where_its_session_shows() -> Check {
    let mut model = window("code");
    let (said, effects) = hand(&mut model, THREAD, 7)?;
    assert_eq!(said, json!({"opened": true}));
    let [pane] = panes(&model, 7)[..] else {
        return Err("not one pane for the hand-off".into());
    };
    assert!(drawn(&model, pane), "the hand-off waits behind a tab");
    let [(feed, bytes)] = &typed(&effects)[..] else {
        return Err(format!("not one line typed: {:?}", typed(&effects)).into());
    };
    assert_eq!(
        bytes.as_slice(),
        LINE.as_bytes(),
        "typed as given, no Enter"
    );
    assert!(!bytes.contains(&b'\r') && !bytes.contains(&b'\n'));
    let (shell, shows) = handoff::of_feed(&model, *feed).ok_or("the shell is no hand-off's")?;
    assert_eq!((shell.cwd.as_str(), shows), ("/work/app", pane));

    let (said, effects) = hand(&mut model, "elsewhere", 8)?;
    let note = "That session is not on screen.";
    assert_eq!(said, json!({"opened": false, "note": note}));
    assert!(typed(&effects).is_empty(), "a shell was typed into for it");
    Ok(())
}

/// Dies with an end told twice or never, a status lost or misread, the shell's text left out,
/// or a closed tab whose shell is left running and its worker never told.
#[test]
fn a_handoff_shell_that_ends_or_whose_tab_closes_is_told_of_once() -> Check {
    let mut model = window("code");
    let (_, effects) = hand(&mut model, THREAD, 7)?;
    let [(feed, _)] = typed(&effects)[..] else {
        return Err("not one shell".into());
    };
    let first = told(&ended(&mut model, feed, "3", "$ gh auth login\nlogged in"))?;
    let session = THREAD;
    let expected = json!({"sessionId": session, "handoff": 7, "exitCode": 3,
        "output": "$ gh auth login\nlogged in"});
    assert_eq!(first, [expected]);
    assert!(told(&ended(&mut model, feed, "0", "again"))?.is_empty());

    let (_, effects) = hand(&mut model, THREAD, 9)?;
    let [(feed, _)] = typed(&effects)[..] else {
        return Err("not one shell".into());
    };
    step(
        &mut model,
        Msg::Feed(feed, FeedEvent::Status(FeedStatus::Live)),
    );
    let [pane] = panes(&model, 9)[..] else {
        return Err("not one pane for the second hand-off".into());
    };
    let closed = step(&mut model, Msg::Grid(GridMsg::Close(pane)));
    assert!(
        closed.contains(&Effect::Source(feed, SourceCmd::Close)),
        "the shell runs on"
    );
    assert!(
        told(&closed)?.is_empty(),
        "told before the shell's text came"
    );
    let hung = told(&ended(&mut model, feed, "129", "half typed"))?;
    let expected = json!({"sessionId": session, "handoff": 9, "output": "half typed"});
    assert_eq!(hung, [expected], "a closed tab has no exit code");
    assert!(told(&ended(&mut model, feed, "1", "later"))?.is_empty());
    let kept = model
        .wire
        .handoffs
        .iter()
        .any(|handoff| handoff.number == 9);
    assert!(!kept, "a told hand-off with no pane is kept");
    Ok(())
}
