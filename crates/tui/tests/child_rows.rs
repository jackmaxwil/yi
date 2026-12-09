//! What a family of children leaves in scrollback: nothing at spawn, one table once all ended.
use std::error::Error;

use serde_json::Number;
use yi_runtime::{ChildStatus, PARENT_CLOSED};
use yi_tui::app::{App, TuiOptions};
use yi_tui::cell::{Cell, TranscriptMode};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::keymap::default_keymap;
use yi_types::entry::Entry;
use yi_types::event::{AgentEvent, ToolResult};
use yi_types::message::{AgentMessage, Content};
use yi_types::subagent::{
    CHILD_ENTRY, ChildActivity, ChildEnded, ChildExit, ChildId, ChildSpawned, ChildTrail,
    ChildUpdate, FailClass,
};

use crate::common::{self, agent_rows};

type TestResult = Result<(), Box<dyn Error>>;
type Rows = Vec<Vec<String>>;

fn app_at(width: usize) -> App {
    App::new(
        TuiOptions {
            model: common::test_model("faux-1"),
            session_name: "child rows".to_owned(),
            cwd: "/tmp".to_owned(),
            lane: None,
            context_window: 128_000,
            session_dir: String::new(),
            keys: Vec::new(),
            initial_prompt: None,
            pace: 0,
            follow: yi_types::config::FollowMode::default(),
            assist: None,
            start_notice: None,
        },
        Theme::new(ColorTier::TrueColor, true),
        default_keymap(),
        width,
    )
}

fn app() -> App {
    app_at(100)
}

/// A child as the host first reports it: running, nothing spent, nothing said.
fn running(name: &str) -> ChildUpdate {
    ChildUpdate {
        id: ChildId(format!("sub-{name}")),
        name: name.to_owned(),
        status: ChildStatus::Running,
        activity: ChildActivity::Waiting,
        tool_use_count: 0,
        token_count: 0,
        cost: None,
        answer_preview: None,
        error: None,
        exit: None,
        flag: None,
        session: Some(format!("session-{name}")),
        role: Some("reader".to_owned()),
        task: Some("Inspect replay ordering".to_owned()),
        elapsed_ms: None,
    }
}

/// The same child's terminal update, with the cause the host gives each kind of exit.
fn ended(name: &str, exit: ChildExit) -> ChildUpdate {
    let completed = exit == ChildExit::Completed;
    let error = match exit {
        ChildExit::Completed => None,
        ChildExit::Failed { .. } => Some("provider refused"),
        ChildExit::Repossessed => Some("repossessed"),
        _ => Some("interrupted"),
    };
    ChildUpdate {
        status: if completed {
            ChildStatus::Completed
        } else {
            ChildStatus::Error
        },
        tool_use_count: 2,
        token_count: 35,
        cost: Number::from_f64(0.012),
        answer_preview: completed.then(|| "Both rows replayed".to_owned()),
        error: error.map(str::to_owned),
        exit: Some(exit),
        elapsed_ms: Some(4_000),
        ..running(name)
    }
}

const PROVIDER: ChildExit = ChildExit::Failed {
    class: FailClass::Provider,
};

fn tool_start(call: &str) -> AgentEvent {
    AgentEvent::ToolExecutionStart {
        tool_call_id: call.to_owned(),
        tool_name: "ipython".to_owned(),
        args: serde_json::json!({"code": "h = await rlm.run('inspect')"}),
    }
}

fn tool_end(call: &str) -> AgentEvent {
    AgentEvent::ToolExecutionEnd {
        tool_call_id: call.to_owned(),
        tool_name: "ipython".to_owned(),
        result: ToolResult {
            content: vec![Content::Text {
                text: "ok".to_owned(),
                text_signature: None,
            }],
            details: serde_json::json!({"stdout": "ok\n"}),
            usage: None,
            added_tool_names: None,
            terminate: None,
        },
        is_error: false,
    }
}

fn commits(app: &mut App) -> Vec<String> {
    common::flat_trimmed(&app.take_commits())
}

fn words(row: &str) -> Vec<String> {
    row.split_whitespace().map(str::to_owned).collect()
}

/// Each agents table in `rows`, as the rows between two blanks that name a child.
fn tables(rows: &[String]) -> Vec<Rows> {
    let blocks = rows.split(|row| row.trim().is_empty());
    let tables = blocks.map(agent_rows);
    tables.filter(|table| !table.is_empty()).collect()
}

/// The table blocks themselves, every row as drawn: a lone row, or a headline and its frame.
fn drawn_tables(rows: &[String]) -> Vec<Vec<String>> {
    let blocks = rows.split(|row| row.trim().is_empty());
    let tables = blocks.filter(|block| !agent_rows(block).is_empty());
    tables.map(<[String]>::to_vec).collect()
}

/// A framed row's cells between its bars, trimmed.
fn framed(row: &str) -> Vec<&str> {
    let inner = row.trim().trim_start_matches('│').trim_end_matches('│');
    inner.split('│').map(str::trim).collect()
}

/// Dies with a child's row landing above the cell that spawned it: the pair test where the
/// dependent, the child, finishes before its antecedent, the kernel cell.
#[test]
fn an_early_end_waits_for_the_cell_it_was_born_under() -> TestResult {
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    app.reduce_agent(tool_start("cell-1"));
    app.adopt(&running("scout"), None, Some("cell-1"));
    app.reduce_child_update(&ended("scout", ChildExit::Completed));
    let early = commits(&mut app);
    assert_eq!(
        agent_rows(&early),
        Rows::new(),
        "nothing lands while the cell still runs: {early:#?}"
    );
    app.reduce_agent(tool_end("cell-1"));
    let rows = commits(&mut app);
    let cell = rows.iter().position(|row| row.starts_with("⊙ python"));
    let child = rows.iter().position(|row| row.contains("Scout"));
    assert!(
        cell.is_some() && cell < child,
        "the row lands under its cell: {rows:#?}"
    );
    assert_eq!(
        agent_rows(&rows),
        [words("● Scout Done Both rows replayed 4s")],
        "{rows:#?}"
    );
    Ok(())
}

/// Dies with a family split across scrollback: the child that ended first committed alone, and
/// its sibling's row landed rows below it, under whatever the parent said in between.
#[test]
fn a_child_that_ends_first_waits_for_its_sibling_and_both_land_in_one_table() -> TestResult {
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    app.reduce_agent(tool_start("cell-1"));
    for name in ["scout", "writer"] {
        app.adopt(&running(name), None, Some("cell-1"));
    }
    app.reduce_child_update(&ended("writer", ChildExit::Completed));
    app.reduce_agent(tool_end("cell-1"));
    let held = commits(&mut app);
    assert_eq!(
        agent_rows(&held),
        Rows::new(),
        "the one that ended waits for the one still running: {held:#?}"
    );
    app.reduce_child_update(&ended("scout", ChildExit::Completed));
    let rows = commits(&mut app);
    assert_eq!(
        tables(&rows),
        [vec![
            words("● Scout Done Both rows replayed 4s"),
            words("● Writer Done Both rows replayed 4s"),
        ]],
        "one table, in the order they were spawned: {rows:#?}"
    );
    Ok(())
}

/// Dies with a second fan-out that never reaches scrollback, or that repeats the first one's
/// rows: a landed family must stop counting toward the next.
#[test]
fn a_second_family_lands_as_a_second_table() -> TestResult {
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    let mut rows = Vec::new();
    for (call, family) in [
        ("cell-1", ["scout", "writer"]),
        ("cell-2", ["planner", "tester"]),
    ] {
        app.reduce_agent(tool_start(call));
        for name in family {
            app.adopt(&running(name), None, Some(call));
            app.reduce_child_update(&ended(name, ChildExit::Completed));
        }
        app.reduce_agent(tool_end(call));
        rows.extend(commits(&mut app));
    }
    let names = |table: &Rows| -> Vec<String> {
        let name = |row: &Vec<String>| row.get(1).cloned().unwrap_or_default();
        table.iter().map(name).collect()
    };
    let landed: Vec<Vec<String>> = tables(&rows).iter().map(names).collect();
    assert_eq!(
        landed,
        [["Scout", "Writer"], ["Planner", "Tester"]],
        "{rows:#?}"
    );
    Ok(())
}

/// Dies with a row at spawn, the old `── subagent` rule: scrollback said a child existed before
/// it had anything to report, once for every child of a wide fan-out.
#[test]
fn a_spawn_leaves_no_row_and_a_late_end_lands_below_what_came_since() -> TestResult {
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    app.reduce_agent(tool_start("cell-1"));
    app.reduce_agent(tool_end("cell-1"));
    commits(&mut app);
    app.adopt(&running("scout"), None, Some("cell-1"));
    assert_eq!(
        commits(&mut app),
        Vec::<String>::new(),
        "a spawn commits nothing"
    );
    app.commit_cell(&Cell::Notice {
        text: "parent moved on".to_owned(),
    });
    app.reduce_child_update(&ended("scout", ChildExit::Completed));
    let rows = commits(&mut app);
    let parent = rows.iter().position(|row| row.contains("parent moved on"));
    let child = rows.iter().position(|row| row.contains("Scout"));
    assert!(parent.is_some() && parent < child, "{rows:#?}");
    assert_eq!(agent_rows(&rows).len(), 1, "{rows:#?}");
    Ok(())
}

/// Every way a run ends, with the cause its host records, and the state word its row shows.
fn exits() -> [(ChildExit, Option<&'static str>, &'static str); 6] {
    [
        (ChildExit::Completed, None, "● Scout Done"),
        (PROVIDER, Some("provider refused"), "✕ Scout Failed"),
        (
            ChildExit::Interrupted,
            Some("interrupted"),
            "✕ Scout Stopped",
        ),
        (ChildExit::Reaped, Some("interrupted"), "✕ Scout Reaped"),
        (
            ChildExit::Repossessed,
            Some("repossessed"),
            "✕ Scout Revoked",
        ),
        (
            ChildExit::Repossessed,
            Some(PARENT_CLOSED),
            "✕ Scout Closed",
        ),
    ]
}

/// Dies with every unhappy ending reading `Failed`: a child the user stopped, one its parent
/// reaped and one whose lease closed all looked like a child that broke.
#[test]
fn terminal_first_rows_name_every_actual_outcome() -> TestResult {
    let (spawn, recorded) = trail_parts()?;
    for (exit, error, said) in exits() {
        let mut update = ended("scout", exit);
        update.error = error.map(str::to_owned);
        let mut live = app();
        live.adopt(&update, None, None);
        let line = ChildEnded {
            exit,
            error: error.map(str::to_owned),
            ..recorded.clone()
        };
        let entries = [
            custom(1, &ChildTrail::Spawned(spawn.clone()))?,
            custom(2, &ChildTrail::Ended(line))?,
        ];
        let mut replay = app();
        replay.replay_entries(&entries);
        for (from, app) in [("live", &mut live), ("replayed", &mut replay)] {
            let rows = agent_rows(&commits(app));
            let [row] = rows.as_slice() else {
                return Err(format!("{from} {exit:?}: one row, got {rows:?}").into());
            };
            let state = row.get(..3).unwrap_or_default();
            assert_eq!(state, words(said), "{from} {exit:?}: {row:?}");
        }
    }
    Ok(())
}

/// Dies with a re-run child reading as its first run ended: the cell that woke it was still
/// open, so the stale `Done` was what landed when the second run had been stopped.
#[test]
fn a_second_run_under_an_open_cell_lands_once_as_it_last_ended() -> TestResult {
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    app.reduce_agent(tool_start("cell-1"));
    app.adopt(&running("scout"), None, Some("cell-1"));
    app.reduce_child_update(&ended("scout", ChildExit::Completed));
    app.reduce_child_update(&running("scout"));
    app.reduce_child_update(&ended("scout", ChildExit::Interrupted));
    let early = commits(&mut app);
    assert_eq!(agent_rows(&early), Rows::new(), "{early:#?}");
    app.reduce_agent(tool_end("cell-1"));
    let rows = commits(&mut app);
    assert_eq!(
        agent_rows(&rows),
        [words("✕ Scout Stopped interrupted 4s")],
        "{rows:#?}"
    );
    Ok(())
}

/// Dies with a woken child's second ending lost: its row had landed once, so the run a later
/// message started ended with nothing in scrollback to say how.
#[test]
fn a_child_that_runs_again_lands_again_in_a_later_table() -> TestResult {
    let mut app = app();
    app.adopt(&running("scout"), None, None);
    app.reduce_child_update(&ended("scout", ChildExit::Completed));
    let first = commits(&mut app);
    assert_eq!(
        agent_rows(&first),
        [words("● Scout Done Both rows replayed 4s")],
        "{first:#?}"
    );
    app.reduce_child_update(&running("scout"));
    assert_eq!(commits(&mut app), Vec::<String>::new(), "running again");
    app.reduce_child_update(&ended("scout", ChildExit::Interrupted));
    let second = commits(&mut app);
    assert_eq!(
        agent_rows(&second),
        [words("✕ Scout Stopped interrupted 4s")],
        "{second:#?}"
    );
    Ok(())
}

/// Dies with a respawn under a reused id swallowed: the host gave the id a new session, and the
/// row the first session had landed stood in for the second.
#[test]
fn a_new_session_under_a_known_id_lands_as_its_own_row() -> TestResult {
    let mut app = app();
    app.adopt(&ended("scout", ChildExit::Interrupted), None, None);
    let first = agent_rows(&commits(&mut app));
    assert_eq!(first, [words("✕ Scout Stopped interrupted 4s")]);
    let mut again = ended("scout", ChildExit::Completed);
    again.session = Some("session-scout-2".to_owned());
    app.adopt(&again, None, None);
    let second = agent_rows(&commits(&mut app));
    assert_eq!(second, [words("● Scout Done Both rows replayed 4s")]);
    Ok(())
}

/// Dies with one run drawn twice: the host repeats a terminal update on every removal and
/// roster tick, and a late one carries a token count that moved after the run ended.
#[test]
fn terminal_updates_and_roster_ticks_commit_one_end_per_run() -> TestResult {
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    app.reduce_agent(tool_start("cell-1"));
    app.adopt(&running("scout"), None, Some("cell-1"));
    let end = ended("scout", ChildExit::Completed);
    for _ in 0..3 {
        app.reduce_child_update(&end);
    }
    for _ in 0..5 {
        app.adopt(&end, None, Some("cell-1"));
    }
    app.reduce_agent(tool_end("cell-1"));
    let mut rows = commits(&mut app);
    let mut late = end.clone();
    late.token_count += 1;
    app.reduce_child_update(&late);
    app.adopt(&late, None, Some("cell-1"));
    rows.extend(commits(&mut app));
    assert_eq!(
        agent_rows(&rows),
        [words("● Scout Done Both rows replayed 4s")],
        "{rows:#?}"
    );
    Ok(())
}

/// Dies with a finished child back on screen: past the cap its card is dropped, and the next
/// roster tick, which still lists it, adopted it again as a row that would never leave.
#[test]
fn eviction_and_roster_ticks_never_duplicate_committed_rows() -> TestResult {
    let mut app = app();
    let roster: Vec<ChildUpdate> = (0..33)
        .map(|index| ended(&format!("scout-{index:02}"), ChildExit::Completed))
        .collect();
    for update in &roster {
        app.adopt(update, None, None);
    }
    let landed = agent_rows(&commits(&mut app));
    let names: std::collections::HashSet<String> = (landed.iter())
        .map(|row| row.get(1..3).unwrap_or_default().join(" "))
        .collect();
    assert_eq!(names.len(), 33, "each of the 33 landed once: {landed:?}");
    for _ in 0..2 {
        for update in &roster {
            app.adopt(update, None, None);
        }
    }
    assert_eq!(
        commits(&mut app),
        Vec::<String>::new(),
        "a repeated roster adds nothing to scrollback"
    );
    let live = common::rows_sized(&mut app, 100, 40)?;
    assert_eq!(
        agent_rows(&live),
        Rows::new(),
        "and brings no landed child back to the live block: {live:#?}"
    );
    Ok(())
}

/// Dies with a plan's child named by its path: forty rows opening `ship-the-release/` and
/// cut before the part that tells them apart.
#[test]
fn a_plan_childs_row_shows_its_todo_name_in_sentence_case() -> TestResult {
    let name = "ship-the-release/write-the-notes";
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    app.reduce_agent(tool_start("cell-1"));
    app.adopt(&running(name), None, Some("cell-1"));
    app.reduce_child_update(&ended(name, ChildExit::Completed));
    app.reduce_agent(tool_end("cell-1"));
    let rows = commits(&mut app);
    assert_eq!(
        agent_rows(&rows),
        [words("● Write the notes Done Both rows replayed 4s")],
        "{rows:#?}"
    );
    Ok(())
}

/// Dies with the headline of a landed family saying only how many ended: what the fan-out
/// cost, in tokens and in money, was on the old end rules and nowhere on the table.
#[test]
fn a_landed_headline_totals_the_familys_tokens_and_names_a_cost_only_when_one_was_recorded()
-> TestResult {
    for (cost, said) in [
        (
            Number::from_f64(0.012),
            "2 Agents Done 2 · 3K tokens · $0.012 4s",
        ),
        (None, "2 Agents Done 2 · 3K tokens 4s"),
    ] {
        let mut app = app();
        app.reduce_agent(AgentEvent::AgentStart);
        app.reduce_agent(tool_start("cell-1"));
        for (name, tokens, cost) in [("scout", 35, cost), ("writer", 3_516, None)] {
            app.adopt(&running(name), None, Some("cell-1"));
            let mut end = ended(name, ChildExit::Completed);
            (end.token_count, end.cost) = (tokens, cost);
            app.reduce_child_update(&end);
        }
        app.reduce_agent(tool_end("cell-1"));
        let rows = commits(&mut app);
        let headline = rows.iter().find(|row| row.contains(" Agents"));
        let headline = headline.ok_or_else(|| format!("no headline: {rows:#?}"))?;
        assert_eq!(words(headline), words(said), "{rows:#?}");
    }
    Ok(())
}

/// The longest assistant text a scrubbed real session holds, on one line as a preview is and
/// without the Markdown marks a row drops.
fn recorded_answer() -> Result<String, Box<dyn Error>> {
    let mut best = common::recorded_answer()?;
    best.retain(|c| !"`*#".contains(c));
    Ok(best.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Dies with `… [kept 240 of 19672 chars · cap PREVIEW_CHARS = 240 · read history://scout]` in
/// a table: an address a person cannot open, on a screen wide enough to show past the answer.
#[test]
fn the_runtimes_cut_row_never_reaches_a_scrollback_row() -> TestResult {
    const CAP: usize = 240;
    let answer = recorded_answer()?;
    let total = answer.chars().count();
    assert!(total > CAP, "the recorded answer is past the preview cap");
    let head: String = answer.chars().take(CAP).collect();
    let cut = yi_runtime::mailbox::CUT_ROW;
    let preview = format!(
        "{head}{cut}{CAP} of {total} chars · cap PREVIEW_CHARS = {CAP} · read history://scout]"
    );
    for preview in [
        preview,
        format!("é{cut}1 of 2 chars · cap PREVIEW_CHARS = 1]"),
    ] {
        let mut app = app_at(400);
        let mut end = ended("scout", ChildExit::Completed);
        end.answer_preview = Some(preview.clone());
        app.adopt(&end, None, None);
        let rows = commits(&mut app);
        let row = rows.iter().find(|row| row.contains("Scout"));
        let row = row.ok_or_else(|| format!("no row: {rows:#?}"))?;
        let kept = preview.split(cut).next().unwrap_or_default();
        let tail: String = kept
            .chars()
            .skip(kept.chars().count().saturating_sub(20))
            .collect();
        assert!(
            row.trim_end().ends_with("4s") && row.contains(tail.trim()),
            "the answer's head is shown to its last word: {row:?}"
        );
        assert!(
            !row.contains("[kept") && !row.contains("PREVIEW_CHARS"),
            "and the cut row is not: {row:?}"
        );
    }
    Ok(())
}

/// Dies with a wide fan-out's failures folded into dots, or with a dot the count does not own
/// up to: past eight, a child that broke keeps its row and every calm one is counted.
#[test]
fn past_eight_ended_children_the_failed_keep_rows_and_the_done_are_counted_dots() -> TestResult {
    let broke = [
        (1, PROVIDER),
        (4, ChildExit::Interrupted),
        (7, ChildExit::Reaped),
    ];
    let exit_of = |index: usize| {
        let found = broke.iter().find(|(at, _)| *at == index);
        found.map_or(ChildExit::Completed, |(_, exit)| *exit)
    };
    for (count, dots) in [(8, None), (9, Some(6)), (12, Some(9))] {
        let mut app = app();
        app.reduce_agent(AgentEvent::AgentStart);
        app.reduce_agent(tool_start("cell-1"));
        for index in 0..count {
            let name = format!("scout-{index:02}");
            app.adopt(&running(&name), None, Some("cell-1"));
            app.reduce_child_update(&ended(&name, exit_of(index)));
        }
        app.reduce_agent(tool_end("cell-1"));
        let rows = commits(&mut app);
        let table = agent_rows(&rows);
        let named: Vec<String> = (table.iter())
            .map(|row| row.get(1..4).unwrap_or_default().join(" "))
            .collect();
        let failed = ["Scout 01 Failed", "Scout 04 Stopped", "Scout 07 Reaped"];
        let more = rows.iter().find(|row| row.contains(" more"));
        match dots {
            None => {
                assert_eq!(named.len(), 8, "eight is no crowd: {rows:#?}");
                assert_eq!(named.get(..3), Some(failed.map(str::to_owned).as_slice()));
                assert_eq!(more, None, "{rows:#?}");
            }
            Some(dots) => {
                assert_eq!(
                    named, failed,
                    "{count}: only what broke is named: {rows:#?}"
                );
                let marks = "●".repeat(dots);
                assert_eq!(
                    more.map(|row| framed(row)),
                    Some(vec!["", marks.as_str(), &format!("{dots} more")]),
                    "{count}: {rows:#?}"
                );
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_host_caps_the_journaled_start_task() -> TestResult {
    use std::sync::Arc;
    use yi_runtime::session_store::{CreateOptions, JsonlRepo, SessionRepo, lock_session};
    use yi_runtime::{AgentSession, ProviderStream, SessionConfig, SubagentHost};

    let dir = crate::scratch::Scratch::new("yi-tui-child-task-cap")?;
    let mut repo = JsonlRepo::new(dir.join("sessions"), "/tmp");
    let parent = repo.create(CreateOptions::default())?;
    let root_file = lock_session(&parent)
        .file_path()
        .cloned()
        .ok_or("no root file")?;
    let store = Arc::clone(&parent);
    let host = Arc::new(SubagentHost::new(common::child_host_options(
        &dir,
        1,
        Arc::new(move || Some(Arc::clone(&store))),
        Arc::new(|build| {
            Ok(AgentSession::new(
                SessionConfig {
                    system_prompt: String::new(),
                    model: build.model,
                    thinking_level: build.thinking,
                    tool_execution: yi_runtime::ExecutionMode::Sequential,
                },
                Arc::new(ProviderStream::new(None)),
            ))
        }),
    )));
    let args = serde_json::json!({"name": "scout", "role": "root"});
    host.spawn(
        "x".repeat(241),
        args.as_object().cloned().unwrap_or_default(),
    )?;
    let entries = recorded_entries(&root_file.to_string_lossy())?;
    let task = trails(&entries).into_iter().find_map(|trail| match trail {
        ChildTrail::Spawned(line) => line.task,
        _ => None,
    });
    let task = task.ok_or("no journaled task")?;
    let cut = "[kept 240 of 241 chars · cap PREVIEW_CHARS = 240 · read history://scout]";
    assert!(task.contains(cut), "{task}");
    Ok(())
}

const ENRICHED_SESSION: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/sessions/01a00000.jsonl"
);
const LEGACY_SESSION: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/sessions/01a13357.jsonl"
);

fn recorded_entries(path: &str) -> Result<Vec<Entry>, Box<dyn Error>> {
    std::fs::read_to_string(path)?
        .lines()
        .filter(|line| line.contains("\"kind\":\"entry\""))
        .map(|line| serde_json::from_str(line).map_err(Into::into))
        .collect()
}

fn trails(entries: &[Entry]) -> Vec<ChildTrail> {
    let trail = |entry: &Entry| match entry {
        Entry::Custom {
            custom_type,
            data: Some(data),
            ..
        } if custom_type == CHILD_ENTRY => serde_json::from_value(data.clone()).ok(),
        _ => None,
    };
    entries.iter().filter_map(trail).collect()
}

fn custom(seq: u64, trail: &ChildTrail) -> Result<Entry, Box<dyn Error>> {
    Ok(Entry::Custom {
        id: format!("child-{seq}"),
        custom_type: CHILD_ENTRY.to_owned(),
        data: Some(serde_json::to_value(trail)?),
        parent_id: None,
        seq,
        timestamp: seq,
    })
}

/// The spawn line and the end line the enriched session recorded for its one child.
fn trail_parts() -> Result<(ChildSpawned, ChildEnded), Box<dyn Error>> {
    let (mut spawn, mut end) = (None, None);
    for trail in trails(&recorded_entries(ENRICHED_SESSION)?) {
        match trail {
            ChildTrail::Spawned(line) => spawn = spawn.or(Some(line)),
            ChildTrail::Ended(line) => end = end.or(Some(line)),
            ChildTrail::Other => {}
        }
    }
    Ok((
        spawn.ok_or("no recorded spawn")?,
        end.ok_or("no recorded end")?,
    ))
}

/// The update a live host would have sent for a recorded spawn line and, once ended, its end.
fn update_of(spawn: &ChildSpawned, end: Option<&ChildEnded>) -> ChildUpdate {
    let status = match end.map(|end| end.exit) {
        None => ChildStatus::Running,
        Some(ChildExit::Completed) => ChildStatus::Completed,
        Some(_) => ChildStatus::Error,
    };
    ChildUpdate {
        id: spawn.id.clone(),
        name: spawn.name.clone(),
        status,
        activity: ChildActivity::Waiting,
        tool_use_count: 0,
        token_count: end.map_or(0, |end| end.tokens),
        cost: end.and_then(|end| end.cost.clone()),
        answer_preview: end.and_then(|end| end.answer_preview.clone()),
        error: end.and_then(|end| end.error.clone()),
        exit: end.map(|end| end.exit),
        flag: None,
        session: Some(spawn.session.clone()),
        role: spawn.role.clone(),
        task: spawn.task.clone(),
        elapsed_ms: end.and_then(|end| end.elapsed_ms),
    }
}

/// Dies with a resumed session that lost its children: a recorded trail, the current shape and
/// the one a host older than `elapsedMs` and `answerPreview` wrote, each draws its child's row.
#[test]
fn replay_builds_enriched_and_reduced_legacy_rows() -> TestResult {
    let mut app = app();
    app.replay_entries(&recorded_entries(ENRICHED_SESSION)?);
    let rows = commits(&mut app);
    assert_eq!(
        agent_rows(&rows),
        [words("● Scout Done The child has two persistent rows.")],
        "{rows:#?}"
    );
    let mut app = app_at(100);
    app.replay_entries(&recorded_entries(LEGACY_SESSION)?);
    let rows = commits(&mut app);
    let table = agent_rows(&rows);
    let [row] = table.as_slice() else {
        return Err(format!("one row for the one recorded child: {rows:#?}").into());
    };
    let said = row.get(..4).unwrap_or_default();
    assert_eq!(said, words("● Guardrail scout Done"), "{rows:#?}");
    Ok(())
}

/// Dies with a resumed session missing the child of a cell that never returned: the session
/// was killed mid-cell, so no tool result ever settles the cell the row waits on.
#[test]
fn replay_flushes_an_unresolved_antecedent_at_eof() -> TestResult {
    let (spawn, end) = trail_parts()?;
    assert!(
        spawn.spawned_by.is_some(),
        "the recorded spawn names a cell"
    );
    let entries = [
        custom(1, &ChildTrail::Spawned(spawn))?,
        custom(2, &ChildTrail::Ended(end))?,
    ];
    let mut app = app();
    app.replay_entries(&entries);
    let rows = commits(&mut app);
    assert_eq!(
        agent_rows(&rows),
        [words("● Scout Done The child has two persistent rows.")],
        "{rows:#?}"
    );
    Ok(())
}

/// Dies with a resumed session drawing no child at all: one of a family was still running when
/// the session was killed, its trail has no end line, and it held every sibling's row back.
#[test]
fn a_replay_lands_the_ended_children_past_one_the_trail_never_ended() -> TestResult {
    let (spawn, end) = trail_parts()?;
    let lost = ChildSpawned {
        name: "writer".to_owned(),
        id: ChildId("sub-0a1b2c3d".to_owned()),
        session: "01a00000-0000-7000-8000-0000000000ff".to_owned(),
        ..spawn.clone()
    };
    let entries = [
        custom(1, &ChildTrail::Spawned(lost))?,
        custom(2, &ChildTrail::Spawned(spawn))?,
        custom(3, &ChildTrail::Ended(end))?,
    ];
    let mut app = app();
    app.replay_entries(&entries);
    let rows = commits(&mut app);
    assert_eq!(
        agent_rows(&rows),
        [words("● Scout Done The child has two persistent rows.")],
        "the ended child lands, the unfinished one draws nothing: {rows:#?}"
    );
    Ok(())
}

/// A family of three built on the recorded trail lines: the recorded child, one that failed
/// and one a parent stopped, each with its own clock, tokens and cost.
fn recorded_family() -> Result<Vec<(ChildSpawned, ChildEnded)>, Box<dyn Error>> {
    let (spawn, end) = trail_parts()?;
    let member = |name: &str, tail: &str, end: ChildEnded| {
        let spawn = ChildSpawned {
            name: name.to_owned(),
            id: ChildId(format!("sub-{tail}")),
            session: format!("01a00000-0000-7000-8000-0000{tail}"),
            ..spawn.clone()
        };
        let end = ChildEnded {
            name: name.to_owned(),
            id: spawn.id.clone(),
            ..end
        };
        (spawn, end)
    };
    let failed = ChildEnded {
        exit: PROVIDER,
        error: Some("provider error: 429\nretry after 30s".to_owned()),
        tokens: 3_516,
        elapsed_ms: Some(170_250),
        cost: Number::from_f64(0.25),
        answer_preview: None,
        ..end.clone()
    };
    let stopped = ChildEnded {
        exit: ChildExit::Interrupted,
        error: Some("interrupted".to_owned()),
        tokens: 812,
        elapsed_ms: Some(4_000),
        answer_preview: None,
        ..end.clone()
    };
    Ok(vec![
        (spawn.clone(), end.clone()),
        member("guardrail-scout", "82050ef6", failed),
        member("release-plan/écrire-les-notes", "0a1b2c3d", stopped),
    ])
}

fn in_mode(width: usize, mode: TranscriptMode) -> App {
    let mut app = app_at(width);
    while app.mode() != mode {
        app.cycle_mode();
    }
    app
}

/// The tables a live session draws for `family`, every child born under the recorded cell.
fn live_tables(app: &mut App, family: &[(ChildSpawned, ChildEnded)]) -> Vec<Vec<String>> {
    app.reduce_agent(tool_start("call-child"));
    for (spawn, _) in family {
        app.adopt(&update_of(spawn, None), None, Some("call-child"));
    }
    for (spawn, end) in family.iter().rev() {
        app.reduce_child_update(&update_of(spawn, Some(end)));
    }
    app.reduce_agent(tool_end("call-child"));
    drawn_tables(&commits(app))
}

fn replayed(family: &[(ChildSpawned, ChildEnded)]) -> Result<Vec<Entry>, Box<dyn Error>> {
    let spawned = family
        .iter()
        .map(|(spawn, _)| ChildTrail::Spawned(spawn.clone()));
    let ended = family
        .iter()
        .rev()
        .map(|(_, end)| ChildTrail::Ended(end.clone()));
    let lines = spawned.chain(ended).zip(1..);
    lines.map(|(trail, seq)| custom(seq, &trail)).collect()
}

/// Dies with a resumed session reading differently from the one the user watched: a row's
/// clock, tokens, cost or words taken from what this client saw instead of what was recorded.
#[test]
fn replayed_rows_match_live_bytes_in_every_mode_and_after_resize() -> TestResult {
    let family = recorded_family()?;
    let lone = family.get(..1).unwrap_or_default();
    for mode in [
        TranscriptMode::Normal,
        TranscriptMode::Thinking,
        TranscriptMode::Verbose,
    ] {
        for family in [lone, family.as_slice()] {
            let live = live_tables(&mut in_mode(100, mode), family);
            let rows = live.first().map_or(0, |table| agent_rows(table).len());
            assert_eq!(
                (live.len(), rows),
                (1, family.len()),
                "{mode:?}: one table, a row a child: {live:#?}"
            );
            let mut replay = in_mode(100, mode);
            replay.replay_entries(&replayed(family)?);
            assert_eq!(drawn_tables(&commits(&mut replay)), live, "{mode:?}");
            replay.set_width(60);
            let resized = common::flat_trimmed(&replay.reflowed(100));
            let narrow = live_tables(&mut in_mode(60, mode), family);
            assert_ne!(narrow, live, "{mode:?}: sixty columns draw another table");
            assert_eq!(drawn_tables(&resized), narrow, "{mode:?}: after a resize");
        }
    }
    Ok(())
}

/// Dies with a resumed session that forgot a child's first run: live, each run's ending landed
/// as its own row; replayed, the second end line replaced the first before either was drawn.
#[test]
fn replay_commits_every_ending_and_matches_the_live_rows() -> TestResult {
    let (spawn, first) = trail_parts()?;
    let second = ChildEnded {
        exit: ChildExit::Interrupted,
        error: Some("interrupted".to_owned()),
        answer_preview: None,
        elapsed_ms: Some(4_000),
        ..first.clone()
    };
    let mut live = app();
    live.reduce_agent(tool_start("call-child"));
    live.adopt(&update_of(&spawn, None), None, Some("call-child"));
    live.reduce_child_update(&update_of(&spawn, Some(&first)));
    live.reduce_agent(tool_end("call-child"));
    live.reduce_child_update(&update_of(&spawn, None));
    live.reduce_child_update(&update_of(&spawn, Some(&second)));
    let live = tables(&commits(&mut live));
    assert_eq!(
        live,
        [
            [words("● Scout Done The child has two persistent rows.")],
            [words("✕ Scout Stopped interrupted 4s")],
        ],
        "live, each run lands as it ends"
    );
    let mut entries = recorded_entries(ENRICHED_SESSION)?;
    entries.push(custom(99, &ChildTrail::Ended(second))?);
    let mut replay = app();
    replay.replay_entries(&entries);
    assert_eq!(tables(&commits(&mut replay)), live, "replayed");
    Ok(())
}

/// Dies with a resumed session whose table sits under the answer written after it: live, the
/// table landed as its cell settled, above the words the parent then said about the child.
#[test]
fn a_replayed_table_lands_under_its_cell_as_the_live_one_did() -> TestResult {
    let answer = "The scout found two rows.";
    let mut entries = recorded_entries(ENRICHED_SESSION)?;
    let last = entries.iter_mut().rev().find_map(|entry| match entry {
        Entry::Message {
            message: AgentMessage::Assistant { content, .. },
            ..
        } => Some(content),
        _ => None,
    });
    last.ok_or("no closing assistant message")?
        .push(Content::Text {
            text: answer.to_owned(),
            text_signature: None,
        });
    let mut app = app();
    app.replay_entries(&entries);
    let rows = commits(&mut app);
    let at = |needle: &str| rows.iter().position(|row| row.contains(needle));
    let (cell, said) = (at("rlm.run("), at(answer));
    let table = rows
        .iter()
        .position(|row| row.trim_start().starts_with('●'));
    assert_eq!(agent_rows(&rows).len(), 1, "{rows:#?}");
    assert!(
        cell.is_some() && cell < table && table < said,
        "cell at {cell:?}, the child's row at {table:?}, the answer at {said:?}: {rows:#?}"
    );
    Ok(())
}

/// Dies with a history applied twice, as a reattach does, drawing each child twice; and with
/// the row lost on a real screen whose viewport does not start at row zero.
#[test]
fn replayed_rows_reach_a_nonzero_vt100_offset_once() -> TestResult {
    use std::io::Write;
    let mut app = app();
    let entries = recorded_entries(ENRICHED_SESSION)?;
    app.replay_entries(&entries);
    app.replay_entries(&entries);
    let mut backend = common::VT100Backend::with_scrollback(140, 36, 200);
    backend.write_all(b"\n\n\n\n\n\n\n\n")?;
    let mut terminal = yi_tui::terminal::Terminal::new(backend, 3)?;
    yi_tui::render::draw(&mut app, &mut terminal, None);
    let screen: Vec<String> = (0..36)
        .map(|row| terminal.backend().row_text(row))
        .collect();
    assert_eq!(
        agent_rows(&screen),
        [words("● Scout Done The child has two persistent rows.")],
        "{screen:#?}"
    );
    Ok(())
}

/// A fan-out built on the recorded trail lines: `count` children no cell holds back, three of
/// them ended badly so the table that lands names rows as well as dots.
fn fleet(count: usize) -> Result<Vec<(ChildSpawned, ChildEnded)>, Box<dyn Error>> {
    let (spawn, end) = trail_parts()?;
    let member = |index: usize| {
        let spawn = ChildSpawned {
            name: format!("scout-{index:02}"),
            id: ChildId(format!("sub-{index:08x}")),
            session: format!("01a00000-0000-7000-8000-{index:012x}"),
            spawned_by: None,
            ..spawn.clone()
        };
        let (exit, error) = match index {
            1 => (PROVIDER, Some("provider refused")),
            4 => (ChildExit::Interrupted, Some("interrupted")),
            7 => (ChildExit::Reaped, Some("interrupted")),
            _ => (end.exit, None),
        };
        let end = ChildEnded {
            name: spawn.name.clone(),
            id: spawn.id.clone(),
            exit,
            error: error.map(str::to_owned),
            ..end.clone()
        };
        (spawn, end)
    };
    Ok((0..count).map(member).collect())
}

/// A live session that spawned all of `family` and saw its first `ended` children end.
fn piled(family: &[(ChildSpawned, ChildEnded)], ended: usize) -> App {
    let mut app = app();
    for (spawn, _) in family {
        app.adopt(&update_of(spawn, None), None, None);
    }
    for (spawn, end) in family.iter().take(ended) {
        app.reduce_child_update(&update_of(spawn, Some(end)));
    }
    app
}

/// How many children a table shows: the rows it names and the dots its count owns up to.
fn shown(rows: &[String]) -> usize {
    let count = |row: &String| {
        framed(row)
            .last()?
            .strip_suffix(" more")?
            .parse::<usize>()
            .ok()
    };
    let dots = rows.iter().find_map(count).unwrap_or(0);
    agent_rows(rows).len().saturating_add(dots)
}

/// Dies with a straggler keeping every finished sibling out of scrollback: one child that ran
/// on held the ended ones in the live table without bound. Thirty-two wait; the next lands them.
#[test]
fn a_running_child_holds_thirty_two_ended_siblings_and_no_more() -> TestResult {
    for (ended, landed) in [(32, 0), (33, 33)] {
        let family = fleet(ended + 1)?;
        let mut app = piled(&family, ended);
        let rows = commits(&mut app);
        assert_eq!(shown(&rows), landed, "{ended} ended: {rows:#?}");
        assert_eq!(tables(&rows).len(), usize::from(landed > 0), "{rows:#?}");
        let live = common::rows_sized(&mut app, 100, 40)?;
        assert_eq!(
            shown(&live),
            ended + 1 - landed,
            "{ended} ended: what has not landed is still live: {live:#?}"
        );
        let runner = format!("Scout {ended}");
        let named = live.iter().any(|row| row.contains(&runner));
        assert_eq!(
            named,
            landed > 0,
            "the one left is the one that runs: {live:#?}"
        );
    }
    Ok(())
}

/// Dies with a resumed session drawing a pile-up where the live one never did: live, the cap
/// landed thirty-three children above what the parent said next; replayed, they landed under it.
#[test]
fn a_replayed_pile_up_lands_the_table_the_live_one_did_and_where_it_did() -> TestResult {
    let family = fleet(34)?;
    let mut live = piled(&family, 33);
    live.commit_cell(&Cell::Notice {
        text: "parent moved on".to_owned(),
    });
    let live = commits(&mut live);

    let spawned = family
        .iter()
        .map(|(spawn, _)| ChildTrail::Spawned(spawn.clone()));
    let ended = family.iter().take(33);
    let ended = ended.map(|(_, end)| ChildTrail::Ended(end.clone()));
    let trail = spawned.chain(ended).zip(1..);
    let mut entries: Vec<Entry> = trail
        .map(|(trail, seq)| custom(seq, &trail))
        .collect::<Result<_, _>>()?;
    let next = yi_types::message::UserContent::Text("parent moved on".to_owned());
    entries.push(Entry::Message {
        id: "next".to_owned(),
        message: AgentMessage::user_input(next, 0),
        terminate: None,
        parent_id: None,
        seq: 99,
        timestamp: yi_types::message::ATTRIBUTED_SINCE_MS + 99,
    });
    let mut replay = app();
    replay.replay_entries(&entries);
    let replayed = commits(&mut replay);

    assert_eq!(shown(&live), 33, "{live:#?}");
    assert_eq!(drawn_tables(&replayed), drawn_tables(&live));
    for (from, rows) in [("live", &live), ("replayed", &replayed)] {
        let table = rows.iter().position(|row| row.contains(" more"));
        let after = rows.iter().position(|row| row.contains("parent moved on"));
        assert!(
            table.is_some() && table < after,
            "{from}: the table at {table:?}, what came next at {after:?}: {rows:#?}"
        );
    }
    Ok(())
}
