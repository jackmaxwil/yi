//! `yi stats --by failures`, `yi debug report` and the start notice, through the real binary over
//! the runtime tests' recorded lines.

use std::error::Error;

use serde_json::{Value, json};

use crate::session_files::session_text;
use crate::workspace::Workspace;

type TestResult = Result<(), Box<dyn Error>>;

const LINES: &str = include_str!("../../runtime/tests/fixtures/health/lines.json");
const SPAWN: &str = "uncategorised/ea5be773da09";

/// `kinds` failures that differ in their words, `times` of each, in one session dated now.
fn failing(workspace: &Workspace, kinds: usize, times: usize, said: &str) -> TestResult {
    let lines: Value = serde_json::from_str(LINES)?;
    let now = yi_runtime::rollup::now_ms() - 60_000;
    let mut out = vec![lines["header"].to_string(), lines["build"].to_string()];
    for n in 0..kinds * times {
        let mut line = lines["spawn"].clone();
        line["timestamp"] = json!(now + n as u64);
        line["message"]["toolCallId"] = json!(format!("call-{n}"));
        let word = ["", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k"];
        let kind = word.get(n / times).ok_or("too many kinds")?;
        line["message"]["content"][0]["text"] = json!(format!("{kind}{said}"));
        out.push(line.to_string());
    }
    let dir = workspace.0.join("home/.yi/sessions/--p--");
    std::fs::create_dir_all(&dir)?;
    Ok(std::fs::write(
        dir.join("1_a.jsonl"),
        out.join("\n") + "\n",
    )?)
}

fn yi(workspace: &Workspace, args: &[&str]) -> Result<(i32, String, String), Box<dyn Error>> {
    let out = crate::yi_bin::yi_command(&workspace.0.join("home"))
        .args(args)
        .current_dir(workspace.project())
        .output()?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let code = out.status.code().ok_or("killed")?;
    Ok((code, text(&out.stdout), text(&out.stderr)))
}

const OPEN_FILES: &str = "failed to spawn: Too many open files (os error 24)";

#[test]
fn stats_by_failures_names_the_next_step_and_the_rows_it_cut() -> TestResult {
    let workspace = Workspace::new("health-stats")?;
    failing(&workspace, 11, 2, OPEN_FILES)?;
    let (code, said, _) = yi(&workspace, &["stats", "--by", "failures"])?;
    assert_eq!(code, 0, "{said}");
    assert!(
        said.contains("30d, your sessions: 1 session(s), 22 call(s)"),
        "{said}"
    );
    assert!(
        said.contains(
            "[… 10 of 11 failures (--top 10); the rest: yi stats --by failures --top 11]"
        ),
        "{said}"
    );
    let (_, whole, _) = yi(&workspace, &["stats", "--by", "failures", "--top", "11"])?;
    assert!(
        whole.contains(&format!("yi debug report {SPAWN}")),
        "{whole}"
    );
    assert!(!whole.contains("[…"), "{whole}");
    Ok(())
}

/// Dies when one session's table counts an answer the gate held as a failed tool call.
#[test]
fn a_held_answer_is_no_error_in_one_sessions_table() -> TestResult {
    let workspace = Workspace::new("health-held")?;
    let lines: Value = serde_json::from_str(LINES)?;
    let id = lines["header"]["id"].as_str().ok_or("no id")?;
    // A session is opened from the directory named after the one the command runs in.
    let cwd = workspace.project().canonicalize()?;
    let name = format!("-{}--", cwd.to_string_lossy().replace('/', "-"));
    let dir = workspace.0.join("home/.yi/sessions").join(name);
    std::fs::create_dir_all(&dir)?;
    let mut held = lines["held"].clone();
    held["seq"] = json!(1);
    let session = format!("{}\n{held}\n", lines["header"]);
    std::fs::write(dir.join(format!("1_{id}.jsonl")), session)?;
    let (code, json, said) = yi(&workspace, &["stats", id, "--json"])?;
    assert_eq!(code, 0, "{said}");
    let folded: Value = serde_json::from_str(&json)?;
    let row = &folded["tools"][0];
    assert_eq!(
        (&row["tool"], &row["calls"], &row["errors"]),
        (&json!("answer"), &json!(1), &json!(0)),
        "{folded}"
    );
    Ok(())
}

/// Dies when a report to send carries the error's own words unasked, or a key when asked.
#[test]
fn a_report_holds_no_error_words_unless_asked_and_never_a_key() -> TestResult {
    let workspace = Workspace::new("health-report")?;
    let key = ["sk-ant-", "api03-", &"Ab3dEf6h".repeat(5)].concat();
    failing(
        &workspace,
        1,
        3,
        &format!("cannot read /Users/ann/plans with {key}"),
    )?;
    let (_, json, _) = yi(&workspace, &["stats", "--by", "failures", "--json"])?;
    let folded: Value = serde_json::from_str(&json)?;
    let id = folded["own"]["rows"][0]["id"].as_str().ok_or("no row")?;
    let (code, bare, said) = yi(&workspace, &["debug", "report", id])?;
    assert_eq!(code, 0, "{said}");
    assert!(
        bare.contains(id) && bare.contains("calls: 3 in 1 session(s)"),
        "{bare}"
    );
    assert!(bare.contains("on Yi: 0.1613.0 (3)"), "{bare}");
    assert!(!bare.contains("ann"), "{bare}");
    assert!(said.contains("nothing was sent"), "{said}");
    let (_, worded, _) = yi(&workspace, &["debug", "report", id, "with-text"])?;
    assert!(
        worded.contains("/Users/ann/plans") && !worded.contains(&key),
        "{worded}"
    );
    let (code, _, said) = yi(&workspace, &["debug", "report", "held/000000000000"])?;
    assert_eq!(code, 1, "{said}");
    Ok(())
}

/// Dies when a session carries no version, or a second turn on the same build stamps it again.
#[test]
fn a_turn_stamps_its_session_with_the_build_once() -> TestResult {
    let workspace = Workspace::new("health-stamp")?;
    for args in [
        &["ask", "--model", "faux/faux-1", "hi"][..],
        &["ask", "--model", "faux/faux-1", "--continue", "hi"],
    ] {
        let out = workspace.yi(args)?;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let text = session_text(&workspace.0.join("home/sessions"))?;
    let stamps: Vec<&str> = text
        .lines()
        .filter(|line| line.contains("\"yi_build\""))
        .collect();
    assert_eq!(stamps.len(), 1, "{stamps:?}");
    let version = String::from_utf8(workspace.yi(&["--version"])?.stdout)?;
    let stamp: Value = serde_json::from_str(stamps.first().ok_or("no stamp")?)?;
    let stamped = stamp["data"]["version"].as_str().ok_or("no version")?;
    assert!(version.contains(stamped), "{stamped} is not {version}");
    Ok(())
}

/// Opens three sessions in one worker: which of them said the line. The client names
/// `<dir>/sessions`, which here is the default one.
fn opened(workspace: &Workspace) -> Result<Vec<bool>, Box<dyn Error>> {
    let yi_dir = workspace.0.join("home/.yi");
    let mut client = crate::acp_protocol::AcpClient::spawn_in(
        crate::yi_bin::yi_command(&workspace.0.join("home")),
        &yi_dir,
        &["--model", "faux/faux-1"],
    )?;
    client.request("1", "initialize", json!({"protocolVersion": 2}))?;
    let mut noticed = Vec::new();
    for n in ["2", "3", "4"] {
        let cwd = json!({"cwd": workspace.project(), "mcpServers": []});
        let mut frames = client.request(n, "session/new", cwd)?;
        let id = (frames.last())
            .and_then(|frame| frame["result"]["sessionId"].as_str())
            .ok_or("no id")?
            .to_owned();
        frames.extend(client.read_until(|frame| {
            frame["params"]["sessionId"] == id.as_str()
                && frame["params"]["update"]["sessionUpdate"] == "_yi/config"
        })?);
        noticed.push(frames.iter().any(|frame| {
            let text = frame["params"]["update"]["text"].as_str();
            text.is_some_and(|text| text.contains("`bash` failed 25 times in one session"))
        }));
        // The lock is taken before the count's thread starts, so no lock is no count.
        let waited = std::time::Instant::now();
        while yi_dir.join("health.flock").exists()
            && !yi_dir.join("health.json").exists()
            && waited.elapsed().as_secs() < 20
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    client.finish()?;
    Ok(noticed)
}

/// The first session counts, the next opens with the line, and the one after does not; with the
/// setting off nothing is counted at all.
#[test]
fn a_flood_opens_the_next_session_with_one_line() -> TestResult {
    let workspace = Workspace::new("health-notice")?;
    failing(&workspace, 1, 25, OPEN_FILES)?;
    assert_eq!(opened(&workspace)?, [false, true, false]);

    let quiet = Workspace::new("health-notice-off")?;
    failing(&quiet, 1, 25, OPEN_FILES)?;
    let config = quiet.0.join("home/.yi/config.json");
    std::fs::write(config, "{\"health\": {\"notice\": false}}")?;
    assert_eq!(opened(&quiet)?, [false, false, false]);
    assert!(!quiet.0.join("home/.yi/health.flock").exists());
    Ok(())
}
