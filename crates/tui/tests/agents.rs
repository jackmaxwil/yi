use std::error::Error;

use crate::common::flat;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use yi_tui::agents::{AgentRow, AgentState, AgentsPopup};
use yi_tui::app::{App, TuiOptions};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::input::handle_terminal_event;
use yi_tui::keymap::{KeyCodeValue, SingleKey, default_keymap};
use yi_tui::popup::{BottomView, PopupResult};
use yi_types::subagent::{ChildActivity, ChildId, ChildStatus, ChildUpdate};

type TestResult = Result<(), Box<dyn Error>>;

fn theme() -> Theme {
    Theme::new(ColorTier::TrueColor, true)
}

fn key(code: KeyCodeValue) -> SingleKey {
    SingleKey {
        code,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

fn row(id: &str, state: AgentState, tokens: u64, spawn: Option<&str>) -> AgentRow {
    AgentRow {
        id: id.to_owned(),
        name: id.to_owned(),
        state,
        tokens,
        toolcalls: 3,
        spawn: spawn.map(str::to_owned),
    }
}

/// Own-usage columns, so the total is the sum of what is on screen.
#[test]
fn the_popup_lists_each_agents_own_tokens_and_sums_them() -> TestResult {
    let popup = AgentsPopup::new(
        vec![
            row("scout", AgentState::Running, 84_000, None),
            row("builder", AgentState::Done, 230_000, None),
        ],
        200_000,
    );
    let rendered = flat(&popup.lines(100, &theme()));
    let joined = rendered.join("\n");
    assert!(joined.contains("84k"), "{joined}");
    assert!(joined.contains("230k"), "{joined}");
    assert!(joined.contains("total 314k over 2 agents"), "{joined}");
    // The context bar is the root's share of its window, in ten cells.
    assert!(joined.contains("▓▓▓▓░░░░░░ 42%"), "{joined}");
    Ok(())
}

/// The uniquely-Yi row: a child comes from a kernel cell, and knowing which
/// cell is the difference between a list of names and a story.
#[test]
fn children_of_one_kernel_cell_are_shown_under_it_once() -> TestResult {
    let popup = AgentsPopup::new(
        vec![
            row("a", AgentState::Running, 1, Some("rlm.run(task=one)")),
            row("b", AgentState::Running, 1, Some("rlm.run(task=one)")),
            row("c", AgentState::Running, 1, Some("rlm.run(task=two)")),
        ],
        200_000,
    );
    let rendered = flat(&popup.lines(100, &theme()));
    assert_eq!(
        rendered
            .iter()
            .filter(|row| row.contains("⊙ rlm.run(task=one)"))
            .count(),
        1,
        "the spawning cell is named once for the family it made: {rendered:?}"
    );
    assert!(
        rendered
            .iter()
            .any(|row| row.contains("⊙ rlm.run(task=two)")),
        "{rendered:?}"
    );
    Ok(())
}

/// Dies with an agent that a first `x` does not stop, or with another row's stopped for it.
#[test]
fn one_press_stops_the_agent_it_is_on() -> TestResult {
    let rows = ["scout", "builder"].map(|name| row(name, AgentState::Running, 1, None));
    let mut popup = AgentsPopup::new(rows.to_vec(), 200_000);
    popup.handle_key(&key(KeyCodeValue::Down));
    assert!(popup.stop.is_none());
    assert!(matches!(
        popup.handle_key(&key(KeyCodeValue::Char('x'))),
        PopupResult::Close
    ));
    assert_eq!(popup.stop.as_deref(), Some("builder"));
    Ok(())
}

/// The roster draws a child's state in the sidebar's marks: `◐` running, `○` finished,
/// `✕` failed (D336).
#[test]
fn the_roster_marks_each_child_in_the_status_vocabulary() -> TestResult {
    let popup = AgentsPopup::new(
        vec![
            row("scout", AgentState::Running, 1, None),
            row("builder", AgentState::Done, 1, None),
            row("broke", AgentState::Failed, 1, None),
        ],
        200_000,
    );
    let rendered = flat(&popup.lines(100, &theme())).join("\n");
    for mark in ["◐ scout", "○ builder", "✕ broke"] {
        assert!(rendered.contains(mark), "{mark}: {rendered}");
    }
    Ok(())
}

/// Plan children are named `<plan>/<todo>`: the shared plan prefix filled the 20-cell name
/// column, so every child of one plan showed the same name.
#[test]
fn plan_children_show_their_own_names() -> TestResult {
    let named = |name: &str| AgentRow {
        name: format!("nine-owner-requests-logins-mcp-acp/{name}"),
        ..row(name, AgentState::Running, 1, None)
    };
    let popup = AgentsPopup::new(vec![named("claude"), named("codex")], 200_000);
    let rendered = flat(&popup.lines(100, &theme())).join("\n");
    for mark in ["◐ claude", "◐ codex"] {
        assert!(rendered.contains(mark), "{mark}: {rendered}");
    }
    Ok(())
}

/// Dies with ctrl+c ignored over an open agents popup: the key that cancels everywhere else
/// left it open.
#[test]
fn ctrl_c_closes_the_agents_popup_without_stopping_a_row() -> TestResult {
    let mut app = App::new(
        TuiOptions {
            session_name: "agents".to_owned(),
            ..crate::common::options()
        },
        theme(),
        default_keymap(),
        80,
    );
    app.adopt(&child_update(), None, None);
    app.open_agents();
    assert!(app.bottom_open(), "the roster never opened");
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    handle_terminal_event(
        &mut app,
        &tx,
        Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
    );
    assert!(!app.bottom_open(), "the popup stays after ctrl-c");
    Ok(())
}

fn child_update() -> ChildUpdate {
    ChildUpdate {
        id: ChildId("sub-scout".to_owned()),
        name: "scout".to_owned(),
        status: ChildStatus::Running,
        activity: ChildActivity::Waiting,
        tool_use_count: 1,
        token_count: 40,
        cost: None,
        answer_preview: None,
        error: None,
        exit: None,
        flag: None,
        session: None,
        role: None,
        task: None,
        elapsed_ms: None,
    }
}
