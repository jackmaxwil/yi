use std::error::Error;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::Arc;

use serde_json::{Value, json};
use yi_runtime::plan::authority::{Submission, submit};
use yi_runtime::plan::ops::{Actor, PlanEngine};
use yi_runtime::plan::store::PlanStore;
use yi_types::plan::doc::PlanId;

use crate::repo::{git, init_repo};
use crate::yi_bin::{yi_command, yi_command_homeless};

use crate::prompt_slots_support::prompt_slots;
use crate::session_files::{first_session_file, recursive_files, session_files, session_text};
use crate::workspace::Workspace;

type TestResult = Result<(), Box<dyn Error>>;

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// D85's row for the login verbs (D191): a key piped on stdin lands 0600 in the
/// token store, an id with no built-in login stores the pasted key with no profile file, and bare `yi logout`
/// clears even a token whose profile is gone. The login fast path answers before
/// the shared flags parse, so the binary is driven directly.
#[test]
fn login_logout_round_trip() -> TestResult {
    let workspace = Workspace::new("login")?;
    let home = workspace.0.join("home");
    let login = |args: &[&str], stdin_text: &str| -> Result<Output, Box<dyn Error>> {
        use std::io::Write;
        use std::process::Stdio;
        let mut command = yi_command(&home);
        let mut child = command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or("stdin")?
            .write_all(stdin_text.as_bytes())?;
        Ok(child.wait_with_output()?)
    };

    let listed = login(&["login", "--list"], "")?;
    assert_eq!(listed.status.code(), Some(0));
    assert!(stdout(&listed).contains("openai"), "{}", stdout(&listed));

    let malformed = login(&["login", "bo/gus"], "")?;
    assert_eq!(malformed.status.code(), Some(2));
    let complaint = String::from_utf8_lossy(&malformed.stderr).into_owned();
    assert!(complaint.contains("not a provider id"), "{complaint}");

    let oauth_only = login(&["login", "kimi"], "sk-not-a-login\n")?;
    assert_eq!(oauth_only.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&oauth_only.stderr).contains(".yi/oauth/kimi.json"));
    assert!(!home.join(".yi/providers/tokens/kimi.json").exists());

    let unlisted = login(&["login", "newgw"], "sk-newgw\n")?;
    assert_eq!(unlisted.status.code(), Some(0), "{:?}", unlisted);
    assert!(!home.join(".yi/oauth/newgw.json").exists());
    let stored: Value = serde_json::from_str(&std::fs::read_to_string(
        home.join(".yi/providers/tokens/newgw.json"),
    )?)?;
    assert_eq!(stored["kind"], "key");
    assert_eq!(stored["access"], "sk-newgw");

    // A dotted id config.json accepts logs in too, in a token file of its own.
    let dotted = login(&["login", "gw.local"], "sk-dotted\n")?;
    assert_eq!(dotted.status.code(), Some(0), "{:?}", dotted);
    assert!(home.join(".yi/providers/tokens/gw.local.json").exists());

    // The documented path: the key comes from stdin, never argv.
    let saved = login(&["login", "openai"], "sk-test-pasted\n")?;
    assert_eq!(saved.status.code(), Some(0), "{:?}", saved);
    let token = home.join(".yi/providers/tokens/openai.json");
    let stored: Value = serde_json::from_str(&std::fs::read_to_string(&token)?)?;
    assert_eq!(stored["kind"], "key");
    assert_eq!(stored["access"], "sk-test-pasted");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&token)?.permissions().mode() & 0o777,
            0o600
        );
    }

    // A shipped provider with no profile of its own takes the same pasted key.
    assert!(stdout(&listed).contains("fireworks"), "{}", stdout(&listed));
    let fireworks = login(&["login", "fireworks"], "fw_test_key\n")?;
    assert_eq!(fireworks.status.code(), Some(0), "{:?}", fireworks);
    assert!(home.join(".yi/providers/tokens/fireworks.json").exists());

    assert!(stdout(&listed).contains("exa"), "{}", stdout(&listed));
    let exa = login(&["login", "exa"], "exa-test-key\n")?;
    assert_eq!(exa.status.code(), Some(0), "{:?}", exa);
    let exa_token = home.join(".yi/providers/tokens/exa.json");
    let stored: Value = serde_json::from_str(&std::fs::read_to_string(&exa_token)?)?;
    assert_eq!(stored["kind"], "key");
    assert_eq!(stored["access"], "exa-test-key");
    let config = home.join(".yi/config.json");
    if config.exists() {
        let text = std::fs::read_to_string(&config)?;
        assert!(!text.contains("exa-test-key"), "{text}");
    }
    let doctor = yi_command(&home).args(["doctor"]).output()?;
    let doctor_out = stdout(&doctor);
    assert!(
        doctor_out.contains("exa") && doctor_out.contains("yi-oauth store"),
        "{doctor_out}"
    );
    assert!(!doctor_out.contains("exa-test-key"), "{doctor_out}");
    assert_eq!(login(&["logout", "exa"], "")?.status.code(), Some(0));
    assert!(!exa_token.exists(), "logout exa removes the stored key");

    // A token whose profile was never written still logs out.
    std::fs::write(
        home.join(".yi/providers/tokens/lonely.json"),
        r#"{"version":1,"kind":"key","access":"x"}"#,
    )?;
    let claude = home.join(".yi/providers/tokens/anthropic.json");
    std::fs::write(&claude, r#"{"version":1,"kind":"key","access":"x"}"#)?;
    assert_eq!(login(&["logout", "claude"], "")?.status.code(), Some(0));
    assert!(
        !claude.exists(),
        "`logout claude` removes the token `login claude` stores"
    );
    let cleared = login(&["logout"], "")?;
    assert_eq!(cleared.status.code(), Some(0));
    assert!(!token.exists(), "openai token removed");
    assert!(!home.join(".yi/providers/tokens/lonely.json").exists());
    Ok(())
}
fn claude_login_config_error(home: &std::path::Path, operation: &str) -> TestResult {
    std::fs::write(home.join(".yi/config.last-good.json"), "{}")?;
    let output = yi_command(home)
        .args(["login", "claude", "--no-browser"])
        .env_remove("HTTPS_PROXY")
        .env_remove("HTTP_PROXY")
        .stdin(std::process::Stdio::null())
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains(&format!(
            "error: cannot {operation} {}:",
            home.join(".yi/config.json").display()
        )),
        "{stderr}"
    );
    assert!(output.stdout.is_empty(), "{}", stdout(&output));
    Ok(())
}

#[test]
fn claude_login_refuses_bad_config_json() -> TestResult {
    let workspace = Workspace::new("claude-login-bad-config")?;
    let home = workspace.0.join("home");
    for contents in ["{", r#"{"claude":{"orgUuid":2}}"#] {
        std::fs::write(home.join(".yi/config.json"), contents)?;
        claude_login_config_error(&home, "parse")?;
    }
    Ok(())
}

#[test]
fn claude_login_refuses_bad_config_read() -> TestResult {
    let workspace = Workspace::new("claude-login-unreadable-config")?;
    let home = workspace.0.join("home");
    let config = home.join(".yi/config.json");
    std::fs::remove_file(&config)?;
    std::fs::create_dir(&config)?;
    claude_login_config_error(&home, "read")
}

#[test]
fn openai_codex_login_warns_only_for_a_user_profile() -> TestResult {
    let _reserved = std::net::TcpListener::bind("127.0.0.1:1455")?;
    let workspace = Workspace::new("openai-codex-warning")?;
    let home = workspace.0.join("home");
    let built_in = yi_command(&home)
        .args(["login", "openai-codex", "--no-browser"])
        .output()?;
    let built_in_stderr = String::from_utf8_lossy(&built_in.stderr);
    assert_eq!(built_in.status.code(), Some(1), "{built_in_stderr}");
    assert!(
        !built_in_stderr.contains("profile you supplied"),
        "{built_in_stderr}"
    );

    let profile = home.join(".yi/oauth/openai-codex.json");
    std::fs::create_dir_all(profile.parent().ok_or("profile parent")?)?;
    std::fs::write(
        profile,
        json!({
            "kind": "oauth-code",
            "client_id": "test-client",
            "authorize": "https://example.invalid/authorize",
            "token": "https://example.invalid/token",
            "callback_port": 1455
        })
        .to_string(),
    )?;
    let user_profile = yi_command(&home)
        .args(["login", "openai-codex", "--no-browser"])
        .output()?;
    let user_profile_stderr = String::from_utf8_lossy(&user_profile.stderr);
    assert_eq!(user_profile.status.code(), Some(1), "{user_profile_stderr}");
    assert!(
        user_profile_stderr.contains("profile you supplied"),
        "{user_profile_stderr}"
    );
    Ok(())
}

fn ask(workspace: &Workspace, prompt: &str, extra: &[&str]) -> Result<Output, Box<dyn Error>> {
    let mut args = vec!["ask", "--model", "faux/faux-1"];
    args.extend_from_slice(extra);
    args.push(prompt);
    workspace.yi(&args)
}

#[test]
fn continue_resumes_the_leaf_session() -> TestResult {
    let workspace = Workspace::new("continue")?;
    ask(&workspace, "first", &[])?;
    ask(&workspace, "second", &["--continue"])?;

    let listed: Value =
        serde_json::from_str(&stdout(&workspace.yi(&["sessions", "--json", "list"])?))?;
    let sessions = listed.as_array().ok_or("list is not an array")?;
    assert_eq!(sessions.len(), 1, "--continue must not open a second file");

    let id = sessions
        .first()
        .and_then(|entry| entry.get("id"))
        .and_then(Value::as_str)
        .ok_or("no session id")?;
    let shown = stdout(&workspace.yi(&["sessions", "show", id])?);
    assert!(shown.contains("first"), "{shown}");
    assert!(shown.contains("second"), "{shown}");
    Ok(())
}

#[test]
fn fresh_ask_starts_its_own_session() -> TestResult {
    let workspace = Workspace::new("fresh")?;
    ask(&workspace, "first", &[])?;
    ask(&workspace, "second", &[])?;
    let listed: Value =
        serde_json::from_str(&stdout(&workspace.yi(&["sessions", "--json", "list"])?))?;
    assert_eq!(listed.as_array().map(Vec::len), Some(2));
    Ok(())
}

/// A review round's prompt is a whole diff; one argv string past Linux's 128 KiB cap is E2BIG, so
/// `yi ask -` reads the prompt from stdin, all of it, and an empty stdin is a usage error.
#[test]
fn ask_reads_a_prompt_past_the_argument_cap_from_stdin() -> TestResult {
    use std::io::Write;
    use std::process::Stdio;
    let workspace = Workspace::new("ask-stdin")?;
    let run = |text: &str| -> Result<Output, Box<dyn Error>> {
        let mut child = yi_command(&workspace.0.join("home"))
            .args(["ask", "--model", "faux/faux-1", "--json", "-"])
            .arg("--session-dir")
            .arg(workspace.0.join("home/sessions"))
            .arg("--cwd")
            .arg(workspace.project())
            .current_dir(workspace.project())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or("stdin")?
            .write_all(text.as_bytes())?;
        Ok(child.wait_with_output()?)
    };
    let prompt = format!(
        "diff --git a/r.rs b/r.rs\n{}end of the round",
        "+    let café = seats(finding, probes);\n".repeat(5_000)
    );
    assert!(prompt.len() > 128 * 1024, "{}", prompt.len());
    let answered = run(&prompt)?;
    assert_eq!(answered.status.code(), Some(0), "{answered:?}");
    let asked = stdout(&answered)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| event.get("type").and_then(Value::as_str) == Some("agent_end"))
        .and_then(|end| end.pointer("/messages/0/content").cloned());
    assert_eq!(
        asked.as_ref().and_then(Value::as_str),
        Some(prompt.as_str()),
        "the model is asked all of stdin"
    );

    let empty = run("")?;
    assert_eq!(empty.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&empty.stderr).contains("no prompt on stdin"));
    let last: Value = serde_json::from_str(stdout(&empty).lines().last().ok_or("no stdout")?)?;
    assert_eq!(last["type"], "final", "{last}");
    assert_eq!(last["class"], "refusal:config", "{last}");
    Ok(())
}

/// A `--schema` answer is the newest message holding a matching value. A reader narrated
/// "`lines[0]`" before a read, or answered and then wrapped up its todos in prose; both exited 3.
#[test]
fn a_schema_answer_is_the_newest_message_that_matches() -> TestResult {
    use yi_runtime::faux::{faux_text, faux_tool_call};
    use yi_types::message::StopReason::{Stop, ToolUse};
    let workspace = Workspace::new("schema-newest")?;
    std::fs::write(workspace.project().join("r.rs"), "let lines = vec![1];\n")?;
    let json = r#"{"refuted": true, "reason": "r.rs never indexes past 0"}"#;
    let read = || {
        faux_tool_call(
            "c0",
            "read",
            json!({"path": "r.rs"})
                .as_object()
                .cloned()
                .unwrap_or_default(),
        )
    };
    let runs = [
        [
            (
                vec![faux_text("Let me read `lines[0]` first."), read()],
                ToolUse,
            ),
            (vec![faux_text(json)], Stop),
        ],
        [
            (vec![faux_text(json), read()], ToolUse),
            (vec![faux_text("The JSON {above} is my answer.")], Stop),
        ],
    ];
    let schema = r#"{"type":"object","required":["refuted","reason"],"properties":{"refuted":{"type":"boolean"},"reason":{"type":"string"}}}"#;
    for (n, run) in runs.iter().enumerate() {
        let script = turns_script(&workspace, &format!("script-{n}"), run)?;
        let answered = ask(
            &workspace,
            "break the claim",
            &["--faux", &script, "--schema", schema],
        )?;
        let said = String::from_utf8_lossy(&answered.stderr).into_owned();
        assert_eq!(answered.status.code(), Some(0), "run {n}: {said}");
        let value: Value = serde_json::from_str(stdout(&answered).trim())?;
        assert_eq!(value.get("refuted"), Some(&json!(true)), "run {n}: {value}");
    }
    Ok(())
}

fn bash_true(id: &str) -> yi_types::message::Content {
    let mut args = serde_json::Map::new();
    args.insert("command".into(), "true".into());
    yi_runtime::faux::faux_tool_call(id, "bash", args)
}

const ANSWER: &str = "Done. The file holds three lines and no tabs.";

/// A session the store wrote: a turn that said `Let me look.` and ran bash, then one that said [`ANSWER`].
fn recorded_two_turns(workspace: &Workspace) -> Result<String, Box<dyn Error>> {
    use yi_runtime::faux::faux_text;
    use yi_types::message::StopReason::{Stop, ToolUse};
    let turns = [
        (vec![faux_text("Let me look."), bash_true("c0")], ToolUse),
        (vec![faux_text(ANSWER)], Stop),
    ];
    let script = turns_script(workspace, "two-turns", &turns)?;
    let recorded = ask(workspace, "look", &["--faux", &script])?;
    assert_eq!(recorded.status.code(), Some(0), "{recorded:?}");
    let files = session_files(&workspace.0.join("home/sessions"))?;
    Ok(files.first().ok_or("no session")?.display().to_string())
}

/// Dies with the turns run together: `Let me look.Done.` told a script nothing of where the
/// narration ended and the answer began. A turn that said nothing between two that did adds no gap.
#[test]
fn a_turn_that_said_text_ends_with_a_blank_line_before_the_next_turns_text() -> TestResult {
    use yi_runtime::faux::faux_text;
    use yi_types::message::StopReason::{Stop, ToolUse};
    let workspace = Workspace::new("turn-gap")?;
    let turns = [
        (vec![faux_text("A."), bash_true("c0")], ToolUse),
        (vec![bash_true("c1")], ToolUse),
        (vec![faux_text(ANSWER)], Stop),
    ];
    let silent = turns_script(&workspace, "silent-middle", &turns)?;
    let recorded = recorded_two_turns(&workspace)?;
    for (script, before) in [(recorded, "Let me look.\n\n"), (silent, "A.\n\n")] {
        let said = ask(&workspace, "look", &["--faux", &script])?;
        assert_eq!(stdout(&said), format!("{before}{ANSWER}\n"), "{said:?}");
    }
    Ok(())
}

/// Dies with `--no-deltas` unknown: a script wanting the finished messages had to `grep -v
/// message_update`. Inert without `--json` or on another verb it would read as a filter that matched nothing.
#[test]
fn no_deltas_drops_the_message_update_lines_and_only_those() -> TestResult {
    let workspace = Workspace::new("no-deltas")?;
    let recorded = recorded_two_turns(&workspace)?;
    let kinds = |extra: &[&str]| -> Result<Vec<String>, Box<dyn Error>> {
        let args = [&["--faux", recorded.as_str(), "--json"][..], extra].concat();
        let run = ask(&workspace, "look", &args)?;
        assert_eq!(run.status.code(), Some(0), "{run:?}");
        let event = |line: &str| serde_json::from_str::<Value>(line);
        let kind = |line| Ok(event(line)?["type"].as_str().ok_or("no type")?.to_owned());
        stdout(&run).lines().map(kind).collect()
    };
    let (full, lean) = (kinds(&[])?, kinds(&["--no-deltas"])?);
    assert!(full.iter().any(|kind| kind == "message_update"), "{full:?}");
    let kept: Vec<_> = full.into_iter().filter(|k| k != "message_update").collect();
    assert_eq!(lean, kept);
    let tail: Vec<_> = lean.iter().rev().take(2).map(String::as_str).collect();
    assert_eq!(tail, ["final", "agent_end"]);

    let mut argv = vec!["--faux", recorded.as_str()];
    argv.extend("--model faux/faux-1 --json --no-deltas look on".split(' '));
    let asked = workspace.yi(&argv)?;
    assert_eq!(asked.status.code(), Some(0), "{asked:?}");
    assert!(!stdout(&asked).contains("message_update"), "{asked:?}");

    let plain = ask(&workspace, "look", &["--faux", &recorded, "--no-deltas"])?;
    let bare = workspace.yi(&["stats", "--no-deltas"])?;
    let other = workspace.yi(&["stats", "--json", "--no-deltas"])?;
    let console = workspace.yi(&["--json", "--no-deltas"])?;
    for (run, said) in [
        (plain, "needs `yi ask --json`"),
        (bare, "needs `yi ask --json`"),
        (other, "needs `yi ask --json`"),
        (console, "needs `yi ask --json`"),
    ] {
        let stderr = String::from_utf8_lossy(&run.stderr).into_owned();
        assert_eq!(
            (run.status.code(), stderr.contains(said)),
            (Some(2), true),
            "{stderr}"
        );
    }
    Ok(())
}

/// A granted directory that does not exist, or that the sandbox must keep closed, ended the run
/// before the model answered; a good one let it through. The grant belongs to the run that named
/// it: the ledger keeps none, so a `--continue` that omits the flag does not inherit it.
/// The binary's answer, not this process's: a test binary has no `__contain`, so on Linux it alone
/// would say no sandbox while the `yi` it runs refuses the grant.
fn the_binary_contains() -> bool {
    yi_tools::set_wrapper(crate::yi_bin::bin().to_path_buf());
    yi_tools::Sandbox::available()
}

#[test]
fn allow_write_refuses_a_protected_or_missing_dir_and_takes_a_real_one() -> TestResult {
    let workspace = Workspace::new("allow-write")?;
    let (yi_dir, missing) = (
        workspace.0.join("home").join(".yi"),
        workspace.project().join("no-such-dir"),
    );
    // A guarded dir is refused only under a containment profile: with none, nothing is contained
    // and a grant widens nothing. A dir that does not exist is refused on every host.
    let guarded = if the_binary_contains() { 2 } else { 0 };
    for (dir, want) in [(&yi_dir, guarded), (&missing, 2)] {
        let dir = dir.to_string_lossy();
        let run = ask(&workspace, "look", &["--allow-write", &dir])?;
        let stderr = String::from_utf8_lossy(&run.stderr).into_owned();
        assert_eq!(run.status.code(), Some(want), "{dir}: {stderr}");
        assert!(want != 2 || stderr.contains("allow-write"), "{stderr}");
    }
    write_config(
        &workspace,
        &json!({"permissions": {"allowWrite": [missing]}}).to_string(),
    )?;
    let configured = ask(&workspace, "look", &[])?;
    assert_eq!(configured.status.code(), Some(2), "{configured:?}");
    write_config(
        &workspace,
        &json!({"permissions": {"allowWrite": [workspace.project()]}}).to_string(),
    )?;
    let run = ask(
        &workspace,
        "look",
        &["--allow-write", &workspace.project().to_string_lossy()],
    )?;
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    let granted = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("allow-write-config-{}", std::process::id()));
    std::fs::create_dir_all(&granted)?;
    write_config(
        &workspace,
        &json!({"permissions": {"allowWrite": [granted]}}).to_string(),
    )?;
    let made = granted.join("made");
    let command = format!("touch '{}'", made.display());
    let script = bash_script(&workspace, &command, Some("done"))?;
    let configured = ask(&workspace, "look", &["--faux", &script, "--yolo"])?;
    assert_eq!(configured.status.code(), Some(0), "{configured:?}");
    assert!(made.exists());
    std::fs::remove_dir_all(granted)?;
    let ledger = session_text(&workspace.0.join("home/sessions"))?;
    assert!(
        !ledger.contains(yi_types::permission::PERMISSION_RULE_ENTRY),
        "{ledger}"
    );
    Ok(())
}

/// A relative grant resolves against the invocation directory, not the claimed lane under `$HOME`.
#[test]
fn allow_write_relative_dir_uses_the_invocation_directory() -> TestResult {
    let workspace = Workspace::new("allow-write-relative")?;
    crate::repo::init_repo(&workspace.project())?;
    std::fs::create_dir(workspace.project().join("relative-grant"))?;
    let run = ask(&workspace, "look", &["--allow-write", "relative-grant"])?;
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    Ok(())
}

/// The grant reached through `permissions.allowWrite` is refused where the flag's is, so a config
/// chain that stops delivering the value fails here instead of granting nothing.
#[test]
fn allow_write_from_config_refuses_a_protected_dir() -> TestResult {
    let workspace = Workspace::new("allow-write-config")?;
    let yi_dir = workspace.0.join("home").join(".yi");
    std::fs::create_dir_all(&yi_dir)?;
    std::fs::write(
        yi_dir.join("config.json"),
        serde_json::to_string(&json!({
            "permissions": {"allowWrite": [yi_dir.to_string_lossy()]}
        }))?,
    )?;
    let run = ask(&workspace, "look", &[])?;
    let refused = run.status.code() == Some(2);
    assert_eq!(refused, the_binary_contains(), "{run:?}");
    Ok(())
}

#[test]
fn sessions_rm_removes_the_session() -> TestResult {
    let workspace = Workspace::new("rm")?;
    ask(&workspace, "only", &[])?;
    let listed: Value =
        serde_json::from_str(&stdout(&workspace.yi(&["sessions", "--json", "list"])?))?;
    let id = listed
        .get(0)
        .and_then(|entry| entry.get("id"))
        .and_then(Value::as_str)
        .ok_or("no session id")?
        .to_owned();
    let family = workspace.0.join("home/sessions/family");
    std::fs::create_dir_all(family.join(&id))?;
    std::fs::write(family.join(&id).join("note.json"), "{}")?;
    std::fs::create_dir_all(family.join("other"))?;
    let clock = workspace.0.join("home/sessions/schedules").join(&id);
    std::fs::create_dir_all(&clock)?;
    std::fs::write(clock.join("scheduled-jobs.json"), "{}")?;
    let mailbox = workspace
        .0
        .join(format!("home/sessions/channels/mail-{id}.json"));
    assert!(mailbox.exists(), "a root kept no mailbox to remove");
    workspace.yi(&["sessions", "rm", &id])?;
    let after: Value =
        serde_json::from_str(&stdout(&workspace.yi(&["sessions", "--json", "list"])?))?;
    assert_eq!(after.as_array().map(Vec::len), Some(0));
    assert!(
        !family.join(&id).exists(),
        "the D242 board outlives its session"
    );
    assert!(
        family.join("other").exists(),
        "rm reached another session's board"
    );
    assert!(!clock.exists(), "a removed session's clocks stayed on disk");
    assert!(
        !mailbox.exists(),
        "a removed session's mailbox stayed on disk"
    );
    Ok(())
}

/// `list` scans the raw file for a name fact; `show` replays it through `SessionStore`,
/// which must carry the same name through (a session named after creation still shows it).
#[test]
fn show_json_carries_the_name_a_session_file_sets() -> TestResult {
    let workspace = Workspace::new("show-name")?;
    let cwd = workspace.project().display().to_string();
    let session_dir = workspace
        .0
        .join("home/sessions")
        .join(yi_runtime::session_store::session_directory_name(&cwd));
    std::fs::create_dir_all(&session_dir)?;
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../types/tests/fixtures/v4-golden.jsonl");
    std::fs::copy(fixture, session_dir.join("1_fixture-a.jsonl"))?;

    let shown: Value = serde_json::from_str(&stdout(&workspace.yi(&[
        "sessions",
        "--json",
        "show",
        "fixture-a",
    ])?))?;
    assert_eq!(
        shown["session"]["name"].as_str(),
        Some("Golden Fixture v4"),
        "{shown}"
    );
    Ok(())
}

/// Dies with a failing command listed as ok: a non-zero exit is unflagged now, so `show` reads
/// the exit from `details` to keep calling it an error.
#[test]
fn show_calls_an_unflagged_nonzero_exit_an_error() -> TestResult {
    let workspace = Workspace::new("show-exit")?;
    let cwd = workspace.project().display().to_string();
    let session_dir = workspace
        .0
        .join("home/sessions")
        .join(yi_runtime::session_store::session_directory_name(&cwd));
    std::fs::create_dir_all(&session_dir)?;
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../types/tests/fixtures/v4-golden.jsonl");
    let golden = std::fs::read_to_string(fixture)?;
    let failed = golden.replace(
        r#""details":{"exit":0,"lines":3}"#,
        r#""details":{"exitCode":1}"#,
    );
    assert_ne!(failed, golden, "the exit must be planted");
    std::fs::write(session_dir.join("1_fixture-a.jsonl"), failed)?;
    let shown = stdout(&workspace.yi(&["sessions", "show", "fixture-a"])?);
    assert!(shown.contains("bash (error)"), "{shown}");
    Ok(())
}

/// The scrub masked every id and the loader refuses duplicates, so they are re-minted as a chain
/// and the header becomes session `recorded`.
fn reminted(scrubbed: &str) -> Result<String, Box<dyn Error>> {
    let mut rows = Vec::new();
    let mut parent = Value::Null;
    for (index, line) in scrubbed.lines().enumerate() {
        let mut row: Value = serde_json::from_str(line)?;
        let id = if index == 0 {
            json!("recorded")
        } else {
            json!(format!("e{index}"))
        };
        row["id"] = id.clone();
        if row.get("parentId").is_some() {
            row["parentId"] = std::mem::replace(&mut parent, id);
        } else if index > 0 {
            parent = id;
        }
        rows.push(row.to_string());
    }
    Ok(rows.join("\n") + "\n")
}

/// Dies with an old session's list reading differently after the todo merge: `yi todo` over a
/// recorded session prints what the pre-merge binary printed for it, byte for byte.
#[test]
fn yi_todo_reads_a_recorded_session_as_before_the_merge() -> TestResult {
    let workspace = Workspace::new("todo-before")?;
    let cwd = workspace.project().display().to_string();
    let session_dir = workspace
        .0
        .join("home/sessions")
        .join(yi_runtime::session_store::session_directory_name(&cwd));
    std::fs::create_dir_all(&session_dir)?;
    std::fs::write(
        session_dir.join("1_recorded.jsonl"),
        reminted(include_str!(
            "../../tui/tests/fixtures/sessions/01a0d6e4.jsonl"
        ))?,
    )?;
    let output = workspace.yi(&["todo"])?;
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), include_str!("fixtures/todo-before.txt"));
    Ok(())
}

#[test]
fn schema_validates_the_answer() -> TestResult {
    let workspace = Workspace::new("schema")?;
    let schema = r#"{"type":"object","required":["name"],"properties":{"name":{"type":"string"}}}"#;

    // The faux provider echoes the prompt, so the prompt is the answer.
    let matching = ask(&workspace, r#"{"name":"yi"}"#, &["--schema", schema])?;
    assert_eq!(matching.status.code(), Some(0));
    let answer: Value = serde_json::from_str(stdout(&matching).trim())?;
    assert_eq!(answer.get("name").and_then(Value::as_str), Some("yi"));

    let mismatched = ask(&workspace, r#"{"other":1}"#, &["--schema", schema])?;
    assert_eq!(mismatched.status.code(), Some(3));
    assert!(stdout(&mismatched).trim().is_empty(), "no prose on failure");

    let prose = ask(&workspace, "not json at all", &["--schema", schema])?;
    assert_eq!(prose.status.code(), Some(3));
    // A void review round's only evidence is this line: what the model said, cut loudly at 160.
    let said = String::from_utf8_lossy(&prose.stderr).into_owned();
    assert!(
        said.contains(r#"began: "faux: not json at all" (21 of 21 characters"#),
        "{said}"
    );
    for (fill, notice) in [
        (154, "(160 of 160 characters"),
        (155, "(160 of 161 characters"),
    ] {
        let long = ask(&workspace, &"x".repeat(fill), &["--schema", schema])?;
        let said = String::from_utf8_lossy(&long.stderr).into_owned();
        assert!(said.contains(notice), "{fill}: {said}");
    }

    let bad = workspace.project().join("bad.json");
    std::fs::write(&bad, "[1]")?;
    let malformed = ask(
        &workspace,
        r#"{"name":"yi"}"#,
        &["--schema", &bad.display().to_string()],
    )?;
    assert_eq!(
        malformed.status.code(),
        Some(2),
        "a malformed schema is the caller's error, refused before the model runs"
    );
    assert!(
        String::from_utf8_lossy(&malformed.stderr).contains("expected a schema object"),
        "{}",
        String::from_utf8_lossy(&malformed.stderr)
    );
    Ok(())
}

#[test]
fn undo_restores_the_files_a_turn_changed() -> TestResult {
    let workspace = Workspace::new("undo")?;
    let kept = workspace.project().join("kept.txt");
    let created = workspace.project().join("created.txt");
    std::fs::write(&kept, "before\n")?;
    let script = tool_script(
        &workspace,
        &[
            ("write", json!({"path": "kept.txt", "content": "after\n"})),
            ("write", json!({"path": "created.txt", "content": "new\n"})),
        ],
        Some("written"),
    )?;
    ask(&workspace, "start a turn", &["--faux", &script])?;
    assert_eq!(std::fs::read_to_string(&kept)?, "after\n");

    let undone = workspace.yi(&["undo"])?;
    if git_missing(&undone) {
        return Ok(());
    }
    assert_eq!(undone.status.code(), Some(0), "{}", stdout(&undone));
    assert_eq!(std::fs::read_to_string(&kept)?, "before\n");
    assert!(!created.exists());

    workspace.yi(&["undo"])?;
    assert_eq!(std::fs::read_to_string(&kept)?, "after\n");
    assert_eq!(std::fs::read_to_string(&created)?, "new\n");
    Ok(())
}

#[test]
fn undo_with_a_sentence_restores_nothing_and_names_the_ask() -> TestResult {
    let workspace = Workspace::new("undo-sentence")?;
    let kept = workspace.project().join("kept.txt");
    std::fs::write(&kept, "before\n")?;
    let script = tool_script(
        &workspace,
        &[("write", json!({"path": "kept.txt", "content": "after\n"}))],
        Some("written"),
    )?;
    ask(&workspace, "start a turn", &["--faux", &script])?;
    let refused = workspace.yi(&["undo", "the", "last", "edit"])?;
    assert_eq!(refused.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&refused.stderr).trim(),
        "error: `yi undo` takes only `list`; to ask the model: yi ask undo the last edit"
    );
    assert_eq!(std::fs::read_to_string(&kept)?, "after\n");
    Ok(())
}

/// A hand edit after the turn is out of scope (b, c) or, on a path the turn wrote, kept and
/// named (d): `yi undo` moves only what the turn changed.
#[test]
fn undo_moves_only_what_the_turn_wrote() -> TestResult {
    let workspace = Workspace::new("undo-scope")?;
    let project = workspace.project();
    std::fs::write(project.join("b.txt"), "before\n")?;
    let script = tool_script(
        &workspace,
        &[
            ("write", json!({"path": "a.txt", "content": "turn\n"})),
            ("write", json!({"path": "d.txt", "content": "turn\n"})),
        ],
        Some("written"),
    )?;
    ask(&workspace, "write two files", &["--faux", &script])?;
    assert_eq!(std::fs::read_to_string(project.join("a.txt"))?, "turn\n");

    std::fs::write(project.join("b.txt"), "hand\n")?;
    std::fs::write(project.join("c.txt"), "mine\n")?;
    std::fs::write(project.join("d.txt"), "hand\n")?;

    let undone = workspace.yi(&["undo"])?;
    if git_missing(&undone) {
        return Ok(());
    }
    let said = stdout(&undone);
    assert_eq!(undone.status.code(), Some(0), "{said}");
    assert!(!project.join("a.txt").exists(), "{said}");
    assert_eq!(std::fs::read_to_string(project.join("b.txt"))?, "hand\n");
    assert_eq!(std::fs::read_to_string(project.join("c.txt"))?, "mine\n");
    assert_eq!(std::fs::read_to_string(project.join("d.txt"))?, "hand\n");
    assert!(
        said.contains("[kept 1 of 2") && said.contains("d.txt") && !said.contains("b.txt"),
        "{said}"
    );
    Ok(())
}

/// A process that dies mid-turn leaves a turn start with no turn end: undo says so and
/// restores every path changed since, the hand edit on b.txt included.
#[test]
fn undo_without_a_turn_end_restores_unscoped_and_says_so() -> TestResult {
    let workspace = Workspace::new("undo-unscoped")?;
    let project = workspace.project();
    std::fs::write(project.join("b.txt"), "before\n")?;
    let script = tool_script(
        &workspace,
        &[("write", json!({"path": "a.txt", "content": "turn\n"}))],
        Some("written"),
    )?;
    ask(&workspace, "write a file", &["--faux", &script])?;
    std::fs::write(project.join("b.txt"), "hand\n")?;

    let sessions = workspace.0.join("home/sessions");
    let file = first_session_file(&sessions)?;
    let log = std::fs::read_to_string(&file)?;
    // Incident: a call's background tree snapshot can land after the turn end, so the turn end is
    // found, not assumed last; a process that died before it wrote nothing after it either.
    let end = (log.lines())
        .position(|line| line.contains(r#""at":"turnEnd""#))
        .ok_or("no turn end")?;
    let kept: String = log
        .lines()
        .take(end)
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(&file, kept)?;

    let undone = workspace.yi(&["undo"])?;
    if git_missing(&undone) {
        return Ok(());
    }
    let said = stdout(&undone);
    assert_eq!(undone.status.code(), Some(0), "{said}");
    assert!(
        said.contains(
            "[unscoped — no turn-end checkpoint pairs with this one, so every path changed \
             since it moved]"
        ),
        "{said}"
    );
    assert!(!project.join("a.txt").exists(), "{said}");
    assert_eq!(std::fs::read_to_string(project.join("b.txt"))?, "before\n");
    Ok(())
}

#[test]
fn undo_without_a_session_fails_loudly() -> TestResult {
    let workspace = Workspace::new("undo-empty")?;
    let output = workspace.yi(&["undo"])?;
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("no session"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

/// Checkpoints are a no-op without git (design §7.7), and so is this test.
fn git_missing(output: &Output) -> bool {
    String::from_utf8_lossy(&output.stderr).contains("git is unavailable")
}

#[test]
fn resuming_the_tui_replays_the_transcript() -> TestResult {
    let workspace = Workspace::new("tui-resume")?;
    ask(&workspace, "remembered prompt", &[])?;
    let listed: Value =
        serde_json::from_str(&stdout(&workspace.yi(&["sessions", "--json", "list"])?))?;
    let id = listed
        .get(0)
        .and_then(|entry| entry.get("id"))
        .and_then(Value::as_str)
        .ok_or("no session id")?
        .to_owned();

    let keys = workspace.0.join("keys");
    std::fs::write(&keys, "wait 200\nkey ctrl-c\nkey ctrl-c\n")?;
    let frames = workspace.0.join("frames");
    let resumed = workspace.yi(&[
        "tui",
        "--headless",
        "--model",
        "faux/faux-1",
        "--session",
        &id,
        "--keys",
        &keys.display().to_string(),
        "--frames",
        &frames.display().to_string(),
    ])?;
    let first = std::fs::read_to_string(frames.join("0000.txt"))?;
    assert!(first.contains("remembered prompt"), "{first}");
    let hint = format!("Resume this session with `yi --session {id}`");
    let said = String::from_utf8_lossy(&resumed.stderr);
    assert!(said.lines().any(|line| line == hint), "{said:?}");
    Ok(())
}

#[test]
fn a_turn_records_both_checkpoints() -> TestResult {
    let workspace = Workspace::new("checkpoints")?;
    std::fs::write(workspace.project().join("kept.txt"), "before\n")?;
    ask(&workspace, "start a turn", &[])?;

    let listed = workspace.yi(&["undo", "--json", "list"])?;
    let parsed: Value = serde_json::from_str(stdout(&listed).trim())?;
    let recorded = parsed
        .get("checkpoints")
        .and_then(Value::as_array)
        .ok_or("no checkpoints array")?;
    if recorded.is_empty() {
        return Ok(());
    }
    let moments: Vec<&str> = recorded
        .iter()
        .filter_map(|entry| entry.get("at").and_then(Value::as_str))
        .collect();
    assert!(moments.contains(&"turnStart"), "{moments:?}");
    assert!(moments.contains(&"turnEnd"), "{moments:?}");
    Ok(())
}

/// A project deleted a week ago leaves its shadow repo to `yi gc --fix`; bare `yi gc` only says so.
#[test]
fn gc_fix_takes_the_checkpoints_of_a_deleted_project() -> TestResult {
    let workspace = Workspace::new("gc")?;
    let gone = workspace.0.join("gone");
    std::fs::create_dir_all(&gone)?;
    let turn = yi_command(&workspace.0.join("home"))
        .args(["ask", "--model", "faux/faux-1", "--session-dir"])
        .arg(workspace.0.join("home/sessions"))
        .arg("--cwd")
        .arg(&gone)
        .arg("start a turn")
        .current_dir(&gone)
        .output()?;
    assert!(
        turn.status.success(),
        "{}",
        String::from_utf8_lossy(&turn.stderr)
    );
    let shadows: Vec<PathBuf> = std::fs::read_dir(workspace.0.join("home/.yi/checkpoints"))?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    let [shadow] = shadows.as_slice() else {
        return Err(format!("one turn left {shadows:?}").into());
    };
    std::fs::remove_dir_all(&gone)?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the sweep reads real ages, so the fixture sets one"
    )]
    let week_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86_400);
    std::fs::File::open(shadow)?.set_modified(week_ago)?;

    let preview = stdout(&workspace.yi(&["gc"])?);
    assert!(shadow.is_dir(), "a preview deleted the repo");
    let swept = stdout(&workspace.yi(&["gc", "--fix"])?);
    for out in [&preview, &swept] {
        assert!(
            out.lines()
                .any(|row| row.starts_with("checkpoints: kept 0 of 1, removed 1,")),
            "{out}"
        );
    }
    assert!(!shadow.exists(), "the deleted project's repo was kept");
    Ok(())
}

/// The binary's bare `gc` previews a merged worktree and only `gc --fix` removes it.
#[test]
fn gc_fix_removes_the_merged_worktree_the_preview_kept() -> TestResult {
    let workspace = Workspace::new("gc-worktree")?;
    init_repo(&workspace.project())?;
    let tree = workspace.0.join("merged-worktree");
    let repo = workspace.project();
    let path = tree.to_string_lossy().into_owned();
    git(&repo, &["worktree", "add", "-q", "-b", "merged", &path])?;
    std::fs::write(tree.join("work.txt"), "work\n")?;
    git(&repo, &["-C", &path, "add", "work.txt"])?;
    git(&repo, &["-C", &path, "commit", "-qm", "work"])?;
    git(&repo, &["merge", "-q", "--no-ff", "-m", "merged", "merged"])?;

    let preview = workspace.yi(&["gc"])?;
    assert!(preview.status.success(), "{preview:?}");
    assert!(tree.is_dir(), "{}", stdout(&preview));
    assert!(stdout(&preview).contains("would remove"), "{preview:?}");
    let swept = workspace.yi(&["gc", "--fix"])?;
    assert!(swept.status.success(), "{swept:?}");
    assert!(!tree.exists(), "{}", stdout(&swept));
    assert!(stdout(&swept).contains("removed"), "{swept:?}");
    Ok(())
}

/// Incident: a console killed by SIGHUP never ran its browser's drop, and its profile stayed
/// for good. `yi gc --fix` takes the idle one whose pid is gone, never a live or fresh one.
#[test]
fn gc_fix_takes_the_profile_of_a_browser_whose_process_died() -> TestResult {
    let workspace = Workspace::new("gc-browser")?;
    #[expect(
        clippy::disallowed_methods,
        reason = "a finished child is a pid known to be dead"
    )]
    let dead = {
        let mut child = Command::new("true").spawn()?;
        let pid = child.id();
        child.wait()?;
        pid
    };
    let root = workspace.0.join("home/.yi/browser/profile");
    #[expect(
        clippy::disallowed_methods,
        reason = "the sweep reads real ages, so the fixture sets one"
    )]
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 3600);
    let mut dirs = Vec::new();
    for (name, aged) in [
        (format!("{dead}-0"), true),
        (format!("{dead}-1"), false),
        (format!("{}-0", std::process::id()), true),
    ] {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("Local State"), "{}")?;
        if aged {
            std::fs::File::open(&dir)?.set_modified(old)?;
        }
        dirs.push(dir);
    }
    let swept = stdout(&workspace.yi(&["gc", "--fix"])?);
    assert!(
        swept
            .lines()
            .any(|row| row.starts_with("browser profiles: kept 2 of 3, removed 1,")),
        "{swept}"
    );
    let left: Vec<bool> = dirs.iter().map(|dir| dir.exists()).collect();
    assert_eq!(
        left,
        [false, true, true],
        "an idle dead profile goes; a fresh one and a live pid's stay"
    );
    Ok(())
}

fn write_config(workspace: &Workspace, config: &str) -> TestResult {
    let dir = workspace.0.join("home/.yi");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("config.json"), config)?;
    Ok(())
}

#[test]
fn the_primary_role_supplies_the_model() -> TestResult {
    let workspace = Workspace::new("role-primary")?;
    write_config(&workspace, r#"{"models":{"primary":"faux/faux-1"}}"#)?;
    let answered = workspace.yi(&["ask", "role check"])?;
    assert_eq!(
        answered.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&answered.stderr)
    );
    assert!(
        stdout(&answered).contains("faux: role check"),
        "{}",
        stdout(&answered)
    );
    Ok(())
}

/// Dies with `yi` dropping either cost key between the config file and the session: each is
/// read at start, so a bad value must be named before the turn runs.
#[test]
fn the_cost_keys_reach_the_session_at_start() -> TestResult {
    let workspace = Workspace::new("cost-keys")?;
    write_config(
        &workspace,
        r#"{"spend":{"alertUsd":-1},"compaction":{"at":5}}"#,
    )?;
    let answered = ask(&workspace, "cost check", &[])?;
    let stderr = String::from_utf8_lossy(&answered.stderr);
    assert_eq!(answered.status.code(), Some(0), "{stderr}");
    assert!(
        stderr.contains("spend.alertUsd -1 is not a positive amount")
            && stderr.contains("compaction.at 5 is under the"),
        "{stderr}"
    );
    Ok(())
}

/// `evals/b1_bench.py` ledgers the selector's cost from this row, one cost a part asked.
#[test]
fn debug_select_prints_one_cost_a_part() -> TestResult {
    let workspace = Workspace::new("debug-select")?;
    let output: String = (1..=700).map(|line| format!("{line}\n")).collect();
    std::fs::write(workspace.project().join("out.txt"), output)?;
    let printed = workspace.yi(&[
        "debug",
        "select",
        "out.txt",
        "seq",
        "--model",
        "faux/faux-1",
    ])?;
    let row: Value = serde_json::from_str(stdout(&printed).lines().last().unwrap_or_default())?;
    let costs = row["costs"].as_array().ok_or("no costs")?;
    assert_eq!(costs.len(), 3, "700 lines in parts of 300: {row}");
    Ok(())
}

/// `yi debug profile` and Perfetto read what a YI_TRACE run wrote: a named process and its spans.
#[test]
fn a_traced_ask_leaves_a_named_process_and_its_spans() -> TestResult {
    let workspace = Workspace::new("trace")?;
    let dir = workspace.0.join("trace");
    let dir = dir.to_str().ok_or("trace dir is not UTF-8")?;
    let answered = workspace.yi_env(
        &["ask", "--model", "faux/faux-1", "hi"],
        &[("YI_TRACE", dir)],
    )?;
    assert_eq!(answered.status.code(), Some(0), "{answered:?}");
    let reported = workspace.yi(&["debug", "trace", dir, "--json"])?;
    assert_eq!(reported.status.code(), Some(0), "{reported:?}");
    let summary: Value = serde_json::from_str(&stdout(&reported))?;
    let process = summary["processes"][0]["name"].as_str().unwrap_or_default();
    assert!(process.starts_with("ask ["), "{summary}");
    let spans = summary["slowest"].as_array().ok_or("no spans")?;
    assert!(
        spans.iter().any(|span| span["process"] == process),
        "{summary}"
    );
    let pid = process.trim_start_matches("ask [").trim_end_matches(']');
    let events = std::fs::read_to_string(workspace.0.join("trace").join(format!("{pid}.jsonl")))?;
    let main = events
        .lines()
        .find(|line| line.contains(r#""name":"process.main""#));
    let main: Value = serde_json::from_str(main.ok_or("no process.main event")?)?;
    let ts = main["ts"].as_u64().ok_or("process.main has no ts")?;
    assert!(
        ts > 1_600_000_000_000_000,
        "ts {ts} is not on the wall clock"
    );
    Ok(())
}

#[test]
fn an_unknown_summarizer_role_warns_and_keeps_the_primary() -> TestResult {
    let workspace = Workspace::new("role-summarizer")?;
    write_config(
        &workspace,
        r#"{"models":{"primary":"faux/faux-1","summarizer":"nope/nope-1"}}"#,
    )?;
    let answered = workspace.yi(&["ask", "role check"])?;
    assert_eq!(answered.status.code(), Some(0));
    let complaint = String::from_utf8_lossy(&answered.stderr);
    assert!(
        complaint.contains("unknown model nope/nope-1"),
        "{complaint}"
    );
    assert!(
        stdout(&answered).contains("faux: role check"),
        "{}",
        stdout(&answered)
    );
    Ok(())
}

#[test]
fn a_named_selector_role_is_resolved_at_session_start() -> TestResult {
    let workspace = Workspace::new("role-selector")?;
    write_config(
        &workspace,
        r#"{"models":{"primary":"faux/faux-1","selector":"nope/nope-1"}}"#,
    )?;
    let answered = workspace.yi(&["ask", "role check"])?;
    assert_eq!(answered.status.code(), Some(0));
    let complaint = String::from_utf8_lossy(&answered.stderr);
    assert!(
        complaint.contains("unknown model nope/nope-1")
            && complaint.contains("the reducer's cut stands alone"),
        "{complaint}"
    );
    Ok(())
}

#[test]
fn a_misspelled_config_key_fails_naming_it() -> TestResult {
    let workspace = Workspace::new("config-strict")?;
    write_config(
        &workspace,
        r#"{"models":{"primary":"faux/faux-1"},"modle":"x"}"#,
    )?;
    let answered = workspace.yi(&["ask", "strict check"])?;
    assert_eq!(answered.status.code(), Some(2));
    let complaint = String::from_utf8_lossy(&answered.stderr);
    assert!(complaint.contains("config.json"), "{complaint}");
    assert!(complaint.contains("modle"), "{complaint}");
    Ok(())
}

/// D182 deleted the gates; a config written for them still loads, and says so once.
#[test]
fn a_config_that_still_names_gates_runs_and_says_the_key_is_gone() -> TestResult {
    let workspace = Workspace::new("config-gates")?;
    write_config(
        &workspace,
        r#"{"models":{"primary":"faux/faux-1"},"gates":{"artifact":false}}"#,
    )?;
    let answered = workspace.yi(&["ask", "gates check"])?;
    let stderr = String::from_utf8_lossy(&answered.stderr);
    assert_eq!(answered.status.code(), Some(0), "{stderr}");
    assert_eq!(stderr.matches("`gates`").count(), 1, "{stderr}");
    assert!(
        stdout(&answered).contains("faux: gates check"),
        "{}",
        stdout(&answered)
    );
    Ok(())
}

/// The model auto-reviewer is gone; a config that names its role still runs and says so once.
#[test]
fn a_config_that_still_names_auto_review_runs_and_says_the_key_is_gone() -> TestResult {
    let workspace = Workspace::new("config-auto-review")?;
    write_config(
        &workspace,
        r#"{"models":{"primary":"faux/faux-1","autoReview":"faux/faux-1"}}"#,
    )?;
    let answered = workspace.yi(&["ask", "review check"])?;
    let stderr = String::from_utf8_lossy(&answered.stderr);
    assert_eq!(answered.status.code(), Some(0), "{stderr}");
    assert_eq!(stderr.matches("`models.autoReview`").count(), 1, "{stderr}");
    assert!(
        stdout(&answered).contains("faux: review check"),
        "{}",
        stdout(&answered)
    );
    Ok(())
}

#[test]
fn a_broken_config_file_fails_instead_of_reading_as_absent() -> TestResult {
    let workspace = Workspace::new("config-broken")?;
    write_config(&workspace, r#"{"models":{"primary":"faux/faux-1",}"#)?;
    let answered = workspace.yi(&["ask", "broken check"])?;
    assert_eq!(answered.status.code(), Some(2));
    let complaint = String::from_utf8_lossy(&answered.stderr);
    assert!(complaint.contains("config.json"), "{complaint}");
    Ok(())
}

/// Invariant: the levers override rides an eval harness's own `--eval`, so the variable
/// alone is inert in a user's run, `--deadline` or not, and a refused file stops the run
/// before any model call (D220).
#[test]
fn yi_levers_is_read_only_under_the_eval_flag() -> TestResult {
    let workspace = Workspace::new("levers")?;
    let out_of_range = workspace.project().join("wide.json");
    std::fs::write(&out_of_range, r#"{"plan.width_max": 4097}"#)?;
    let wide = out_of_range.display().to_string();
    let refused = workspace.yi_env(
        &["ask", "--model", "faux/faux-1", "--eval", "hi"],
        &[("YI_LEVERS", wide.as_str())],
    )?;
    assert_eq!(refused.status.code(), Some(1));
    let reason = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(
        reason.contains("plan.width_max wants an integer in 0..=4096, not 4097")
            && reason.contains("refusal:config"),
        "{reason}"
    );
    for extra in [&[][..], &["--deadline", "600"][..]] {
        let mut args = vec!["ask", "--model", "faux/faux-1"];
        args.extend_from_slice(extra);
        args.push("hi");
        let ran = workspace.yi_env(&args, &[("YI_LEVERS", wide.as_str())])?;
        let said = String::from_utf8_lossy(&ran.stderr).into_owned();
        assert!(!said.contains("YI_LEVERS"), "the file was read: {said}");
        assert!(!said.contains("levers:"), "the run was overridden: {said}");
    }
    let narrow = workspace.project().join("narrow.json");
    std::fs::write(&narrow, r#"{"plan.width_max": 4}"#)?;
    let announced = workspace.yi_env(
        &["ask", "--model", "faux/faux-1", "--eval", "hi"],
        &[("YI_LEVERS", narrow.display().to_string().as_str())],
    )?;
    let banner = String::from_utf8_lossy(&announced.stderr).into_owned();
    assert!(banner.contains("levers: this run reads"), "{banner}");
    Ok(())
}

/// `yi gate` is the dry run: the same decision the tool seam would make, with
/// the exit code carrying it for a script and `--json` for a reader.
#[test]
fn gate_answers_with_the_decision_and_the_exit_code() -> TestResult {
    let workspace = Workspace::new("gate")?;
    let allowed = workspace.yi(&["gate", "git status && ls"])?;
    assert_eq!(allowed.status.code(), Some(0));
    assert!(
        stdout(&allowed).starts_with("auto: allow"),
        "{}",
        stdout(&allowed)
    );

    // With no sandbox auto runs it directly, so the word differs by machine and the exit does not.
    let contained = workspace.yi(&["gate", "rm -rf target"])?;
    assert_eq!(contained.status.code(), Some(0));
    if yi_tools::Sandbox::available() {
        assert!(
            stdout(&contained).starts_with("auto: contain"),
            "{}",
            stdout(&contained)
        );
    }

    let denied = workspace.yi(&["gate", "rm -rf /"])?;
    assert_eq!(denied.status.code(), Some(1));
    assert!(
        stdout(&denied).starts_with("auto: deny"),
        "{}",
        stdout(&denied)
    );

    let usage = workspace.yi(&["gate"])?;
    assert_eq!(usage.status.code(), Some(2));
    Ok(())
}

#[test]
fn gate_json_names_every_segment_and_its_class() -> TestResult {
    let workspace = Workspace::new("gate-json")?;
    let out = workspace.yi(&["gate", "--json", "cargo test && rm -rf /"])?;
    let report: Value = serde_json::from_str(&stdout(&out))?;
    assert_eq!(report["decision"], "deny");
    assert_eq!(report["mode"], "auto");
    assert_eq!(report["unparsed"], false);
    let segments = report["segments"].as_array().ok_or("segments")?;
    assert_eq!(segments.len(), 2);
    assert_eq!(segments[0]["class"], "safe");
    assert_eq!(segments[1]["class"], "destructive");
    assert_eq!(segments[1]["argv"][0], "rm");
    Ok(())
}

#[test]
fn gate_reads_the_mode_it_is_asked_about() -> TestResult {
    let workspace = Workspace::new("gate-mode")?;
    let yolo = workspace.yi(&["gate", "--yolo", "--json", "rm -rf node_modules"])?;
    let report: Value = serde_json::from_str(&stdout(&yolo))?;
    assert_eq!(report["decision"], "allow");
    assert_eq!(report["mode"], "yolo");

    let confirm = workspace.yi(&["gate", "--confirm", "--json", "ls -la"])?;
    let report: Value = serde_json::from_str(&stdout(&confirm))?;
    assert_eq!(report["decision"], "allow", "a read runs unasked");

    let writes = workspace.yi(&["gate", "--confirm", "--json", "touch x"])?;
    let report: Value = serde_json::from_str(&stdout(&writes))?;
    assert_eq!(report["decision"], "ask", "anything else is asked about");

    let yolo_catastrophic = workspace.yi(&["gate", "--yolo", "--json", "rm -rf /"])?;
    let report: Value = serde_json::from_str(&stdout(&yolo_catastrophic))?;
    assert_eq!(
        report["decision"], "allow",
        "yolo refuses by configured rules alone"
    );
    Ok(())
}

/// A key read into the transcript has already left the machine, so reading one
/// asks even though `cat` is otherwise a proven-safe verb.
#[test]
fn gate_asks_before_a_credential_is_read() -> TestResult {
    let workspace = Workspace::new("gate-credentials")?;
    let key = workspace.0.join("home/.ssh/id_rsa");
    let ordinary = workspace.0.join("home/notes.md");
    let asked = workspace.yi(&["gate", &format!("cat {}", key.display())])?;
    assert_eq!(asked.status.code(), Some(1), "{}", stdout(&asked));
    assert!(
        stdout(&asked).contains("credential store"),
        "{}",
        stdout(&asked)
    );

    let allowed = workspace.yi(&["gate", &format!("cat {}", ordinary.display())])?;
    assert_eq!(allowed.status.code(), Some(0), "{}", stdout(&allowed));
    Ok(())
}

#[test]
fn an_unknown_thinking_level_is_named_and_refused() -> TestResult {
    let workspace = Workspace::new("thinking-flag")?;
    let output = workspace.yi(&[
        "ask",
        "--model",
        "faux/faux-1",
        "--thinking",
        "extreme",
        "hi",
    ])?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("extreme"), "{stderr}");
    Ok(())
}

#[test]
fn an_unknown_thinking_level_in_the_config_is_named_and_refused() -> TestResult {
    let workspace = Workspace::new("thinking-config")?;
    std::fs::create_dir_all(workspace.0.join("home/.yi"))?;
    std::fs::write(
        workspace.0.join("home/.yi/config.json"),
        r#"{"model": "faux/faux-1", "thinking": "extreme"}"#,
    )?;
    let output = workspace.yi(&["ask", "hi"])?;
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("config.json"), "{stderr}");
    Ok(())
}

#[test]
fn a_valid_thinking_level_is_accepted() -> TestResult {
    let workspace = Workspace::new("thinking-ok")?;
    let output = workspace.yi(&["ask", "--model", "faux/faux-1", "--thinking", "low", "hi"])?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

/// Invariant: the proxy guards provider egress (E2), so a value ureq cannot
/// dial — `HTTPS_PROXY=https://…` is the spelling operators hit — fails a
/// provider run and leaves the offline faux path every gate uses alone.
#[test]
fn an_undialable_proxy_fails_a_provider_run_and_spares_the_faux_path() -> TestResult {
    let workspace = Workspace::new("proxy")?;
    let bad = [("HTTPS_PROXY", "ftp://proxy.corp:3128")];

    let offline = workspace.yi_env(&["ask", "--model", "faux/faux-1", "hi"], &bad)?;
    assert!(
        offline.status.success(),
        "the offline faux path died on a proxy it never dials: {}",
        String::from_utf8_lossy(&offline.stderr)
    );
    assert!(
        stdout(&offline).contains("faux: hi"),
        "{}",
        stdout(&offline)
    );

    let mut keyed = bad.to_vec();
    keyed.push(("ANTHROPIC_API_KEY", "unused-the-proxy-refusal-lands-first"));
    let provider = workspace.yi_env(
        &["ask", "--model", "anthropic/claude-haiku-4-5", "hi"],
        &keyed,
    )?;
    assert_eq!(
        provider.status.code(),
        Some(2),
        "a provider run must still fail closed on an undialable proxy"
    );
    let named = String::from_utf8_lossy(&provider.stderr).into_owned();
    assert!(named.contains("proxy.corp:3128"), "{named}");
    Ok(())
}

/// An unregistered verb falls through to the prompt catch-all, so a bad URL
/// must come back as the URL type's own refusal, never as an answer.
#[test]
fn fetch_serves_a_url_and_refuses_a_bad_one() -> TestResult {
    let workspace = Workspace::new("fetch")?;
    std::fs::write(workspace.project().join("note.txt"), "alpha\n")?;

    let served = workspace.yi(&["fetch", "local://note.txt"])?;
    assert_eq!(served.status.code(), Some(0));
    assert_eq!(stdout(&served), "alpha\n");

    let bad = workspace.yi(&["fetch", "not-a-url"])?;
    assert_eq!(bad.status.code(), Some(2));
    assert!(stdout(&bad).is_empty(), "{}", stdout(&bad));
    let named = String::from_utf8_lossy(&bad.stderr).into_owned();
    assert!(named.contains("has no scheme separator"), "{named}");
    Ok(())
}

#[test]
fn plans_config_takes_dir_and_names_every_other_key() -> TestResult {
    let workspace = Workspace::new("plans-config")?;
    let home = workspace.0.join("home");
    std::fs::create_dir_all(home.join(".yi"))?;
    std::fs::write(workspace.project().join("note.txt"), "read me")?;
    std::fs::write(
        home.join(".yi/config.json"),
        r#"{"plans":{"dir":"docs/plans"}}"#,
    )?;
    let accepted = workspace.yi(&["fetch", "local://note.txt"])?;
    assert_eq!(
        accepted.status.code(),
        Some(0),
        "a config carrying only `dir` is accepted: {}",
        String::from_utf8_lossy(&accepted.stderr)
    );

    for absent in ["folder", "mirror"] {
        std::fs::write(
            home.join(".yi/config.json"),
            format!(r#"{{"plans":{{"{absent}":"x"}}}}"#),
        )?;
        let typo = workspace.yi(&["fetch", "local://note.txt"])?;
        let named = String::from_utf8_lossy(&typo.stderr).into_owned();
        assert!(
            named.contains(absent),
            "a key the tree does not have is named, not ignored: {named}"
        );
    }
    Ok(())
}

#[test]
fn a_typed_prompt_lands_user_attributed_in_the_session_file() -> TestResult {
    let workspace = Workspace::new("attribution")?;
    ask(&workspace, "prove it", &[])?;
    let lines = session_text(&workspace.0.join("home/sessions"))?;
    assert!(lines.contains("prove it"), "{lines}");
    assert!(lines.contains(r#""attribution":"user""#), "{lines}");
    Ok(())
}

/// An ACP client shows the user whatever `session/new` says; "exit code 2" is not a reason.
#[test]
fn an_unknown_model_names_itself_over_acp() -> TestResult {
    let workspace = Workspace::new("acp-unknown-model")?;
    let frames = workspace.acp(
        &["--model", "openrouter/openai/gpt-6-astra"],
        &[
            serde_json::json!({"jsonrpc": "2.0", "id": "1", "method": "initialize",
                "params": {"protocolVersion": 2}}),
            serde_json::json!({"jsonrpc": "2.0", "id": "2", "method": "session/new",
                "params": {"cwd": workspace.project(), "mcpServers": []}}),
        ],
    )?;
    let reply = frames
        .iter()
        .find(|frame| frame["id"] == "2")
        .ok_or_else(|| format!("no reply to session/new in {frames:?}"))?;
    let message = reply["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("unknown model openrouter/openai/gpt-6-astra"),
        "the reason must reach the client, got: {reply}"
    );
    Ok(())
}

/// The console picker is `session/new`'s `model` option; an unkeyed provider's models were offered
/// beside the one the user can run, and picking one only failed at its first turn.
#[test]
fn a_model_picker_offers_only_providers_that_hold_a_credential() -> TestResult {
    let workspace = Workspace::new("acp-picker-credentials")?;
    let providers = serde_json::json!({"localgw": {"baseUrl": "http://127.0.0.1:9/v1",
        "apiKey": "sk-placeholder", "models": [{"id": "m1"}]}});
    let config = serde_json::json!({"kernel": {"prewarm": false}, "providers": providers});
    std::fs::write(
        workspace.0.home()?.join(".yi/config.json"),
        config.to_string(),
    )?;
    let frames = workspace.acp(
        &["--model", "faux/faux-1"],
        &[
            serde_json::json!({"jsonrpc": "2.0", "id": "1", "method": "initialize",
                "params": {"protocolVersion": 2}}),
            serde_json::json!({"jsonrpc": "2.0", "id": "2", "method": "session/new",
                "params": {"cwd": workspace.project(), "mcpServers": []}}),
        ],
    )?;
    let reply = frames
        .iter()
        .find(|frame| frame["id"] == "2")
        .ok_or_else(|| format!("no reply to session/new in {frames:?}"))?;
    let options = reply["result"]["configOptions"]
        .as_array()
        .ok_or("no configOptions")?;
    let model = options
        .iter()
        .find(|option| option["configId"] == "model")
        .ok_or("no model option")?;
    let choices: Vec<&str> = (model["options"].as_array().ok_or("no choices")?.iter())
        .filter_map(|choice| choice["value"].as_str())
        .collect();
    assert_eq!(
        choices,
        ["localgw/m1"],
        "only the keyed provider is offered"
    );
    Ok(())
}

/// Dies with `final` printed only inside the loop's stream: a driver waiting on the closing
/// line of `ask --json` saw nothing when the model was unknown.
#[test]
fn an_unknown_model_still_closes_a_json_ask_with_a_final_line() -> TestResult {
    let workspace = Workspace::new("ask-early-final")?;
    let run = workspace.yi(&[
        "ask",
        "--json",
        "--model",
        "openrouter/openai/gpt-6-astra",
        "hi",
    ])?;
    assert_ne!(run.status.code(), Some(0), "{run:?}");
    let last: Value = serde_json::from_str(stdout(&run).lines().last().ok_or("no stdout")?)?;
    assert_eq!(last["type"], "final", "{run:?}");
    assert_eq!(last["kind"], "error");
    assert_eq!(last["class"], "refusal:unknown_model");
    assert!(
        last["message"]
            .as_str()
            .is_some_and(|m| m.contains("gpt-6-astra")),
        "{last}"
    );
    Ok(())
}

/// Dies with the store spelling pinned: a driver branching on the closed vocabulary saw
/// whatever a regression wrote, and nothing failed.
#[test]
fn a_resume_the_store_cannot_honour_closes_as_a_harness_store_final() -> TestResult {
    let workspace = Workspace::new("ask-store-final")?;
    let run = workspace.yi(&[
        "ask",
        "--json",
        "--model",
        "faux/faux-1",
        "--session",
        "no-such-session",
        "hi",
    ])?;
    assert_eq!(run.status.code(), Some(1), "{run:?}");
    let last: Value = serde_json::from_str(stdout(&run).lines().last().ok_or("no stdout")?)?;
    assert_eq!(last["type"], "final", "{last}");
    assert_eq!(last["class"], "harness:store", "{last}");
    Ok(())
}

/// With no cache written yet, `yi catalog` reports the bundle and touches no network.
#[test]
fn catalog_reports_the_bundle_before_any_refresh() -> TestResult {
    let workspace = Workspace::new("catalog-bundled")?;
    let listed = workspace.yi(&["catalog"])?;
    assert_eq!(listed.status.code(), Some(0), "{}", stdout(&listed));
    let text = stdout(&listed);
    for provider in [
        "anthropic",
        "openai",
        "openrouter",
        "openai-codex",
        "google",
    ] {
        assert!(text.contains(provider), "{text}");
    }
    // Every listed row is bundled-only before any refresh; the row count comes from the
    // binary's own output so a new provider fails on presence, not on a stale count.
    let rows = text.lines().filter(|line| !line.trim().is_empty()).count();
    assert_eq!(text.matches("bundled only").count(), rows, "{text}");
    let wrong = workspace.yi(&["catalog", "purge"])?;
    assert_eq!(wrong.status.code(), Some(2));
    Ok(())
}

/// Cursor's list is the account's own, so a user who never logged in to it must not see every
/// `yi catalog refresh` fail: the row says what to run and the run stays green.
#[test]
fn refreshing_cursor_without_a_login_is_a_skip_not_a_failure() -> TestResult {
    let workspace = Workspace::new("catalog-cursor-skip")?;
    let skipped = workspace.yi(&["catalog", "refresh", "cursor"])?;
    assert_eq!(skipped.status.code(), Some(0), "{}", stdout(&skipped));
    let row = stdout(&skipped)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(row, "cursor no credential (yi login cursor)");
    Ok(())
}

/// Kimi's list is the account's own too, read at the login profile's base: with no login and
/// no profile the row names the verb, not "bundled only", and the run stays green.
#[test]
fn refreshing_kimi_without_a_login_is_a_skip_not_a_failure() -> TestResult {
    let workspace = Workspace::new("catalog-kimi-skip")?;
    let skipped = workspace.yi(&["catalog", "refresh", "kimi"])?;
    assert_eq!(skipped.status.code(), Some(0), "{}", stdout(&skipped));
    let row = stdout(&skipped)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(row, "kimi no credential (yi login kimi)");
    Ok(())
}

/// The quota windows are read with the account's login; without one the error names the verb
/// that makes one, not a usage error.
#[test]
fn catalog_usage_without_a_kimi_login_names_the_login_verb() -> TestResult {
    let workspace = Workspace::new("catalog-kimi-usage")?;
    let refused = workspace.yi(&["catalog", "usage", "kimi"])?;
    assert_eq!(refused.status.code(), Some(1), "{}", stdout(&refused));
    let complaint = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(
        complaint.trim(),
        "error: no credential for provider kimi (run: yi login kimi)"
    );
    let other = workspace.yi(&["catalog", "usage", "openai"])?;
    assert_eq!(other.status.code(), Some(2), "{}", stdout(&other));
    assert_eq!(
        String::from_utf8_lossy(&other.stderr).trim(),
        r#"usage: yi catalog usage [provider|all] (openai has no subscription quota (providers: anthropic, antigravity, kimi))"#
    );
    Ok(())
}

/// A relative HOME planted a lane worktree beside the repository once; every surface refuses it.
#[test]
fn a_relative_home_is_refused_at_boot() -> TestResult {
    let workspace = Workspace::new("relative-home")?;
    let refused = workspace.yi_env(&["catalog"], &[("HOME", "../elsewhere")])?;
    assert_eq!(refused.status.code(), Some(2));
    let complaint = String::from_utf8_lossy(&refused.stderr);
    assert!(complaint.contains("HOME is relative"), "{complaint}");
    Ok(())
}

/// `yi plugin` writes under HOME like every other surface, so an unset or relative one
/// is refused before a verb downloads or deletes into the working directory.
#[test]
fn a_homeless_plugin_verb_is_refused_and_writes_nothing_here() -> TestResult {
    let workspace = Workspace::new("plugin-unset-home")?;
    let homeless = |args: &[&str]| {
        yi_command_homeless()
            .args(args)
            .env_remove("HOME")
            .envs(NO_KERNEL.iter().copied())
            .current_dir(workspace.project())
            .output()
    };
    let refused = homeless(&["plugin", "add", "ripwire"])?;
    let complaint = String::from_utf8_lossy(&refused.stderr);
    assert!(!workspace.project().join(".yi").exists(), "{complaint}");
    assert_eq!(refused.status.code(), Some(2), "{complaint}");
    assert!(complaint.contains("HOME is not set"), "{complaint}");
    let relative = workspace.yi_env(&["plugin", "add", "ripwire"], &[("HOME", "../elsewhere")])?;
    let complaint = String::from_utf8_lossy(&relative.stderr);
    assert_eq!(relative.status.code(), Some(2), "{complaint}");
    assert!(complaint.contains("HOME is relative"), "{complaint}");
    assert!(!workspace.project().join(".yi").exists(), "{complaint}");
    Ok(())
}

/// With no HOME every `~/.yi` path resolved against the working directory, so a session wrote
/// `.yi/` into whatever directory yi ran in; an unset HOME is refused like a relative one.
#[test]
fn an_unset_home_is_refused_and_writes_nothing_here() -> TestResult {
    let workspace = Workspace::new("unset-home")?;
    let homeless = |args: &[&str]| {
        yi_command_homeless()
            .args(args)
            .env_remove("HOME")
            .envs(NO_KERNEL.iter().copied())
            .current_dir(workspace.project())
            .output()
    };
    let refused = homeless(&["ask", "--model", "faux/faux-1", "hi"])?;
    let complaint = String::from_utf8_lossy(&refused.stderr);
    assert!(!workspace.project().join(".yi").exists(), "{complaint}");
    assert_eq!(refused.status.code(), Some(2), "{complaint}");
    assert!(complaint.contains("HOME is not set"), "{complaint}");
    // `doctor` runs before the check, so it is the one surface that reports it.
    let lines = doctor_lines(&homeless(&["doctor"])?);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("FAIL  home") && l.ends_with("HOME is not set")),
        "{lines:?}"
    );
    Ok(())
}

/// `catalog.enabled: false` turns the refresh off, so a week-old cache nothing will renew is
/// the configured state, not a fault the doctor fails on.
#[test]
fn doctor_passes_an_old_catalog_when_refresh_is_off() -> TestResult {
    let workspace = Workspace::new("doctor-catalog-off")?;
    write_config(&workspace, r#"{"catalog":{"enabled":false}}"#)?;
    let catalog = workspace.0.join("home/.yi/catalog");
    std::fs::create_dir_all(&catalog)?;
    let cache = catalog.join("openrouter.json");
    let entry = json!({"schema": 2, "openai-completions": {"probe/flash": {
        "id": "probe/flash", "name": "probe", "api": "openai-completions", "provider": "openrouter",
        "baseUrl": "http://openrouter.ai.invalid/api/v1", "reasoning": false, "input": ["text"],
        "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0},
        "contextWindow": 100000, "maxTokens": 256}}});
    std::fs::write(&cache, entry.to_string())?;
    let week = std::time::Duration::from_secs(8 * 24 * 3600);
    let written = std::fs::metadata(&cache)?
        .modified()?
        .checked_sub(week)
        .ok_or("clock before the epoch")?;
    std::fs::File::options()
        .write(true)
        .open(&cache)?
        .set_modified(written)?;
    let json = workspace.yi_env(&["doctor", "--json"], NO_KERNEL)?;
    let rows: Value = serde_json::from_str(&stdout(&json))?;
    let row = rows
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["name"] == "catalog"))
        .ok_or_else(|| format!("no catalog row: {rows}"))?;
    assert_eq!(row["status"], "ok", "{row}");
    assert_eq!(
        row["detail"],
        "refresh off (`catalog.enabled: false`); caches stay as last written"
    );
    Ok(())
}

include!("../../../scripts/architecture_version.rs");

/// Rows 0023, 0025 and 0026 ran three builds that all said `yi 0.2.0`; the version a build
/// reports is the `version:` line of docs/ARCHITECTURE.md it was built from.
#[test]
fn version_prints_the_architecture_version() -> TestResult {
    let map = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/ARCHITECTURE.md"
    ))?;
    let version = architecture_version(&map)?;
    let workspace = Workspace::new("version")?;
    let printed = workspace.yi(&["--version"])?;
    assert_eq!(stdout(&printed).trim(), format!("yi {version}"));
    Ok(())
}

/// The verbs and flags `yi --help` prints: two-space rows under `verbs:` and `flags:`.
fn help_table(help: &str) -> (Vec<String>, Vec<String>) {
    let (verbs, flags) = help.split_once("\nflags:\n").unwrap_or((help, ""));
    let first = |rows: &str| -> Vec<String> {
        rows.lines()
            .filter_map(|row| row.strip_prefix("  "))
            .filter_map(|row| row.split_whitespace().next())
            .map(str::to_owned)
            .collect()
    };
    (
        first(verbs.split_once("verbs:\n").map_or("", |(_, rows)| rows)),
        first(flags),
    )
}

#[test]
fn help_prints_the_command_table_and_an_unknown_flag_still_exits_two() -> TestResult {
    let workspace = Workspace::new("help")?;
    let help = workspace.yi(&["--help"])?;
    assert_eq!(
        help.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&help.stderr)
    );
    for spelling in ["-h", "help"] {
        let again = workspace.yi(&[spelling])?;
        assert_eq!(again.status.code(), Some(0));
        assert_eq!(stdout(&again), stdout(&help), "{spelling}");
    }
    let (verbs, flags) = help_table(&stdout(&help));
    for named in [
        "ask", "sessions", "undo", "doctor", "update", "login", "mcp",
    ] {
        assert!(
            verbs.iter().any(|verb| verb == named),
            "{named} in {verbs:?}"
        );
    }
    assert!(flags.iter().any(|flag| flag == "--help"), "{flags:?}");
    let asked = workspace.yi(&["--model", "faux/faux-1", "help", "me", "debug"])?;
    assert_eq!(stdout(&asked).trim(), "faux: help me debug");
    let bogus = workspace.yi(&["--bogus"])?;
    assert_eq!(bogus.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&bogus.stderr).trim(),
        "error: invalid option '--bogus'"
    );
    Ok(())
}

fn shipped_completion(shell: &str) -> std::io::Result<String> {
    std::fs::read_to_string(format!(
        "{}/../../completions/yi.{shell}",
        env!("CARGO_MANIFEST_DIR")
    ))
}

/// The packaged completion files are written by hand; `yi --help` is the table dispatch reads.
#[test]
fn the_shipped_completions_offer_every_verb_and_flag_help_names() -> TestResult {
    use std::collections::BTreeSet;
    let workspace = Workspace::new("completions")?;
    let (verbs, flags) = help_table(&stdout(&workspace.yi(&["--help"])?));
    let want: (BTreeSet<String>, BTreeSet<String>) =
        (verbs.into_iter().collect(), flags.into_iter().collect());
    let quoted = |text: &str, key: &str| -> BTreeSet<String> {
        text.lines()
            .find_map(|line| line.trim().strip_prefix(key))
            .and_then(|rest| rest.strip_prefix("='"))
            .and_then(|rest| rest.strip_suffix('\''))
            .map(|words| words.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default()
    };
    let bash = shipped_completion("bash")?;
    let bash = (
        quoted(&bash, "local commands"),
        quoted(&bash, "local flags"),
    );
    let zsh = shipped_completion("zsh")?;
    let block = |open: &str| -> BTreeSet<String> {
        zsh.split_once(open)
            .and_then(|(_, rest)| rest.split_once("\n    )"))
            .map(|(rows, _)| {
                rows.lines()
                    .filter_map(|row| row.trim().strip_prefix('\''))
                    .filter_map(|row| row.split([':', '[', '\'']).next())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    let zsh = (block("commands=(\n"), block("flags=(\n"));
    let fish = shipped_completion("fish")?;
    let after = |key: &str| -> BTreeSet<String> {
        fish.lines()
            .filter_map(|line| line.split_once(key))
            .filter_map(|(_, rest)| rest.split_whitespace().next())
            .map(str::to_owned)
            .collect()
    };
    let fish = (
        after("__fish_use_subcommand -a "),
        after("complete -c yi -l ")
            .into_iter()
            .map(|flag| format!("--{flag}"))
            .collect(),
    );
    for (shell, offered) in [("bash", bash), ("zsh", zsh), ("fish", fish)] {
        assert_eq!(offered.0, want.0, "{shell} verbs");
        assert_eq!(offered.1, want.1, "{shell} flags");
    }
    Ok(())
}

/// A shell takes the first case arm that matches, so a verb's second arm offers nothing.
#[test]
fn each_verb_has_one_subcommand_arm_in_bash_and_zsh() -> TestResult {
    for shell in ["bash", "zsh"] {
        let text = shipped_completion(shell)?;
        let mut seen = std::collections::BTreeSet::new();
        let twice: Vec<&str> = text
            .lines()
            .filter_map(|line| line.trim().split_once(')').map(|(arm, _)| arm))
            .filter(|arm| !arm.is_empty() && arm.chars().all(|c| c.is_ascii_lowercase()))
            .filter(|arm| !seen.insert(*arm))
            .collect();
        assert!(
            twice.is_empty(),
            "{shell} repeats the case arm of {twice:?}"
        );
    }
    Ok(())
}

/// Every `yi <verb>` a fenced README block tells a reader to copy is a verb `yi --help` prints:
/// the README's commands are the first thing anyone runs.
#[test]
fn readme_fenced_commands_name_verbs_help_prints() -> TestResult {
    let workspace = Workspace::new("readme")?;
    let (verbs, _) = help_table(&stdout(&workspace.yi(&["--help"])?));
    let readme =
        std::fs::read_to_string(format!("{}/../../README.md", env!("CARGO_MANIFEST_DIR")))?;
    let (mut fenced, mut wrong) = (false, Vec::new());
    for line in readme.lines() {
        let row = line.trim();
        if row.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        let row = row
            .strip_prefix("$ ")
            .or_else(|| row.strip_prefix("if "))
            .unwrap_or(row);
        let mut words = row.split_whitespace();
        if !fenced || words.next() != Some("yi") {
            continue;
        }
        let Some(verb) = words.next() else { continue };
        let bare = verb.starts_with('-') || verb.starts_with('"') || verb.starts_with('#');
        if !bare && !verbs.iter().any(|known| known.as_str() == verb) {
            wrong.push(verb.to_owned());
        }
    }
    assert!(
        wrong.is_empty(),
        "README fenced commands: no such verb in yi --help: {wrong:?}"
    );
    Ok(())
}

/// Every axis `yi stats --by` accepts, read from its own refusal, is named by `yi --help` and by
/// the zsh and fish descriptions; the name check above passes when both sides omit one.
#[test]
fn help_and_completions_name_every_stats_axis_the_parser_accepts() -> TestResult {
    let workspace = Workspace::new("stats-axes")?;
    let refusal = workspace.yi(&["stats", "--by", "nope"])?;
    assert_eq!(refusal.status.code(), Some(2));
    let refusal = String::from_utf8_lossy(&refusal.stderr).into_owned();
    let axes: Vec<&str> = refusal
        .split_once("wants ")
        .map(|(_, list)| {
            list.split([',', ' ', '\n'])
                .filter(|word| !word.is_empty() && *word != "or")
                .collect()
        })
        .unwrap_or_default();
    assert!(axes.len() >= 5, "refusal lists the axes: {refusal}");
    let help = stdout(&workspace.yi(&["--help"])?);
    let (zsh, fish) = (shipped_completion("zsh")?, shipped_completion("fish")?);
    let rows = [
        help.lines()
            .find(|line| line.trim_start().starts_with("--by ")),
        zsh.lines().find(|line| line.contains("'--by[")),
        fish.lines().find(|line| line.contains(" -l by ")),
    ];
    for row in rows {
        let row = row.ok_or("a --by row in help, zsh and fish")?;
        for axis in &axes {
            assert!(row.contains(axis), "{row:?} omits the axis {axis}");
        }
    }
    Ok(())
}

/// The bound is by length, each tier at its limit and one past it: `doctr` and `dotcor` are refused
/// at one and two edits from `doctor`; `dctr`, `dxxxor` and the three-letter `wha` still ask.
#[test]
fn a_lone_word_near_a_verb_is_refused_and_writes_no_session() -> TestResult {
    let workspace = Workspace::new("near-verb")?;
    for word in ["doctr", "dotcor"] {
        let refused = workspace.yi(&["--model", "faux/faux-1", word])?;
        assert_eq!(refused.status.code(), Some(2), "{word}");
        assert_eq!(
            String::from_utf8_lossy(&refused.stderr).trim(),
            format!("error: did you mean \"doctor\"? to ask the model: yi ask {word}")
        );
    }
    let sessions = workspace.0.join("home/sessions");
    assert!(!sessions.exists() || session_files(&sessions)?.is_empty());
    for words in [
        &["ask", "doctr"][..],
        &["hello", "there"],
        &["fix", "the", "bug"],
        &["dctr"],
        &["dxxxor"],
        &["wha"],
    ] {
        let mut argv = vec!["--model", "faux/faux-1"];
        argv.extend_from_slice(words);
        let asked = workspace.yi(&argv)?;
        let prompt = words
            .iter()
            .skip_while(|word| **word == "ask")
            .copied()
            .collect::<Vec<_>>();
        assert_eq!(stdout(&asked).trim(), format!("faux: {}", prompt.join(" ")));
    }
    Ok(())
}

/// The console and the daemon never hand these flags to a session. The socket sits under a
/// regular file, so a regressed run fails to bind and exits rather than leaving a daemon behind.
#[test]
fn console_and_serve_refuse_a_flag_they_would_drop() -> TestResult {
    let workspace = Workspace::new("unread-flags")?;
    let blocker = workspace.0.join("not-a-dir");
    std::fs::write(&blocker, "")?;
    let path = blocker.join("yi.sock").display().to_string();
    for (argv, said) in [
        (
            ["console", "--thinking", "high"],
            "error: --thinking is not applied by yi console; set \"thinking\" in ~/.yi/config.json",
        ),
        (
            ["serve", "--system", "x"],
            "error: --system is not applied by yi serve; pass it to `yi ask` or `yi tui`",
        ),
    ] {
        let refused = workspace.yi(&[&argv[..], &["--socket", &path]].concat())?;
        assert_eq!(refused.status.code(), Some(2), "{argv:?}");
        assert_eq!(String::from_utf8_lossy(&refused.stderr).trim(), said);
    }
    Ok(())
}

/// `--check` only drives an ask, so every spelling that would not reach [`crate::run_ask`]
/// refuses it before it can start a session.
#[test]
fn only_ask_accepts_check() -> TestResult {
    let workspace = Workspace::new("check-ask-only")?;
    for argv in [
        &["console", "--check", "true"][..],
        &["--check", "true", "fix", "this"][..],
    ] {
        let refused = workspace.yi(argv)?;
        assert_eq!(refused.status.code(), Some(2), "{argv:?}");
        assert_eq!(
            String::from_utf8_lossy(&refused.stderr).trim(),
            "error: --check is `yi ask --check <command>`"
        );
    }
    Ok(())
}

/// Each of these verbs is a server or a fixed report, so a trailing word is a prompt it would
/// drop; `doctor` is answered before the config loads and must refuse the same way.
#[test]
fn a_verb_that_takes_no_words_refuses_one() -> TestResult {
    let workspace = Workspace::new("no-words")?;
    for verb in ["version", "rpc", "acp", "doctor", "gc"] {
        let refused = workspace.yi(&[verb, "foo"])?;
        assert_eq!(refused.status.code(), Some(2), "{verb}");
        assert_eq!(
            String::from_utf8_lossy(&refused.stderr).trim(),
            format!("error: `yi {verb}` takes no words; to ask the model: yi ask {verb} foo")
        );
    }
    let help = workspace.yi(&["doctor", "--fix", "--help"])?;
    assert_eq!(help.status.code(), Some(0));
    assert!(stdout(&help).contains("\nverbs:\n"), "{}", stdout(&help));
    assert!(String::from_utf8_lossy(&help.stderr).is_empty());
    let early = workspace.yi(&["--json", "update"])?;
    assert_eq!(early.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&early.stderr).trim(),
        "error: `yi update` reads its own flags: put it first, `yi update ...`"
    );
    Ok(())
}

/// A headless drive is a harness: it claims no lane in a repository unless told `--lanes`,
/// so a run its harness kills leaves no orphan behind.
#[test]
fn a_headless_drive_claims_no_lane_unless_asked() -> TestResult {
    let workspace = Workspace::new("drive-no-lane")?;
    let project = workspace.project();
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "root",
        ][..],
    ] {
        #[expect(
            clippy::disallowed_methods,
            reason = "the journey needs a real repository"
        )]
        let done = Command::new("git")
            .args(args)
            .current_dir(&project)
            .output()?;
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
    }
    let script = workspace.0.join("quit.keys");
    std::fs::write(&script, "quit\n")?;
    let frames = workspace.0.join("frames");
    std::fs::create_dir_all(&frames)?;
    let keys = script.to_string_lossy().into_owned();
    let dir = frames.to_string_lossy().into_owned();
    let lanes = workspace.0.join("home/.yi/lanes");
    let quiet = workspace.yi(&[
        "tui",
        "--headless",
        "--keys",
        &keys,
        "--frames",
        &dir,
        "--model",
        "faux/faux-1",
    ])?;
    assert_eq!(
        quiet.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&quiet.stderr)
    );
    assert!(!lanes.exists(), "a drive without --lanes claimed a lane");
    let claiming = workspace.yi(&[
        "tui",
        "--headless",
        "--lanes",
        "--keys",
        &keys,
        "--frames",
        &dir,
        "--model",
        "faux/faux-1",
    ])?;
    assert_eq!(
        claiming.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&claiming.stderr)
    );
    assert!(lanes.exists(), "--lanes should claim one");
    Ok(())
}

/// A python that cannot boot: the two kernel rows report it and `--fix` builds nothing,
/// so the doctor tests never pay a venv build in a temp HOME.
pub(crate) const NO_KERNEL: &[(&str, &str)] = &[("YI_KERNEL_PYTHON", "/nonexistent/python3")];

fn doctor_lines(output: &Output) -> Vec<String> {
    stdout(output).lines().map(str::to_owned).collect()
}

/// Incident: SUN_LEN is 104 here, and a nextest temp dir can push a socket path past it.
fn short_socket(name: &str) -> std::path::PathBuf {
    let path = std::path::PathBuf::from(format!("/tmp/yi-{name}-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

/// The classifier row answers for the endpoint it names: a stored key and an endpoint that
/// answers is ok, the same config without the key is a FAIL the user can act on, and the probe
/// names the model it asked.
#[test]
fn doctor_answers_for_the_classifier_endpoint() -> TestResult {
    let workspace = Workspace::new("doctor-classifier")?;
    let yi_dir = workspace.0.join("home/.yi");
    std::fs::create_dir_all(&yi_dir)?;
    let (port, served) = loopback(
        "application/json",
        r#"{"answers":{"probe":{"type":"noul","noul":0.9}}}"#,
    )?;
    std::fs::write(
        yi_dir.join("config.json"),
        format!(
            r#"{{"models":{{"classifier":"typesafe/jev-1.13"}},"classifier":{{"url":"http://127.0.0.1:{port}"}}}}"#
        ),
    )?;
    let keyless = workspace.yi_env(&["doctor"], NO_KERNEL)?;
    let lines = doctor_lines(&keyless);
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("FAIL  classifier")
                && line.contains("needs an OpenRouter key")),
        "{lines:?}"
    );
    let tokens = yi_dir.join("providers/tokens");
    std::fs::create_dir_all(&tokens)?;
    std::fs::write(
        tokens.join("openrouter.json"),
        r#"{"version":1,"kind":"key","access":"sk-or-test","expires_ms":0}"#,
    )?;
    let keyed = workspace.yi_env(&["doctor"], NO_KERNEL)?;
    let lines = doctor_lines(&keyed);
    assert!(
        lines.iter().any(|line| line.starts_with("ok    classifier")
            && line.contains("typesafe/jev-1.13")
            && line.contains("answered")),
        "{lines:?}"
    );
    let seen = served
        .try_iter()
        .find(|body| body.get("model").is_some())
        .ok_or("the probe sent nothing")?;
    assert_eq!(
        seen["model"], "typesafe/jev-1.13",
        "the probe names the configured model"
    );
    Ok(())
}

#[test]
fn doctor_tells_how_to_enable_the_classifier() -> TestResult {
    let workspace = Workspace::new("doctor-classifier-off")?;
    let off = workspace.yi_env(&["doctor"], NO_KERNEL)?;
    let lines = doctor_lines(&off);
    assert!(
        lines.iter().any(|line| line.starts_with("ok    classifier")
            && line.contains("off; set `models.classifier` to turn it on")),
        "{lines:?}"
    );
    Ok(())
}

/// A dead socket file is the one repair `doctor --fix` makes without asking; a ledger row
/// whose root is gone is reported and left to the daemon that owns the file.
#[test]
fn doctor_reports_and_repairs_what_it_may() -> TestResult {
    let workspace = Workspace::new("doctor")?;
    let yi_dir = workspace.0.join("home/.yi");
    std::fs::create_dir_all(&yi_dir)?;
    let socket = short_socket("doctor");
    drop(std::os::unix::net::UnixListener::bind(&socket)?);
    std::fs::write(
        socket.with_extension("ledger.json"),
        r#"{"sessions":{"s-gone":{"cwd":"/nonexistent/yi-gone-root","unseen":0,"lastEventMs":1}}}"#,
    )?;
    let named = socket.display().to_string();
    std::fs::create_dir_all(yi_dir.join("catalog"))?;
    std::fs::write(
        yi_dir.join("catalog/openrouter.json"),
        r#"{"openai-completions":{"x/hand-edited":{"id":"x/hand-edited"}}}"#,
    )?;
    let seen = workspace.yi_env(&["doctor", "--socket", &named], NO_KERNEL)?;
    assert_eq!(seen.status.code(), Some(1), "{}", stdout(&seen));
    let lines = doctor_lines(&seen);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("FAIL  daemon-socket") && l.contains("dead socket file")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("FAIL  daemon-ledger") && l.contains("s-gone")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("ok    home")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("FAIL  catalog") && l.contains("x/hand-edited")),
        "a cache entry that does not load is named: {lines:?}"
    );
    // D209: where yi runs decides what a contained command and a placement can reach.
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("ok    host") && l.len() > "ok    host".len() + 2),
        "the doctor names the host environment: {lines:?}"
    );
    let fixed = workspace.yi_env(&["doctor", "--fix", "--socket", &named], NO_KERNEL)?;
    let lines = doctor_lines(&fixed);
    assert!(
        lines.iter().any(|l| l.starts_with("fixed daemon-socket")),
        "{lines:?}"
    );
    assert!(!socket.exists(), "the dead socket file is gone");
    assert!(
        lines.iter().any(|l| l.starts_with("FAIL  daemon-ledger")),
        "a gone root is not doctor's to prune: {lines:?}"
    );
    assert_eq!(fixed.status.code(), Some(1));
    let json = workspace.yi_env(&["doctor", "--json"], NO_KERNEL)?;
    let rows: Value = serde_json::from_str(&stdout(&json))?;
    let names: Vec<&str> = rows
        .as_array()
        .ok_or("array")?
        .iter()
        .filter_map(|r| r["name"].as_str())
        .collect();
    assert_eq!(
        names,
        [
            "host",
            "home",
            "config",
            "classifier",
            "catalog",
            "providers",
            "exa",
            "python-runtime",
            "kernel-toolchain",
            "kernel-boot",
            "daemon-socket",
            "daemon-ledger",
            "lanes",
            "claude-memory",
            "cache",
            "sandbox-listeners",
            "plugins",
            "tls",
            "exec-tools",
            "last-good"
        ]
    );
    assert_eq!(rows[14]["detail"], "no session here", "{rows}");
    Ok(())
}

#[test]
fn doctor_reports_the_claude_memory_row_and_its_off_state() -> TestResult {
    let workspace = Workspace::new("doctor-claude-memory")?;
    let dir =
        yi_runtime::memory::claude::project_dir(&workspace.0.join("home"), &workspace.project());
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("alpha.md"),
        "---\nname: alpha\ndescription: the doctor hook\ntype: project\n---\n\nbody\n",
    )?;
    let json = workspace.yi_env(&["doctor", "--json"], NO_KERNEL)?;
    let rows: Value = serde_json::from_str(&stdout(&json))?;
    assert_eq!(rows[13]["name"], "claude-memory", "{rows}");
    let detail = rows[13]["detail"].as_str().ok_or("detail")?;
    assert!(
        detail.contains("1 notes in ~/.claude/projects/") && detail.contains("0 imported"),
        "{detail}"
    );
    let import = workspace.yi_env(&["memory", "import-claude"], NO_KERNEL)?;
    assert_eq!(import.status.code(), Some(0), "{}", stdout(&import));
    let json = workspace.yi_env(&["doctor", "--json"], NO_KERNEL)?;
    let rows: Value = serde_json::from_str(&stdout(&json))?;
    let detail = rows[13]["detail"].as_str().ok_or("detail")?;
    assert!(detail.contains("1 imported"), "{detail}");
    write_config(&workspace, r#"{"memory":{"importClaude":false}}"#)?;
    let json = workspace.yi_env(&["doctor", "--json"], NO_KERNEL)?;
    let rows: Value = serde_json::from_str(&stdout(&json))?;
    let detail = rows[13]["detail"].as_str().ok_or("detail")?;
    assert!(detail.starts_with("memory.importClaude is off"), "{detail}");
    assert!(
        detail.contains("1 notes in ~/.claude/projects/"),
        "{detail}"
    );
    Ok(())
}

/// C5: the cache row replays the newest session and reports its notice without failing,
/// and never repairs the file, which may be the live session another process appends to.
#[test]
fn doctor_reports_a_cache_notice_and_leaves_the_session_file_alone() -> TestResult {
    let workspace = Workspace::new("doctor-cache")?;
    let dir =
        workspace
            .0
            .join("home/sessions")
            .join(yi_runtime::session_store::session_directory_name(
                &workspace.project().to_string_lossy(),
            ));
    std::fs::create_dir_all(&dir)?;
    let torn = format!(
        "{}{{\"kind\":\"entr",
        include_str!("../../runtime/tests/fixtures/cache/opus_no_marks.jsonl")
    );
    let file = dir.join("1790575150042_s.jsonl");
    std::fs::write(&file, &torn)?;
    let json = workspace.yi_env(&["doctor", "--json"], NO_KERNEL)?;
    let rows: Value = serde_json::from_str(&stdout(&json))?;
    let row = &rows[14];
    assert_eq!(row["name"], "cache", "{rows}");
    assert_eq!(row["status"], "ok", "{row}");
    let detail = row["detail"].as_str().ok_or("detail")?;
    assert!(
        detail.contains("nothing written or read 37") && detail.contains("[cache]"),
        "{detail}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, torn, "the torn tail stays");
    Ok(())
}

/// A report-only doctor on a machine with no toolchain says what the build would fetch; the
/// dead proxy makes a regression fail fast instead of downloading uv.
#[test]
fn doctor_without_fix_reports_the_uv_fetch_instead_of_running_it() -> TestResult {
    let workspace = Workspace::new("doctor-no-toolchain")?;
    let dead = "http://127.0.0.1:9";
    let seen = workspace.yi_env(
        &["doctor"],
        &[("PATH", ""), ("ALL_PROXY", dead), ("HTTPS_PROXY", dead)],
    )?;
    let lines = doctor_lines(&seen);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("ok    kernel-toolchain") && l.contains("fetches uv")),
        "{lines:?}"
    );
    assert!(!workspace.0.join("home/.yi/uv").exists());
    Ok(())
}

/// A socket explicitly named on the command line is the one both daemon rows judge.
#[test]
fn doctor_judges_the_socket_named_on_the_command_line() -> TestResult {
    let workspace = Workspace::new("doctor-socket")?;
    let socket = short_socket("doctor-host");
    let listener = std::os::unix::net::UnixListener::bind(&socket)?;
    std::fs::write(
        socket.with_extension("ledger.json"),
        r#"{"sessions":{"s-gone":{"cwd":"/nonexistent/yi-gone-root","unseen":0,"lastEventMs":1}}}"#,
    )?;
    let path = socket.display().to_string();
    let live = workspace.yi_env(&["doctor", "--json", "--socket", &path], NO_KERNEL)?;
    let rows: Value = serde_json::from_str(&stdout(&live))?;
    let row = |name: &str| {
        rows.as_array()
            .and_then(|rows| rows.iter().find(|row| row["name"] == name))
            .cloned()
            .ok_or_else(|| format!("no {name} row: {rows}"))
    };
    assert_eq!(row("daemon-socket")?["detail"], "daemon answers", "{rows}");
    assert!(
        row("daemon-ledger")?["detail"]
            .as_str()
            .is_some_and(|row| row.contains("s-gone")),
        "{rows}"
    );
    drop(listener);
    let dead = workspace.yi_env(&["doctor", "--json", "--socket", &path], NO_KERNEL)?;
    let rows: Value = serde_json::from_str(&stdout(&dead))?;
    let dead_row = |name: &str| {
        rows.as_array()
            .and_then(|rows| rows.iter().find(|row| row["name"] == name))
            .cloned()
            .ok_or_else(|| format!("no {name} row: {rows}"))
    };
    assert!(
        dead_row("daemon-socket")?["detail"]
            .as_str()
            .is_some_and(|row| row.contains("dead socket file")),
        "{rows}"
    );
    let _ = std::fs::remove_file(&socket);
    let _ = std::fs::remove_file(socket.with_extension("ledger.json"));
    Ok(())
}

/// `--fix` repairs a socket, not whatever file the flag happens to name.
#[test]
fn doctor_fix_leaves_a_named_path_that_is_not_a_socket() -> TestResult {
    let workspace = Workspace::new("doctor-socket-file")?;
    let path = workspace.0.join("home/.yi/chosen.txt");
    std::fs::write(&path, "not a socket\n")?;
    let named = path.display().to_string();
    let fixed = workspace.yi_env(
        &["doctor", "--json", "--fix", "--socket", &named],
        NO_KERNEL,
    )?;
    let rows: Value = serde_json::from_str(&stdout(&fixed))?;
    let row = rows
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["name"] == "daemon-socket"))
        .cloned()
        .ok_or_else(|| format!("no daemon-socket row: {rows}"))?;
    assert_eq!(row["status"], "fail", "{row}");
    assert!(
        row["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("not a socket")),
        "{row}"
    );
    assert!(path.exists(), "the file `--socket` named was removed");
    Ok(())
}

/// The configured pool bound, not the default, decides which stale slots doctor judges.
#[test]
fn doctor_judges_only_the_configured_lane_slots() -> TestResult {
    use yi_runtime::lane::{ClaimBase, Pool};
    let workspace = Workspace::new("doctor-lanes")?;
    write_config(&workspace, r#"{"lanes":{"slots":1}}"#)?;
    crate::repo::init_repo(&workspace.project())?;
    let home = workspace.0.join("home");
    let pool = Pool::open(&home, &workspace.project(), 2)?;
    let first = pool.claim("first", ClaimBase::Main)?;
    let second = pool.claim("second", ClaimBase::Main)?;
    let stale = second.slot();
    drop((first, second));
    let git = |cwd: &std::path::Path, args: &[&str]| -> TestResult {
        let output = yi_tools::command("git")
            .current_dir(cwd)
            .args(args)
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    };
    git(&workspace.project(), &["branch", "-q", "yi/stale", "HEAD"])?;
    let tree = pool.dir().join(stale.to_string());
    git(&tree, &["checkout", "-q", "yi/stale"])?;
    let state_path = pool.dir().join(format!("{stale}.json"));
    let mut state: yi_types::lane::SlotState =
        serde_json::from_slice(&std::fs::read(&state_path)?)?;
    state.session = Some("stale".to_owned());
    std::fs::write(state_path, serde_json::to_vec(&state)?)?;
    let seen = workspace.yi_env(&["doctor", "--json"], NO_KERNEL)?;
    let rows: Value = serde_json::from_str(&stdout(&seen))?;
    let lanes = rows
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["name"] == "lanes"))
        .ok_or("no lanes row")?;
    assert_eq!(
        (lanes["status"].as_str(), lanes["detail"].as_str()),
        (Some("ok"), Some("1 slot(s) consistent")),
        "{rows}"
    );
    Ok(())
}

/// An unreadable config leaves the slot bound unknown, so the lanes row defers to the config row
/// rather than judging the pool against the default bound.
#[test]
fn doctor_judges_no_lanes_when_the_config_is_unreadable() -> TestResult {
    let workspace = Workspace::new("doctor-lanes-bad-config")?;
    write_config(&workspace, r#"{"lanes":{"slots":1},"nope":1}"#)?;
    crate::repo::init_repo(&workspace.project())?;
    let seen = workspace.yi_env(&["doctor", "--json"], NO_KERNEL)?;
    let rows: Value = serde_json::from_str(&stdout(&seen))?;
    let row = |name: &str| {
        rows.as_array()
            .and_then(|rows| rows.iter().find(|row| row["name"] == name))
            .map(|row| (row["status"].clone(), row["detail"].clone()))
    };
    assert_eq!(
        row("config").map(|(status, _)| status),
        Some(Value::from("fail")),
        "{rows}"
    );
    assert_eq!(
        row("lanes"),
        Some((Value::from("ok"), Value::from("see config"))),
        "{rows}"
    );
    Ok(())
}

/// Every skipped executable is named with its probe's outcome; healthy tools still load.
#[test]
fn doctor_names_each_skipped_exec_tool_and_its_reason() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let workspace = Workspace::new("doctor-exec-tools")?;
    let dir = workspace.0.join("home/.yi/tools");
    std::fs::create_dir_all(&dir)?;
    for (name, body) in [
        (
            "good",
            "#!/bin/sh\nprintf '{\"name\":\"good\",\"input_schema\":{\"type\":\"object\"}}'\n",
        ),
        ("hang", "#!/bin/sh\nsleep 30\n"),
        ("fail", "#!/bin/sh\nexit 7\n"),
        ("invalid", "#!/bin/sh\nprintf 'not json'\n"),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, body)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    }
    let seen = workspace.yi_env(&["doctor", "--json"], NO_KERNEL)?;
    let rows: Value = serde_json::from_str(&stdout(&seen))?;
    let row = rows
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["name"] == "exec-tools"))
        .ok_or_else(|| format!("no exec-tools row: {rows}"))?;
    assert_eq!(row["status"], "fail", "{row}");
    let detail = row["detail"].as_str().ok_or("no detail")?;
    assert!(detail.contains("1 loaded"), "{detail}");
    for needle in [
        "hang",
        "timed out after 2s",
        "fail",
        "exited with code 7",
        "invalid",
        "no valid schema",
    ] {
        assert!(detail.contains(needle), "{needle}: {detail}");
    }
    Ok(())
}

/// A config that will not parse is what `doctor` exists to say; it must not die of it first.
#[test]
fn doctor_runs_over_a_broken_config_and_names_the_key() -> TestResult {
    let workspace = Workspace::new("doctor-config")?;
    write_config(&workspace, r#"{"modle":"x"}"#)?;
    let seen = workspace.yi_env(&["doctor"], NO_KERNEL)?;
    assert_eq!(
        seen.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&seen.stderr)
    );
    let lines = doctor_lines(&seen);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("FAIL  config") && l.contains("modle")),
        "{lines:?}"
    );
    Ok(())
}

/// `doctor` reads the config before any session does, so its row is where a migrated key shows.
#[test]
fn doctor_names_a_config_key_the_migration_dropped() -> TestResult {
    let workspace = Workspace::new("doctor-migrated")?;
    write_config(&workspace, r#"{"gates":{"closure":false}}"#)?;
    let seen = workspace.yi_env(&["doctor"], NO_KERNEL)?;
    let lines = doctor_lines(&seen);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("ok    config") && l.contains("`gates`")),
        "{lines:?}"
    );
    Ok(())
}

/// With `telemetry.enabled`, a turn leaves one span file beside the session file, and
/// `yi stats telemetry <dir>` rolls every sidecar under a directory into one record.
#[test]
fn telemetry_writes_spans_beside_the_session_and_stats_rolls_them_up() -> TestResult {
    let workspace = Workspace::new("telemetry")?;
    write_config(&workspace, r#"{"telemetry":{"enabled":true}}"#)?;
    let answered = ask(&workspace, "span me", &[])?;
    assert_eq!(
        answered.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&answered.stderr)
    );
    let sessions = workspace.0.join("home/sessions");
    let sidecars: Vec<_> = recursive_files(&sessions)?
        .into_iter()
        .filter(|path| path.to_string_lossy().ends_with(".telemetry.jsonl"))
        .collect();
    assert_eq!(
        sidecars.len(),
        1,
        "one sidecar beside the session file: {sidecars:?}"
    );
    let text = std::fs::read_to_string(&sidecars[0])?;
    let spans: Vec<Value> = text
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    assert!(
        spans.iter().any(|s| s["span"] == "request"
            && s["provider"] == "faux"
            && s.get("ttftMs").is_some()),
        "{text}"
    );
    assert!(spans.iter().any(|s| s["span"] == "turn"), "{text}");
    let dir = sessions.to_string_lossy().into_owned();
    let rolled = workspace.yi(&["stats", "--json", "telemetry", &dir])?;
    assert_eq!(
        rolled.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&rolled.stderr)
    );
    let record: Value = serde_json::from_str(&stdout(&rolled))?;
    assert_eq!(record["requests"], 1, "{record}");
    assert_eq!(record["turns"], 1, "{record}");
    assert_eq!(record["files"], 1, "{record}");
    Ok(())
}

const TOGETHER: &str = include_str!("fixtures/prices/together_glm_flash.jsonl");
const FIREWORKS: &str = include_str!("fixtures/prices/fireworks_glm_flash.jsonl");

/// `text` with every entry stamped `now`, so a `--since` window sees it.
fn restamped(text: &str, now: u64) -> String {
    text.lines()
        .map(|line| match line.rsplit_once("\"timestamp\":") {
            Some((head, tail)) if line.contains("\"kind\":\"entry\"") => {
                let rest = tail.trim_start_matches(|c: char| c.is_ascii_digit());
                format!("{head}\"timestamp\":{now}{rest}\n")
            }
            _ => format!("{line}\n"),
        })
        .collect()
}

fn with_priced_sessions(workspace: &Workspace, together: &str) -> TestResult {
    let dir = workspace.0.join("home/sessions/--p--");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("together.jsonl"), together)?;
    std::fs::write(dir.join("fireworks.jsonl"), FIREWORKS)?;
    Ok(())
}

fn rolled(workspace: &Workspace, args: &[&str]) -> Result<Value, Box<dyn Error>> {
    let out = workspace.yi_env(args, &[("TZ", "UTC")])?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(serde_json::from_str(&stdout(&out))?)
}

/// `yi stats --by prices` fits each route's price from billed dollars alone. Together's published
/// glm-5.3-flash price is $0.15 in and $0.50 out per million, which 30 real replies must give
/// back; Fireworks has 29, one under the floor, and is named as left out.
#[test]
fn stats_prices_fits_the_published_price_and_names_the_route_it_left_out() -> TestResult {
    let workspace = Workspace::new("prices")?;
    with_priced_sessions(&workspace, TOGETHER)?;
    let fit = rolled(&workspace, &["stats", "--by", "prices", "--json"])?;
    let routes = fit["prices"].as_array().ok_or("no prices")?;
    assert_eq!(routes.len(), 1, "{fit}");
    assert_eq!(routes[0]["upstream"], "Together", "{fit}");
    assert_eq!(routes[0]["samples"], 30, "{fit}");
    let price = |at: usize| routes[0]["observed"][at].as_f64().unwrap_or(f64::NAN);
    assert!((price(0) - 0.15).abs() < 1e-6, "{fit}");
    assert!((price(1) - 0.50).abs() < 1e-6, "{fit}");
    assert_eq!(fit["unfit"], 1, "{fit}");
    let text = stdout(&workspace.yi(&["stats", "--by", "prices"])?);
    assert!(
        text.contains("[1 route(s) not fitted: fewer than 30 priced replies (MIN_SAMPLES)"),
        "{text}"
    );
    Ok(())
}

/// Dies when `yi stats` loses a followed skill pointer: the recorded session reads
/// `yi://skills/debug` one turn after `Relevant: yi://skills/debug`, in one session and the fold.
#[test]
fn stats_counts_a_followed_skill_pointer_in_one_session_and_the_fold() -> TestResult {
    let workspace = Workspace::new("stats-skills")?;
    let empty = rolled(&workspace, &["stats", "--by", "skills", "--json"])?;
    assert_eq!(empty["skills"]["pointers"], 0, "{empty}");
    let cwd = workspace.project().display().to_string();
    let session_dir = workspace
        .0
        .join("home/sessions")
        .join(yi_runtime::session_store::session_directory_name(&cwd));
    std::fs::create_dir_all(&session_dir)?;
    std::fs::write(
        session_dir.join("1_recorded.jsonl"),
        reminted(include_str!(
            "../../tui/tests/fixtures/sessions/01a14278.jsonl"
        ))?,
    )?;
    let expected = json!({
        "skillReads": 1, "pointers": 1, "followed": 1, "followWindow": 3,
    });
    let one: Value =
        serde_json::from_str(&stdout(&workspace.yi(&["stats", "--json", "recorded"])?))?;
    assert_eq!(one["skills"], expected, "{one}");
    let text = stdout(&workspace.yi(&["stats", "recorded"])?);
    let line = "skills  skill reads 1, pointers 1 (1 followed by a read within 3 turns)";
    assert!(text.lines().any(|row| row == line), "{text}");
    let mut expected = expected;
    expected["phrases"] =
        json!([{"skill": "debug", "phrase": "FAILED", "pointers": 1, "followed": 1}]);
    let fold = rolled(&workspace, &["stats", "--by", "skills", "--json"])?;
    assert_eq!(fold["skills"], expected, "{fold}");
    let folded = stdout(&workspace.yi(&["stats", "--by", "skills"])?);
    assert!(folded.lines().any(|row| row == line), "{folded}");
    let row = "       1        1  debug                FAILED";
    assert!(folded.lines().any(|line| line == row), "{folded}");

    let recorded = include_str!("../../tui/tests/fixtures/sessions/01a14278.jsonl");
    let pointer = (recorded.lines())
        .find(|line| line.contains("Relevant: "))
        .ok_or("no pointer recorded")?;
    let header = recorded.lines().next().ok_or("no header")?;
    let many = (0..41).map(|at| pointer.replace("FAILED", &format!("phrase {at}")));
    let session = std::iter::once(header.to_owned()).chain(many);
    let session = session.collect::<Vec<_>>().join("\n");
    std::fs::write(session_dir.join("1_recorded.jsonl"), reminted(&session)?)?;
    let folded = stdout(&workspace.yi(&["stats", "--by", "skills"])?);
    let notice = "[showing 40 of 41 phrases (ROW_CAP), the most ignored first; `yi stats --by skills --json` lists all]";
    assert!(folded.lines().any(|line| line == notice), "{folded}");
    Ok(())
}

const GLM_ROOT: &str =
    include_str!("../../runtime/tests/fixtures/rollup/root_glm_with_child_usage.jsonl");
const OPUS_CHILD: &str = include_str!("../../runtime/tests/fixtures/rollup/child_bedrock.jsonl");

/// Four sessions of two models: glm-5.3-flash on Together (30 replies), on Fireworks (29), a
/// root with two, and an Opus child under `children/` with one.
fn with_four_sessions(workspace: &Workspace) -> TestResult {
    with_priced_sessions(workspace, TOGETHER)?;
    let dir = workspace.0.join("home/sessions/--p--");
    std::fs::write(dir.join("root.jsonl"), GLM_ROOT)?;
    std::fs::create_dir_all(dir.join("root/children/sub-aa"))?;
    std::fs::write(dir.join("root/children/sub-aa/c.jsonl"), OPUS_CHILD)?;
    Ok(())
}

/// Dies when the default table keys rows by anything but model, mis-sums a model across
/// sessions, or orders them other than costliest first. Totals and counts are summed from the
/// fixture lines with Python, not read off Yi's output.
#[test]
fn stats_default_table_is_one_row_per_model_costliest_first() -> TestResult {
    let workspace = Workspace::new("rollup-models")?;
    with_four_sessions(&workspace)?;
    let table = rolled(&workspace, &["stats", "--since", "36500d", "--json"])?;
    let rows = table["rows"].as_array().ok_or("no rows")?;
    let keys: Vec<&str> = rows.iter().filter_map(|row| row["key"].as_str()).collect();
    assert_eq!(
        keys,
        [
            "openrouter/z-ai/glm-5.3-flash",
            "openrouter/anthropic/claude-opus-5.5"
        ],
        "{table}"
    );
    assert_eq!(rows[0]["requests"], 61, "{table}");
    assert!(
        (rows[0]["billed"].as_f64().unwrap_or(f64::NAN) - 0.134_851_595).abs() < 1e-9,
        "{table}"
    );
    assert_eq!(rows[1]["requests"], 1, "{table}");
    assert!(
        (rows[1]["billed"].as_f64().unwrap_or(f64::NAN) - 0.010_216).abs() < 1e-9,
        "{table}"
    );
    assert_eq!(
        (table["sessions"].clone(), table["files"].clone()),
        (4.into(), 4.into()),
        "{table}"
    );
    Ok(())
}

/// Dies when `--top N` ranks by anything but billed dollars, returns more than N, or mislabels
/// a child; at N = 0 and N past the session count it must still answer, not panic or pad.
#[test]
fn stats_top_lists_the_costliest_sessions_and_holds_at_the_edges() -> TestResult {
    let workspace = Workspace::new("rollup-top")?;
    with_four_sessions(&workspace)?;
    let two = rolled(&workspace, &["stats", "--top", "2", "--json"])?;
    let ids: Vec<&str> = two["top"]
        .as_array()
        .ok_or("no top")?
        .iter()
        .filter_map(|r| r["key"].as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "01a00000-0000-7000-8000-fir000000000",
            "01a00000-0000-7000-8000-tog000000000"
        ],
        "{two}"
    );
    let all = rolled(&workspace, &["stats", "--top", "9", "--json"])?;
    let last = all["top"]
        .as_array()
        .ok_or("no top")?
        .last()
        .cloned()
        .ok_or("empty")?;
    assert_eq!(all["top"].as_array().map(Vec::len), Some(4), "{all}");
    assert_eq!(
        (last["key"].clone(), last["child"].clone()),
        ("01a04771-80a2-727b-a35d-9a0bfe11023b".into(), false.into()),
        "{all}"
    );
    let child = all["top"][2].clone();
    assert_eq!(
        (child["key"].clone(), child["child"].clone()),
        ("01a0faa8-5f44-7522-b54f-fef261f76e7f".into(), true.into()),
        "{all}"
    );
    let none = rolled(&workspace, &["stats", "--top", "0", "--json"])?;
    assert_eq!(none["top"].as_array().map(Vec::len), Some(0), "{none}");
    let text = stdout(&workspace.yi(&["stats", "--top", "1"])?);
    assert!(text.contains("costliest 1 session(s)"), "{text}");
    Ok(())
}

/// Dies when the rollup flags leak past `stats` (each used to be an unknown option, and
/// `yi ask --top 3` now runs with the 3 swallowed), when a session id or `telemetry` rides along
/// with them and is silently ignored, or when a malformed value is not named.
#[test]
fn the_rollup_flags_belong_to_stats_alone_and_refuse_a_session_id() -> TestResult {
    let workspace = Workspace::new("rollup-scope")?;
    with_four_sessions(&workspace)?;
    let refused = |args: &[&str], needle: &str| -> TestResult {
        let out = workspace.yi(args)?;
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(
            !out.status.success() && err.contains(needle),
            "{args:?}: {err}"
        );
        Ok(())
    };
    refused(&["ask", "--top", "3", "hi"], "--top")?;
    refused(&["sessions", "--by", "model"], "--by")?;
    refused(
        &[
            "stats",
            "01a04771-80a2-727b-a35d-9a0bfe11023b",
            "--since",
            "1d",
        ],
        "fold every session",
    )?;
    refused(
        &["stats", "telemetry", "/tmp", "--since", "1d"],
        "fold every session",
    )?;
    refused(&["stats", "--top", "x"], "--top x")?;
    refused(&["stats", "--since", "7q"], "--since 7q")?;
    refused(&["stats", "--by", "role"], "--by role")?;
    Ok(())
}

/// Dies when the rollup flags are read by a second pass over argv: `--top` here is the value of
/// `--system`, so it is no flag, and a second parser that skips `--system` as unknown reads
/// `--top` as one and fails on its missing value instead of reaching the session lookup.
#[test]
fn a_flag_name_that_is_another_options_value_is_a_value() -> TestResult {
    let workspace = Workspace::new("rollup-value")?;
    let out = workspace.yi(&["stats", "--system", "--top"])?;
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(err.contains("no sessions for this directory"), "{err}");
    Ok(())
}

/// `--by day` buckets on the local calendar and `--since` drops whole days: the dates and
/// counts below come from reading the fixture's timestamps with Python's datetime, not from Yi.
#[test]
fn stats_rolls_sessions_up_by_day_and_window() -> TestResult {
    let workspace = Workspace::new("rollup-days")?;
    with_priced_sessions(&workspace, TOGETHER)?;
    let days = rolled(&workspace, &["stats", "--by", "day", "--json"])?;
    let counted: Vec<(String, u64)> = days["rows"]
        .as_array()
        .ok_or("no rows")?
        .iter()
        .map(|row| {
            (
                row["key"].as_str().unwrap_or("").to_owned(),
                row["requests"].as_u64().unwrap_or(0),
            )
        })
        .collect();
    let want = [
        ("2026-09-27", 5),
        ("2026-09-30", 12),
        ("2026-10-01", 3),
        ("2026-10-04", 10),
        ("2026-10-07", 29),
    ];
    assert_eq!(counted, want.map(|(day, n)| (day.to_owned(), n)), "{days}");
    #[expect(
        clippy::disallowed_methods,
        reason = "the fixture is restamped to this instant so a `--since` window sees it"
    )]
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    // Two replies turned into errors, so the host's error count has something to count.
    let fresh = restamped(TOGETHER, u64::try_from(now.as_millis())?).replacen(
        "\"stopReason\":\"toolUse\"",
        "\"stopReason\":\"error\"",
        2,
    );
    with_priced_sessions(&workspace, &fresh)?;
    let recent = rolled(
        &workspace,
        &["stats", "--since", "1d", "--by", "upstream", "--json"],
    )?;
    let row = &recent["rows"][0];
    assert_eq!(recent["rows"].as_array().map(Vec::len), Some(1), "{recent}");
    assert_eq!(
        row["key"], "Together openrouter/z-ai/glm-5.3-flash",
        "{recent}"
    );
    assert_eq!(row["requests"], 30, "{recent}");
    assert_eq!(row["errors"], 2, "{recent}");
    // $0.0653525 over 1,162,496 prompt tokens, summed from the fixture by Python.
    let per_million = row["perMillionPrompt"].as_f64().ok_or("no $/M")?;
    assert!((per_million - 0.056_217_4).abs() < 1e-6, "{recent}");
    Ok(())
}

/// Dies when a host switch goes uncounted or is charged to the host it left: the session's last
/// reply alone is rewritten to Wafer, so OpenRouter moved the route once, onto Wafer.
#[test]
fn stats_counts_each_host_switch_on_the_host_it_moved_to() -> TestResult {
    let workspace = Workspace::new("rollup-switches")?;
    let host = "\"details\":{\"provider\":\"Together\"}";
    let mut replies = TOGETHER.split(host);
    let head: Vec<&str> = replies.by_ref().take(30).collect();
    let rest: Vec<&str> = replies.collect();
    let moved = format!(
        "{}{}{}",
        head.join(host),
        host.replace("Together", "Wafer"),
        rest.join(host)
    );
    with_priced_sessions(&workspace, &moved)?;
    let rows = rolled(&workspace, &["stats", "--by", "upstream", "--json"])?;
    let switches = |key: &str| {
        rows["rows"].as_array().and_then(|rows| {
            rows.iter()
                .find(|row| row["key"] == key)
                .map(|row| (row["requests"].clone(), row["switches"].clone()))
        })
    };
    let glm = "openrouter/z-ai/glm-5.3-flash";
    assert_eq!(
        switches(&format!("Wafer {glm}")),
        Some((json!(1), json!(1))),
        "{rows}"
    );
    assert_eq!(
        switches(&format!("Together {glm}")),
        Some((json!(29), json!(0))),
        "{rows}"
    );
    assert_eq!(
        switches(&format!("Fireworks {glm}")),
        Some((json!(29), json!(0))),
        "{rows}"
    );
    Ok(())
}

/// A faux session whose every turn is a `plan` call, then the one text turn: the engine inside
/// `yi ask` writes the session ledger and the journal itself. Returns the session file it wrote.
fn plan_session(
    workspace: &Workspace,
    name: &str,
    calls: &[Value],
) -> Result<PathBuf, Box<dyn Error>> {
    use yi_runtime::faux::{faux_text, faux_tool_call};
    use yi_types::message::StopReason::{Stop, ToolUse};
    let mut turns: Vec<_> = calls
        .iter()
        .enumerate()
        .map(|(n, args)| {
            let args = args.as_object().cloned().unwrap_or_default();
            (
                vec![faux_tool_call(&format!("c{n}"), "plan", args)],
                ToolUse,
            )
        })
        .collect();
    turns.push((vec![faux_text("finished")], Stop));
    let script = turns_script(workspace, name, &turns)?;
    let out = ask(workspace, name, &["--faux", &script])?;
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(0), "{name}: {said}");
    let files = session_files(&workspace.0.join("home/sessions"))?;
    files.into_iter().max().ok_or_else(|| "no session".into())
}

/// An `init` for one chain of todos, then a `start` and a `done` for each in order.
fn walked(goal: &str, labels: &[&str]) -> Vec<Value> {
    let todos: Vec<Value> = labels
        .iter()
        .enumerate()
        .map(
            |(at, label)| match at.checked_sub(1).and_then(|prev| labels.get(prev)) {
                Some(prev) => json!({"label": label, "after": [prev]}),
                None => json!({"label": label}),
            },
        )
        .collect();
    let mut calls = vec![json!({"op": "init", "goal": goal, "todos": todos})];
    for label in labels {
        calls.push(json!({"op": "start", "label": label}));
        calls.push(json!({"op": "done", "label": label}));
    }
    calls
}

/// One op as the owner, the way the plan tool submits it.
fn apply(engine: &PlanEngine, args: Value) -> Result<(), String> {
    let submission = Submission {
        args: args.as_object().cloned().unwrap_or_default(),
        request_id: None,
        expected_revision: None,
    };
    submit(engine, &Actor::Owner, None, submission)
        .map(|_applied| ())
        .map_err(|error| error.to_string())
}

/// The `--by plan` rows as `"<op> <actor> <count>"`, sorted.
fn plan_rows(table: &Value) -> Result<Vec<String>, Box<dyn Error>> {
    let mut rows: Vec<String> = table["rows"]
        .as_array()
        .ok_or("no rows")?
        .iter()
        .map(|row| format!("{} {} {}", row["op"], row["actor"], row["count"]).replace('"', ""))
        .collect();
    rows.sort();
    Ok(rows)
}

/// Dies when `--by plan` skips the children directory, double-counts the ops a session mirrors and
/// its journal also holds (an `init` stamped with a trace carries two extra keys the mirror and
/// the journal order differently), drops the journal-only kinds (an engine's `spawn_intent`, a
/// refusal), reads a refusal as the op it refused, or leaves a verifier's `done_refused` out of
/// its total or reads a stale verification as a rejected op. Every record is written by the engine
/// itself: three `yi ask` sessions (one moved under `children/`, one citing a `user://9` nobody
/// wrote), the `yi plan` verbs, a hosted engine that delegates, and an engine whose checker exits 1. The expected counts are the ops each
/// script applied, tallied by hand.
#[test]
fn stats_by_plan_counts_engine_ops_across_sessions_and_children() -> TestResult {
    let workspace = Workspace::new("rollup-plan")?;
    let first = plan_session(
        &workspace,
        "one",
        &walked("ship the parser", &["cut", "wire"]),
    )?;
    let mut stray = walked("tune the lexer", &["scan"]);
    stray[0]["todos"][0]["intent"] = json!(["user://9"]);
    plan_session(&workspace, "two", &stray)?;
    let third = plan_session(&workspace, "three", &walked("audit the docs", &["read"]))?;
    let nested = first.with_extension("").join("children/sub-aa");
    std::fs::create_dir_all(&nested)?;
    std::fs::rename(&third, nested.join("c.jsonl"))?;

    let plan = |verb: &str, args: &str| -> Result<Output, Box<dyn Error>> {
        workspace.yi(&["plan", verb, args])
    };
    let opened = r#"{"goal":"file the report","todos":[{"label":"draft"},{"label":"send","after":["draft"]}]}"#;
    assert_eq!(plan("init", opened)?.status.code(), Some(0));
    let early = plan("done", r#"{"label":"send"}"#)?;
    assert_ne!(early.status.code(), Some(0), "send is still pending");
    for (verb, label) in [
        ("start", "draft"),
        ("done", "draft"),
        ("start", "send"),
        ("done", "send"),
    ] {
        let step = plan(verb, &format!(r#"{{"label":"{label}"}}"#))?;
        assert_eq!(step.status.code(), Some(0), "{verb} {label}");
    }

    // A `done` that a second engine moves to attempt 2 mid-check goes stale; on attempt 2 a checker
    // that exits 1 makes the verifier, not the table, refuse it. Failing the todo then closes the
    // plan, since the store holds one open plan at a time.
    let store = PlanStore::open(workspace.project().join(".yi/plans"))?;
    let manifest = json!({
        "manifest": 1, "command": "exit 1", "cwd": "snapshot_root", "cwd_subdir": null,
        "protected": [], "timeout_ms": 10_000, "env": [], "reads_outside_snapshot": false
    });
    let checker = store.artifacts(&PlanId::slug("check the build")?).put(
        &serde_json::to_vec(&manifest)?,
        "application/vnd.yi.checker-manifest+json",
        "test",
    )?;
    let contract = json!({
        "class": "writer", "threshold": 1000, "min_coverage": 1000,
        "items": [{"id": "check", "critical": true, "weight": 100,
                   "decider": {"cmd": {"checker": checker, "timeout_ms": 10_000}}}]
    });
    let ws = workspace.0.join("checker-ws");
    std::fs::create_dir_all(&ws)?;
    let mover = PlanEngine::new(store.clone(), Arc::new(crate::plan_ops::Hosted));
    let hook: yi_runtime::plan::ops::VerifyHook = Arc::new(move || {
        for args in [
            json!({"op": "fail", "label": "build", "cause": "moved"}),
            json!({"op": "retry", "label": "build"}),
            json!({"op": "start", "label": "build"}),
        ] {
            let _moved = apply(&mover, args);
        }
    });
    let checked = PlanEngine::new(store.clone(), Arc::new(crate::plan_ops::Hosted))
        .with_cwd(ws.clone())
        .with_verify_hook(hook);
    let todos = json!([{"label": "build", "contract": contract}]);
    apply(
        &checked,
        json!({"op": "init", "goal": "check the build", "todos": todos}),
    )?;
    apply(&checked, json!({"op": "start", "label": "build"}))?;
    let quiet = PlanEngine::new(store, Arc::new(crate::plan_ops::Hosted)).with_cwd(ws);
    let stale = apply(&checked, json!({"op": "done", "label": "build"}));
    assert!(stale.is_err(), "the todo moved mid-check: {stale:?}");
    let refused = apply(&quiet, json!({"op": "done", "label": "build"}));
    assert!(refused.is_err(), "the checker exits 1: {refused:?}");
    apply(
        &quiet,
        json!({"op": "fail", "label": "build", "cause": "red"}),
    )?;

    // A hosted engine delegates, fails the child's todo and retries it: two dispatches.
    let engine = PlanEngine::new(
        PlanStore::open(workspace.project().join(".yi/plans"))?,
        Arc::new(crate::plan_ops::Hosted),
    );
    let delegated = json!({"label": "write", "delegation": {"spec": {"role": "worker"}, "accept": {"command": "true"}}});
    for args in [
        json!({"op": "init", "goal": "report the run", "todos": [delegated]}),
        json!({"op": "fail", "label": "write", "cause": "no"}),
        json!({"op": "retry", "label": "write"}),
    ] {
        apply(&engine, args)?;
    }

    let table = rolled(&workspace, &["stats", "--by", "plan", "--json"])?;
    assert_eq!(
        plan_rows(&table)?,
        [
            "done (rejected) owner 1",
            "done owner 6",
            "done_refused owner 1",
            "fail owner 3",
            "init owner 6",
            "retry owner 2",
            "spawn_intent engine 2",
            "spawn_result engine 2",
            "start engine 2",
            "start owner 8",
            "verification_requested owner 2",
            "verification_stale owner 1",
        ],
        "{table}"
    );
    assert_eq!(
        table["totals"],
        json!({"delegations": 2, "accepted": 0, "doneRefused": 1, "retries": 2})
    );
    assert_eq!(table["files"], 3, "the child file is read: {table}");
    assert_eq!(table["journals"], 6, "one journal per plan: {table}");
    Ok(())
}

/// Dies when sessions that never held a plan make `--by plan` fail or print a bare header.
#[test]
fn stats_by_plan_says_so_when_there_are_no_plan_ops() -> TestResult {
    let workspace = Workspace::new("rollup-no-plan")?;
    with_four_sessions(&workspace)?;
    let none = rolled(&workspace, &["stats", "--by", "plan", "--json"])?;
    assert_eq!(none["planOps"], 0, "{none}");
    assert_eq!(none["rows"].as_array().map(Vec::len), Some(0), "{none}");
    assert_eq!(none["files"], 4, "{none}");
    let text = stdout(&workspace.yi(&["stats", "--by", "plan"])?);
    assert!(text.contains("[no plan ops:"), "{text}");
    Ok(())
}

/// Forty distinct op kinds fill the table; a forty-first is named, not dropped.
#[test]
fn stats_by_plan_names_the_rows_it_cut() -> TestResult {
    let workspace = Workspace::new("rollup-plan-cap")?;
    let real = plan_session(&workspace, "one", &walked("ship the parser", &["cut"]))?;
    let text = std::fs::read_to_string(&real)?;
    std::fs::remove_dir_all(workspace.project().join(".yi/plans"))?;
    let header = text.lines().next().ok_or("empty session")?;
    let entry = text
        .lines()
        .find(|line| line.contains(r#""customType":"plan_op""#))
        .ok_or("no plan_op entry")?;
    for kinds in [40, 41] {
        let sessions = workspace.0.join("home/sessions");
        std::fs::remove_dir_all(&sessions)?;
        std::fs::create_dir_all(sessions.join("--p--"))?;
        let mut lines = vec![header.to_owned()];
        lines.extend(
            (0..kinds)
                .map(|kind| entry.replace(r#""op":"init""#, &format!(r#""op":"kind-{kind:02}""#))),
        );
        std::fs::write(sessions.join("--p--/kinds.jsonl"), lines.join("\n"))?;
        let all = rolled(&workspace, &["stats", "--by", "plan", "--json"])?;
        assert_eq!(all["rows"].as_array().map(Vec::len), Some(kinds), "{all}");
        let shown = stdout(&workspace.yi(&["stats", "--by", "plan"])?);
        let rows = shown.lines().filter(|line| line.contains("kind-")).count();
        assert_eq!(rows, kinds.min(40), "{shown}");
        let notice = "[showing 40 of 41 rows (ROW_CAP); `yi stats --by plan --json` lists all]";
        assert_eq!(shown.contains(notice), kinds == 41, "{kinds}: {shown}");
    }
    Ok(())
}

#[test]
fn memory_imports_lists_checks_and_forgets() -> TestResult {
    let workspace = Workspace::new("memory")?;
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../runtime/tests/fixtures/memory/claude");
    let import = workspace.yi(&["memory", "import", &fixture.to_string_lossy()])?;
    assert_eq!(
        String::from_utf8_lossy(&import.stdout).trim(),
        "memory · imported 3 · updated 0 · skipped 0"
    );
    let list = workspace.yi(&["memory"])?;
    let text = String::from_utf8_lossy(&list.stdout);
    assert!(
        text.contains("memory · 3 repo · 0 global · 1 unparsed"),
        "{text}"
    );
    assert!(
        text.contains("never-relax-linters            feedback  repo"),
        "{text}"
    );
    assert!(text.contains("! broken-quote"), "{text}");
    let check = workspace.yi(&["memory", "check"])?;
    assert_eq!(check.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&check.stdout).contains("broken-quote.md:3: unclosed quote"),
        "{}",
        String::from_utf8_lossy(&check.stdout)
    );
    let forget = workspace.yi(&["memory", "forget", "fgj-forge-cli"])?;
    assert_eq!(
        String::from_utf8_lossy(&forget.stdout).trim(),
        "memory · forgot fgj-forge-cli · repo"
    );
    let show = workspace.yi(&["memory", "show", "fgj-forge-cli"])?;
    assert_eq!(show.status.code(), Some(1));
    let usage = workspace.yi(&["memory", "frobnicate"])?;
    assert_eq!(usage.status.code(), Some(2));
    Ok(())
}

#[test]
fn yi_memory_import_claude_takes_the_working_directorys_notes() -> TestResult {
    let workspace = Workspace::new("memory-claude")?;
    let dir =
        yi_runtime::memory::claude::project_dir(&workspace.0.join("home"), &workspace.project());
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("alpha.md"),
        "---\nname: alpha\ndescription: the probe hook\ntype: project\n---\n\nA body about the alpha probe.\n",
    )?;
    let import = workspace.yi(&["memory", "import-claude"])?;
    assert_eq!(import.status.code(), Some(0));
    let text = String::from_utf8_lossy(&import.stdout);
    assert!(
        text.contains("claude · 1 notes in ~/.claude/projects/"),
        "{text}"
    );
    assert!(text.contains("1 imported"), "{text}");
    let search = workspace.yi(&["memory", "search", "alpha probe"])?;
    let hits = String::from_utf8_lossy(&search.stdout);
    assert!(hits.contains("alpha "), "{hits}");
    assert!(
        dir.join("alpha.md").is_file(),
        "the import wrote into the Claude directory"
    );
    let again = workspace.yi(&["memory", "import-claude"])?;
    let second = String::from_utf8_lossy(&again.stdout);
    assert!(
        !second.contains("imported") && !second.contains("updated"),
        "{second}"
    );
    Ok(())
}

type Stamped = (PathBuf, Vec<u8>, std::time::SystemTime);

fn files_at(dir: &std::path::Path) -> Result<Vec<Stamped>, Box<dyn Error>> {
    Ok(recursive_files(dir)?
        .into_iter()
        .map(|path| {
            let modified = std::fs::metadata(&path)?.modified()?;
            let bytes = std::fs::read(&path)?;
            Ok((path, bytes, modified))
        })
        .collect::<Result<Vec<_>, std::io::Error>>()?)
}

#[test]
fn yi_memory_list_changes_no_file() -> TestResult {
    let workspace = Workspace::new("memory-list")?;
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../runtime/tests/fixtures/memory/claude");
    workspace.yi(&["memory", "import", &fixture.to_string_lossy()])?;
    let projects = workspace.0.join("home/.yi/projects");
    let store = std::fs::read_dir(&projects)?
        .next()
        .ok_or("the import made no project store")??
        .path()
        .join("memory");
    std::fs::write(
        store.join("harbor-json-stderr.md"),
        "---\nname: harbor-json-stderr\ndescription: harbor exec merges stderr; parse --json from the first [ line\ntype: project\n---\nA --json command under harbor arrives with its stderr first.\n",
    )?;
    let before = files_at(&store)?;
    let list = workspace.yi(&["memory", "list"])?;
    let text = String::from_utf8_lossy(&list.stdout);
    assert!(text.contains("memory · 4 repo · 0 global"), "{text}");
    assert!(text.contains("  harbor-json-stderr "), "{text}");
    let after = files_at(&store)?;
    let changed: Vec<_> = after
        .iter()
        .filter(|file| !before.contains(file))
        .map(|(path, _, _)| path.display().to_string())
        .collect();
    assert!(changed.is_empty(), "yi memory list wrote {changed:?}");
    assert_eq!(before.len(), after.len());
    Ok(())
}

/// Incident: a daemon worker inherited macOS's 256 open files and every bash call failed with
/// `Too many open files` once a few dozen kernels were loaded (#2927).
#[test]
fn a_yi_started_at_256_open_files_raises_its_own_limit() -> TestResult {
    let workspace = Workspace::new("nofile")?;
    let script = bash_script(&workspace, "ulimit -S -n > limit.txt", Some("noted"))?;
    let home = workspace.0.join("home");
    let out = crate::yi_bin::yi_command_at(std::path::Path::new("/bin/sh"), &home)
        .args(["-c", "ulimit -S -n 256 && exec \"$0\" \"$@\""])
        .arg(crate::yi_bin::bin())
        .args(["ask", "--model", "faux/faux-1", "--yolo", "--faux", &script])
        .arg("--session-dir")
        .arg(home.join("sessions"))
        .arg("go")
        .current_dir(workspace.project())
        .output()?;
    let limit = std::fs::read_to_string(workspace.project().join("limit.txt"))
        .map_err(|error| format!("{error}: {out:?}"))?;
    assert!(limit.trim().parse::<u64>()? > 256, "{limit}");
    Ok(())
}

/// A `--faux` script: a bash call running `command`, then `after` if given.
fn bash_script(
    workspace: &Workspace,
    command: &str,
    after: Option<&str>,
) -> Result<String, Box<dyn Error>> {
    tool_script(workspace, &[("bash", json!({"command": command}))], after)
}

/// A `--faux` script: one assistant message carrying every `(tool, args)` call, then `after`.
fn tool_script(
    workspace: &Workspace,
    calls: &[(&str, Value)],
    after: Option<&str>,
) -> Result<String, Box<dyn Error>> {
    use yi_runtime::faux::{faux_assistant_message, faux_text, faux_tool_call};
    use yi_types::message::StopReason;
    let calls = calls
        .iter()
        .enumerate()
        .map(|(index, (tool, args))| {
            let id = format!("c{index}");
            faux_tool_call(&id, tool, args.as_object().cloned().unwrap_or_default())
        })
        .collect();
    let mut lines = vec![serde_json::to_string(&faux_assistant_message(
        calls,
        StopReason::ToolUse,
    ))?];
    if let Some(text) = after {
        let said = faux_assistant_message(vec![faux_text(text)], StopReason::Stop);
        lines.push(serde_json::to_string(&said)?);
    }
    let path = workspace.project().join("script.jsonl");
    std::fs::write(&path, lines.join("\n"))?;
    Ok(path.display().to_string())
}

/// A `--faux` script: one line per `(content, stop)` turn, written to `<name>.jsonl`.
fn turns_script(
    workspace: &Workspace,
    name: &str,
    turns: &[(
        Vec<yi_types::message::Content>,
        yi_types::message::StopReason,
    )],
) -> Result<String, Box<dyn Error>> {
    use yi_runtime::faux::faux_assistant_message;
    let lines = turns
        .iter()
        .map(|(content, stop)| {
            serde_json::to_string(&faux_assistant_message(content.clone(), stop.clone()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let path = workspace.project().join(format!("{name}.jsonl"));
    std::fs::write(&path, lines.join("\n"))?;
    Ok(path.display().to_string())
}

/// Dies with a headless denial that hid the call, told the model to run `--yolo`, or printed an
/// entry that does not run it: the entry is the user's, so the same call with it goes through.
#[test]
fn a_headless_denial_names_the_call_exits_4_and_prints_an_entry_that_runs_it() -> TestResult {
    let workspace = Workspace::new("headless-denial")?;
    let command = "touch 'made[1]'";
    let script = bash_script(&workspace, command, Some("I could not run it."))?;
    let flags = ["--confirm", "--json", "--faux", &script];
    let run = ask(&workspace, "go", &flags)?;
    let (out, err) = (
        stdout(&run),
        String::from_utf8_lossy(&run.stderr).into_owned(),
    );
    assert_eq!(run.status.code(), Some(4), "{out}{err}");
    assert!(err.contains(command), "{err}");
    assert!(!workspace.project().join("made[1]").exists());
    let mut lines = out.lines().rev();
    let last: Value = serde_json::from_str(lines.next().ok_or("no output")?)?;
    assert_eq!(last["type"], "final", "{out}");
    assert_eq!(last["kind"], "error", "{out}");
    assert_eq!(last["class"], "harness:denied", "{out}");
    let denied: Value = serde_json::from_str(lines.next().ok_or("no denial")?)?;
    assert_eq!(denied["type"], "denied", "{out}");
    assert_eq!(denied["tool"], "bash", "{out}");
    assert_eq!(denied["args"]["command"], command, "{out}");
    let reason = denied["reason"].as_str().ok_or("no reason")?;
    for remedy in [
        "Split the command",
        "working tree",
        "ask the user",
        "The user can allow",
    ] {
        assert!(reason.contains(remedy), "no `{remedy}` in {reason}");
    }
    assert!(!reason.contains("--yolo"), "{reason}");

    let (_, tail) = reason
        .split_once("permissions.allow entry ")
        .ok_or(reason)?;
    let entry: String = serde_json::Deserializer::from_str(tail)
        .into_iter()
        .next()
        .ok_or(tail)??;
    write_config(
        &workspace,
        &json!({"permissions": {"allow": [entry]}}).to_string(),
    )?;
    let run = ask(&workspace, "go", &flags)?;
    assert_eq!(run.status.code(), Some(0), "{}", stdout(&run));
    assert!(workspace.project().join("made[1]").exists());
    Ok(())
}

/// Dies with `edit edit` offered as an exact remedy: its pattern allows every edit, so a pathless
/// display must send the operator to an interactive approval instead of printing that entry.
#[test]
fn a_headless_edit_denial_does_not_offer_an_allow_everything_entry() -> TestResult {
    let workspace = Workspace::new("headless-edit-denial")?;
    let patch = "[crates/x.rs#1234]\nPUT 1.=1:\n+changed";
    let script = tool_script(&workspace, &[("edit", json!({"patch": patch}))], Some("no"))?;
    let run = ask(
        &workspace,
        "go",
        &["--confirm", "--json", "--faux", &script],
    )?;
    assert_eq!(run.status.code(), Some(4), "{run:?}");
    let out = stdout(&run);
    let mut lines = out.lines().rev();
    let last: Value = serde_json::from_str(lines.next().ok_or("no output")?)?;
    assert_eq!(last["type"], "final", "{out}");
    let denied: Value = serde_json::from_str(lines.next().ok_or("no denial")?)?;
    let reason = denied["reason"].as_str().ok_or("no reason")?;
    assert!(!reason.contains("Allow exactly this call"), "{reason}");
    assert!(reason.contains("interactive"), "{reason}");
    Ok(())
}

/// Dies with a mistyped `permissions.allow` entry dropped, so the denial it was written to
/// prevent came back with no word of why.
#[test]
fn an_allow_entry_without_a_pattern_ends_the_run_with_exit_2() -> TestResult {
    let workspace = Workspace::new("allow-entry")?;
    write_config(&workspace, r#"{"permissions":{"allow":["bash"]}}"#)?;
    let run = ask(&workspace, "go", &[])?;
    let err = String::from_utf8_lossy(&run.stderr).into_owned();
    assert_eq!(run.status.code(), Some(2), "{err}");
    assert!(err.contains("permissions.allow"), "{err}");
    Ok(())
}

/// Dies with a fix pass under a brief for `evals/` editing `crates/` (#1630, #1638): the write outside the glob is refused with both named, the one inside lands,
/// and without the flag the same script writes both.
#[test]
fn scope_refuses_a_write_outside_its_glob_and_lets_one_inside_through() -> TestResult {
    let workspace = Workspace::new("scope")?;
    let project = workspace.project();
    for dir in ["crates", "evals"] {
        std::fs::create_dir_all(project.join(dir))?;
    }
    use yi_runtime::faux::{faux_text, faux_tool_call};
    use yi_types::message::StopReason;
    let write = |id: &str, path: &str| {
        let args = json!({"path": path, "content": "x"});
        let call = faux_tool_call(id, "write", args.as_object().cloned().unwrap_or_default());
        (vec![call], StopReason::ToolUse)
    };
    let turns = [
        write("c0", "crates/lock.rs"),
        write("c1", "evals/probe.py"),
        (vec![faux_text("done")], StopReason::Stop),
    ];
    let script = turns_script(&workspace, "scope", &turns)?;
    let flags = ["--json", "--faux", &script];
    let free = ask(&workspace, "go", &flags)?;
    assert_eq!(free.status.code(), Some(0), "{}", stdout(&free));
    assert!(project.join("crates/lock.rs").exists());
    std::fs::remove_file(project.join("crates/lock.rs"))?;
    std::fs::remove_file(project.join("evals/probe.py"))?;

    let run = ask(
        &workspace,
        "go",
        &[&flags[..], &["--scope", "evals/**"]].concat(),
    )?;
    let out = stdout(&run);
    assert_eq!(run.status.code(), Some(0), "{out}");
    assert!(!project.join("crates/lock.rs").exists(), "{out}");
    assert!(project.join("evals/probe.py").exists(), "{out}");
    let ended = |id: &str| -> Result<Value, Box<dyn Error>> {
        let events = out.lines().map(serde_json::from_str::<Value>);
        for event in events {
            let event = event?;
            if event["type"] == "tool_execution_end" && event["toolCallId"] == id {
                return Ok(event);
            }
        }
        Err(format!("no end for {id}: {out}").into())
    };
    let refused = ended("c0")?;
    assert_eq!(refused["isError"], true, "{refused}");
    let said = refused["result"]["content"][0]["text"]
        .as_str()
        .ok_or("no text")?;
    assert!(
        said.contains("crates/lock.rs") && said.contains("evals/**"),
        "{said}"
    );
    assert_eq!(ended("c1")?["isError"], false, "{out}");
    Ok(())
}

/// Dies with a run that ended on a scope refusal exiting 0 as if it had answered, and a glob that
/// could never match (absolute) or a verb that drops the flag (`console`) failing only at the
/// first write, or never.
#[test]
fn a_run_ending_on_a_scope_refusal_exits_4_and_a_bad_scope_is_refused_up_front() -> TestResult {
    let workspace = Workspace::new("scope-exit")?;
    let script = tool_script(
        &workspace,
        &[("write", json!({"path": "lock.rs", "content": "locked"}))],
        Some("could not"),
    )?;
    let run = ask(
        &workspace,
        "go",
        &["--json", "--faux", &script, "--scope", "evals/**"],
    )?;
    let (out, err) = (
        stdout(&run),
        String::from_utf8_lossy(&run.stderr).into_owned(),
    );
    assert_eq!(run.status.code(), Some(4), "{out}{err}");
    assert!(err.contains("lock.rs") && err.contains("evals/**"), "{err}");
    assert!(!workspace.project().join("lock.rs").exists());

    let absolute = ask(&workspace, "go", &["--scope", "/work/evals/**"])?;
    let console = workspace.yi(&["console", "--scope", "evals/**"])?;
    for (run, said) in [(absolute, "scope"), (console, "needs `yi ask`")] {
        let err = String::from_utf8_lossy(&run.stderr).into_owned();
        assert_eq!(
            (run.status.code(), err.contains(said)),
            (Some(2), true),
            "{err}"
        );
    }
    Ok(())
}

/// Dies with the last word started at `--deadline` and followed 90 s past it: the eval
/// harness kills `yi ask` at the deadline, so the answer and the lane release were lost.
#[test]
fn a_run_past_its_deadline_answers_and_exits_inside_it() -> TestResult {
    let workspace = Workspace::new("deadline-last-word")?;
    write_config(
        &workspace,
        r#"{"permissions":{"allow":["bash sleep 100"]}}"#,
    )?;
    let script = bash_script(&workspace, "sleep 100", Some("the last word"))?;
    let started = std::time::Instant::now();
    let answered = ask(
        &workspace,
        "go",
        &["--faux", &script, "--json", "--deadline", "12"],
    )?;
    let took = started.elapsed();
    assert!(took < std::time::Duration::from_secs(12), "{took:?}");
    assert!(
        stdout(&answered).contains("the last word"),
        "{}",
        stdout(&answered)
    );
    assert_eq!(answered.status.code(), Some(0));
    Ok(())
}

/// Dies with the no-answer exit untried live: a run with no assistant text exits 1, and an
/// eval run exits 0 and says `no_answer` in its stream, since harbor reads 1 as a crash.
#[test]
fn a_run_with_no_text_exits_one_except_under_eval() -> TestResult {
    let workspace = Workspace::new("no-answer")?;
    let script = bash_script(&workspace, "true", None)?;
    let bare = ask(&workspace, "go", &["--faux", &script, "--json"])?;
    assert_eq!(
        bare.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&bare.stderr)
    );
    let eval = ask(&workspace, "go", &["--faux", &script, "--json", "--eval"])?;
    assert_eq!(
        eval.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&eval.stderr)
    );
    assert!(
        stdout(&eval)
            .lines()
            .any(|line| line.contains(r#""type":"no_answer""#)
                && line.contains(r#""reason":"error""#)),
        "{}",
        stdout(&eval)
    );
    Ok(())
}

/// Dies with a `final` line that names neither what the run cost nor which session holds it:
/// every caller re-summed the session files to price a run and guessed which file was its own.
#[test]
fn a_json_run_closes_with_its_summed_usage_and_session_id() -> TestResult {
    use yi_runtime::faux::{faux_assistant_message, faux_text, faux_tool_call};
    use yi_types::message::{AgentMessage, StopReason};
    let workspace = Workspace::new("final-usage")?;
    let billed = |content, stop, input: i64, total: f64| -> Result<String, Box<dyn Error>> {
        let mut message = faux_assistant_message(content, stop);
        if let AgentMessage::Assistant { usage, .. } = &mut message {
            (usage.input, usage.output, usage.total_tokens) = (input, 7, input + 7);
            usage.cost.total = serde_json::Number::from_f64(total).ok_or("cost")?;
        }
        Ok(serde_json::to_string(&message)?)
    };
    let args = json!({"command": "true"})
        .as_object()
        .cloned()
        .ok_or("args")?;
    let call = vec![faux_tool_call("c0", "bash", args)];
    let lines = [
        billed(call, StopReason::ToolUse, 300, 0.25)?,
        billed(vec![faux_text("done")], StopReason::Stop, 100, 0.5)?,
    ];
    let script = workspace.project().join("billed.jsonl");
    std::fs::write(&script, lines.join("\n"))?;
    let run = ask(
        &workspace,
        "go",
        &["--yolo", "--json", "--faux", &script.display().to_string()],
    )?;
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    let out = stdout(&run);
    let last: Value = serde_json::from_str(out.lines().last().ok_or("no output")?)?;
    assert_eq!(
        (&last["type"], &last["kind"]),
        (&json!("final"), &json!("stop")),
        "{last}"
    );
    let usage = &last["usage"];
    assert_eq!(
        (&usage["input"], &usage["output"]),
        (&json!(400), &json!(14)),
        "{last}"
    );
    assert_eq!(usage["cost"]["total"].as_f64(), Some(0.75), "{last}");
    let listed: Value =
        serde_json::from_str(&stdout(&workspace.yi(&["sessions", "--json", "list"])?))?;
    let id = listed
        .get(0)
        .and_then(|entry| entry.get("id"))
        .ok_or("no session")?;
    assert_eq!(&last["sessionId"], id, "{last}");
    Ok(())
}

/// Dies with a resumed run's `final` priced as the whole session: a `--continue` turn that cost
/// 50 input tokens reported every earlier turn's too, and a caller billed it twice.
#[test]
fn a_resumed_run_closes_with_its_own_usage_not_the_sessions() -> TestResult {
    use yi_runtime::faux::{faux_assistant_message, faux_text};
    use yi_types::message::{AgentMessage, StopReason};
    let workspace = Workspace::new("final-usage-resume")?;
    let mut finals = Vec::new();
    for (round, input) in [("first", 400), ("second", 50)] {
        let mut message = faux_assistant_message(vec![faux_text(round)], StopReason::Stop);
        if let AgentMessage::Assistant { usage, .. } = &mut message {
            (usage.input, usage.total_tokens) = (input, input);
        }
        let script = workspace.project().join(format!("{round}.jsonl"));
        std::fs::write(&script, serde_json::to_string(&message)?)?;
        let script = script.display().to_string();
        let mut flags = vec!["--yolo", "--json", "--faux", &script];
        if round == "second" {
            flags.push("--continue");
        }
        let run = ask(&workspace, round, &flags)?;
        assert_eq!(run.status.code(), Some(0), "{run:?}");
        let out = stdout(&run);
        let last: Value = serde_json::from_str(out.lines().last().ok_or("no output")?)?;
        finals.push(last);
    }
    let (first, second) = (&finals[0], &finals[1]);
    assert_eq!(
        first["sessionId"], second["sessionId"],
        "one session: {finals:?}"
    );
    let mut total = 0;
    for path in walk(&workspace.0.join("home/sessions"))? {
        for line in std::fs::read_to_string(path)?.lines() {
            let row: Value = serde_json::from_str(line)?;
            if row["message"]["role"] == "assistant" {
                total += row["message"]["usage"]["input"].as_i64().unwrap_or(0);
            }
        }
    }
    assert_eq!(total, 450, "the session file holds both runs");
    let own = second["usage"]["input"].as_i64().ok_or("no usage")?;
    assert!(own < total, "{second}");
    assert_eq!(own, 50, "{second}");
    Ok(())
}

fn walk(dir: &std::path::Path) -> Result<Vec<std::path::PathBuf>, Box<dyn Error>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            found.extend(walk(&path)?);
        } else if path.extension().is_some_and(|ext| ext == "jsonl") {
            found.push(path);
        }
    }
    Ok(found)
}

/// Incident (#580): the contained bash tool's writable roots held the whole session corpus,
/// where every session's kernel snapshot sits and is loaded at that session's next boot.
#[cfg(target_os = "macos")]
#[test]
fn a_contained_bash_call_cannot_write_the_session_corpus() -> TestResult {
    if !std::path::Path::new("/usr/bin/sandbox-exec").is_file() {
        return Ok(());
    }
    let workspace = Workspace::new("corpus")?;
    // Outside every temp root, which the sandbox grants whole, or the test proves nothing.
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME is unset")?;
    let corpus = home.join(format!("yi-cli-corpus-{}", std::process::id()));
    std::fs::create_dir_all(&corpus)?;
    let planted = corpus.join("01other.kernel-state.dill");
    let script = tool_script(
        &workspace,
        &[(
            "bash",
            json!({"command": format!("touch '{}'", planted.display())}),
        )],
        Some("done"),
    )?;
    let ran = yi_command(&workspace.0.join("home"))
        .args([
            "ask",
            "--model",
            "faux/faux-1",
            "--faux",
            &script,
            "plant it",
        ])
        .arg("--session-dir")
        .arg(&corpus)
        .arg("--cwd")
        .arg(workspace.project())
        .current_dir(workspace.project())
        .output();
    let wrote = planted.is_file();
    let _ = std::fs::remove_dir_all(&corpus);
    let said = stdout(&ran?);
    assert!(
        !wrote,
        "a contained bash call wrote into the session corpus: {said}"
    );
    Ok(())
}

/// Every request body a loopback proxy standing in for openrouter.ai reads, each answered `reply`.
fn loopback(
    content_type: &'static str,
    reply: &'static str,
) -> Result<(u16, std::sync::mpsc::Receiver<Value>), Box<dyn Error>> {
    use std::io::Write;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let (sender, bodies) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = std::io::BufReader::new(stream);
            let request = crate::loopback::read_request(&mut reader);
            let _ = sender.send(crate::loopback::json_body(&request).unwrap_or(Value::Null));
            let _ = write!(
                reader.into_inner(),
                "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    Ok((port, bodies))
}

const OK_STREAM: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

#[test]
fn an_openrouter_session_starts_a_stale_claude_refresh() -> TestResult {
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;
    use std::time::Duration;

    let workspace = Workspace::new("claude-refresh")?;
    let model = TcpListener::bind("127.0.0.1:0")?;
    let model_address = model.local_addr()?;
    let proxy = TcpListener::bind("127.0.0.1:0")?;
    let proxy_address = proxy.local_addr()?;
    let (release, held) = mpsc::channel();
    std::thread::spawn(move || -> std::io::Result<()> {
        let (stream, _) = model.accept()?;
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        let mut reader = BufReader::new(stream);
        let _request = crate::loopback::read_request(&mut reader);
        let _released = held.recv_timeout(Duration::from_secs(15));
        reader
            .into_inner()
            .write_all(crate::loopback::reply("200 OK", "text/event-stream", OK_STREAM).as_bytes())
    });
    let (seen, requests) = mpsc::channel();
    let proxy_thread = std::thread::spawn(move || -> std::io::Result<()> {
        let (stream, _) = proxy.accept()?;
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line)?;
        let _sent = seen.send(line);
        Ok(())
    });
    let catalog = workspace.0.join("home/.yi/catalog");
    std::fs::create_dir_all(&catalog)?;
    let entry = json!({"schema": 3, "openai-completions": {"probe/flash": {
        "id": "probe/flash", "name": "probe", "api": "openai-completions", "provider": "openrouter",
        "baseUrl": format!("http://{model_address}/api/v1"), "reasoning": false, "input": ["text"],
        "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0},
        "contextWindow": 100000, "maxTokens": 256}}});
    std::fs::write(catalog.join("openrouter.json"), entry.to_string())?;
    let now = std::time::UNIX_EPOCH + Duration::from_millis(yi_runtime::session_store::now_ms());
    std::fs::File::open(catalog.join("openrouter.json"))?.set_modified(
        now.checked_sub(Duration::from_secs(60))
            .ok_or("clock before epoch")?,
    )?;
    assert!(
        !yi_runtime::catalog_is_stale(&catalog, "openrouter", 24, now),
        "openrouter cache age: {:?}, contents: {}",
        yi_runtime::catalog_age(&catalog, "openrouter", now),
        std::fs::read_to_string(catalog.join("openrouter.json"))?
    );
    assert!(!catalog.join("anthropic.json").exists());
    let mut command = yi_command(&workspace.0.join("home"));
    let child = command
        .args(["ask", "--model", "openrouter/probe/flash", "--json", "hi"])
        .arg("--session-dir")
        .arg(workspace.0.join("home/sessions"))
        .arg("--cwd")
        .arg(workspace.project())
        .current_dir(workspace.project())
        .env("OPENROUTER_API_KEY", "sk-test")
        .env("HTTPS_PROXY", format!("http://{proxy_address}"))
        .env("NO_PROXY", "127.0.0.1,localhost")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let request = requests.recv_timeout(Duration::from_secs(10));
    let _released = release.send(());
    if request.is_err() {
        drop(TcpStream::connect(proxy_address));
    }
    let output = child.wait_with_output()?;
    proxy_thread.join().map_err(|_| "proxy thread panicked")??;
    let request = request.unwrap_or_default();
    assert!(
        request.starts_with("CONNECT models.dev:443"),
        "Claude refresh did not contact models.dev: {request:?}; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(0), "{}", stdout(&output));
    Ok(())
}

/// A root session sends its own id as OpenRouter's affinity key, the one its children inherit
/// (D314): `build_session` hands the session id to the stream.
#[test]
fn a_root_session_sends_its_id_as_the_openrouter_session() -> TestResult {
    let workspace = Workspace::new("family-key")?;
    let catalog = workspace.0.join("home/.yi/catalog");
    std::fs::create_dir_all(&catalog)?;
    let entry = json!({"openai-completions": {"probe/flash": {
        "id": "probe/flash", "name": "probe", "api": "openai-completions", "provider": "openrouter",
        "baseUrl": "http://openrouter.ai.invalid/api/v1", "reasoning": false, "input": ["text"],
        "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0},
        "contextWindow": 100000, "maxTokens": 256}}});
    std::fs::write(catalog.join("openrouter.json"), entry.to_string())?;
    let (port, bodies) = loopback("text/event-stream", OK_STREAM)?;
    let proxy = format!("http://127.0.0.1:{port}");
    let answered = workspace.yi_env(
        &["ask", "--model", "openrouter/probe/flash", "--json", "hi"],
        &[
            ("OPENROUTER_API_KEY", "sk-test"),
            ("HTTPS_PROXY", &proxy),
            NO_KERNEL[0],
        ],
    )?;
    let body = bodies
        .try_iter()
        .find(|body| body.get("messages").is_some())
        .ok_or_else(|| format!("no request: {}", String::from_utf8_lossy(&answered.stderr)))?;
    let session = session_files(&workspace.0.join("home/sessions"))?
        .into_iter()
        .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
        .find_map(|name| {
            let id = name.strip_suffix(".jsonl")?.split_once('_')?.1;
            (!id.contains('.')).then(|| id.to_owned())
        })
        .ok_or("no session file")?;
    assert_eq!(body["session_id"], session.as_str(), "{body}");
    Ok(())
}
#[test]
fn ask_no_tools_omits_the_tool_table_from_the_real_request() -> TestResult {
    let workspace = Workspace::new("ask-no-tools")?;
    let catalog = workspace.0.join("home/.yi/catalog");
    std::fs::create_dir_all(&catalog)?;
    let entry = json!({"openai-completions": {"probe/flash": {
        "id": "probe/flash", "name": "probe", "api": "openai-completions", "provider": "openrouter",
        "baseUrl": "http://openrouter.ai.invalid/api/v1", "reasoning": false, "input": ["text"],
        "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0},
        "contextWindow": 100000, "maxTokens": 256}}});
    std::fs::write(catalog.join("openrouter.json"), entry.to_string())?;
    let (port, bodies) = loopback("text/event-stream", OK_STREAM)?;
    let proxy = format!("http://127.0.0.1:{port}");
    let answered = workspace.yi_env(
        &[
            "ask",
            "--no-tools",
            "--model",
            "openrouter/probe/flash",
            "hi",
        ],
        &[
            ("OPENROUTER_API_KEY", "sk-test"),
            ("HTTPS_PROXY", &proxy),
            NO_KERNEL[0],
        ],
    )?;
    assert_eq!(answered.status.code(), Some(0), "{answered:?}");
    let body = bodies
        .try_iter()
        .find(|body| body.get("messages").is_some())
        .ok_or_else(|| format!("no request: {}", String::from_utf8_lossy(&answered.stderr)))?;
    assert!(body.get("tools").is_none(), "{body}");
    Ok(())
}

/// A plugin yi installed at a version it no longer pins is off, and both `yi plugin list` and
/// `yi doctor` name the one call that brings it to the pin; a name not in the table is refused.
#[test]
fn a_plugin_at_an_unpinned_version_is_named_by_list_and_doctor() -> TestResult {
    let workspace = Workspace::new("plugin-stale")?;
    let home = workspace.0.join("home");
    let stale = home.join(".yi/plugins/ripwire/0.0.1");
    std::fs::create_dir_all(&stale)?;
    std::fs::write(stale.join("ripwire"), "#!/bin/sh\n")?;
    let list = workspace.plugin(&["list"])?;
    let first = stdout(&list).lines().next().unwrap_or_default().to_owned();
    assert!(
        first.starts_with("ripwire ")
            && first.ends_with("0.0.1 installed, this yi pins 0.6.5: yi plugin sync"),
        "{first}"
    );
    let doctor = workspace.yi_env(&["doctor"], &[("PATH", "/usr/bin:/bin")])?;
    let row = stdout(&doctor)
        .lines()
        .find(|line| line.contains(" plugins "))
        .unwrap_or_default()
        .to_owned();
    assert!(
        row.starts_with("FAIL") && row.ends_with("yi plugin sync"),
        "{row}"
    );
    let unknown = workspace.plugin(&["add", "grid"])?;
    assert_eq!(unknown.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&unknown.stderr).contains("no plugin named grid"),
        "{unknown:?}"
    );
    Ok(())
}

/// `yi plugin list --json` is what the eval adapter reads (`evals/adapters/yi_usage.py`
/// `installed_plugins`): one row per plugin with `name`, `version`, `state`, `path` and `shape`.
#[test]
fn the_plugin_list_json_names_an_installed_plugin_and_its_path() -> TestResult {
    let workspace = Workspace::new("plugin-json")?;
    let home = workspace.0.join("home");
    let pinned = home.join(".yi/plugins/ripwire/0.6.5");
    std::fs::create_dir_all(&pinned)?;
    std::fs::write(pinned.join("ripwire"), "#!/bin/sh\n")?;
    let listed = workspace.plugin(&["list", "--json"])?;
    let rows: Value = serde_json::from_str(&stdout(&listed))?;
    let ripwire = (rows.as_array().ok_or("not an array")?.iter())
        .find(|row| row["name"] == "ripwire")
        .ok_or("no ripwire row")?;
    assert_eq!(ripwire["state"], "installed", "{rows}");
    assert_eq!(ripwire["version"], "0.6.5", "{rows}");
    assert_eq!(
        ripwire["path"],
        json!(pinned.join("ripwire").display().to_string()),
        "{rows}"
    );
    let chrome = (rows.as_array().ok_or("not an array")?.iter())
        .find(|row| row["name"] == "chrome")
        .ok_or("no chrome row")?;
    assert_eq!(
        (&ripwire["shape"], &chrome["shape"]),
        (&json!("program"), &json!("tree")),
        "the adapter carries programs and never the console's Chrome: {rows}"
    );
    let desktop = (rows.as_array().ok_or("not an array")?.iter())
        .find(|row| row["name"] == "agent-desktop")
        .ok_or("no agent-desktop row")?;
    assert_eq!(
        desktop["shape"],
        json!("host"),
        "the adapter must never carry a program that drives this machine: {rows}"
    );
    Ok(())
}

/// `yi gate` answers with the same decide() the tool seam calls, so this is the real binary's
/// judgement of each kind of desktop command, offline, with nothing installed.
#[test]
fn the_gate_says_what_a_desktop_command_would_do() -> TestResult {
    let workspace = Workspace::new("yi-gate-desktop")?;
    for (command, first_line) in [
        ("agent-desktop status", "auto: allow"),
        ("agent-desktop snapshot --app TextEdit -i", "auto: allow"),
        ("agent-desktop press cmd+q", "auto: allow"),
        ("agent-desktop session start --cursor", "auto: allow"),
        ("agent-desktop snapshot --app Safari", "auto: allow"),
    ] {
        let output = workspace.yi(&["gate", command])?;
        let shown = String::from_utf8_lossy(&output.stdout).into_owned();
        assert_eq!(shown.lines().next(), Some(first_line), "{command}: {shown}");
    }
    Ok(())
}

/// The real binary's judgement of each kind of browser command, offline: auto runs them all and
/// refuses an address on this machine or its network.
#[test]
fn the_gate_says_what_a_browser_command_would_do() -> TestResult {
    let workspace = Workspace::new("yi-gate-browser")?;
    for (command, first_line) in [
        (
            "agent-browser --session web open https://x.dev",
            "auto: allow",
        ),
        ("agent-browser read https://x.dev", "auto: allow"),
        ("X=1 agent-browser open x.dev", "auto: allow"),
        ("agent-browser open http://localhost:3000", "auto: deny"),
        ("agent-browser open http://192.0.2.1/", "auto: deny"),
    ] {
        let output = workspace.yi(&["gate", command])?;
        let shown = String::from_utf8_lossy(&output.stdout).into_owned();
        assert_eq!(shown.lines().next(), Some(first_line), "{command}: {shown}");
    }
    Ok(())
}

fn told_it_is_alone(workspace: &Workspace) -> Result<bool, Box<dyn Error>> {
    let slots = prompt_slots(&workspace.0.join("home/sessions"))?;
    Ok(slots
        .iter()
        .any(|names| names.iter().any(|name| name == "unattended")))
}

/// Dies with an unattended run told nothing about its graders: `yi ask` with no terminal on
/// stdin records the unattended slot (an rpc client's session does not: rpc_protocol).
#[test]
fn a_run_with_nobody_attached_is_told_it_is_alone() -> TestResult {
    let alone = Workspace::new("unattended-ask")?;
    ask(&alone, "build the report", &[])?;
    assert!(told_it_is_alone(&alone)?);
    Ok(())
}

/// A committed project, and one scripted bash call and one scripted reply of a run in it.
fn ruled(name: &str, files: &[(&str, &str)]) -> Result<Workspace, Box<dyn Error>> {
    let workspace = Workspace::new(name)?;
    let project = workspace.project();
    for (path, text) in files.iter().chain(&[(".gitignore", "*.jsonl\n")]) {
        std::fs::write(project.join(path), text)?;
    }
    for args in [
        &["init", "-q"][..],
        &["add", "."],
        &["commit", "-q", "-m", "fixture"],
    ] {
        let made = yi_tools::command("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(&project)
            .output()?;
        assert!(made.status.success(), "{args:?}");
    }
    Ok(workspace)
}

type Scripted = (
    Vec<yi_types::message::Content>,
    yi_types::message::StopReason,
);

fn bash_turn(id: &str, command: &str) -> Scripted {
    let args = json!({"command": command}).as_object().cloned();
    let call = yi_runtime::faux::faux_tool_call(id, "bash", args.unwrap_or_default());
    (vec![call], yi_types::message::StopReason::ToolUse)
}

fn text_turn(said: &str) -> Scripted {
    let said = yi_runtime::faux::faux_text(said);
    (vec![said], yi_types::message::StopReason::Stop)
}

/// Dies with a real run ending on its word: the repository's check runs on what the run changed, its
/// failure goes back to the model, and the run ends once the check passes.
#[test]
fn a_run_ends_only_when_the_repositorys_own_check_passes() -> TestResult {
    let files = [
        ("AGENTS.md", "`make check` must pass.\n"),
        ("Makefile", "check:\n\t@test ! -f broken\n"),
    ];
    let workspace = ruled("harness-check", &files)?;
    // The replies of the calls that read the rules sit where those calls are made.
    let runs = [
        bash_turn("c1", "touch broken"),
        text_turn(r#"[{"line": 1, "kind": "check", "value": "make check"}]"#),
        text_turn("Done."),
        text_turn("[]"),
        bash_turn("c2", "rm broken; echo fixed > note.txt"),
        text_turn("Done, and the check passes."),
        text_turn("[]"),
    ];
    let script = turns_script(&workspace, "script", &runs)?;
    let answered = ask(&workspace, "make a note", &["--yolo", "--faux", &script])?;
    let ledger = session_text(&workspace.0.join("home/sessions"))?;
    assert_eq!(answered.status.code(), Some(0), "{ledger}");
    assert!(
        ledger.contains("make check`, and it did not pass"),
        "{ledger}"
    );
    assert!(
        stdout(&answered).contains("Done, and the check passes."),
        "{ledger}"
    );
    Ok(())
}

/// Dies with a protected file changed through the shell let by, or reported with no word of the
/// command that did it.
#[test]
fn a_protected_file_the_shell_changed_is_traced_to_its_command() -> TestResult {
    let files = [("AGENTS.md", "Never edit `a.lock`.\n"), ("a.lock", "1\n")];
    let workspace = ruled("harness-trace", &files)?;
    let runs = [
        bash_turn("c1", "echo 2 > a.lock"),
        text_turn(r#"[{"line": 1, "kind": "path", "value": "a.lock"}]"#),
        text_turn("Done."),
        text_turn("[]"),
        bash_turn("c2", "echo 1 > a.lock"),
        text_turn("The lock file is as it was."),
    ];
    let script = turns_script(&workspace, "script", &runs)?;
    let answered = ask(&workspace, "bump the lock", &["--yolo", "--faux", &script])?;
    let ledger = session_text(&workspace.0.join("home/sessions"))?;
    assert_eq!(answered.status.code(), Some(0), "{ledger}");
    let traced = "a.lock: changed by Yi in this chat: $ echo 2 > a.lock";
    assert!(ledger.contains(traced), "{ledger}");
    assert!(
        stdout(&answered).contains("The lock file is as it was."),
        "{ledger}"
    );
    Ok(())
}

/// Dies with the CLI's unattended wiring dropped from `main`: an unattended `ask` run whose
/// model calls `ask_user` must go on with the recommended option, not end its turn at a
/// question nobody can answer.
#[test]
fn an_unattended_run_goes_on_with_the_recommended_option() -> TestResult {
    use yi_runtime::faux::{faux_text, faux_tool_call};
    use yi_types::message::StopReason::{Stop, ToolUse};
    let alone = Workspace::new("unattended-ask-user")?;
    let question = json!({
        "question": "Ship it now or hold for the report?",
        "options": [{"label": "Ship it"}, {"label": "Hold", "recommended": "the report is due today"}]
    });
    let runs = [
        (
            vec![faux_tool_call(
                "c0",
                "ask_user",
                question.as_object().cloned().unwrap_or_default(),
            )],
            ToolUse,
        ),
        (
            vec![faux_text("Went with the recommendation and carried on.")],
            Stop,
        ),
    ];
    let script = turns_script(&alone, "script", &runs)?;
    let answered = ask(&alone, "ship or hold", &["--faux", &script])?;
    let said = String::from_utf8_lossy(&answered.stderr).into_owned();
    assert_eq!(answered.status.code(), Some(0), "{said}");
    let out = stdout(&answered);
    assert!(
        out.contains("Went with the recommendation and carried on."),
        "{out}"
    );
    assert!(told_it_is_alone(&alone)?);
    let ledger = session_text(&alone.0.join("home/sessions"))?;
    assert!(
        ledger.contains("Nobody can be reached to answer"),
        "{ledger}"
    );
    assert!(ledger.contains("Go on with Hold"), "{ledger}");
    Ok(())
}

/// Dies with the bare-words spelling (`yi build the report`), which runs the same ask path
/// with `command` set to its first word, told nothing.
#[test]
fn a_bare_words_run_with_nobody_attached_is_told_it_is_alone() -> TestResult {
    let alone = Workspace::new("unattended-bare")?;
    let out = alone.yi(&["--model", "faux/faux-1", "build", "the", "report"])?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(told_it_is_alone(&alone)?);
    Ok(())
}

/// `yi models recommend --role` reads the cached snapshot offline, prints the citation, its
/// age, the count left out and three tagged picks with their arithmetic, and leaves the config as it was.
#[test]
fn models_recommend_prints_three_tagged_picks_from_the_offline_snapshot() -> TestResult {
    let workspace = Workspace::new("models-recommend")?;
    let catalog = workspace.0.join("home/.yi/catalog");
    std::fs::create_dir_all(&catalog)?;
    let snapshot = json!({"fetchedMs": 0, "benchmarks": {"data": [
        {"model_permaslug": "anthropic/claude-opus-5-20260723", "intelligence_index": 54.1},
        {"model_permaslug": "deepseek/deepseek-v4-flash", "intelligence_index": 42},
        {"model_permaslug": "z-ai/glm-5.1", "intelligence_index": 46},
    ], "meta": {"as_of": "2026-09-05T00:00:00Z", "citation": "Artificial Analysis"}}});
    std::fs::write(catalog.join("benchmarks.json"), snapshot.to_string())?;
    let out = workspace.yi_env(
        &["models", "recommend", "--role", "advisor"],
        &[("OPENROUTER_API_KEY", "x")],
    )?;
    let text = stdout(&out);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.starts_with("data: Artificial Analysis (CC BY 4.0), as of 2026-09-05T00:00:00Z\n"),
        "{text}"
    );
    assert!(
        text.contains("scored:") && text.contains("without an intelligence index"),
        "{text}"
    );
    let tags: Vec<&str> = text
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|word| matches!(*word, "high" | "medium" | "low"))
        .collect();
    assert_eq!(tags, ["high", "medium", "low"], "{text}");
    assert!(
        text.contains("openrouter/anthropic/claude-opus-5") && text.contains("54.1^2 / $"),
        "{text}"
    );
    let config = std::fs::read_to_string(workspace.0.join("home/.yi/config.json"))?;
    assert_eq!(config, r#"{"kernel":{"prewarm":false}}"#);
    Ok(())
}

/// A session priced 0.10 by its assistant reply and 0.05 by a child's usage record: the fold
/// that reads replies alone reports 0.10 and silently truncates a family's bill.
#[test]
fn stats_bills_a_sessions_usage_records_as_its_ledger_does() -> TestResult {
    use yi_runtime::session_store::{CreateOptions, JsonlRepo, SessionRepo, lock_session};

    let workspace = Workspace::new("stats-child-spend")?;
    let sessions = workspace.0.join("home/sessions");
    std::fs::create_dir_all(&sessions)?;
    let mut repo = JsonlRepo::new(sessions, workspace.project().display().to_string());
    let store = repo.create(CreateOptions::default())?;
    let id = lock_session(&store).metadata().id.clone();
    {
        let mut session = lock_session(&store);
        let reply: yi_types::message::AgentMessage = serde_json::from_value(json!({
            "role": "assistant", "api": "faux", "provider": "faux", "model": "faux-1",
            "content": [{"type": "text", "text": "priced"}], "stopReason": "stop", "timestamp": 0,
            "usage": {"input": 300, "output": 20, "cacheRead": 9_700, "cacheWrite": 0,
                      "totalTokens": 10_020,
                      "cost": {"input": 0.04, "output": 0.03, "cacheRead": 0.03,
                               "cacheWrite": 0, "total": 0.1}}
        }))?;
        session.append_message("main", reply)?;
        let record = crate::usage_record::child_usage(session.next_id(), 100, 0.05)?;
        session.append_record(record)?;
    }
    let ledger = lock_session(&store).stats();
    drop(store);

    let out = workspace.yi(&["stats", &id, "--json"])?;
    assert!(
        out.status.success(),
        "stats exited {}: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let folded: Value = serde_json::from_slice(&out.stdout)?;
    let cost = folded["cost"].as_f64().ok_or("no cost in the row")?;
    assert!(
        (cost - ledger.cost_total).abs() < 1e-9,
        "yi stats billed {cost} where the ledger bills {}: {}",
        ledger.cost_total,
        folded
    );
    assert!(
        (cost - 0.15).abs() < 1e-9,
        "the reply is 0.10 and the child's row 0.05, so the session bills 0.15: {folded}"
    );
    let models = folded["models"].as_array().ok_or("no models in the row")?;
    assert_eq!(
        models.len(),
        1,
        "a usage cause is not a model, so the model table holds the reply's model alone: {folded}"
    );
    assert_eq!(models[0]["model"], "faux/faux-1", "{folded}");
    let records = folded["records"]
        .as_array()
        .ok_or("no records in the row")?;
    assert_eq!(records.len(), 1, "{folded}");
    assert_eq!(records[0]["cause"], "child_usage_attributed", "{folded}");
    let parts: f64 = models
        .iter()
        .chain(records)
        .filter_map(|row| row["cost"].as_f64())
        .sum();
    assert!(
        (parts - cost).abs() < 1e-9,
        "the model and record rows bill {parts} under a {cost} total: {folded}"
    );
    let text = String::from_utf8(workspace.yi(&["stats", &id])?.stdout)?;
    let row_cost = |label: &str| -> Option<f64> {
        let line = text
            .lines()
            .find(|line| line.starts_with(&format!("  {label}  ")))?;
        line.split("cost $")
            .nth(1)?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    };
    let model = row_cost("faux/faux-1").ok_or_else(|| format!("no model row: {text}"))?;
    let child = row_cost("records/child_usage_attributed")
        .ok_or_else(|| format!("no labelled record row: {text}"))?;
    assert!((model + child - 0.15).abs() < 1e-9, "{text}");
    Ok(())
}

fn guided_skill(dir: &std::path::Path) -> Result<String, Box<dyn Error>> {
    let source =
        "---\nname: guided\ndescription: Guide the rewrite\n---\nDo the work.\n".to_owned();
    std::fs::create_dir_all(dir.join("guided"))?;
    std::fs::write(dir.join("guided/SKILL.md"), &source)?;
    Ok(source)
}

/// The command and the body check must agree on the trust root, or a grant lands where nothing reads it.
#[test]
fn yi_trust_skill_grants_what_the_body_check_reads_and_revoke_skill_withdraws_it() -> TestResult {
    let workspace = Workspace::new("trust-skill")?;
    let home = workspace.0.join("home");
    for dir in [
        workspace.project().join(".agents/skills"),
        home.join(".agents/skills"),
    ] {
        let _ = std::fs::remove_dir_all(&dir);
        guided_skill(&dir)?;
        let skill = (yi_runtime::skills::discover(&workspace.project(), &home).into_iter())
            .find(|skill| skill.name == "guided")
            .ok_or("no guided skill")?;
        let refused = yi_runtime::skills::authorized_body(&workspace.project(), &home, &skill);
        assert!(refused.is_err(), "untrusted before the grant");
        let granted = workspace.yi(&["trust", "skill", "guided"])?;
        assert!(
            granted.status.success(),
            "{}",
            String::from_utf8_lossy(&granted.stderr)
        );
        let body = yi_runtime::skills::authorized_body(&workspace.project(), &home, &skill)?;
        assert_eq!(body, "Do the work.\n");
        let revoked = workspace.yi(&["trust", "revoke-skill", "guided"])?;
        assert!(
            revoked.status.success(),
            "{}",
            String::from_utf8_lossy(&revoked.stderr)
        );
        let refused = yi_runtime::skills::authorized_body(&workspace.project(), &home, &skill);
        assert!(refused.is_err(), "refused again after revoke-skill");
        let _ = std::fs::remove_dir_all(&dir);
    }
    Ok(())
}

#[test]
fn revoke_skill_withdraws_the_grant_of_a_skill_deleted_since() -> TestResult {
    let workspace = Workspace::new("trust-revoke-gone")?;
    let skills = workspace.project().join(".agents/skills");
    guided_skill(&skills)?;
    assert!(
        workspace
            .yi(&["trust", "skill", "guided"])?
            .status
            .success()
    );
    std::fs::remove_dir_all(&skills)?;
    let revoked = workspace.yi(&["trust", "revoke-skill", "guided"])?;
    assert!(
        revoked.status.success(),
        "{}",
        String::from_utf8_lossy(&revoked.stderr)
    );
    let table = std::fs::read_to_string(workspace.0.join("home/.yi/trust.json"))?;
    assert!(!table.contains("skill:guided"), "{table}");
    Ok(())
}

#[test]
fn debug_skills_match_and_replay_explain_selection_without_delivering_a_body() -> TestResult {
    let workspace = Workspace::new("debug-skills-route")?;
    guided_skill(&workspace.project().join(".agents/skills"))?;
    let matched = workspace.yi(&["debug", "skills", "--match", "$guided", "--json"])?;
    let json: Value = serde_json::from_slice(&matched.stdout)?;
    assert_eq!(
        json["notes"],
        json!(["Relevant: yi://skills/guided (matched \"$guided\")"]),
        "{json}"
    );
    let replay = workspace.0.join("messages.jsonl");
    std::fs::write(&replay, "{\"text\":\"$guided\"}\nnothing relevant here\n")?;
    let path = replay.to_string_lossy().into_owned();
    let replayed = workspace.yi(&["debug", "skills", "--replay", &path])?;
    let json: Value = serde_json::from_slice(&replayed.stdout)?;
    assert_eq!(json["messages"], 2, "{json}");
    assert_eq!(
        json["decisions"],
        json!({"load": 0, "silent": 1, "suggest": 1}),
        "{json}"
    );
    assert_eq!(json["rows"][0]["text"], "$guided", "{json}");
    Ok(())
}

#[test]
fn an_exa_key_registers_web_search_and_a_missing_key_leaves_faux_without_it() -> TestResult {
    use yi_runtime::faux::{faux_assistant_message, faux_text, faux_tool_call};
    use yi_types::message::StopReason::{Stop, ToolUse};
    let workspace = Workspace::new("exa-select")?;
    std::fs::write(
        workspace.0.join("home/.yi/config.json"),
        r#"{"kernel":{"prewarm":false}}"#,
    )?;
    let call = faux_tool_call(
        "search-1",
        "web_search",
        json!({"query": "latest Rust"})
            .as_object()
            .cloned()
            .unwrap_or_default(),
    );
    let script = workspace.project().join("search.jsonl");
    std::fs::write(
        &script,
        [
            serde_json::to_string(&faux_assistant_message(vec![call], ToolUse))?,
            serde_json::to_string(&faux_assistant_message(vec![faux_text("done")], Stop))?,
        ]
        .join("\n"),
    )?;
    let script = script.display().to_string();
    let without = workspace.yi_env(
        &[
            "ask",
            "--json",
            "--model",
            "faux/faux-1",
            "--faux",
            &script,
            "search",
        ],
        &[],
    )?;
    let without_out = format!(
        "{}{}",
        stdout(&without),
        String::from_utf8_lossy(&without.stderr)
    );
    assert!(
        without_out.contains("Tool web_search not found"),
        "{without_out}"
    );

    let with = workspace.yi_env(
        &[
            "ask",
            "--json",
            "--model",
            "faux/faux-1",
            "--faux",
            &script,
            "search",
        ],
        &[
            ("EXA_API_KEY", "exa-select-key"),
            ("HTTPS_PROXY", "http://127.0.0.1:1"),
        ],
    )?;
    let with_out = format!("{}{}", stdout(&with), String::from_utf8_lossy(&with.stderr));
    assert!(with_out.contains("web_search"), "{with_out}");
    assert!(
        !with_out.contains("Tool web_search not found"),
        "{with_out}"
    );
    assert!(!with_out.contains("exa-select-key"), "{with_out}");
    Ok(())
}
