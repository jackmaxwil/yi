//! `yi stats --by failures` and `yi debug report <id>`: Yi's own failures ranked by the calls they
//! cost, what each one needs next, and one of them written up to send.

use std::path::Path;

use serde_json::{Value, json};
use yi_runtime::health::{
    Fix, Fixes, Health, Row, SESSION_CAP, Totals, UNKNOWN_VERSION, Whose, fix_of, scan,
};
use yi_runtime::rollup::{DAY_MS, day_label, now_ms};
use yi_runtime::schedule::Zone;

const VERSION: &str = env!("ARCHITECTURE_VERSION");
const DEFAULT_SPAN: (&str, u64) = ("30d", 30 * DAY_MS);
/// What the trial of rising failures compares: a week against the four before it.
const RISING_SPAN: u64 = 36 * DAY_MS;
const ROWS: usize = 10;
const LINE_CAP: usize = 72;
const BUNDLED: &str = include_str!("../../../../docs/known-fixes.json");
/// Invariant: spelled whole, so the mirror's replace rule sends a public build's reports to GitHub.
const ISSUES: &str = "https://github.com/jackmaxwil/yi/issues/new";

fn bundled() -> Fixes {
    serde_json::from_str(BUNDLED).unwrap_or_default()
}

/// The newest release's list over this build's own; offline, or run from a build tree, this
/// build's alone, and the line saying so.
fn known_fixes() -> (Fixes, Option<String>) {
    let mut fixes = bundled();
    match crate::update::newest_fixes() {
        None => (fixes, None),
        Some(Ok(newer)) => {
            fixes.extend(newer);
            (fixes, None)
        }
        Some(Err(error)) => {
            let note = format!(
                "[the newest release's list of fixes could not be read ({error}); only fixes up to {VERSION} are known here]"
            );
            (fixes, Some(note))
        }
    }
}

fn next_step(row: &Row, fix: &Fix) -> String {
    let report = format!("yi debug report {}", row.id);
    match fix {
        Fix::Newer(version) => format!("fixed in {version}: yi update"),
        Fix::Held(version) => format!("fixed in {version}, which you run"),
        Fix::CameBack(version) => format!("came back in {version}: {report}"),
        Fix::Unknown if row.whose == Whose::Yi => report,
        Fix::Unknown => match row.line.as_str() {
            "refusal:no_key" | "transport:http_401" | "transport:http_403" => {
                format!("yi login {}", row.tool)
            }
            "provider:quota" | "transport:http_429" => {
                format!("{} is limiting you: wait, or switch model", row.tool)
            }
            _ => "yi doctor".to_owned(),
        },
    }
}

fn whose(row: &Row) -> &'static str {
    match row.whose {
        Whose::Yi => "Yi",
        Whose::Setup => "setup",
    }
}

fn row_json(row: &Row, fix: &Fix) -> Value {
    json!({
        "id": row.id, "whose": whose(row), "tool": row.tool, "line": row.line,
        "lost": row.lost, "total": row.total, "sessions": row.sessions, "worst": row.worst,
        "firstMs": row.first_ms, "lastMs": row.last_ms,
        "versions": row.versions, "models": row.models, "next": next_step(row, fix),
    })
}

fn heading(window: &str, totals: Totals, who: &str) -> String {
    format!(
        "{window}, {who}: {} session(s), {} call(s)",
        totals.sessions, totals.calls
    )
}

fn table(rows: &[Row], fixes: &Fixes, top: usize) {
    if rows.is_empty() {
        println!("  no failures of Yi's or of your setup");
        return;
    }
    println!(
        "{:>6} {:>8}  {:<5}  what / next",
        "lost", "sessions", "whose"
    );
    let mut cut = false;
    for row in rows.iter().take(top) {
        let line: String = row.line.chars().take(LINE_CAP).collect();
        cut |= line.len() < row.line.len();
        println!(
            "{:>6} {:>8}  {:<5}  {}: {line}",
            row.lost,
            row.sessions,
            whose(row),
            row.tool
        );
        println!("{:>24}{}", "", next_step(row, &fix_of(row, fixes, VERSION)));
    }
    if rows.len() > top {
        println!(
            "[… {top} of {} failures (--top {top}); the rest: yi stats --by failures --top {}]",
            rows.len(),
            rows.len()
        );
    }
    if cut {
        println!("[… error lines cut at {LINE_CAP} characters (LINE_CAP); whole: --json]");
    }
}

pub(super) fn run(
    dir: &Path,
    span: Option<(&str, u64)>,
    top: Option<usize>,
    json_out: bool,
) -> i32 {
    let (window, span) = span.unwrap_or(DEFAULT_SPAN);
    let now = now_ms();
    let since = now.saturating_sub(span);
    let health = scan(dir, since.min(now.saturating_sub(RISING_SPAN)));
    let (fixes, unread) = known_fixes();
    let rising = health.rising(now);
    let groups = [("your sessions", false), ("automated runs", true)].map(|(who, automated)| {
        (
            who,
            health.totals(automated, since),
            health.rank(automated, since),
        )
    });
    if json_out {
        let [own, automated] = groups.map(|(_, totals, rows)| {
            let rows: Vec<Value> = (rows.iter())
                .map(|row| row_json(row, &fix_of(row, &fixes, VERSION)))
                .collect();
            json!({
                "sessions": totals.sessions, "calls": totals.calls,
                "projectFailures": totals.project, "nudges": totals.nudges,
                "unstamped": totals.unstamped, "rows": rows,
            })
        });
        let out = json!({
            "since": window, "files": health.files, "unreadable": health.unreadable,
            "badLines": health.bad_lines, "version": VERSION, "own": own,
            "automated": automated, "rising": rising, "fixesNote": unread,
        });
        println!("{out}");
        return 0;
    }
    for (who, totals, rows) in &groups {
        if *who == "automated runs" && totals.sessions == 0 {
            continue;
        }
        println!("{}", heading(window, *totals, who));
        table(rows, &fixes, top.unwrap_or(ROWS));
        println!(
            "  also {} command(s) or cells that ran and failed: the project's, not Yi's",
            totals.project
        );
        if totals.nudges > 0 {
            println!(
                "  and {} time(s) a reply of three words or fewer sent Yi back to open to-dos",
                totals.nudges
            );
        }
        println!();
    }
    println!(
        "lost counts at most {SESSION_CAP} a session (SESSION_CAP). A refusal is not always a bug: read the session before calling it one."
    );
    print_notes(
        &health,
        &groups.map(|(_, totals, _)| totals),
        &rising,
        unread,
    );
    0
}

fn print_notes(health: &Health, groups: &[Totals], rising: &[String], unread: Option<String>) {
    let unstamped =
        (groups.iter()).fold(0, |sum: usize, group| sum.saturating_add(group.unstamped));
    if unstamped > 0 {
        println!(
            "[{unstamped} session(s) carry no Yi version: they ran before Yi recorded one, so a fix cannot be checked against them]"
        );
    }
    if !rising.is_empty() {
        println!("rising against the four weeks before (on trial, often wrong):");
        rising.iter().take(ROWS).for_each(|id| println!("  {id}"));
        if rising.len() > ROWS {
            println!(
                "[… {ROWS} of {} rising (ROWS {ROWS}); the rest: --json]",
                rising.len()
            );
        }
    }
    if health.unreadable > 0 || health.bad_lines > 0 {
        println!(
            "[skipped {} unreadable file(s) and {} unparseable line(s) of {} file(s) read; every figure leaves them out]",
            health.unreadable, health.bad_lines, health.files
        );
    }
    unread.iter().for_each(|note| println!("{note}"));
}

/// Writes one failure up to send and says where; nothing is sent. The error's own words are left
/// out unless asked for, since they can hold a path, a name or a line of the person's code.
pub(crate) fn report(dir: &Path, id: &str, with_text: bool) -> i32 {
    let since = now_ms().saturating_sub(DEFAULT_SPAN.1);
    let health = scan(dir, since);
    let found = [false, true].into_iter().find_map(|automated| {
        let rows = health.rank(automated, since);
        rows.into_iter().find(|row| row.id == id)
    });
    let Some(row) = found else {
        eprintln!(
            "error: no failure `{id}` in the last {}; `yi stats --by failures` lists them",
            DEFAULT_SPAN.0
        );
        return 1;
    };
    let (fixes, unread) = known_fixes();
    print!(
        "{}",
        written(&row, &fix_of(&row, &fixes, VERSION), with_text)
    );
    unread.iter().for_each(|note| eprintln!("{note}"));
    eprintln!("nothing was sent; read it, then file it at {ISSUES}");
    0
}

fn counted(counts: &std::collections::BTreeMap<String, u64>) -> String {
    let each: Vec<String> = counts
        .iter()
        .map(|(name, n)| format!("{name} ({n})"))
        .collect();
    match each.is_empty() {
        true => UNKNOWN_VERSION.to_owned(),
        false => each.join(", "),
    }
}

fn written(row: &Row, fix: &Fix, with_text: bool) -> String {
    let zone = Zone::local();
    let fixed = match fix {
        Fix::Unknown => "no known fix".to_owned(),
        Fix::Newer(version) => format!("fixed in {version}, newer than this build"),
        Fix::Held(version) => format!("fixed in {version}; not seen on it"),
        Fix::CameBack(version) => format!("came back in {version}"),
    };
    let mut out = format!(
        "Yi failure {}\n\n- lost: {} call(s) in {} session(s), {} at most in one\n- seen: {} to {}\n- on Yi: {}\n- models: {}\n- fix: {fixed}\n- this build: {VERSION}, {} {}\n",
        row.id,
        row.total,
        row.sessions,
        row.worst,
        day_label(&zone, row.first_ms),
        day_label(&zone, row.last_ms),
        counted(&row.versions),
        counted(&row.models),
        std::env::consts::OS,
        std::env::consts::ARCH,
    );
    if with_text {
        out.push_str(&format!(
            "- error: {}\n",
            yi_runtime::health::masked(&row.line)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies when the list the binary carries stops parsing: every fix would read as unknown.
    #[test]
    fn the_bundled_fixes_parse() -> Result<(), Box<dyn std::error::Error>> {
        let fixes: Fixes = serde_json::from_str(BUNDLED)?;
        assert_eq!(fixes, bundled());
        Ok(())
    }
}
