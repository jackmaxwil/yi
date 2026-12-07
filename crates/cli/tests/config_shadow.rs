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
  "plans": { "dir": "docs/plans" }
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

/// A key a newer build wrote (#2023) once stopped every start; now Yi runs on the copy the last
/// good start kept, says so on stderr and in a new session, and never rewrites the user's file.
#[test]
fn one_bad_key_runs_on_the_last_good_copy_and_every_new_session_says_so() -> TestResult {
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
    let doctor = workspace.yi_env(&["doctor", "--json"], NO_KERNEL)?;
    let rows: Value = serde_json::from_slice(&doctor.stdout)?;
    let row = (rows.as_array().ok_or("doctor rows")?.iter())
        .find(|row| row["name"] == "last-good")
        .ok_or_else(|| format!("no last-good row in {rows}"))?;
    assert_eq!(row["status"], "fail", "{row}");
    assert!(
        row["detail"]
            .as_str()
            .is_some_and(|said| said.contains("dock")),
        "{row}"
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
    let notice = frames
        .iter()
        .find(|frame| frame["params"]["update"]["sessionUpdate"] == "_yi/notice")
        .and_then(|frame| frame["params"]["update"]["text"].as_str())
        .ok_or_else(|| format!("no _yi/notice in {frames:?}"))?;
    assert!(
        notice.contains("dock") && notice.contains("last good copy"),
        "{notice}"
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
