//! What a window opens by itself: nothing, but a kind the person always opens. What a session
//! has new is news, not a pane.

use crate::address::uri::Address;
use crate::command::by_kind::{PANE_ALWAYS, word};
use crate::grid::place::probe::Check;
use crate::grid::windows::Pane;
use crate::ids::{PaneId, SettingKey, ThreadId};
use crate::kind::Kind;
use crate::model::Model;
use crate::msg::{Msg, step};
use crate::pane::PaneKind::{self, Agents, Changes, Chat, Code, Files, Logs, Web};
use crate::pane::{Opens, Place};
use crate::settings::schema::SettingValue;
use crate::settings::store::{OPENS, OPENS_ROW, SettingsMsg};

use super::GridMsg;
use super::tests::{MAIN, change, drawn, pane, record};

/// The chat alone in session `a`, told that `kinds` have something to show.
fn window(saved: &'static str, kinds: &[PaneKind]) -> Model {
    let mut model = record();
    let window = MAIN;
    change(&mut model, GridMsg::Show { window, saved });
    tell(&mut model, "a", kinds);
    model
}

fn tell(model: &mut Model, thread: &str, kinds: &[PaneKind]) {
    let (window, kinds) = (MAIN, kinds.to_vec());
    let thread = Some(ThreadId::new(thread));
    let told = GridMsg::Have {
        window,
        kinds,
        thread,
    };
    change(model, told);
}

fn open(model: &mut Model, kind: PaneKind) {
    let window = MAIN;
    change(model, GridMsg::Open { window, kind });
}

fn of(model: &Model, kind: PaneKind) -> Vec<&Pane> {
    let panes = model.grid.panes.iter();
    panes.filter(|pane| pane.kind == kind).collect()
}

fn tabs(model: &Model, of: PaneId) -> Result<Vec<PaneKind>, String> {
    let kind = |pane: &PaneId| model.grid.kind(*pane).ok_or("a tab of no kind".to_owned());
    model.grid.tabs(MAIN, of).iter().map(kind).collect()
}

fn sorted(kinds: &[PaneKind]) -> Vec<PaneKind> {
    let mut kinds = kinds.to_vec();
    kinds.sort();
    kinds
}

/// Writes the person's words on what opens by itself, as the settings file would hold them.
fn say(model: &mut Model, words: &'static str) {
    step(model, Msg::Settings(SettingsMsg::Declare(vec![OPENS_ROW])));
    let value = Some(SettingValue::Text(words.into()));
    let set = SettingsMsg::Set(SettingKey::fixed(OPENS), value);
    step(model, Msg::Settings(set));
}

/// Dies with a pane nobody asked for: an agent's first edit, a page, a child agent and a cell's
/// picture each opened one, again in every session that had some.
#[test]
fn nothing_a_session_has_opens_a_pane() -> Check {
    let mut model = window("chat", &[Chat]);
    for thread in ["a", "b", "a"] {
        tell(&mut model, thread, &[Chat]);
        tell(&mut model, thread, PaneKind::ALL);
        assert_eq!(model.grid.panes.len(), 1, "{:?}", model.grid.panes);
        assert_eq!(drawn(&model)?.len(), 1, "the chat alone in {thread}");
    }
    Ok(())
}

/// Dies with a closed pane that is back after the next edit, a look at another session or a
/// restart. Its place is kept: opened again, it is where it was.
#[test]
fn a_closed_pane_stays_closed_until_it_is_opened_again() -> Check {
    let mut model = window("chat", &[Chat, Changes]);
    open(&mut model, Changes);
    let was = drawn(&model)?;
    let closed = |model: &Model| Ok::<bool, String>(drawn(model)?.len() == 1);
    let changes = pane(&model, Changes)?;
    change(&mut model, GridMsg::Close(changes));
    assert!(closed(&model)?);
    tell(&mut model, "a", &[Chat]);
    tell(&mut model, "a", &[Chat, Changes]);
    assert!(closed(&model)?, "a commit, then another edit");
    tell(&mut model, "b", &[Chat, Changes]);
    tell(&mut model, "a", &[Chat, Changes]);
    assert!(closed(&model)?, "another session and back");
    let text = serde_json::to_string(&model.grid)?;
    model.grid = serde_json::from_str(&text)?;
    tell(&mut model, "a", &[Chat, Changes]);
    assert!(closed(&model)?, "a restart");
    open(&mut model, Changes);
    let rects = |placed: Vec<(PaneId, _)>| placed.into_iter().map(|(_, at)| at).collect();
    let (was, now): (Vec<_>, Vec<_>) = (rects(was), rects(drawn(&model)?));
    assert_eq!(now, was);
    Ok(())
}

/// Dies when an open pane goes because its kind ran dry: the person opened it, so it stays.
#[test]
fn an_open_pane_stays_while_its_kind_has_nothing() -> Check {
    let mut model = window("chat", &[Chat, Changes]);
    open(&mut model, Changes);
    tell(&mut model, "a", &[Chat]);
    assert_eq!(drawn(&model)?.len(), 2);
    Ok(())
}

/// What a phone's bar marks: a kind with something new in the session shown, until a pane of it
/// is drawn. Another session's is not this one's, and a kind that is always there is no news.
#[test]
fn something_new_is_news_until_a_pane_of_its_kind_is_drawn() -> Check {
    let news = |model: &Model| {
        let shown = model.grid.shows.get(&MAIN).cloned();
        let news = model.grid.news.get(&(MAIN, shown)).cloned();
        news.unwrap_or_default().into_iter().collect::<Vec<_>>()
    };
    let mut model = window("chat", &[Chat, Files]);
    assert_eq!(news(&model), []);
    tell(&mut model, "a", &[Chat, Files, Changes, Agents]);
    assert_eq!(news(&model), [Changes, Agents]);
    tell(&mut model, "b", &[Chat, Files]);
    assert_eq!(news(&model), [], "none of it is b's");
    tell(&mut model, "a", &[Chat, Files, Changes, Agents]);
    open(&mut model, Changes);
    assert_eq!(news(&model), [Agents], "Changes is in view");
    let changes = pane(&model, Changes)?;
    change(&mut model, GridMsg::Close(changes));
    assert_eq!(news(&model), [Agents], "and was seen");
    Ok(())
}

/// A pane that is out docks back beside the neighbour it remembers, and that neighbour may
/// have come back as a tab behind another: the pane docks beside the slot it is in.
#[test]
fn a_pane_docks_beside_the_slot_its_old_neighbour_came_back_into() -> Check {
    let mut model = window("everything", &[Chat, Changes, Web]);
    let web = pane(&model, Web)?;
    change(&mut model, GridMsg::Leave(web));
    let (window, saved) = (MAIN, "chat");
    change(&mut model, GridMsg::Show { window, saved });
    open(&mut model, Code);
    open(&mut model, Changes);
    let code = pane(&model, Code)?;
    change(&mut model, GridMsg::Front(code));
    let (code, chat) = (pane(&model, Code)?, pane(&model, Chat)?);
    assert_eq!(
        tabs(&model, code)?,
        [Code, Changes],
        "Changes is behind Code"
    );
    let before = drawn(&model)?;
    change(&mut model, GridMsg::Rejoin(web));
    let after = drawn(&model)?;
    let of = |placed: &[(PaneId, _)], pane| crate::grid::place::probe::find(placed, pane);
    assert_eq!(
        of(&after, chat)?,
        of(&before, chat)?,
        "the chat kept its room"
    );
    let (old, half, docked) = (of(&before, code)?, of(&after, code)?, of(&after, web)?);
    assert!(
        (half.w + docked.w - old.w).abs() < 0.5,
        "{half:?} {docked:?}"
    );
    Ok(())
}

/// A pane out in a window of its own has that window to itself: nothing opens beside it.
#[test]
fn nothing_opens_in_a_window_that_is_not_the_sessions_home() -> Check {
    let mut model = window("chat", &[Chat]);
    say(&mut model, "changes work");
    open(&mut model, Code);
    let code = pane(&model, Code)?;
    change(&mut model, GridMsg::Leave(code));
    let window = model.grid.window_of(code).ok_or("it is in no window")?;
    assert_ne!(window, MAIN);
    let (kinds, thread) = (vec![Chat, Code, Changes], Some(ThreadId::new("a")));
    let told = GridMsg::Have {
        window,
        kinds,
        thread,
    };
    change(&mut model, told);
    assert_eq!(of(&model, Changes).len(), 0, "{:?}", model.grid.panes);
    assert_eq!(
        model
            .grid
            .place(window, crate::grid::place::probe::FRAME_1)
            .len(),
        1
    );
    Ok(())
}

/// Just chat is a page to read: not even a kind the person always opens is beside it.
#[test]
fn just_chat_opens_nothing_beside_it() -> Check {
    let mut model = window("just-chat", &[Chat]);
    say(&mut model, "changes work");
    tell(&mut model, "a", &[Chat, Changes]);
    assert_eq!(model.grid.panes.len(), 1, "{:?}", model.grid.panes);
    Ok(())
}

/// "Always open here": the kind opens in the place said, not its own, in each session with one
/// pane for them all, and no more once the word is gone.
#[test]
fn a_kind_the_person_said_always_of_opens_in_the_place_said() -> Check {
    let mut model = window("chat", &[Chat, Code]);
    open(&mut model, Code);
    let code = pane(&model, Code)?;
    say(&mut model, "logs work");
    tell(&mut model, "a", &[Chat, Code, Logs]);
    assert_eq!(tabs(&model, code)?, [Code, Logs], "a tab of the work place");
    tell(&mut model, "b", &[Chat, Code, Logs]);
    assert_eq!(of(&model, Logs).len(), 1, "one pane for both sessions");
    say(&mut model, "");
    tell(&mut model, "c", &[Chat, Code, Logs]);
    assert_eq!(
        drawn(&model)?.len(),
        1,
        "with the word gone, c has the chat"
    );
    Ok(())
}

/// What a menu row says of the pane under it: its kind, and for always the place of the slot
/// it is in now. A tab's address names its pane; the chat and a pane about a thing have no word.
#[test]
fn a_menu_row_reads_its_word_from_the_pane_and_the_slot_it_is_in() -> Check {
    let mut model = window("chat", &[Chat, Code]);
    open(&mut model, Code);
    open(&mut model, Changes);
    let (chat, changes) = (pane(&model, Chat)?, pane(&model, Changes)?);
    let at = |kind: Kind, id: String| Address::new(kind, id);
    let grid = &model.grid;
    let here = Some((changes, Changes, Opens::Always(Place::Work)));
    let tab = at(Kind::Tab, format!("{}/0", changes.0))?;
    assert_eq!(word(grid, PANE_ALWAYS, &tab), here);
    let whole = at(Kind::Pane, changes.0.to_string())?;
    assert_eq!(word(grid, PANE_ALWAYS, &whole), here);
    let chat = at(Kind::Pane, chat.0.to_string())?;
    assert_eq!(word(grid, PANE_ALWAYS, &chat), None, "the chat has no word");
    let line = at(Kind::Lines, "src/a.rs#L1".to_owned())?;
    assert_eq!(word(grid, PANE_ALWAYS, &line), None, "a line is no pane");
    Ok(())
}

/// A slot is of the place its first pane goes: a kind always opened in the work place makes
/// one there, and the next work pane joins it.
#[test]
fn a_pane_always_opened_in_a_place_holds_that_place_for_the_next() -> Check {
    let mut model = window("chat", &[Chat]);
    say(&mut model, "logs work");
    tell(&mut model, "a", &[Chat, Logs]);
    let logs = pane(&model, Logs)?;
    assert_eq!(drawn(&model)?.len(), 2, "its place opened beside the chat");
    open(&mut model, Changes);
    assert_eq!(tabs(&model, logs)?, [Logs, Changes]);
    Ok(())
}

/// A layout picked opens what this session has something for, in the places it says, and what
/// the person always opens. It is this session's layout to see: the next has its chat alone.
#[test]
fn a_layout_picked_opens_its_panes_in_this_session_only() -> Check {
    let mut model = window("chat", &[Chat, Changes, Files]);
    let (window, saved) = (MAIN, "review");
    change(&mut model, GridMsg::Show { window, saved });
    let kinds = |model: &Model| super::resting::kinds_drawn(model);
    assert_eq!(kinds(&model)?, sorted(&[Files, Changes, Chat]));
    tell(&mut model, "b", &[Chat, Changes, Files]);
    assert_eq!(kinds(&model)?, [Chat], "b picked no layout");
    tell(&mut model, "a", &[Chat]);
    assert_eq!(kinds(&model)?.len(), 3, "and a's are still there");
    Ok(())
}

/// Dies with a session whose pane is gone because a layout was picked in another.
#[test]
fn a_layout_picked_in_one_session_closes_nothing_in_another() -> Check {
    let mut model = window("chat", &[Chat]);
    open(&mut model, Agents);
    tell(&mut model, "b", &[Chat, Changes]);
    let (window, saved) = (MAIN, "review");
    change(&mut model, GridMsg::Show { window, saved });
    assert_eq!(drawn(&model)?.len(), 2, "b has its chat and Changes");
    let shown = model.grid.window(MAIN).and_then(|window| window.saved);
    assert_eq!(shown, Some("review"));
    tell(&mut model, "a", &[Chat]);
    let kinds = super::resting::kinds_drawn(&model)?;
    assert_eq!(kinds, sorted(&[Chat, Agents]), "a has what it had");
    Ok(())
}

/// Dies with another session's file drawn alone: the Code layout has no chat to fall back on.
#[test]
fn a_session_with_no_pane_in_a_layout_without_a_chat_gets_its_chat() -> Check {
    let mut model = window("chat", &[Chat, Code]);
    let (window, saved) = (MAIN, "code");
    change(&mut model, GridMsg::Show { window, saved });
    let kinds = |model: &Model| super::resting::kinds_drawn(model);
    assert_eq!(kinds(&model)?, [Code]);
    tell(&mut model, "b", &[Chat, Code]);
    assert_eq!(kinds(&model)?, [Chat]);
    tell(&mut model, "a", &[Chat, Code]);
    assert_eq!(kinds(&model)?, [Code], "a is as it was left");
    Ok(())
}
