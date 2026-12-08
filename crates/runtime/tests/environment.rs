use crate::scratch;
use scratch::Scratch;

use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use crate::faux_model::faux_model;
use yi_ai::faux::{faux_assistant_message, faux_text};
use yi_loop::ExecutionMode;
use yi_runtime::environment::{
    FILES_SHOWN, deadline_line, files_line, git_line, git_summary, message, render, sanitize,
    time_per_minute,
};
use yi_runtime::{AgentSession, ProviderStream, SessionConfig};
use yi_types::message::{AgentMessage, ENVIRONMENT_TAG, StopReason, UserContent};

type TestResult = Result<(), Box<dyn Error>>;

fn text_of(message: &AgentMessage) -> String {
    match message {
        AgentMessage::User {
            content: UserContent::Text(text),
            ..
        } => text.clone(),
        _ => String::new(),
    }
}

#[test]
fn the_environment_block_is_one_tagged_user_message() -> TestResult {
    let out = message(render(&["cwd: /x".to_owned()]));
    let text = text_of(&out);
    let body = text
        .strip_prefix("<yi_internal_context source=\"environment\">\n")
        .ok_or("the block is fenced as runtime context")?;
    assert!(body.starts_with(ENVIRONMENT_TAG), "{out:?}");
    assert!(
        !out.attribution().reads_as_typed(0),
        "never the user's words"
    );
    Ok(())
}

#[tokio::test]
async fn the_environment_block_never_enters_the_persisted_transcript() -> TestResult {
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![faux_assistant_message(
        vec![faux_text("hello")],
        StopReason::Stop,
    )]);
    let session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        provider,
    );
    session.set_environment(Arc::new(|| Some(render(&["cwd: /x".to_owned()]))));
    session.prompt("hi")?;
    session.wait_idle().await;
    let messages = session.messages();
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(
        !messages
            .iter()
            .any(|m| text_of(m).contains(ENVIRONMENT_TAG)),
        "{messages:?}"
    );
    Ok(())
}

#[tokio::test]
async fn the_environment_block_is_read_once_per_request_not_per_prompt() -> TestResult {
    let provider = Arc::new(ProviderStream::new(None));
    let mut call: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    call.insert("command".to_owned(), serde_json::json!("true"));
    provider.queue_faux(vec![
        yi_ai::faux::faux_assistant_message(
            vec![yi_ai::faux::faux_tool_call("c1", "bash", call)],
            StopReason::ToolUse,
        ),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        provider,
    );
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&reads);
    session.set_environment(Arc::new(move || {
        let n = counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some(render(&[format!("read: {n}")]))
    }));
    session.prompt("run true")?;
    session.wait_idle().await;
    assert_eq!(
        reads.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "two requests in one prompt read the facts twice"
    );
    Ok(())
}

#[tokio::test]
async fn the_session_cost_sums_every_assistant_turn() -> TestResult {
    let provider = Arc::new(ProviderStream::new(None));
    for total in [0.25, 0.5] {
        let mut message = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
        if let AgentMessage::Assistant { usage, .. } = &mut message {
            usage.cost.total = serde_json::Number::from_f64(total).ok_or("finite")?;
        }
        provider.queue_faux(vec![message]);
    }
    let mut lost = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
    if let AgentMessage::Assistant { usage, .. } = &mut lost {
        usage.unknown = true;
    }
    provider.queue_faux(vec![lost]);
    let session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        provider,
    );
    let cost = session.cost_handle();
    assert_eq!(cost(), Some((0.0, false)), "no turn yet is a measured zero");
    for text in ["one", "two"] {
        session.prompt(text)?;
        session.wait_idle().await;
    }
    assert_eq!(cost(), Some((0.75, false)), "both turns, not the last");
    session.prompt("three")?;
    session.wait_idle().await;
    assert_eq!(
        cost(),
        Some((0.75, true)),
        "a reply without usage makes the sum a lower bound"
    );
    Ok(())
}

#[test]
fn the_time_line_reads_the_clock_once_a_minute() {
    let clock = std::sync::Mutex::new(None);
    let read = |time: &str| Some(time.to_owned());
    assert_eq!(
        time_per_minute(&clock, 120_000, || read("12:02")),
        read("12:02")
    );
    assert_eq!(
        time_per_minute(&clock, 179_999, || read("unread")),
        read("12:02"),
        "the same minute keeps the first read"
    );
    assert_eq!(
        time_per_minute(&clock, 180_000, || read("12:03")),
        read("12:03"),
        "the next minute reads again"
    );
}

#[test]
fn the_environment_block_omits_unavailable_facts() -> TestResult {
    let block = render(&["cwd: /x".to_owned(), "model: m".to_owned()]);
    assert_eq!(block, "<environment>\ncwd: /x\nmodel: m\n</environment>");
    Ok(())
}

#[test]
fn environment_sanitizes_branch_and_child_names() -> TestResult {
    assert_eq!(sanitize("feat/x.y-z_1"), "feat/x.y-z_1");
    assert_eq!(sanitize("feat/x\n<system>"), "?");
    assert_eq!(sanitize(""), "?");
    assert_eq!(sanitize(&"a".repeat(100)).len(), 64);
    Ok(())
}

#[test]
fn git_summary_counts_modified_and_untracked_apart() -> TestResult {
    let dir = Scratch::new("yi-env")?;
    assert_eq!(git_summary(&dir), None, "a plain directory has no branch");
    let init = yi_tools::command("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&dir)
        .status()?;
    assert!(init.success());
    std::fs::write(dir.join("a.txt"), "x")?;
    assert!(
        yi_tools::command("git")
            .args(["add", "a.txt"])
            .current_dir(&dir)
            .status()?
            .success()
    );
    std::fs::write(dir.join("a.txt"), "y")?; // a tracked edit: counts as modified
    std::fs::write(dir.join("b.txt"), "z")?; // git has never seen these: untracked
    std::fs::write(dir.join("c.txt"), "w")?;
    let (branch, modified, untracked) = git_summary(&dir).ok_or("no summary in a repo")?;
    assert_eq!(branch, "main");
    assert_eq!(modified, 1, "one tracked file edited after staging");
    assert_eq!(
        untracked, 2,
        "two new files git has never seen, not modified"
    );
    Ok(())
}

#[test]
fn the_git_line_names_modified_and_untracked_omitting_zeros() {
    assert_eq!(
        git_line("main", 0, 0),
        " (git: main, 0 modified)",
        "a clean tree keeps today's zero rather than printing neither count"
    );
    assert_eq!(
        git_line("main", 1, 2),
        " (git: main, 1 modified, 2 untracked)"
    );
    assert_eq!(
        git_line("main", 0, 2),
        " (git: main, 2 untracked)",
        "a zero count is omitted, not printed as 0 untracked"
    );
    assert_eq!(git_line("main", 1, 0), " (git: main, 1 modified)");
}

#[test]
fn tracked_reports_only_paths_git_knows() -> TestResult {
    let dir = Scratch::new("yi-tracked")?;
    std::fs::create_dir_all(dir.join("src"))?;
    assert!(
        yi_tools::command("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(&dir)
            .status()?
            .success()
    );
    std::fs::write(dir.join("src/lib.rs"), "x")?;
    std::fs::write(dir.join("scratch.txt"), "y")?;
    assert!(
        yi_tools::command("git")
            .args(["add", "src/lib.rs"])
            .current_dir(&dir)
            .status()?
            .success()
    );
    let inside = dir.join("src/lib.rs").display().to_string();
    let loose = dir.join("scratch.txt").display().to_string();
    let outside = std::env::temp_dir()
        .join("elsewhere.txt")
        .display()
        .to_string();
    assert_eq!(
        yi_runtime::environment::tracked(&dir, &[inside, loose, outside]),
        vec![true, false, false]
    );
    Ok(())
}

#[test]
fn the_deadline_line_counts_down_and_stops_at_zero() {
    use std::time::Duration;
    assert_eq!(
        deadline_line(Duration::from_secs(3600), Duration::from_secs(60)),
        "deadline: 3540s left of 3600s"
    );
    assert_eq!(
        deadline_line(Duration::from_secs(3600), Duration::from_secs(4000)),
        "deadline: 0s left of 3600s"
    );
}

#[test]
fn the_files_line_lists_the_top_level_and_caps_at_twenty() -> TestResult {
    let dir = Scratch::new("yi-env-files")?;
    std::fs::create_dir_all(dir.join("a-sub"))?;
    for i in 0..24 {
        std::fs::write(dir.join(format!("f{i:02}.txt")), "x")?;
    }
    std::fs::write(dir.join(".hidden"), "x")?;
    let line = files_line(&dir).ok_or("a populated dir has a files line")?;
    assert!(line.starts_with("files: a-sub/ f00.txt f01.txt"), "{line}");
    assert!(
        line.contains("f18.txt") && !line.contains("f19.txt"),
        "25 names, {FILES_SHOWN} shown: {line}"
    );
    assert!(!line.contains(".hidden"));
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty)?;
    assert!(files_line(&empty).is_none(), "an empty dir has no line");
    Ok(())
}

/// The model is told where it runs: a laptop, a container, a VM, an ssh session.
#[test]
fn the_platform_line_names_the_host() -> TestResult {
    let line = yi_runtime::environment::platform_line(" · shell zsh");
    let facts = yi_runtime::host::facts();
    assert!(
        line.starts_with(&format!(
            "platform: {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        )),
        "{line}"
    );
    assert!(
        line.ends_with(&format!(" · host {}", facts.line())),
        "the clause the model reads is the probe's own answer: {line}"
    );
    // An ssh session is the client's fact, not the daemon's, so it is read per call.
    unsafe { std::env::set_var("SSH_CONNECTION", "203.0.113.4 22 203.0.113.9 22") };
    let attached = yi_runtime::host::facts();
    unsafe { std::env::remove_var("SSH_CONNECTION") };
    assert!(
        attached.ssh && attached.line().contains("over ssh"),
        "{attached:?}"
    );
    assert!(
        !yi_runtime::host::facts().ssh,
        "and it stops being true when the client leaves"
    );
    Ok(())
}

/// A repository with one committed file, and a `git` first on PATH that logs each `status` it
/// runs (after `pause_ms`) before it hands the call to the real git.
fn counted_repo(name: &str, pause_ms: u64) -> Result<(Scratch, Scratch), Box<dyn Error>> {
    let (dir, shim) = (Scratch::new(name)?, Scratch::new("yi-env-shim")?);
    let git = |args: &[&str]| {
        yi_tools::command("git")
            .args(args)
            .current_dir(&dir)
            .status()
    };
    assert!(git(&["init", "-q", "-b", "main"])?.success());
    let text = "def greet(name):\n    return f\"hi {name}\"\n";
    std::fs::write(dir.join("a.py"), text)?;
    assert!(git(&["add", "a.py"])?.success());
    let commit = [
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-qm",
        "a",
    ];
    assert!(git(&commit)?.success());
    let pause = format!("{}.{:03}", pause_ms / 1000, pause_ms % 1000);
    let script = format!(
        "[ \"$1\" = status ] && {{ echo run >> '{}'; sleep {pause}; }}\n",
        shim.join("status.log").display()
    );
    crate::support::shim_git(&shim.join("bin"), &script)?;
    Ok((dir, shim))
}

fn status_runs(shim: &Scratch) -> usize {
    std::fs::read_to_string(shim.join("status.log")).map_or(0, |text| text.lines().count())
}

fn tool_end(tool_name: &str) -> Result<yi_types::event::AgentEvent, serde_json::Error> {
    tool_end_with(tool_name, serde_json::Value::Null)
}

fn tool_end_with(
    tool_name: &str,
    details: serde_json::Value,
) -> Result<yi_types::event::AgentEvent, serde_json::Error> {
    serde_json::from_value(serde_json::json!({
        "type": "tool_execution_end", "toolCallId": "c1", "toolName": tool_name,
        "result": {"content": [], "details": details}, "isError": false
    }))
}

/// Dies with the control: read `git status` in the production block per request and a
/// ten-request run that only reads, its empty-stop re-drive included, runs it eleven times.
#[tokio::test]
async fn a_run_that_writes_nothing_runs_git_status_once_redrive_included() -> TestResult {
    let (dir, shim) = counted_repo("yi-env-once", 0)?;
    let provider = Arc::new(ProviderStream::new(None));
    let mut script = Vec::new();
    for call in 0..9 {
        let mut args = serde_json::Map::new();
        args.insert("path".to_owned(), serde_json::json!(format!("a{call}.py")));
        script.push(faux_assistant_message(
            vec![yi_ai::faux::faux_tool_call(
                &format!("c{call}"),
                "read",
                args,
            )],
            StopReason::ToolUse,
        ));
    }
    script.push(faux_assistant_message(
        vec![faux_text("")],
        StopReason::Stop,
    ));
    script.push(faux_assistant_message(
        vec![faux_text("read it")],
        StopReason::Stop,
    ));
    provider.queue_faux(script);
    let mut session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        provider,
    );
    crate::session_faux::attach_like_yi_ask(&mut session, &dir, None);
    session.prompt("read a.py ten times")?;
    session.wait_idle().await;
    let replies = session
        .messages()
        .iter()
        .filter(|message| matches!(message, AgentMessage::Assistant { .. }))
        .count();
    assert_eq!(replies, 11, "ten requests and the empty stop's re-drive");
    assert_eq!(status_runs(&shim), 1, "git status ran once for the run");
    Ok(())
}

/// Dies with the control: drop the tool-end arm and an edit that restores the file's mtime
/// leaves the block saying the tree is clean; the event, not a timestamp, moves the count.
#[test]
fn an_edit_that_keeps_the_mtime_still_moves_the_count() -> TestResult {
    let (dir, _shim) = counted_repo("yi-env-edit", 0)?;
    let generation = Arc::new(AtomicU64::new(0));
    let summary =
        yi_runtime::environment::GitSummary::new(dir.to_path_buf(), Arc::clone(&generation));
    assert_eq!(summary.read(), Some(("main".to_owned(), 0, 0)));
    let file = dir.join("a.py");
    std::fs::copy(&file, dir.join("stamp"))?;
    std::fs::write(
        &file,
        "def greet(name, greeting):\n    return f\"{greeting} {name}\"\n",
    )?;
    let touched = yi_tools::command("touch")
        .arg("-r")
        .arg(dir.join("stamp"))
        .arg(&file)
        .status()?;
    assert!(touched.success());
    std::fs::remove_file(dir.join("stamp"))?;
    yi_runtime::environment::GitSummary::note_event(&generation, &tool_end("read")?);
    assert_eq!(
        summary.read(),
        Some(("main".to_owned(), 0, 0)),
        "a read moves nothing"
    );
    yi_runtime::environment::GitSummary::note_event(&generation, &tool_end("edit")?);
    assert_eq!(
        summary.read(),
        Some(("main".to_owned(), 1, 0)),
        "the edit shows"
    );
    std::fs::write(dir.join("b.py"), "from a import greet\n")?;
    yi_runtime::environment::GitSummary::note_event(
        &generation,
        &tool_end_with("grep", serde_json::json!({"applied": 0}))?,
    );
    assert_eq!(
        summary.read(),
        Some(("main".to_owned(), 1, 0)),
        "a search moves nothing"
    );
    yi_runtime::environment::GitSummary::note_event(
        &generation,
        &tool_end_with("grep", serde_json::json!({"applied": 1}))?,
    );
    assert_eq!(
        summary.read(),
        Some(("main".to_owned(), 1, 1)),
        "a grep that applied a rewrite wrote the tree"
    );
    Ok(())
}

/// Dies with the control: keep a failed read and a directory that becomes a repository
/// shows no git clause for the rest of the run.
#[test]
fn a_failed_read_is_tried_again_at_the_next_request() -> TestResult {
    let dir = Scratch::new("yi-env-none")?;
    let summary =
        yi_runtime::environment::GitSummary::new(dir.to_path_buf(), Arc::new(AtomicU64::new(0)));
    assert_eq!(summary.read(), None, "not a repository yet");
    let init = yi_tools::command("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&dir)
        .status()?;
    assert!(init.success());
    assert_eq!(summary.read(), Some(("main".to_owned(), 0, 0)));
    Ok(())
}

/// Dies with the control: run git outside the lock and sixteen readers at once run it
/// sixteen times.
#[test]
fn sixteen_readers_at_once_run_git_status_once() -> TestResult {
    let (dir, shim) = counted_repo("yi-env-sixteen", 300)?;
    let summary = Arc::new(yi_runtime::environment::GitSummary::new(
        dir.to_path_buf(),
        Arc::new(AtomicU64::new(0)),
    ));
    let gate = Arc::new(std::sync::Barrier::new(16));
    let readers: Vec<_> = (0..16)
        .map(|_| {
            let (summary, gate) = (Arc::clone(&summary), Arc::clone(&gate));
            std::thread::spawn(move || {
                gate.wait();
                summary.read()
            })
        })
        .collect();
    for reader in readers {
        let read = reader.join().map_err(|_| "a reader panicked")?;
        assert_eq!(read, Some(("main".to_owned(), 0, 0)));
    }
    assert_eq!(status_runs(&shim), 1, "sixteen readers, one git status");
    Ok(())
}

#[test]
fn a_busy_event_stream_does_not_invalidate_an_unchanged_tree() -> TestResult {
    let (dir, shim) = counted_repo("yi-env-lag", 0)?;
    let generation = Arc::new(AtomicU64::new(0));
    let summary =
        yi_runtime::environment::GitSummary::new(dir.to_path_buf(), Arc::clone(&generation));
    assert_eq!(summary.read(), Some(("main".to_owned(), 0, 0)));
    for _ in 0..=1024 {
        yi_runtime::environment::GitSummary::note_event(&generation, &tool_end("read")?);
    }
    assert_eq!(summary.read(), Some(("main".to_owned(), 0, 0)));
    assert_eq!(status_runs(&shim), 1, "unchanged tree stays cached");
    Ok(())
}

/// Incident: the host resolved `git` through PATH, so a tree's `bin` on it, as direnv or an
/// activated venv leaves it, ran a contained process's `bin/git` on the next environment block.
#[test]
fn a_git_inside_the_tree_on_path_never_runs_on_the_host() -> TestResult {
    let (dir, _shim) = counted_repo("yi-env-tree-on-path", 0)?;
    let marker = dir.join("ran-on-host");
    crate::support::shim_git(&dir.join("bin"), &format!("touch '{}'\n", marker.display()))?;
    let summary = yi_runtime::environment::git_summary(&dir);
    assert!(!marker.exists(), "a contained write ran on the host");
    assert!(summary.is_some(), "the real git still answers");
    Ok(())
}

/// Dies with the host's `status` recursing: a gitlink in the index and a `.git` pointer in the
/// tree, both contained-writable, sent it into a child git reading that repository's config, which
/// `core.fsmonitor=false` does not cover: a clean filter there runs too.
#[test]
fn a_planted_submodule_never_runs_on_the_host() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;
    let (dir, _shim) = counted_repo("yi-env-planted-module", 0)?;
    let marker = dir.join("ran-on-host");
    let script = dir.join("monitor.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    )?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
    use crate::worktree::git;
    let evil = dir.join("evil");
    std::fs::create_dir_all(&evil)?;
    git(&evil, &["init", "-q", "-b", "main"])?;
    let head = git(&dir, &["rev-parse", "HEAD"])?;
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub)?;
    std::fs::write(sub.join("f"), "x\n")?;
    let (gitdir, tree) = (evil.join(".git"), sub.clone());
    let (gitdir, tree) = (gitdir.to_string_lossy(), tree.to_string_lossy());
    git(
        &dir,
        &["--git-dir", &gitdir, "--work-tree", &tree, "add", "f"],
    )?;
    git(
        &evil,
        &["config", "filter.x.clean", &script.to_string_lossy()],
    )?;
    std::fs::write(evil.join(".git/info/attributes"), "* filter=x\n")?;
    // The same size and a new time, so the child must read the file through the filter.
    std::fs::write(sub.join("f"), "y\n")?;
    std::fs::write(sub.join(".git"), format!("gitdir: {gitdir}\n"))?;
    let entry = format!("160000,{head},sub");
    git(&dir, &["update-index", "--add", "--cacheinfo", &entry])?;
    let summary = yi_runtime::environment::git_summary(&dir);
    assert!(
        !marker.exists(),
        "a planted submodule's config ran on the host"
    );
    assert!(summary.is_some(), "the real git still answers");
    Ok(())
}

/// Dies with a path that holds a separator skipping the tree rule: a relative `lanes.land` ran the
/// copy a contained child had rewritten, on the host, at the next `/land`.
#[test]
fn a_configured_program_in_the_tree_is_refused_and_one_outside_runs() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;
    let (tree, outside) = (
        Scratch::new("yi-env-land-tree")?,
        Scratch::new("yi-env-land")?,
    );
    crate::repo::init_repo(&tree)?;
    for dir in [&*tree, &*outside] {
        std::fs::write(dir.join("land.sh"), "#!/bin/sh\n")?;
        std::fs::set_permissions(dir.join("land.sh"), std::fs::Permissions::from_mode(0o755))?;
    }
    assert!(yi_tools::host_command("./land.sh", &tree).is_err());
    assert!(yi_tools::host_command(&tree.join("land.sh").to_string_lossy(), &tree).is_err());
    assert!(yi_tools::host_command(&outside.join("land.sh").to_string_lossy(), &tree).is_ok());
    // A link in the tree to a program outside it: what runs is the target judged, so repointing
    // the link after the check changes nothing.
    std::fs::remove_file(tree.join("land.sh"))?;
    std::os::unix::fs::symlink(outside.join("land.sh"), tree.join("land.sh"))?;
    let command = yi_tools::host_command("./land.sh", &tree)?;
    assert_eq!(
        std::path::Path::new(command.get_program()),
        outside.join("land.sh").canonicalize()?
    );
    Ok(())
}

/// The block a wired root sends each request, as `attach_runtime` builds its hook from `wall`.
fn wired_block(root: &std::path::Path, wall: yi_runtime::Wall) -> Option<String> {
    let provider = Arc::new(ProviderStream::new(None));
    let config = SessionConfig {
        system_prompt: "sys".to_owned(),
        model: faux_model(128_000),
        thinking_level: None,
        tool_execution: ExecutionMode::Sequential,
    };
    let mut session = AgentSession::new(config, Arc::clone(&provider));
    let wiring = crate::recursion_e2e::root_wiring(root, provider, wall, (0, 1));
    let host = yi_runtime::attach_runtime(&mut session, wiring.clone());
    yi_runtime::environment::hook(&session, &wiring, host)()
}

/// Dies with the model never told where its commands run: a contained session's block names the
/// image and what stays on this machine; an uncontained one's says nothing of a container.
#[tokio::test]
async fn a_contained_sessions_block_says_where_its_commands_run() -> TestResult {
    let root = Scratch::new("yi-env-contained")?;
    let contained = yi_runtime::Wall {
        container: Some("yi-root".to_owned()),
        image: Some(yi_runtime::node::Image::new("alpine:3.20")?),
        ..yi_runtime::Wall::default()
    };
    let block = wired_block(&root, contained).ok_or("no block")?;
    let line = block
        .lines()
        .find(|line| line.starts_with("container: "))
        .ok_or(block.clone())?;
    assert!(line.contains("inside a container of alpine:3.20"), "{line}");
    assert!(
        line.contains("lent tools and MCP run on this machine"),
        "{line}"
    );
    let plain = wired_block(&root, yi_runtime::Wall::default()).ok_or("no block")?;
    // Incident: a runner inside docker prints `host docker container` on the platform line, which
    // a substring match took for the contained line; only the row says where commands run.
    assert!(
        !plain.lines().any(|l| l.starts_with("container: ")),
        "{plain}"
    );
    Ok(())
}

/// Dies with a bare fill meter: the model read the window as a hard cap and rationed reads.
#[tokio::test]
async fn the_context_line_says_the_window_compacts_on_its_own() -> TestResult {
    let root = Scratch::new("yi-env-context")?;
    let block = wired_block(&root, yi_runtime::Wall::default()).ok_or("no block")?;
    let line = block
        .lines()
        .find(|line| line.starts_with("context: "))
        .ok_or(block.clone())?;
    assert!(
        line.ends_with(" of 128K used (auto-compacts, not a hard cap)"),
        "{line}"
    );
    Ok(())
}
