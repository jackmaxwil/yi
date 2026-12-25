//! What a person bringing main in from Changes would notice if it broke.

use yd_core::msg::{Msg, step};
use yd_core::reduce::drafts::DraftId;
use yd_core::reduce::drafts::clashes::BringResult;
use yd_core::row::Rows;
use yd_core::wire::event::WireEvent;

use super::super::scenes::bringing;
use super::*;

fn over(
    files: usize,
    change: impl FnOnce(&mut BringResult),
) -> Result<(Runtime<Win>, Sent), Box<dyn Error>> {
    let (mut rt, sent) = window()?;
    {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        bringing(&mut hub, files);
        let bring = hub.model.wire.brings.values_mut().next();
        change(bring.and_then(|b| b.stands.as_mut()).ok_or("no merge")?);
    }
    rt.invalidate();
    rt.frame(0.0);
    rt.frame(0.0);
    let look = sent.borrow_mut().drain(..).find_map(|effect| match effect {
        Effect::Wire(request) if request.line.contains("_yi/bring") => Some(request.line),
        _ => None,
    });
    let look = look.ok_or("the pane did not look")?;
    assert!(look.contains(r#""do":"look""#), "showing it only looks");
    let id = look
        .split_once("\"id\":")
        .and_then(|(_, id)| id.split_once([',', '}']));
    let id = id.ok_or("no id")?.0;
    {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        let bring = hub.model.wire.brings.values().next();
        let stands = bring.and_then(|b| b.stands.clone()).ok_or("no merge")?;
        let files = stands.files.iter();
        let files = files.map(|f| format!(r#"{{"path":"{}","left":{}}}"#, f.path, f.left));
        let files = files.collect::<Vec<_>>().join(",");
        let (into, active, project) = (stands.into, stands.active, stands.project);
        let refused = stands
            .refused
            .map(|why| format!(r#","refused":"{why}","oldGit":true"#));
        let refused = refused.unwrap_or_default();
        let told = format!(
            r#"{{"jsonrpc":"2.0","id":{id},"result":{{"from":"main","into":"{into}","active":{active},"project":{project},"files":[{files}]{refused}}}}}"#
        );
        step(&mut hub.model, Msg::Wire(WireEvent::Line(told)));
    }
    rt.invalidate();
    rt.frame(0.0);
    Ok((rt, sent))
}

fn says(rt: &Runtime<Win>, words: &str) -> bool {
    let all = rt.elements();
    let mut live = all.iter().filter(|e| !e.exiting);
    live.any(|e| e.text.as_deref().is_some_and(|text| text.contains(words)))
}

fn asked(sent: &Sent) -> Vec<String> {
    let sent = sent.borrow();
    let lines = sent.iter().filter_map(|effect| match effect {
        Effect::Wire(request) if request.line.contains("_yi/bring") => Some(&request.line),
        _ => None,
    });
    let asks = lines.filter_map(|line| line.split_once("\"do\":\"")?.1.split_once('"'));
    asks.map(|(ask, _)| ask.to_owned()).collect()
}

/// Dies with main brought in by looking at the pane, or an offer that says nothing of where it
/// goes when the chat works in the project folder itself.
#[test]
fn main_is_offered_and_brought_in_by_a_press() -> Result<(), Box<dyn Error>> {
    let (mut rt, sent) = over(0, |stands| {
        (stands.active, stands.project) = (false, true);
        stands.into = "feature".to_owned();
    })?;
    assert!(says(
        &rt,
        "main has moved on. It goes into feature, in the project folder."
    ));
    assert!(asked(&sent).is_empty(), "nothing is brought in unasked");
    click(&mut rt, "Bring main in")?;
    assert_eq!(asked(&sent), ["start"]);
    rt.frame(0.016);
    assert!(says(&rt, "Working…"));
    Ok(())
}

/// Dies with main offered where the host's git cannot bring it in, or no word there of what to do
/// and no way to look once it is done. The phone draws the same rows.
#[test]
fn an_old_git_is_said_before_anybody_presses() -> Result<(), Box<dyn Error>> {
    let why = "Bringing main into this chat needs git 2.38 or newer, and the computer Yi runs on has 2.34. Update git there, or ask the agent to merge main into this chat.";
    let (mut rt, sent) = over(0, |stands| {
        (stands.active, stands.old_git) = (false, true);
        stands.refused = Some(why.to_owned());
    })?;
    assert!(says(&rt, why) && !says(&rt, "Bring main in"));
    click(&mut rt, "Look again")?;
    assert_eq!(asked(&sent), ["look"]);
    Ok(())
}

/// Dies with a clashing file not listed and not said to be missing, a press on one that opens
/// another, or a merge offered as done with files open.
#[test]
fn clashing_files_are_listed_up_to_six_and_open_from_there() -> Result<(), Box<dyn Error>> {
    // The scene's first file, the one that is settled, is last.
    let (mut rt, _) = over(6, |_| {})?;
    assert!(says(&rt, "main clashes in 6 files, 5 to settle.") && says(&rt, "src/日本.rs"));
    assert!(!says(&rt, "[…]") && !says(&rt, "Bring main in"));
    click(&mut rt, "src/part_2.rs")?;
    {
        let hub = rt.state.hub.try_borrow()?;
        let id = DraftId {
            thread: hub
                .model
                .wire
                .threads
                .keys()
                .next()
                .ok_or("no thread")?
                .clone(),
            path: "/work/atlas-api/src/part_2.rs".to_owned(),
        };
        let draft = hub.model.wire.drafts.get(&id).ok_or("not asked for")?;
        assert!(draft.settling().is_some());
        let open = hub.model.tables.get(yd_core::feed::OPEN_FILES);
        assert!(open.is_some_and(|open| open.len() == 1), "the file shows");
    }
    let (rt, _) = over(7, |_| {})?;
    assert!(says(
        &rt,
        "[…] 6 of 7 files. The others show as these are settled."
    ));
    assert!(
        !says(&rt, "src/日本.rs"),
        "one already settled is what is left out"
    );
    Ok(())
}

/// Dies with a merge finished with a file open, no way to finish it, or one stopped by a slip.
#[test]
fn a_settled_merge_is_finished_and_an_open_one_stopped_by_two_presses() -> Result<(), Box<dyn Error>>
{
    let (mut rt, sent) = over(1, |_| {})?;
    assert!(says(&rt, "Every clash with main is settled."));
    click(&mut rt, "Bring main in")?;
    assert_eq!(asked(&sent), ["finish"]);
    let (mut rt, sent) = over(3, |_| {})?;
    click(&mut rt, "Stop")?;
    assert!(asked(&sent).is_empty());
    rt.frame(0.016);
    assert!(says(
        &rt,
        "Stop settling? Answers are dropped, unless Yi is writing the files already: it then says what was written."
    ));
    click(&mut rt, "Stop")?;
    assert_eq!(asked(&sent), ["abandon"]);
    Ok(())
}

/// Dies with a finish that hangs and no way to end it, or one that takes the answers with it.
#[test]
fn a_finish_under_way_is_stopped_by_one_press() -> Result<(), Box<dyn Error>> {
    let (mut rt, sent) = over(1, |_| {})?;
    click(&mut rt, "Bring main in")?;
    rt.frame(0.016);
    assert!(says(&rt, "Working…"));
    click(&mut rt, "Stop")?;
    assert_eq!(asked(&sent), ["finish", "stop"]);
    Ok(())
}

/// Dies with a merge that could not be made said to nobody, or said for ever.
#[test]
fn what_an_ask_came_to_is_said_until_it_is_read() -> Result<(), Box<dyn Error>> {
    let (mut rt, _) = over(0, |stands| stands.active = false)?;
    {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        let bring = hub
            .model
            .wire
            .brings
            .values_mut()
            .next()
            .ok_or("no merge")?;
        bring.said = Some("This chat's changes are not committed yet.".to_owned());
    }
    rt.invalidate();
    rt.frame(0.0);
    assert!(says(&rt, "This chat’s changes are not committed yet."));
    click(&mut rt, "OK")?;
    rt.frame(0.016);
    assert!(!says(&rt, "not committed yet"));
    let back = "To take out only these: `git -C '/w' stash push`.";
    {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        let bring = hub.model.wire.brings.values_mut().next();
        bring.ok_or("no merge")?.said = Some(back.to_owned());
    }
    rt.invalidate();
    rt.frame(0.0);
    assert!(says(&rt, back), "a command with other quotes does not run");
    Ok(())
}
