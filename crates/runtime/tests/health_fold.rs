//! Yi's own failures folded from session files. `fixtures/health/lines.json` holds one recorded line
//! of each sort, its text shortened; the tests vary the ids and the clock.

use std::error::Error;
use std::path::Path;

use serde_json::{Value, json};
use yi_runtime::health::{
    Fix, Fixes, Row, SESSION_CAP, Whose, check_daily, fix_of, scan, take_notice,
};
use yi_runtime::rollup::{DAY_MS, now_ms};

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

const LINES: &str = include_str!("fixtures/health/lines.json");

/// One session file: each part is a recorded line's name and how many times it happened.
fn session(dir: &Path, name: &str, at: u64, parts: &[(&str, usize)]) -> TestResult {
    let lines: Value = serde_json::from_str(LINES)?;
    let mut out = vec![lines["header"].to_string()];
    for (part, times) in parts {
        for _ in 0..*times {
            let mut line = lines[*part].clone();
            let n = out.len();
            line["timestamp"] = json!(at + n as u64);
            if line["message"]["toolCallId"].is_string() {
                line["message"]["toolCallId"] = json!(format!("call-{name}-{n}"));
            }
            out.push(line.to_string());
        }
    }
    let path = dir.join(format!("{name}.jsonl"));
    std::fs::create_dir_all(path.parent().ok_or("a session has a directory")?)?;
    Ok(std::fs::write(path, out.join("\n") + "\n")?)
}

fn row<'a>(rows: &'a [Row], tool: &str) -> Result<&'a Row, Box<dyn Error>> {
    Ok(rows
        .iter()
        .find(|row| row.tool == tool)
        .ok_or_else(|| format!("no {tool} row in {rows:?}"))?)
}

/// Dies when one runaway session outranks a failure thirty sessions met.
#[test]
fn a_runaway_session_counts_for_at_most_the_cap() -> TestResult {
    let dir = Scratch::new("yi-health-cap")?;
    session(&dir, "--p--/1_flood", 1000, &[("spawn", 40)])?;
    for n in 0..30 {
        session(
            &dir,
            &format!("--p--/{n}_wide"),
            5000 + n * 100,
            &[("held", 1)],
        )?;
    }
    let rows = scan(&dir, 0).rank(false, 0);
    let (wide, flood) = (row(&rows, "answer")?, row(&rows, "bash")?);
    assert_eq!((wide.lost, wide.sessions), (30, 30));
    assert_eq!(
        (flood.lost, flood.total, flood.worst),
        (SESSION_CAP, 40, 40)
    );
    assert_eq!(rows.first().map(|row| row.tool.as_str()), Some("answer"));
    Ok(())
}

/// Dies when one damaged reply line is parsed, and counted as damaged, once for each failure after it.
#[test]
fn a_reply_is_read_once_however_many_calls_failed_after_it() -> TestResult {
    let dir = Scratch::new("yi-health-reply")?;
    session(&dir, "--p--/1_a", 1000, &[("spawn", 3)])?;
    let path = dir.join("--p--/1_a.jsonl");
    let text = std::fs::read_to_string(&path)?;
    let (header, calls) = text.split_once('\n').ok_or("no header")?;
    std::fs::write(
        &path,
        format!("{header}\n{{\"role\":\"assistant\"\n{calls}"),
    )?;
    let health = scan(&dir, 0);
    assert_eq!((health.totals(false, 0).calls, health.bad_lines), (3, 1));
    Ok(())
}

/// Dies when the person's own failing command, or a call they stopped, is counted as Yi's.
#[test]
fn a_failing_command_is_the_projects_and_a_stopped_call_nobodys() -> TestResult {
    let dir = Scratch::new("yi-health-project")?;
    session(
        &dir,
        "--p--/1_a",
        1000,
        &[("exit", 3), ("aborted", 2), ("provider", 1)],
    )?;
    let health = scan(&dir, 0);
    let rows = health.rank(false, 0);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let login = row(&rows, "kimi")?;
    assert_eq!(
        (login.whose, login.line.as_str()),
        (Whose::Setup, "transport:http_403")
    );
    let totals = health.totals(false, 0);
    assert_eq!((totals.calls, totals.project), (5, 3));
    Ok(())
}

/// Dies when a refusal splits into a row per tool or per number: the audit's largest failure did.
#[test]
fn one_refusal_is_one_row_whatever_it_named() -> TestResult {
    let dir = Scratch::new("yi-health-one-row")?;
    session(&dir, "--p--/1_a", 1000, &[("not_run", 2), ("held", 1)])?;
    let path = dir.join("--p--/1_a.jsonl");
    let text = std::fs::read_to_string(&path)?;
    let other = (text.replace("Tool call \\\"ipython\\\"", "Tool call \\\"read\\\""))
        .replace("\"toolName\":\"ipython\"", "\"toolName\":\"read\"")
        .replace("1000, 900, 1800, 2700", "7")
        .replace("call---p--", "call-other");
    std::fs::write(dir.join("--p--/2_b.jsonl"), other)?;
    let rows = scan(&dir, 0).rank(false, 0);
    let counted: Vec<_> = rows.iter().map(|row| (row.total, row.sessions)).collect();
    assert_eq!(counted, [(4, 2), (2, 2)], "{rows:?}");
    Ok(())
}

/// Dies when a bot's runs are ranked among the person's, or a subagent is counted as a session.
#[test]
fn automated_runs_and_subagents_land_with_their_root() -> TestResult {
    let dir = Scratch::new("yi-health-groups")?;
    session(
        &dir,
        "pr-rounds/x/1_bot",
        1000,
        &[("unattended", 1), ("spawn", 3)],
    )?;
    session(
        &dir,
        "pr-rounds/x/1_bot/children/2_c",
        2000,
        &[("spawn", 1)],
    )?;
    session(&dir, "--p--/3_own", 3000, &[("build", 1), ("exit", 1)])?;
    session(&dir, "--p--/3_own/children/4_c", 4000, &[("spawn", 1)])?;
    let health = scan(&dir, 0);
    let (own, bots) = (health.rank(false, 0), health.rank(true, 0));
    assert_eq!(
        (row(&bots, "bash")?.total, row(&bots, "bash")?.sessions),
        (4, 1)
    );
    assert_eq!(row(&own, "bash")?.total, 1);
    let versions: Vec<&String> = row(&own, "bash")?.versions.keys().collect();
    assert_eq!(versions, ["0.1613.0"], "a subagent ran on its root's build");
    assert_eq!(
        (
            health.totals(false, 0).unstamped,
            health.totals(true, 0).unstamped
        ),
        (0, 1)
    );
    Ok(())
}

/// Dies when a fork, which copies its parent's lines, doubles what the parent lost.
#[test]
fn a_forks_copied_calls_count_once() -> TestResult {
    let dir = Scratch::new("yi-health-fork")?;
    session(&dir, "--p--/1_a", 1000, &[("spawn", 3)])?;
    std::fs::copy(dir.join("--p--/1_a.jsonl"), dir.join("--p--/2_fork.jsonl"))?;
    assert_eq!(row(&scan(&dir, 0).rank(false, 0), "bash")?.total, 3);
    Ok(())
}

/// Dies when an ordinary short reply is read as "go on": the list must be open and Yi stopped.
#[test]
fn a_short_reply_counts_only_over_open_to_dos() -> TestResult {
    let dir = Scratch::new("yi-health-nudge")?;
    let called = ("exit", 1);
    session(
        &dir,
        "--p--/1_open",
        1000,
        &[called, ("todo", 1), ("stop", 1), ("user", 1)],
    )?;
    session(
        &dir,
        "--p--/2_none",
        2000,
        &[called, ("stop", 1), ("user", 1)],
    )?;
    session(
        &dir,
        "--p--/3_first",
        3000,
        &[called, ("todo", 1), ("user", 1)],
    )?;
    assert_eq!(scan(&dir, 0).totals(false, 0).nudges, 1);
    Ok(())
}

#[test]
fn a_fix_is_newer_held_or_came_back_by_the_versions_seen() -> TestResult {
    let dir = Scratch::new("yi-health-fix")?;
    session(&dir, "--p--/1_a", 1000, &[("build", 1), ("spawn", 1)])?;
    let rows = scan(&dir, 0).rank(false, 0);
    let seen = row(&rows, "bash")?;
    let fixed = |at: &str| Fixes::from([(seen.id.clone(), at.to_owned())]);
    let named = |at: &str| at.to_owned();
    assert_eq!(fix_of(seen, &Fixes::new(), "0.1613.0"), Fix::Unknown);
    assert_eq!(
        fix_of(seen, &fixed("0.1614.0"), "0.1613.0"),
        Fix::Newer(named("0.1614.0"))
    );
    assert_eq!(
        fix_of(seen, &fixed("0.1614.0"), "0.1614.0"),
        Fix::Held(named("0.1614.0"))
    );
    // Compared as numbers: as text 0.999.0 is the later of the two.
    assert_eq!(
        fix_of(seen, &fixed("0.999.0"), "0.1614.0"),
        Fix::CameBack(named("0.1613.0"))
    );
    Ok(())
}

fn checked(home: &Path) -> Result<Option<String>, Box<dyn Error>> {
    let check = check_daily(home, &home.join("sessions"), "0.1613.0").ok_or("no check was due")?;
    check.join().map_err(|_| "the check died")?;
    Ok(take_notice(home))
}

/// Dies when the line is said twice, said for a bot, or said one short of the cap.
#[test]
fn a_flood_is_said_once_and_only_past_the_cap() -> TestResult {
    let flood = usize::try_from(SESSION_CAP)?;
    let at = now_ms().saturating_sub(DAY_MS / 2);
    let home = Scratch::new("yi-health-said")?;
    session(&home, "sessions/--p--/1_a", at, &[("spawn", flood)])?;
    assert_eq!(
        checked(&home)?.as_deref(),
        Some(
            "Yi health: `bash` failed 25 times in one session for the same reason. See it with `yi stats --by failures`, or ask me about it."
        )
    );
    assert_eq!(take_notice(&home), None);
    assert!(
        check_daily(&home, &home.join("sessions"), "0.1613.0").is_none(),
        "checked twice in a day"
    );
    std::fs::write(home.join(".yi/health.json"), {
        let mut state: Value =
            serde_json::from_slice(&std::fs::read(home.join(".yi/health.json"))?)?;
        state["checkedMs"] = json!(at.saturating_sub(DAY_MS));
        state.to_string()
    })?;
    assert_eq!(
        checked(&home)?,
        None,
        "the same failure on the same version"
    );

    let quiet = Scratch::new("yi-health-quiet")?;
    session(&quiet, "sessions/--p--/1_a", at, &[("spawn", flood - 1)])?;
    session(
        &quiet,
        "sessions/pr-rounds/2_b",
        at,
        &[("unattended", 1), ("spawn", 60)],
    )?;
    session(&quiet, "sessions/--p--/3_c", at, &[("exit", 60)])?;
    assert_eq!(checked(&quiet)?, None);
    Ok(())
}

/// Dies when a steady failure is called rising, or a new one in several sessions is missed.
#[test]
fn only_a_failure_past_its_usual_rate_is_rising() -> TestResult {
    let dir = Scratch::new("yi-health-rising")?;
    let now = now_ms();
    for week in 0..5_u64 {
        let at = now.saturating_sub(week * 7 * DAY_MS + DAY_MS);
        let fresh = if week == 0 { 4 } else { 0 };
        for n in 0..3 {
            let name = format!("--p--/{week}{n}_a");
            session(
                &dir,
                &name,
                at + n * 1000,
                &[("exit", 100), ("held", 4), ("spawn", fresh)],
            )?;
        }
    }
    let health = scan(&dir, 0);
    let new = row(&health.rank(false, 0), "bash")?.id.clone();
    assert_eq!(health.rising(now), [new]);
    Ok(())
}
