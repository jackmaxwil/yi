use std::error::Error;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Output;

use serde_json::{Value, json};

use crate::cli_surfaces::NO_KERNEL;
use crate::workspace::Workspace;

type TestResult = Result<(), Box<dyn Error>>;

/// Every section a long-lived config carries; the bad key sits one level down among good ones.
const GOOD: &str = r#"{
  "model": "faux/faux-1",
  "thinking": "medium",
  "models": { "primary": "faux/faux-1", "summarizer": "faux/faux-1" },
  "kernel": { "prewarm": false },
  "permissions": { "mode": "auto", "allow": ["bash git status"] },
  "console": { "sidebar": "hidden", "projectOrder": ["/tmp/other-root"] },
  "mcp": { "enabled": false },
  "bash": { "autoBackgroundMs": 60000 },
  "plans": { "dir": "docs/plans" },
  "memory": { "importClaude": false }
}
"#;

fn bad() -> String {
    GOOD.replace(
        r#""sidebar": "hidden","#,
        r#""sidebar": "hidden", "dock": "left","#,
    )
}

fn paths(workspace: &Workspace) -> [PathBuf; 2] {
    let yi = workspace.0.join("home/.yi");
    [yi.join("config.json"), yi.join("config.last-good.json")]
}

fn start(workspace: &Workspace) -> Result<Output, Box<dyn Error>> {
    std::fs::write(workspace.project().join("note.txt"), "alpha\n")?;
    workspace.yi(&["fetch", "local://note.txt"])
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A hand edit that breaks one key among many good ones once stopped every start; now Yi runs on
/// the copy the last good start kept, says so, and never rewrites the user's file.
#[test]
fn one_bad_key_runs_on_the_last_good_copy_and_says_so() -> TestResult {
    let workspace = Workspace::new("config-shadow")?;
    let [config, shadow] = paths(&workspace);
    std::fs::write(&config, GOOD)?;
    let kept = start(&workspace)?;
    assert_eq!(kept.status.code(), Some(0), "{}", stderr(&kept));
    assert_eq!(std::fs::read_to_string(&shadow)?, GOOD);
    assert_eq!(
        std::fs::metadata(&shadow)?.permissions().mode() & 0o777,
        0o600
    );

    std::fs::write(&config, bad())?;
    let ran = start(&workspace)?;
    let said = stderr(&ran);
    assert_eq!(ran.status.code(), Some(0), "{said}");
    assert!(
        said.contains("dock") && said.contains(&*shadow.to_string_lossy()),
        "{said}"
    );
    assert_eq!(std::fs::read_to_string(&config)?, bad());
    assert_eq!(std::fs::read_to_string(&shadow)?, GOOD);
    let row = doctor_row(&workspace, "last-good")?;
    assert_eq!(row["status"], "fail", "{row}");
    assert!(
        row["detail"]
            .as_str()
            .is_some_and(|said| said.contains("dock")),
        "{row}"
    );
    let memory = doctor_row(&workspace, "claude-memory")?;
    let off = (memory["detail"].as_str())
        .is_some_and(|said| said.starts_with("memory.importClaude is off"));
    assert!(
        off,
        "the copy's opt-out reaches readers outside the start: {memory}"
    );
    Ok(())
}

fn doctor_row(workspace: &Workspace, name: &str) -> Result<Value, Box<dyn Error>> {
    let doctor = workspace.yi_env(&["doctor", "--json"], NO_KERNEL)?;
    let rows: Value = serde_json::from_slice(&doctor.stdout)?;
    let row = (rows.as_array().ok_or("doctor rows")?.iter())
        .find(|row| row["name"] == name)
        .ok_or_else(|| format!("no {name} row in {rows}"))?;
    Ok(row.clone())
}

/// The run takes its settings from the copy: the model is set nowhere but there, so a copy read
/// as an empty config would end `yi ask` with "no model configured".
#[test]
fn a_run_on_the_copy_takes_the_copys_settings() -> TestResult {
    let workspace = Workspace::new("config-shadow-ask")?;
    let [config, shadow] = paths(&workspace);
    std::fs::write(&shadow, GOOD)?;
    std::fs::write(&config, bad())?;
    let asked = workspace.yi(&["ask", "hello"])?;
    assert_eq!(asked.status.code(), Some(0), "{}", stderr(&asked));
    Ok(())
}

/// Each session a worker opens or resumes starts with the notice while the file is broken, and
/// none does once the file loads again, though the worker started on the copy.
#[test]
fn every_session_opens_with_the_notice_until_the_file_loads() -> TestResult {
    let workspace = Workspace::new("config-shadow-sessions")?;
    let [config, shadow] = paths(&workspace);
    std::fs::write(&shadow, GOOD)?;
    std::fs::write(&config, bad())?;
    let home = workspace.0.join("home");
    let mut client = crate::acp_protocol::AcpClient::spawn_in(
        crate::yi_bin::yi_command(&home),
        &workspace.project(),
        &["--model", "faux/faux-1"],
    )?;
    client.request("1", "initialize", json!({"protocolVersion": 2}))?;
    let cwd = json!({"cwd": workspace.project(), "mcpServers": []});
    let first_update = |frames: &[Value]| {
        let update = frames
            .iter()
            .find(|frame| frame["method"] == "session/update");
        update.map(|frame| frame["params"]["update"].clone())
    };
    let mut id = String::new();
    for n in ["2", "3"] {
        let frames = client.request(n, "session/new", cwd.clone())?;
        let first = first_update(&frames).ok_or_else(|| format!("no update in {frames:?}"))?;
        assert_eq!(first["sessionUpdate"], "_yi/notice", "{frames:?}");
        assert!(
            first["text"]
                .as_str()
                .is_some_and(|text| text.contains("dock"))
        );
        id = (frames.last())
            .and_then(|frame| frame["result"]["sessionId"].as_str())
            .ok_or("no id")?
            .to_owned();
        let built = |frame: &Value| frame["params"]["sessionId"] == id.as_str();
        client.read_until(|frame| {
            built(frame) && frame["params"]["update"]["sessionUpdate"] == "_yi/config"
        })?;
    }
    client.request("4", "session/close", json!({"sessionId": id}))?;
    let resume = json!({"sessionId": id, "cwd": workspace.project()});
    let frames = client.request("5", "session/resume", resume.clone())?;
    let first = first_update(&frames).ok_or_else(|| format!("no update in {frames:?}"))?;
    assert_eq!(first["sessionUpdate"], "_yi/notice", "{frames:?}");

    std::fs::write(&config, GOOD)?;
    client.request("6", "session/close", json!({"sessionId": id}))?;
    let frames = client.request("7", "session/resume", resume)?;
    assert!(
        first_update(&frames).is_none_or(|update| update["sessionUpdate"] != "_yi/notice"),
        "{frames:?}"
    );
    client.finish()
}

/// A value pasted where it does not belong, an API key say, is echoed by the parse error: quoted
/// for a map, backticked for an enum or a number. The notice goes to every client of the server,
/// so neither it nor stderr may carry the value; the line still says where.
#[test]
fn a_misplaced_value_never_reaches_the_notice_or_stderr() -> TestResult {
    let cases = [
        (
            r#"{ "enabled": false }"#,
            r#""pasted-value-7f3a""#,
            "pasted-value-7f3a",
        ),
        (
            r#""medium""#,
            r#""pasted-variant-7f3a""#,
            "pasted-variant-7f3a",
        ),
        (
            r#"{ "prewarm": false }"#,
            r#"{ "prewarm": 987654321 }"#,
            "987654321",
        ),
    ];
    for (good, misplaced, secret) in cases {
        let workspace = Workspace::new("config-shadow-secret")?;
        let [config, shadow] = paths(&workspace);
        std::fs::write(&shadow, GOOD)?;
        std::fs::write(&config, GOOD.replace(good, misplaced))?;
        let said = stderr(&start(&workspace)?);
        assert!(
            said.contains("last good copy") && !said.contains(secret),
            "{said}"
        );
        let frames = workspace.acp(
            &["--model", "faux/faux-1"],
            &[
                json!({"jsonrpc": "2.0", "id": "1", "method": "initialize",
                    "params": {"protocolVersion": 2}}),
                json!({"jsonrpc": "2.0", "id": "2", "method": "session/new",
                    "params": {"cwd": workspace.project(), "mcpServers": []}}),
            ],
        )?;
        let notice = (frames.iter())
            .find(|frame| frame["params"]["update"]["sessionUpdate"] == "_yi/notice")
            .and_then(|frame| frame["params"]["update"]["text"].as_str())
            .ok_or_else(|| format!("no _yi/notice in {frames:?}"))?;
        assert!(
            notice.contains(" line ") && !notice.contains(secret),
            "{notice}"
        );
    }
    Ok(())
}

/// An allow entry that is not `TOOL PATTERN` parses, yet every session refuses it: it fails the
/// load like a parse error, so Yi runs on the copy and the copy keeps the good bytes.
#[test]
fn a_bad_allow_entry_runs_on_the_copy_and_keeps_it() -> TestResult {
    let workspace = Workspace::new("config-shadow-allow")?;
    let [config, shadow] = paths(&workspace);
    std::fs::write(&config, GOOD)?;
    assert_eq!(start(&workspace)?.status.code(), Some(0));
    let typo = GOOD.replace(
        r#"["bash git status"]"#,
        r#"["bash git status", "pasted-allow-7f3a"]"#,
    );
    std::fs::write(&config, typo)?;
    let asked = workspace.yi(&["ask", "hello"])?;
    let said = stderr(&asked);
    assert_eq!(asked.status.code(), Some(0), "{said}");
    assert!(
        said.contains("permissions.allow entry 2") && said.contains("last good copy"),
        "{said}"
    );
    assert!(
        !said.contains("pasted-allow-7f3a"),
        "the entry's own text reached the notice: {said}"
    );
    assert_eq!(std::fs::read_to_string(&shadow)?, GOOD);
    Ok(())
}

/// The solo TUI draws over the stderr line, so its session opens with the same notice in-app.
#[test]
fn a_solo_session_on_the_copy_shows_the_notice() -> TestResult {
    let workspace = Workspace::new("config-shadow-tui")?;
    let [config, shadow] = paths(&workspace);
    std::fs::write(&shadow, GOOD)?;
    std::fs::write(&config, bad())?;
    let (keys, frames) = (workspace.0.join("keys"), workspace.0.join("frames"));
    std::fs::write(&keys, "wait-frame 5000 faux-1\nquit\n")?;
    let drove = crate::yi_bin::yi_command(&workspace.0.join("home"))
        .args([
            "tui",
            "--headless",
            "--model",
            "faux/faux-1",
            "--size",
            "250x30",
        ])
        .arg("--session-dir")
        .arg(workspace.0.join("sessions"))
        .arg("--keys")
        .arg(&keys)
        .arg("--frames")
        .arg(&frames)
        .current_dir(workspace.project())
        .output()?;
    assert!(drove.status.success(), "{}", stderr(&drove));
    let entries = crate::session_files::frame_entries(&frames)?;
    let last = std::fs::read_to_string(entries.last().ok_or("no frames dumped")?.path())?;
    assert!(
        last.lines().any(|row| row.contains("unknown field `dock`")),
        "{last}"
    );
    Ok(())
}

/// `yi update` probes a release with `--version`: a release that cannot read the user's config
/// must fail it even with a good copy kept, or the install replaces a yi that could.
#[test]
fn the_update_probe_refuses_a_config_it_cannot_read_even_with_a_copy_kept() -> TestResult {
    let workspace = Workspace::new("config-shadow-probe")?;
    let [config, shadow] = paths(&workspace);
    std::fs::write(&shadow, GOOD)?;
    std::fs::write(&config, bad())?;
    let probed = workspace.yi(&["--version"])?;
    assert_eq!(probed.status.code(), Some(2));
    assert!(stderr(&probed).contains("dock"), "{}", stderr(&probed));
    std::fs::remove_file(&shadow)?;
    std::fs::write(&config, GOOD)?;
    assert_eq!(workspace.yi(&["--version"])?.status.code(), Some(0));
    assert!(!shadow.exists(), "a probe is not a start and keeps no copy");
    Ok(())
}

/// A copy this build cannot read is no fallback, so `yi doctor` fails it while the file loads.
#[test]
fn the_doctor_fails_a_copy_this_build_cannot_read() -> TestResult {
    let workspace = Workspace::new("config-shadow-doctor")?;
    let [config, shadow] = paths(&workspace);
    std::fs::write(&config, GOOD)?;
    std::fs::write(&shadow, bad())?;
    let row = doctor_row(&workspace, "last-good")?;
    assert_eq!(row["status"], "fail", "{row}");
    Ok(())
}

/// With no copy, or a copy that no longer loads either, the start still ends naming the key.
#[test]
fn no_usable_copy_exits_2_naming_the_key() -> TestResult {
    for copy in [None, Some("{\"sidebar\": true}")] {
        let workspace = Workspace::new("config-shadow-none")?;
        let [config, shadow] = paths(&workspace);
        std::fs::write(&config, bad())?;
        if let Some(copy) = copy {
            std::fs::write(&shadow, copy)?;
        }
        let refused = start(&workspace)?;
        assert_eq!(refused.status.code(), Some(2), "{copy:?}");
        assert!(stderr(&refused).contains("dock"), "{}", stderr(&refused));
        assert_eq!(
            std::fs::read(&shadow).ok().as_deref(),
            copy.map(str::as_bytes)
        );
    }
    Ok(())
}

/// Eight starts at once each keep the copy: every one renames a whole file of its own, so none
/// warns and the copy is the file.
#[test]
fn starts_at_once_all_leave_a_whole_copy() -> TestResult {
    let workspace = Workspace::new("config-shadow-race")?;
    let [config, shadow] = paths(&workspace);
    std::fs::write(&config, GOOD)?;
    std::fs::write(workspace.project().join("note.txt"), "alpha\n")?;
    let home = workspace.0.join("home");
    let children = (0..8)
        .map(|_| {
            (crate::yi_bin::yi_command(&home))
                .args(["fetch", "local://note.txt", "--cwd"])
                .arg(workspace.project())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
        })
        .collect::<Result<Vec<_>, _>>()?;
    for child in children {
        let run = child.wait_with_output()?;
        assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
        assert!(!stderr(&run).contains("warning"), "{}", stderr(&run));
    }
    assert_eq!(std::fs::read_to_string(&shadow)?, GOOD);
    let litter: Vec<String> = std::fs::read_dir(workspace.0.join("home/.yi"))?
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".config"))
        .collect();
    assert!(litter.is_empty(), "{litter:?}");
    Ok(())
}

/// The copy follows the bytes, not the clock: an edit that keeps the old timestamp is still kept.
#[test]
fn an_edit_that_keeps_its_timestamp_is_still_kept() -> TestResult {
    let workspace = Workspace::new("config-shadow-mtime")?;
    let [config, shadow] = paths(&workspace);
    std::fs::write(&config, GOOD)?;
    let stamp = std::fs::metadata(&config)?.modified()?;
    assert_eq!(start(&workspace)?.status.code(), Some(0));
    let edited = GOOD.replace("medium", "high");
    std::fs::write(&config, &edited)?;
    std::fs::File::options()
        .write(true)
        .open(&config)?
        .set_modified(stamp)?;
    assert_eq!(start(&workspace)?.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&shadow)?, edited);
    Ok(())
}
