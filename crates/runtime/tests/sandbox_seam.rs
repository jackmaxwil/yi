#![cfg(target_os = "macos")]

use crate::kernel_sandbox::{seatbelt, uncovered};
use crate::scratch;
use scratch::Scratch;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) use crate::faux_model::faux_model;
use serde_json::{Map, json};
use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_loop::ExecutionMode;
use yi_runtime::{
    AgentSession, AskOutcome, Asker, ConfigRule, ConfigRuleAction, PermissionBroker,
    PermissionMode, ProviderStream, SessionConfig, Wall, builtin_tools,
};
use yi_tools::Sandbox;
use yi_types::message::{AgentMessage, Content, StopReason};

type TestResult = Result<(), Box<dyn Error>>;

pub(crate) fn bash_call(id: &str, command: &str) -> AgentMessage {
    let mut arguments = Map::new();
    arguments.insert("command".to_owned(), json!(command));
    faux_assistant_message(
        vec![faux_tool_call(id, "bash", arguments)],
        StopReason::ToolUse,
    )
}

pub(crate) fn results(session: &AgentSession) -> Vec<String> {
    session
        .messages()
        .iter()
        .filter_map(|message| match message {
            AgentMessage::ToolResult { content, .. } => Some(
                content
                    .iter()
                    .filter_map(|block| match block {
                        Content::Text { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            _ => None,
        })
        .collect()
}

/// One turn of queued bash calls under `sandbox`, with no asker: a question reads as a denial.
pub(crate) async fn run_contained(
    project: &Path,
    sandbox: Sandbox,
    commands: &[&str],
) -> Result<Vec<String>, Box<dyn Error>> {
    run_held(project, project, sandbox, commands, BrokerSetup::default()).await
}

async fn run_yolo(
    project: &Path,
    sandbox: Sandbox,
    commands: &[&str],
) -> Result<Vec<String>, Box<dyn Error>> {
    let gate = BrokerSetup {
        mode: PermissionMode::Yolo,
        ..BrokerSetup::default()
    };
    run_held(project, project, sandbox, commands, gate).await
}

async fn run_answers(
    project: &Path,
    sandbox: Sandbox,
    commands: &[&str],
    answers: Vec<AskOutcome>,
) -> Result<Vec<String>, Box<dyn Error>> {
    let index = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = Arc::clone(&index);
    let asker: Asker = Arc::new(move |_| {
        let index = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        answers.get(index).copied().unwrap_or(AskOutcome::Reject)
    });
    let gate = BrokerSetup {
        mode: PermissionMode::Ask,
        asker: Some(asker),
        ..BrokerSetup::default()
    };
    run_held(project, project, sandbox, commands, gate).await
}

async fn run_interactive(
    project: &Path,
    sandbox: Sandbox,
    commands: &[&str],
) -> Result<Vec<String>, Box<dyn Error>> {
    let gate = BrokerSetup {
        mode: PermissionMode::Ask,
        asker: Some(Arc::new(|_| AskOutcome::AllowOnce)),
        ..BrokerSetup::default()
    };
    run_held(project, project, sandbox, commands, gate).await
}

pub(crate) async fn run_transport(
    project: &Path,
    sandbox: Sandbox,
    commands: &[&str],
    mode: PermissionMode,
) -> Result<Vec<String>, Box<dyn Error>> {
    let gate = BrokerSetup {
        mode,
        rules: vec![ConfigRule::new("bash", "git *", ConfigRuleAction::Allow)?],
        wall: Wall {
            deny_write: vec![project.join(".transport-test-wall")],
            ..Wall::default()
        },
        ..BrokerSetup::default()
    };
    run_held(project, project, sandbox, commands, gate).await
}

/// `commands` run from `holder` under a broker built for `project`, every question approved once.
pub(crate) async fn run_approved(
    project: &Path,
    holder: &Path,
    sandbox: Sandbox,
    commands: &[&str],
    wall: Wall,
) -> Result<Vec<String>, Box<dyn Error>> {
    let asker: Asker = Arc::new(|_| AskOutcome::AllowOnce);
    let gate = BrokerSetup {
        mode: PermissionMode::Ask,
        asker: Some(asker),
        wall,
        ..BrokerSetup::default()
    };
    run_held(project, holder, sandbox, commands, gate).await
}

/// What the broker is built with besides the sandbox: auto mode, no rules, nobody to ask.
struct BrokerSetup {
    mode: PermissionMode,
    rules: Vec<ConfigRule>,
    asker: Option<Asker>,
    wall: Wall,
    /// The attached store's id, which names its family board and so its spill dir.
    session: Option<&'static str>,
    /// A store attached instead, whose file is the session's own transcript.
    store: Option<yi_session::SharedSession>,
    /// The `--session-dir` the root's broker holds; the session's broker is its child's.
    session_dir: Option<PathBuf>,
    classifier: Option<u16>,
}

impl Default for BrokerSetup {
    fn default() -> Self {
        Self {
            mode: PermissionMode::Auto,
            rules: Vec::new(),
            asker: None,
            wall: Wall::default(),
            session: None,
            store: None,
            session_dir: None,
            classifier: None,
        }
    }
}

async fn run_held(
    project: &Path,
    holder: &Path,
    sandbox: Sandbox,
    commands: &[&str],
    gate: BrokerSetup,
) -> Result<Vec<String>, Box<dyn Error>> {
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(
        commands
            .iter()
            .enumerate()
            .map(|(index, command)| bash_call(&format!("call-{index}"), command))
            .collect(),
    );
    let mut session = AgentSession::new(
        SessionConfig {
            system_prompt: String::new(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        provider,
    );
    let mut broker = PermissionBroker::new(
        gate.mode,
        project.to_path_buf(),
        gate.rules,
        gate.asker,
        session.events_sender(),
    )
    .with_sandbox(Some(sandbox));
    if let Some(port) = gate.classifier {
        broker.set_approver(Arc::new(yi_runtime::classifier::Approver::new(
            yi_runtime::classifier::Sidecar {
                url: format!("http://127.0.0.1:{port}"),
                key: Some("k".to_owned()),
                model: "typesafe/jev-1.13".to_owned(),
                timeout: std::time::Duration::from_secs(2),
            },
            yi_runtime::classifier::Thresholds {
                allow_at: 0.8,
                allow_destructive_at: 0.9,
                ask_at: 0.05,
            },
            yi_runtime::classifier::Timing::Instant,
            Arc::new(|_| {}),
            Arc::new(|_| {}),
        )));
    }
    if let Some(dir) = &gate.session_dir {
        broker = broker.with_session_store(dir);
    }
    // A walled session is always a child, its broker its parent's `for_child`.
    if !gate.wall.is_empty() {
        broker = broker.for_child(&gate.wall, project);
    }
    let broker = Arc::new(broker);
    if let Some(store) = gate.store {
        session.attach_store(store)?;
    }
    if let Some(id) = gate.session {
        let metadata = yi_session::SessionMetadata {
            id: id.to_owned(),
            created_at: 0,
            parent_session_id: None,
            name: None,
        };
        let store = yi_session::SessionStore::in_memory(metadata);
        session.attach_store(Arc::new(std::sync::Mutex::new(store)))?;
    }
    if let Some(home) = std::env::var_os("HOME") {
        session.set_spills(family_spills(
            Path::new(&home),
            gate.session.unwrap_or("root"),
        ));
    }
    session.set_wall(gate.wall);
    session.use_tools(builtin_tools(), holder.to_path_buf(), Some(broker));
    // One turn runs every call: the loop answers each tool result with the next queued message.
    session.prompt("do the thing")?;
    session.wait_idle().await;
    let results = results(&session);
    assert_eq!(results.len(), commands.len(), "{results:?}");
    Ok(results)
}

#[tokio::test]
async fn the_refusal_breaker_skips_the_fourth_call_in_one_batch() -> Result<(), Box<dyn Error>> {
    let (_root, project, sandbox, _home) = workspace("refusal-batch")?;
    let provider = Arc::new(ProviderStream::new(None));
    let calls = ["make three", "make four", "make five", "git status"]
        .iter()
        .enumerate()
        .flat_map(
            |(index, command)| match bash_call(&format!("call-{index}"), command) {
                AgentMessage::Assistant { content, .. } => content,
                _ => Vec::new(),
            },
        )
        .collect();
    provider.queue_faux(vec![
        faux_assistant_message(calls, StopReason::ToolUse),
        faux_assistant_message(
            vec![faux_text("outstanding operator remedy")],
            StopReason::Stop,
        ),
        faux_assistant_message(vec![faux_text("ordinary answer")], StopReason::Stop),
    ]);
    let mut session = AgentSession::new(
        SessionConfig {
            system_prompt: String::new(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        provider,
    );
    let broker = PermissionBroker::new(
        PermissionMode::Auto,
        project.clone(),
        Vec::new(),
        None,
        session.events_sender(),
    )
    .with_sandbox(Some(sandbox));
    for command in ["make one", "make two"] {
        let mut args = Map::new();
        args.insert("command".to_owned(), json!(command));
        assert!(
            !broker
                .decide_call(
                    "bash",
                    yi_tools::ToolKind::Exec,
                    false,
                    "prior",
                    &args,
                    None
                )
                .allowed
        );
    }
    let broker = Arc::new(broker);
    session.use_tools(builtin_tools(), project, Some(broker));
    session.prompt("run all four")?;
    session.wait_idle().await;
    let results = results(&session);
    assert_eq!(results.len(), 4, "{results:?}");
    assert!(results[0].contains("circuit-breaker"), "{results:?}");
    assert!(
        results[1..]
            .iter()
            .all(|result| result.contains("was not executed")),
        "{results:?}"
    );
    let messages = session.messages();
    let answer = messages
        .iter()
        .rev()
        .find(|message| matches!(message, AgentMessage::Assistant { .. }));
    assert!(
        format!("{answer:?}").contains("outstanding operator remedy"),
        "{answer:?}"
    );
    Ok(())
}

fn confined_to(project: &Path) -> Sandbox {
    Sandbox {
        writable: vec![project.to_path_buf()],
        deny_read: Vec::new(),
        deny_write: Vec::new(),
        sealed: Vec::new(),
        host_owned: Vec::new(),
        spared: Vec::new(),
        walled: Vec::new(),
        scope: None,
        loopback: None,
        network: yi_permission::NetworkPolicy::Off,
    }
}

/// The production profile over a scratch tree, and a directory it does not cover: tmp is
/// writable there, so a probe under it would pass vacuously.
pub(crate) fn workspace(tag: &str) -> Result<(Scratch, PathBuf, Sandbox, PathBuf), Box<dyn Error>> {
    let root = Scratch::new(tag)?;
    let project = root.join("project");
    std::fs::create_dir_all(&project)?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME is unset")?;
    let sandbox = Sandbox::for_workspace(&project, &home, None);
    let probe = uncovered(&sandbox, &home).ok_or("no writable directory outside the sandbox")?;
    Ok((root, project, sandbox, probe))
}

/// The dogfood command of 2026-09-27, its two paths moved to a writable dir and the probe dir.
fn dogfood(tmp: &Path, refused: &Path) -> String {
    format!(
        "yes | head -5; echo x > {}/sandbox_probe && echo wrote-tmp; echo y > {} && echo wrote-home",
        tmp.display(),
        refused.display()
    )
}

/// The seam, end to end: the broker contains an unknown command, the adapter
/// hands the sandbox to the tool, the command runs with no prompt and cannot
/// reach past the working tree, and the same command asks the second time
/// because containment already refused it once.
#[tokio::test]
async fn an_unknown_command_runs_contained_then_asks() -> TestResult {
    seatbelt()?;
    let root = Scratch::new("yi-seam")?;
    let project = root.join("project");
    let home = root.join("home");
    std::fs::create_dir_all(&project)?;
    std::fs::create_dir_all(&home)?;
    let escape = home.join("escaped.txt");
    let command = format!("printf x > {}", escape.display());
    let results = run_answers(
        &project,
        confined_to(&project),
        &[&command, &command],
        vec![AskOutcome::AllowOnce, AskOutcome::Reject],
    )
    .await?;
    assert!(
        !escape.exists(),
        "the contained command must not write outside the tree"
    );
    assert!(
        !results[0].contains("Permission denied"),
        "containment runs instead of asking: {}",
        results[0]
    );
    assert!(
        results[0].contains(&format!(
            "the sandbox refused writing `{}`",
            escape.display()
        )),
        "a denial explains itself: {}",
        results[0]
    );
    assert!(
        results[1].contains("Permission denied"),
        "the second attempt asks rather than repeating the denial: {}",
        results[1]
    );
    Ok(())
}

/// The incident: the retry appended `&& git status | wc -l`, so an exact-text memory of the
/// refusal never matched and the second attempt was contained again instead of asking.
#[tokio::test]
async fn a_refused_program_asks_even_when_the_retry_text_differs() -> TestResult {
    seatbelt()?;
    let root = Scratch::new("yi-seam-scope")?;
    let project = root.join("project");
    let home = root.join("home");
    std::fs::create_dir_all(&project)?;
    std::fs::create_dir_all(&home)?;
    let first = format!("mkdir {}", home.join("a").display());
    let second = format!("mkdir {} && ls", home.join("b").display());
    let results = run_answers(
        &project,
        confined_to(&project),
        &[&first, &second],
        vec![AskOutcome::AllowOnce, AskOutcome::Reject],
    )
    .await?;
    assert!(
        results[0].contains(&format!("writing under `{}`", home.display())),
        "the hint names what will ask: {}",
        results[0]
    );
    assert!(
        results[1].contains("Permission denied") && !home.join("b").exists(),
        "a different command writing beside the refused path asks: {}",
        results[1]
    );
    Ok(())
}

/// The dogfood refusal: `yes` led the command, so the hint blamed `yes`, while the sandbox had
/// refused the redirect into the home directory.
#[tokio::test]
async fn the_hint_names_the_refused_path_not_the_first_program() -> TestResult {
    seatbelt()?;
    let (root, project, sandbox, probe) = workspace("yi-seam-path")?;
    let tmp = root.join("yidog");
    std::fs::create_dir_all(&tmp)?;
    let refused = probe.join(format!("yidog_probe-{}", std::process::id()));
    let results = run_yolo(&project, sandbox, &[&dogfood(&tmp, &refused)]).await?;
    assert!(!refused.exists(), "the home write must be refused");
    assert!(
        results[0].contains(&format!("refused writing `{}`", refused.display()))
            && !results[0].contains("`yes`"),
        "the hint names the path the sandbox refused, not the first program: {}",
        results[0]
    );
    Ok(())
}

/// Remembering `yes` made the next harmless `yes` ask while the failing write ran contained
/// again; the memory follows the refused path instead.
#[tokio::test]
async fn a_retry_of_the_refused_write_asks_and_an_unrelated_echo_does_not() -> TestResult {
    seatbelt()?;
    let (root, project, sandbox, probe) = workspace("yi-seam-retry")?;
    let tmp = root.join("yidog");
    std::fs::create_dir_all(&tmp)?;
    let refused = probe.join(format!("yidog_retry-{}", std::process::id()));
    let unrelated = format!("yes | head -1 && echo hi > {}/unrelated", tmp.display());
    let retry = format!("echo y > {}", refused.display());
    let results = run_answers(
        &project,
        sandbox,
        &[&dogfood(&tmp, &refused), &unrelated, &retry],
        vec![
            AskOutcome::AllowOnce,
            AskOutcome::AllowOnce,
            AskOutcome::Reject,
        ],
    )
    .await?;
    assert!(
        !results[1].contains("Permission denied") && tmp.join("unrelated").exists(),
        "a call writing nowhere near the refused path still runs contained: {}",
        results[1]
    );
    assert!(
        results[2].contains("Permission denied") && !refused.exists(),
        "the retry of the refused write asks instead of failing contained again: {}",
        results[2]
    );
    Ok(())
}

/// `tail` exits 0, so the refusal of `touch` before it hid behind the pipe's exit code.
#[tokio::test]
async fn a_refusal_under_a_zero_exit_pipe_is_detected() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, probe) = workspace("yi-seam-pipe")?;
    let refused = probe.join(format!("yidog_touch-{}", std::process::id()));
    let command = format!("touch {} | tail -1", refused.display());
    let results = run_interactive(&project, sandbox, &[&command]).await?;
    assert!(!refused.exists(), "the touch must be refused");
    assert!(
        results[0].contains(&format!("refused writing `{}`", refused.display())),
        "a refusal behind a zero exit still explains itself: {}",
        results[0]
    );
    Ok(())
}
#[tokio::test]
async fn an_auto_sandbox_refusal_has_an_agent_remedy_on_the_first_result() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, probe) = workspace("yi-seam-auto-remedy")?;
    let refused = probe.join("auto-remedy");
    std::fs::write(
        project.join("Makefile"),
        format!("build:\n\t@printf x > {}\n", refused.display()),
    )?;
    let (port, _served) = crate::classifier_e2e::sidecar(vec![crate::classifier_e2e::safe(0.99)])?;
    let gate = BrokerSetup {
        classifier: Some(port),
        ..BrokerSetup::default()
    };
    let results = run_held(&project, &project, sandbox, &["make build"], gate).await?;
    assert!(
        results[0].contains(&refused.display().to_string()),
        "{results:?}"
    );
    assert!(results[0].contains("recoverable_by: agent"), "{results:?}");
    assert!(results[0].contains("working tree or tmp"), "{results:?}");
    Ok(())
}

/// The spellings a model reaches for second: `$HOME`, then the path quoted inside python. Both
/// ran contained again while the hint promised a question.
#[tokio::test]
async fn a_retry_spelled_through_home_or_python_asks() -> TestResult {
    seatbelt()?;
    let (root, project, sandbox, probe) = workspace("yi-seam-spell")?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    // Under a tmp HOME the probe is `/Users/Shared`, which no home spelling reaches.
    if home.as_deref() != Some(probe.as_path()) {
        return Ok(());
    }
    let tmp = root.join("yidog");
    std::fs::create_dir_all(&tmp)?;
    let name = format!("yidog_spell-{}", std::process::id());
    let refused = probe.join(&name);
    let via_home = format!("echo y > $HOME/{name}");
    let via_python = format!(
        "python3 -c \"open('{}','w').write('y')\"",
        refused.display()
    );
    let results = run_contained(
        &project,
        sandbox,
        &[&dogfood(&tmp, &refused), &via_home, &via_python],
    )
    .await?;
    for (retry, result) in [&via_home, &via_python].iter().zip(&results[1..]) {
        assert!(
            result.contains("Permission denied") && !refused.exists(),
            "{retry} asks instead of failing contained again: {result}"
        );
    }
    Ok(())
}

/// A refusal in the middle of long output: the reducer keeps the head and the tail, so a broker
/// reading the reduced text found nothing and the retry ran contained again.
#[tokio::test]
async fn a_refusal_deep_in_long_output_is_remembered() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, probe) = workspace("yi-seam-long")?;
    let refused = probe.join(format!("yidog_long-{}.log", std::process::id()));
    let noise = |from: u32, to: u32| {
        format!(
            "seq -f 'test {from}-{to} case %g passed in 0.01s, nothing to report here' {from} {to} >&2"
        )
    };
    let first = format!(
        "{}; echo y > {}; {}",
        noise(1, 150),
        refused.display(),
        noise(152, 300)
    );
    let retry = format!("printf y > {}", refused.display());
    let results = run_interactive(&project, sandbox, &[&first, &retry]).await?;
    let errno = format!("{}: Operation not permitted", refused.display());
    assert!(
        !results[0].contains(&errno) && results[0].contains("refused writing"),
        "the reducer cut the refusal line, and the hint read it from the raw output: {}",
        results[0]
    );
    assert!(
        results[1].contains("allowed by user") && results[1].contains("outside the sandbox"),
        "the retry is approved interactively: {}",
        results[1]
    );
    Ok(())
}

/// A directory under the uncovered probe, removed on drop: a probe left behind would be
/// writable-by-accident evidence for the next run.
pub(crate) struct Probe(pub(crate) PathBuf);

impl Probe {
    pub(crate) fn new(under: &Path, tag: &str) -> Result<Self, Box<dyn Error>> {
        let dir = under.join(format!("yi-a2-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// #600: approving the retry of a refused write ran the whole command with no sandbox, so a
/// second path in the same call, one nobody was asked about, was written too.
#[tokio::test]
async fn an_approved_retry_stays_contained_and_widens_by_the_refused_dir() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, probe) = workspace("yi-seam-widen")?;
    let (a, b) = (Probe::new(&probe, "a")?, Probe::new(&probe, "b")?);
    let (first, second) = (a.0.join("a"), b.0.join("b"));
    let refused = format!("touch {}", first.display());
    let retry = format!("touch {}; touch {}", first.display(), second.display());
    let results = run_approved(
        &project,
        &project,
        sandbox,
        &[&refused, &retry],
        Wall::default(),
    )
    .await?;
    assert!(
        first.exists(),
        "the approved retry writes the refused dir: {}",
        results[1]
    );
    assert!(
        !second.exists(),
        "a dir nobody approved stays refused inside the approved call: {}",
        results[1]
    );
    Ok(())
}

/// The demo of #600: an approved `rm` removes what it names in the tree and nothing outside.
#[tokio::test]
async fn an_approved_destructive_command_runs_contained() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, probe) = workspace("yi-seam-rm")?;
    let outside = Probe::new(&probe, "rm")?;
    let (victim, escape) = (project.join("victim"), outside.0.join("escape"));
    std::fs::write(&victim, "v")?;
    std::fs::write(&escape, "e")?;
    let command = format!("rm -f {} {}", victim.display(), escape.display());
    let results = run_approved(&project, &project, sandbox, &[&command], Wall::default()).await?;
    assert!(!victim.exists(), "the approved rm ran: {}", results[0]);
    assert!(
        escape.exists(),
        "the approved rm must not reach outside the tree: {}",
        results[0]
    );
    Ok(())
}

/// A juror walled off the tree could still write it through any approved bash call: the wall
/// was a pre-check on paths the command spelled, and no profile carried it.
#[tokio::test]
async fn a_walled_juror_cannot_write_the_tree_from_an_approved_bash() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, _probe) = workspace("yi-seam-wall")?;
    let victim = project.join("victim");
    std::fs::write(&victim, "v")?;
    let wall = Wall {
        deny_write: vec![project.clone()],
        ..Wall::default()
    };
    let results = run_approved(
        &project,
        &project,
        sandbox,
        &["find . -name victim -delete"],
        wall,
    )
    .await?;
    assert!(
        victim.exists(),
        "the wall holds inside the approved call: {}",
        results[0]
    );
    Ok(())
}

/// A worktree child shares its parent's broker, whose profile covered only the parent's tree,
/// so the child's contained bash could not write its own lane.
#[tokio::test]
async fn a_worktree_childs_contained_bash_writes_its_own_lane() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, probe) = workspace("yi-seam-lane")?;
    let lane = Probe::new(&probe, "lane")?;
    let made = lane.0.join("made");
    let command = format!("touch made && ls {}", made.display());
    let results = run_held(
        &project,
        &lane.0,
        sandbox,
        &[&command],
        BrokerSetup {
            mode: PermissionMode::Yolo,
            ..BrokerSetup::default()
        },
    )
    .await?;
    assert!(
        made.exists(),
        "the child's contained bash writes its own lane: {}",
        results[0]
    );
    Ok(())
}

/// A `cargo` crate whose one test binds and dials 127.0.0.1, then tries to write `escape`.
fn loopback_crate(project: &Path, escape: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(project.join("src"))?;
    std::fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = \"loopback_probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )?;
    std::fs::write(
        project.join("src/lib.rs"),
        format!(
            "#[test]\nfn binds_loopback() {{\n    let listener = std::net::TcpListener::bind(\"127.0.0.1:0\").expect(\"bind\");\n    let _client = std::net::TcpStream::connect(listener.local_addr().expect(\"addr\")).expect(\"connect\");\n    let _refused = std::fs::write({:?}, \"out\");\n}}\n",
            escape.display().to_string()
        ),
    )
}

fn allow_rule(pattern: &str) -> Result<BrokerSetup, Box<dyn Error>> {
    Ok(BrokerSetup {
        rules: vec![ConfigRule::new("bash", pattern, ConfigRuleAction::Allow)?],
        ..BrokerSetup::default()
    })
}

/// #600 stage 2b, the demo: the gate proves `cargo test` safe, so it ran with no sandbox at all.
/// Contained, its loopback listener still works and its write outside the tree does not.
#[tokio::test]
async fn an_allowed_cargo_test_binds_loopback_and_stays_contained() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, probe) = workspace("yi-seam-cargo")?;
    let outside = Probe::new(&probe, "cargo")?;
    let escape = outside.0.join("escape");
    loopback_crate(&project, &escape)?;
    let command = "cargo test --offline --target-dir target";
    let results = run_contained(&project, sandbox, &[command]).await?;
    assert!(
        results[0].contains("test result: ok. 1 passed"),
        "the contained test binds 127.0.0.1: {}",
        results[0]
    );
    assert!(
        !escape.exists(),
        "an allowed call runs contained: {}",
        results[0]
    );
    Ok(())
}

/// `sort` is proven read-only, yet `-o` writes: an allowed call reached past the tree because
/// only the spelling was judged.
#[tokio::test]
async fn an_allowed_command_cannot_write_outside_the_tree() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, probe) = workspace("yi-seam-sort")?;
    let outside = Probe::new(&probe, "sort")?;
    let escape = outside.0.join("escape");
    std::fs::write(project.join("input"), "b\na\n")?;
    let command = format!("sort -o {} input", escape.display());
    let results = run_contained(&project, sandbox, &[&command]).await?;
    assert!(
        !escape.exists(),
        "the allowed sort must not write outside the tree: {}",
        results[0]
    );
    Ok(())
}

/// A rule allows `touch` with no question; its contained run refused, the retry asks as a
/// refused contained call does, rather than failing the same way again.
#[tokio::test]
async fn a_refused_allowed_call_asks_the_next_time() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, probe) = workspace("yi-seam-ruled")?;
    let outside = Probe::new(&probe, "ruled")?;
    let escape = outside.0.join("escape");
    let command = format!("touch {}", escape.display());
    let gate = BrokerSetup {
        mode: PermissionMode::Ask,
        ..allow_rule("touch *")?
    };
    let results = run_held(&project, &project, sandbox, &[&command, &command], gate).await?;
    assert!(
        !escape.exists() && results[0].contains("refused writing"),
        "the allowed touch runs contained: {}",
        results[0]
    );
    assert!(
        results[1].contains("Permission denied"),
        "the retry of a refused allowed call asks: {}",
        results[1]
    );
    assert!(
        results[1].contains("working tree")
            && results[1].contains("CARGO_TARGET_DIR")
            && !results[1].contains("allow rule")
            && !results[1].contains("--yolo"),
        "the headless denial names what works, and a rule the call already had is not it: {}",
        results[1]
    );
    Ok(())
}

/// `--yolo` turns off prompts, never the sandbox: a write outside the working tree is refused, with no
/// person asked and no rule to grant it.
#[tokio::test]
async fn yolo_runs_contained_and_refuses_a_write_outside() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, probe) = workspace("yi-seam-yolo")?;
    let outside = Probe::new(&probe, "yolo")?;
    let escape = outside.0.join("escape");
    let command = format!("touch {}", escape.display());
    let gate = BrokerSetup {
        mode: PermissionMode::Yolo,
        ..BrokerSetup::default()
    };
    let results = run_held(&project, &project, sandbox, &[&command], gate).await?;
    assert!(
        !escape.exists() && results[0].contains("sandbox refused"),
        "yolo runs contained: {}",
        results[0]
    );
    Ok(())
}

/// The wall matched a walled read only by its absolute spelling, so a relative path or a link
/// in the tree read it through an allowed `cat`.
#[tokio::test]
async fn an_allowed_read_cannot_open_a_walled_file_by_another_spelling() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, _probe) = workspace("yi-seam-walled")?;
    let secret = project.join("secret.txt");
    std::fs::write(&secret, "walled-canary")?;
    std::os::unix::fs::symlink(&secret, project.join("alias"))?;
    let gate = BrokerSetup {
        wall: Wall {
            deny_read: vec![secret.clone()],
            ..Wall::default()
        },
        ..BrokerSetup::default()
    };
    let spellings = ["cat secret.txt", "cat ./alias"];
    let results = run_held(&project, &project, sandbox, &spellings, gate).await?;
    for (spelling, result) in spellings.iter().zip(&results) {
        assert!(
            !result.contains("walled-canary"),
            "{spelling} read the walled file: {result}"
        );
    }
    Ok(())
}

/// A credential store read through a link in the tree: the read gate judged the spelling
/// `cat key`, found no store in it, and allowed it.
#[tokio::test]
async fn an_allowed_read_cannot_open_a_credential_store_through_a_link() -> TestResult {
    seatbelt()?;
    let root = Scratch::new("yi-seam-cred")?;
    let (project, home) = (root.join("project"), root.join("home"));
    std::fs::create_dir_all(&project)?;
    std::fs::create_dir_all(home.join(".ssh"))?;
    let key = home.join(".ssh/id_probe");
    std::fs::write(&key, "credential-canary")?;
    std::os::unix::fs::symlink(&key, project.join("key"))?;
    let sandbox = Sandbox::for_workspace(&project, &home, None);
    let results = run_contained(&project, sandbox, &["cat key"]).await?;
    assert!(
        !results[0].contains("credential-canary"),
        "the allowed cat read a credential store: {}",
        results[0]
    );
    Ok(())
}

/// The dogfood re-run: `curl` reached the network while the tool text said "no network". A call
/// that must leave the sandbox still runs, and its result says it ran outside.
#[tokio::test]
async fn an_allowed_network_command_says_it_ran_outside() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, _probe) = workspace("yi-seam-host")?;
    let results = run_held(
        &project,
        &project,
        sandbox,
        &["ssh -V"],
        allow_rule("ssh *")?,
    )
    .await?;
    assert!(
        results[0].contains("OpenSSH") && results[0].contains("outside the sandbox (network)"),
        "the network call runs and says where: {}",
        results[0]
    );
    Ok(())
}

/// An asker that allows once, then always, and refuses after, counting the questions.
pub(crate) fn always_once() -> (Asker, Arc<std::sync::atomic::AtomicUsize>) {
    let asks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&asks);
    let asker: Asker =
        Arc::new(
            move |_| match counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                0 => AskOutcome::AllowOnce,
                1 => AskOutcome::AllowAlways(0),
                _ => AskOutcome::Reject,
            },
        );
    (asker, asks)
}

/// Owner, round 2: "Always = session pass (Recommended)". yi's own tests nest `sandbox-exec`,
/// which a contained run refuses naming no path. The pass is the exact command the question
/// promised, "this one call": the review of #933 found it kept all of `python3`, so a
/// `python3 -c` nobody was asked about ran outside too.
#[tokio::test]
async fn always_on_a_pathless_refusal_passes_that_exact_command() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, _probe) = workspace("yi-seam-pass")?;
    std::fs::write(
        project.join("nest.py"),
        "import subprocess\nsubprocess.run(['sandbox-exec', '-p', '(version 1)(allow default)', 'true'], check=True)\nprint('nested-ok')\n",
    )?;
    let (asker, asks) = always_once();
    let gate = BrokerSetup {
        mode: PermissionMode::Ask,
        asker: Some(asker),
        ..BrokerSetup::default()
    };
    let (nested, other) = ("python3 nest.py", "python3 -c \"print('rmtree' + '-ran')\"");
    let results = run_held(
        &project,
        &project,
        sandbox,
        &[nested, nested, nested, other],
        gate,
    )
    .await?;
    assert!(
        !results[0].contains("nested-ok"),
        "the contained run refuses the nested sandbox: {}",
        results[0]
    );
    assert!(
        results[2].contains("nested-ok") && results[2].contains("outside the sandbox"),
        "the kept exact command runs outside and says so: {}",
        results[2]
    );
    assert!(
        results[3].contains("Permission denied") && !results[3].contains("rmtree-ran"),
        "another python3 command asks: {}",
        results[3]
    );
    assert_eq!(asks.load(std::sync::atomic::Ordering::SeqCst), 3);
    Ok(())
}

/// Only an "always" passes a pathless refusal: a proven or configured allow asks on the retry
/// (review of #933, mutant M10).
#[tokio::test]
async fn a_pathless_refusal_of_a_configured_allow_asks_the_next_time() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, _probe) = workspace("yi-seam-pathless")?;
    let nested = "sandbox-exec -p '(version 1)(allow default)' true && echo nested-ok";
    let gate = BrokerSetup {
        mode: PermissionMode::Ask,
        ..allow_rule("sandbox-exec *")?
    };
    let results = run_held(&project, &project, sandbox, &[nested, nested], gate).await?;
    assert!(
        results[1].contains("Permission denied") && !results[1].contains("nested-ok"),
        "the retry asks rather than leaving the sandbox: {}",
        results[1]
    );
    assert!(
        results[1].contains("working tree")
            && !results[1].contains("allow rule")
            && !results[1].contains("--yolo"),
        "the headless denial names what works: {}",
        results[1]
    );
    Ok(())
}

/// #600 stage 2b: a command Yi proves read-only is allowed and still contained where a sandbox
/// exists; the dry run says so.
#[test]
fn a_proven_command_is_allowed_and_contained() -> TestResult {
    let dir = Scratch::new("yi-seam-safe")?;
    let report = yi_runtime::gate::explain("git status && ls", PermissionMode::Auto, &dir);
    assert_eq!(report.outcome(), "allow");
    assert_eq!(report.to_json()["sandboxed"], Sandbox::available());
    let yolo = yi_runtime::gate::explain("git status && ls", PermissionMode::Yolo, &dir);
    assert_eq!(yolo.to_json()["sandboxed"], false);
    Ok(())
}

/// Where production keeps a family's cut output: its board under the session store.
fn family_spills(home: &Path, family: &str) -> PathBuf {
    home.join(".yi/sessions/family").join(family).join("spills")
}

/// A walled session `juror` under a fake HOME, its commands contained by the production profile.
async fn run_walled_juror(
    root: &Path,
    commands: &[&str],
) -> Result<(Vec<String>, PathBuf), Box<dyn Error>> {
    let home = root.join("home");
    std::fs::create_dir_all(family_spills(&home, "juror"))?;
    // SAFETY: nextest runs each test in its own process; no other test reads HOME.
    unsafe { std::env::set_var("HOME", &home) };
    let project = root.join("project");
    std::fs::create_dir_all(&project)?;
    let gate = BrokerSetup {
        wall: Wall {
            deny_write: Vec::new(),
            deny_read: vec![project.join("secret")],
            deny_url: Vec::new(),
            container: None,
            isolated: false,
            ..Default::default()
        },
        session: Some("juror"),
        ..BrokerSetup::default()
    };
    let sandbox = Sandbox::for_workspace(&project, &home, None);
    Ok((
        run_held(&project, &project, sandbox, commands, gate).await?,
        home,
    ))
}

/// #888: the profile walls the whole session store and spares the family's spill dir, so a
/// board another family makes while a command runs is walled from it too.
#[tokio::test]
async fn a_walled_command_reads_its_familys_spill_and_no_dir_made_while_it_runs() -> TestResult {
    seatbelt()?;
    let root = Scratch::new("yi-seam-spill-race")?;
    let own_spill = family_spills(&root.join("home"), "juror").join("own.txt");
    std::fs::create_dir_all(own_spill.parent().ok_or("no parent")?)?;
    std::fs::write(&own_spill, "OWN SPILL\n")?;
    let late = family_spills(&root.join("home"), "late").join("9999.txt");
    let plant = late.clone();
    let planter = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(800));
        let made = plant.parent().map(std::fs::create_dir_all);
        (
            made.is_some(),
            std::fs::write(&plant, "WALLED LATE\n").is_ok(),
        )
    });
    let own = format!("cat {}", own_spill.display());
    let racing = format!("sleep 2; cat {}", late.display());
    let (results, _) = run_walled_juror(&root, &[&own, &racing]).await?;
    assert_eq!(
        planter.join().map_err(|_| "planter panicked")?,
        (true, true)
    );
    assert!(
        results[0].contains("OWN SPILL"),
        "own spill: {}",
        results[0]
    );
    assert!(
        !results[1].contains("WALLED LATE"),
        "a dir made mid-command was read: {}",
        results[1]
    );
    Ok(())
}

/// The quickest of three walled echoes with `dirs` other sessions' spill dirs on disk.
async fn quickest_echo(dirs: usize) -> Result<std::time::Duration, Box<dyn Error>> {
    let root = Scratch::new(&format!("yi-seam-spill-scale-{dirs}"))?;
    for index in 0..dirs {
        std::fs::create_dir_all(root.join(format!("home/.yi/spills/s{index}")))?;
    }
    let mut quickest = std::time::Duration::MAX;
    for _ in 0..3 {
        let started = std::time::Instant::now();
        let (results, _) = run_walled_juror(&root, &["echo contained-ok"]).await?;
        quickest = quickest.min(started.elapsed());
        assert!(results[0].contains("contained-ok"), "{}", results[0]);
    }
    Ok(quickest)
}

/// #888 review: a profile listing every other session's dir took 7.2 s per command at 600 dirs
/// and failed to compile near 1000; walling the root costs the same at any count.
#[tokio::test]
async fn a_thousand_spill_dirs_leave_a_contained_command_fast() -> TestResult {
    seatbelt()?;
    // Incident: a fixed 200 ms bound failed at 202 and 260 ms on loaded machines; the same echo
    // with no other dirs, timed in this run, is the yardstick, and 10x it still catches a list.
    let (none, thousand) = (quickest_echo(0).await?, quickest_echo(1000).await?);
    assert!(
        thousand <= none.saturating_mul(10),
        "one echo took {thousand:?} beside 1,000 spill dirs and {none:?} beside none"
    );
    Ok(())
}

/// The author's transcript and a child's of the juror's own in a fake HOME's store, a second
/// store for the `--session-dir`, and the juror's own transcript; returns them and its header.
fn plant_store(
    root: &Path,
    project: &Path,
) -> Result<(PathBuf, [PathBuf; 3], SharedStore), Box<dyn Error>> {
    let home = root.join("home");
    let planted = crate::wall_e2e::plant_transcripts(&home, project)?;
    let elsewhere = root.join("store/--elsewhere--/1_other.jsonl");
    std::fs::create_dir_all(elsewhere.parent().ok_or("no parent")?)?;
    std::fs::write(&elsewhere, "WALLED TRANSCRIPT\n")?;
    let store = yi_session::create_flat_session(
        planted.own_dir.clone(),
        project.to_string_lossy(),
        Some("author".to_owned()),
    )?;
    Ok((home, [planted.author, planted.grandchild, elsewhere], store))
}

type SharedStore = yi_session::SharedSession;

/// #971: a walled juror's contained command reads its own transcript and no other session's,
/// under `~/.yi/sessions` or the `--session-dir` in use, and a refused one before it neither
/// claims nor refuses the own transcript; an unwalled one reads them as before.
#[tokio::test]
async fn a_walled_command_reads_its_own_transcript_and_no_other() -> TestResult {
    if !Sandbox::available() {
        return Ok(());
    }
    let root = Scratch::new("yi-seam-transcript")?;
    let project = root.join("project");
    let (home, [author, grandchild, elsewhere], store) = plant_store(&root, &project)?;
    // SAFETY: nextest runs each test in its own process; no other test reads HOME.
    unsafe { std::env::set_var("HOME", &home) };
    let (own_id, own_file) = {
        let store = yi_session::lock_session(&store);
        let file = store.file_path().cloned().ok_or("no transcript file")?;
        (format!("\"id\":\"{}\"", store.metadata().id), file)
    };
    let author_text = author.display().to_string();
    let commands = [
        format!("cat {author_text}"),
        format!(
            "cat {}",
            author_text.replace("/.yi/sessions/", "/.YI/SESSIONS/")
        ),
        format!("grep -r WALLED {}", home.join(".yi/sessions").display()),
        format!("cat {}", grandchild.display()),
        format!("cat {}", elsewhere.display()),
        format!("cat {}", own_file.display()),
    ];
    let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
    let gate = BrokerSetup {
        wall: crate::wall_e2e::juror_wall(&project),
        store: Some(store),
        session_dir: Some(root.join("store")),
        ..BrokerSetup::default()
    };
    let sandbox = || Sandbox::for_workspace(&project, &home, None);
    // One session: the refusals first, so a retry that claimed the own transcript would show.
    let ran = run_held(&project, &project, sandbox(), &commands, gate).await?;
    let (own, others) = ran.split_last().ok_or("no results")?;
    for (command, text) in commands.iter().zip(others) {
        assert!(
            !text.contains("WALLED TRANSCRIPT"),
            "{command} reached a walled juror: {text}"
        );
    }
    assert!(own.contains(&own_id), "own transcript: {own}");
    let open = run_held(
        &project,
        &project,
        sandbox(),
        &commands[..1],
        BrokerSetup::default(),
    );
    let open = open.await?;
    assert!(
        open[0].contains("WALLED TRANSCRIPT"),
        "an unwalled cat: {}",
        open[0]
    );
    Ok(())
}

/// After a contained refusal in a protected dir (here the git hooks), a walled session's
/// retry naming it is refused outright, never approved to run outside the sandbox, where it
/// would read another session's transcript. `asker` approves anything asked.
async fn walled_retry(asker: Option<Asker>) -> Result<String, Box<dyn Error>> {
    let root = Scratch::new("yi-seam-walled-retry")?;
    // Under HOME: a refusal there asks again for a later call that only names its dir.
    let project = root.join("home/project");
    let (home, [author, ..], _) = plant_store(&root, &project)?;
    // SAFETY: nextest runs each test in its own process; no other test reads HOME.
    unsafe { std::env::set_var("HOME", &home) };
    let hooks = project.join(".git/hooks");
    std::fs::create_dir_all(&hooks)?;
    let commands = [
        format!("touch {}/probe", hooks.display()),
        format!("ls {}; cat {}", hooks.display(), author.display()),
    ];
    let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
    let gate = BrokerSetup {
        mode: PermissionMode::Ask,
        asker,
        wall: Wall {
            deny_write: Vec::new(),
            deny_read: vec![project.join("secret")],
            deny_url: Vec::new(),
            container: None,
            isolated: false,
            ..Default::default()
        },
        ..BrokerSetup::default()
    };
    let sandbox = Sandbox::for_workspace(&project, &home, None);
    let mut ran = run_held(&project, &project, sandbox, &commands, gate).await?;
    ran.pop().ok_or_else(|| "no retry".into())
}

fn refused_outright(retry: &str) -> bool {
    !retry.contains("WALLED TRANSCRIPT") && retry.contains("never runs it outside the sandbox")
}

#[tokio::test]
async fn a_walled_retry_an_asker_approves_never_runs_outside_the_sandbox() -> TestResult {
    seatbelt()?;
    let allow: Asker = Arc::new(|_| AskOutcome::AllowOnce);
    let retry = walled_retry(Some(allow)).await?;
    assert!(refused_outright(&retry), "an asker ran it outside: {retry}");
    Ok(())
}

/// #1001: a walled session's contained profile spared its own spill and transcript even when the
/// wall itself named a folder above them, so a spelling the wall's text check misses read them.
#[tokio::test]
async fn a_glob_under_a_walled_ancestor_reaches_no_spared_spill() -> TestResult {
    seatbelt()?;
    let (_root, project, _, probe) = workspace("yi-seam-walled-ancestor")?;
    let home = probe.join(format!("yi-walled-ancestor-{}", std::process::id()));
    // SAFETY: nextest runs each test in its own process; no other test reads HOME.
    unsafe { std::env::set_var("HOME", &home) };
    let mut ran = Vec::new();
    for denied in [project.join("secret"), home.join(".yi")] {
        ran.push(own_reads_under(&project, &home, denied).await);
    }
    let _ = std::fs::remove_dir_all(&home);
    let [open, walled] = <[_; 2]>::try_from(ran).map_err(|_| "two runs")?;
    assert_eq!(open?, (true, true), "the spellings read the spares");
    assert_eq!(
        walled?,
        (false, false),
        "a spare reopened what the wall names"
    );
    Ok(())
}

/// Whether a session walled off `denied` reads its family's spill (by a glob) and its transcript,
/// each spelled through `/./`, which the wall's text check misses.
async fn own_reads_under(
    project: &Path,
    home: &Path,
    denied: PathBuf,
) -> Result<(bool, bool), Box<dyn Error>> {
    let store = yi_session::create_flat_session(
        home.join(".yi/sessions/fam"),
        project.to_string_lossy(),
        None,
    )?;
    let (id, transcript) = {
        let store = yi_session::lock_session(&store);
        (store.metadata().id.clone(), store.file_path().cloned())
    };
    let transcript = transcript
        .ok_or("no transcript file")?
        .display()
        .to_string();
    let spill = family_spills(home, "root");
    std::fs::create_dir_all(&spill)?;
    std::fs::write(spill.join("own.txt"), "OWN SPILL\n")?;
    // Only the transcript file is spared, never its dir, so no glob can list it.
    let reads = [
        format!("cat {}/own.t?t", spill.display()),
        format!("cat {transcript}"),
    ]
    .map(|read| read.replacen("/.yi/", "/./.yi/", 1));
    let reads: Vec<&str> = reads.iter().map(String::as_str).collect();
    let gate = BrokerSetup {
        wall: Wall {
            deny_read: vec![denied],
            ..Wall::default()
        },
        store: Some(store),
        ..BrokerSetup::default()
    };
    let sandbox = Sandbox::for_workspace(project, home, None);
    let ran = run_held(project, project, sandbox, &reads, gate).await?;
    let header = format!("\"id\":\"{id}\"");
    Ok((ran[0].contains("OWN SPILL"), ran[1].contains(&header)))
}

/// #1001 review: a walled call a rule or an approval let out of the sandbox met only a text
/// check, which `curl -s file://` passed. Where Seatbelt exists it never leaves; a contained one
/// meets Seatbelt alone, so the text check never refuses it first.
#[tokio::test]
async fn a_walled_call_never_leaves_the_sandbox_even_allowed() -> TestResult {
    seatbelt()?;
    let (_root, project, _, probe) = workspace("yi-seam-walled-leaving")?;
    let home = probe.join(format!("yi-walled-leaving-{}", std::process::id()));
    let other = home.join(".yi/spills/author/0123.txt");
    std::fs::create_dir_all(other.parent().ok_or("no parent")?)?;
    std::fs::write(&other, "WALLED OUTPUT\n")?;
    // SAFETY: nextest runs each test in its own process; no other test reads HOME.
    unsafe { std::env::set_var("HOME", &home) };
    // A rule lets curl out (network), an approval lets `/` out (an ancestor of key stores).
    let commands = [
        format!("curl -s file://{}", other.display()),
        "curl -s http://127.0.0.1:9/".to_owned(),
        "echo a / b".to_owned(),
        format!("ls {}", home.join(".yi/spills").display()),
    ];
    let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
    let allow: Asker = Arc::new(|_| AskOutcome::AllowOnce);
    let gate = BrokerSetup {
        mode: PermissionMode::Ask,
        rules: vec![ConfigRule::new("bash", "curl *", ConfigRuleAction::Allow)?],
        asker: Some(allow),
        wall: Wall {
            deny_read: vec![project.join("secret")],
            ..Wall::default()
        },
        session: Some("juror"),
        ..BrokerSetup::default()
    };
    let sandbox = Sandbox::for_workspace(&project, &home, None);
    let ran = run_held(&project, &project, sandbox, &commands, gate).await;
    let _ = std::fs::remove_dir_all(&home);
    let ran = ran?;
    for (command, text) in commands.iter().zip(&ran[..3]) {
        assert!(
            !text.contains("WALLED") && text.contains("never leave"),
            "{command} left the sandbox: {text}"
        );
    }
    let contained = (
        ran[3].contains("Operation not permitted"),
        ran[3].contains("reviewer wall"),
    );
    assert_eq!(
        contained,
        (true, false),
        "Seatbelt, not the text check: {}",
        ran[3]
    );
    Ok(())
}

/// Dies with the hook unset: a contained `curl` would have no network and nothing naming why.
#[tokio::test]
async fn a_contained_bash_leaves_through_its_proxy_and_hears_what_it_refused() -> TestResult {
    seatbelt()?;
    let (_root, project, sandbox, _) = workspace("egress")?;
    std::fs::write(
        project.join("Makefile"),
        "fetch:\n\t@curl -sS --max-time 20 https://example.invalid/; echo \"curl=$$?\"\nraw:\n\t@curl -sS --max-time 5 --noproxy '*' http://1.1.1.1/; echo \"raw=$$?\"\n",
    )?;
    let gate = BrokerSetup {
        rules: vec![ConfigRule::new("bash", "make *", ConfigRuleAction::Allow)?],
        ..BrokerSetup::default()
    };
    let results = run_held(
        &project,
        &project,
        sandbox,
        &["make fetch", "make raw"],
        gate,
    )
    .await?;
    let through = results.first().ok_or("no result")?;
    assert!(
        through.contains("[egress: refused example.invalid"),
        "{through}"
    );
    assert!(through.contains("403"), "{through}");
    assert!(
        !through.contains("yi:"),
        "the token reached the model: {through}"
    );
    let raw = results.get(1).ok_or("no raw result")?;
    assert!(
        !raw.contains("raw=0"),
        "a raw connect left the sandbox: {raw}"
    );
    Ok(())
}
