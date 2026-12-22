use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value};
use yi_permission::CatastrophicContext;
use yi_tools::{ToolContext, ToolOutput, error_output, text_output};
use yi_types::acp::{AcpHandoffDone, AcpHandoffResult};

use crate::session::run::JobReportFn;

const HANDOFF_TAIL: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandoffId(pub u64);

pub struct HandoffAsk<'a> {
    pub stop: Option<&'a yi_tools::CancelFlag>,
    pub handoff: HandoffId,
    pub line: &'a str,
    pub cwd: &'a Path,
}

pub type Passer = Arc<dyn Fn(&HandoffAsk<'_>) -> Option<AcpHandoffResult> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("this is a child session, and only a root session's user can take a command")]
    Child,
    #[error("this session's commands run in a container, and the user's shell is on the host")]
    Container,
    #[error("this session is walled, and a shell of the user's own would step past the wall")]
    Walled,
    #[error("this session holds a permission scope, which a shell of the user's own would not")]
    Scoped,
    #[error("nobody attends this session to press Enter")]
    Unattended,
    #[error("this run ends once idle, so the shell's end could wake nothing")]
    ExitsIdle,
    #[error("a program's call cannot end the turn a hand-off waits on")]
    Program,
    #[error("no attached client can open a shell pane")]
    NoClient,
    #[error("this session was built without a runtime to wake")]
    Unwired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DoneError {
    #[error("no hand-off {handoff}")]
    Unknown { handoff: u64 },
}

pub(crate) struct Seat {
    passer: Mutex<Option<Passer>>,
    open: Mutex<Result<Arc<JobReportFn>, Refusal>>,
}

impl Default for Seat {
    fn default() -> Self {
        Self {
            passer: Mutex::new(None),
            open: Mutex::new(Err(Refusal::Unwired)),
        }
    }
}

impl Seat {
    fn ready(&self, program: bool) -> Result<(Passer, Arc<JobReportFn>), Refusal> {
        if program {
            return Err(Refusal::Program);
        }
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let report = open.as_ref().map(Arc::clone).map_err(|refusal| *refusal)?;
        let passer = self.passer.lock().unwrap_or_else(PoisonError::into_inner);
        Ok((passer.clone().ok_or(Refusal::NoClient)?, report))
    }
}

struct Held {
    session: String,
    command: String,
    report: Arc<JobReportFn>,
    spills: Option<PathBuf>,
}

static HELD: Mutex<BTreeMap<u64, Held>> = Mutex::new(BTreeMap::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

fn held() -> MutexGuard<'static, BTreeMap<u64, Held>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn asked(tool: &str, args: &Map<String, Value>) -> bool {
    tool == "bash" && args.get("handoff").and_then(Value::as_bool) == Some(true)
}

/// What a command needs before Yi can run it. Hand-off is for the last two in every permission
/// mode; a script, a build, a network call or an install is run, yolo or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Capability {
    Run,
    Interactive,
    Secret,
}

const PROMPTS: [&str; 24] = [
    "ssh", "mosh", "telnet", "ftp", "sftp", "sudo", "su", "passwd", "login", "vim", "nvim", "vi",
    "nano", "pico", "emacs", "less", "more", "most", "man", "top", "htop", "btop", "tmux",
    "screen",
];

const SECRETS: [&str; 5] = ["security", "op", "pass", "gopass", "secret-tool"];

const LOGINS: [&str; 4] = ["login", "signin", "sign-in", "credential"];

fn program(argv: &[String]) -> &str {
    let word = argv
        .iter()
        .find(|word| !word.contains('='))
        .map_or("", String::as_str);
    word.rsplit('/').next().unwrap_or_default()
}

pub(crate) fn capability(command: &str, context: &CatastrophicContext) -> Capability {
    let segments = yi_permission::command_segments(command);
    let secret = segments.iter().any(|argv| {
        SECRETS.contains(&program(argv))
            || yi_permission::command_reads_credentials(&argv.join(" "), context).is_some()
    });
    if secret {
        return Capability::Secret;
    }
    let prompt = segments.iter().any(|argv| {
        PROMPTS.contains(&program(argv))
            || argv
                .iter()
                .take(3)
                .any(|word| LOGINS.contains(&word.as_str()))
    });
    if prompt {
        Capability::Interactive
    } else {
        Capability::Run
    }
}

/// Invariant: called past the gate rules and the wall, never the sandbox: the user runs it, and
/// only a command that needs their hands reaches here (`Capability::Run` is spent as bash).
pub(crate) fn hand(
    seat: Option<&Seat>,
    args: &Map<String, Value>,
    context: &ToolContext,
    session: String,
) -> ToolOutput {
    let command = args.get("command").and_then(Value::as_str).map(str::trim);
    let Some(command) = command.filter(|command| !command.is_empty()) else {
        return error_output("A hand-off needs the `command` to type for the user.");
    };
    let (passer, report) = match seat
        .map_or(Err(Refusal::Unwired), |seat| seat.ready(context.program))
    {
        Ok(ready) => ready,
        Err(refusal) => {
            return error_output(format!(
                "Not handed off: {refusal}. Nothing was sent; run it with plain bash, or give the user the command in your reply."
            ));
        }
    };
    let handoff = HandoffId(NEXT.fetch_add(1, Ordering::Relaxed));
    let line = format!("{command}; exit");
    let spills = context.recovery_dir.clone();
    let command = command.to_owned();
    held().insert(
        handoff.0,
        Held {
            session,
            command,
            report,
            spills,
        },
    );
    let ask = HandoffAsk {
        stop: Some(&context.cancelled),
        handoff,
        line: &line,
        cwd: &context.cwd,
    };
    let answer = passer(&ask);
    if !answer.as_ref().is_some_and(|answer| answer.opened) {
        held().remove(&handoff.0);
        let why = match answer.and_then(|answer| answer.note) {
            Some(note) => format!("the client did not open a pane: {note}"),
            None => "no client opened a pane in time".to_owned(),
        };
        return error_output(format!("Not handed off: {why}. Nothing ran."));
    }
    let n = handoff.0;
    let mut output = text_output(format!(
        "Hand-off {n}: `{line}` is typed at the prompt of a shell pane of the user's own, outside Yi's sandbox, and runs when they press Enter. End your turn now: when that shell exits you are woken with hand-off {n}'s exit code and the last lines of its pane."
    ));
    output.result.terminate = Some(true);
    output.result.details = serde_json::json!({"handoff": n});
    output
}

pub fn done(session_id: &str, done: AcpHandoffDone) -> Result<(), DoneError> {
    let unknown = DoneError::Unknown {
        handoff: done.handoff,
    };
    let mut map = held();
    if map
        .get(&done.handoff)
        .is_none_or(|held| held.session != session_id)
    {
        return Err(unknown);
    }
    let held = map.remove(&done.handoff).ok_or(unknown)?;
    drop(map);
    let text = wake_text(done.handoff, &held, done.exit_code, &done.output);
    let news: crate::session::StillNews = Arc::new(|| true);
    (held.report)(vec![(text, news)]);
    Ok(())
}

fn wake_text(handoff: u64, held: &Held, exit: Option<i32>, output: &str) -> String {
    let ended = exit.map_or_else(
        || "ended with no exit code (the shell was killed or its pane closed)".to_owned(),
        |code| format!("ended (exit {code})"),
    );
    let head = format!(
        "<async_result handoff=\"{handoff}\">hand-off {handoff} {ended}: {}",
        held.command
    );
    let Some(mut redactor) = yi_tools::Redactor::new() else {
        return format!(
            "{head}\n[none of the pane's output is shown or kept: its redactor could not build]</async_result>"
        );
    };
    let mut clean = Vec::new();
    redactor.push(output.as_bytes(), &mut clean);
    redactor.finish(&mut clean);
    let clean = String::from_utf8_lossy(&clean);
    let lines: Vec<&str> = clean.lines().collect();
    let total = lines.len();
    let tail = lines
        .get(total.saturating_sub(HANDOFF_TAIL)..)
        .unwrap_or_default();
    let cut = (total > HANDOFF_TAIL).then(|| {
        let spill = yi_tools::CellSpill::new(held.spills.as_deref());
        (spill.sink())("stdout", output);
        let kept = spill.note(0);
        let next = kept.as_deref().and_then(yi_tools::spill_path).map_or_else(
            || "no file kept it; the user's pane still shows it".to_owned(),
            |(_, path)| format!("read(\"{path}\")"),
        );
        let row = yi_tools::cut_row(
            HANDOFF_TAIL,
            total,
            "lines",
            "HANDOFF_TAIL",
            HANDOFF_TAIL,
            &next,
        );
        format!("\n{row}")
    });
    let source = format!("hand-off {handoff} pane");
    let fence = crate::fetch::fence_untrusted(&source, &tail.join("\n"), None);
    format!("{head}\n{fence}{}</async_result>", cut.unwrap_or_default())
}

pub(crate) fn wire(session: &crate::AgentSession, wiring: &crate::wiring::RuntimeWiring) {
    let broker = wiring.broker.as_deref();
    let refusals = [
        (
            wiring.parent_link.is_some() || wiring.depth > 0,
            Refusal::Child,
        ),
        (wiring.wall.container.is_some(), Refusal::Container),
        (
            wiring.wall.binding() || !wiring.wall.is_empty(),
            Refusal::Walled,
        ),
        (
            broker.is_some_and(crate::PermissionBroker::holds_scope),
            Refusal::Scoped,
        ),
        (
            broker.is_some_and(crate::PermissionBroker::unattended),
            Refusal::Unattended,
        ),
        (wiring.exits_idle, Refusal::ExitsIdle),
    ];
    let refusal = refusals
        .into_iter()
        .find_map(|(refused, why)| refused.then_some(why));
    let open = refusal.map_or_else(|| Ok(session.job_report_hook()), Err);
    *session
        .front
        .handoff
        .open
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = open;
}

impl crate::session::AgentSession {
    pub fn set_passer(&self, passer: Option<Passer>) {
        *self
            .front
            .handoff
            .passer
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = passer;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};
    use yi_ai::faux::{faux_assistant_message, faux_model, faux_text};
    use yi_loop::{AgentTool, ToolOutcome};
    use yi_types::acp::{AcpHandoffDone, AcpHandoffResult};
    use yi_types::message::{StopReason, join_text};

    use super::{DoneError, HandoffAsk, Passer, done};
    use crate::session::{AgentSession, SessionConfig};

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    type Asked = Arc<Mutex<Vec<String>>>;

    fn wiring(root: &std::path::Path, depth: u8) -> crate::RuntimeWiring {
        crate::RuntimeWiring {
            lsp: None,
            provider: Arc::new(crate::provider::ProviderStream::new(None)),
            system_prompt: String::new(),
            tool_execution: yi_loop::ExecutionMode::Sequential,
            cwd: root.to_path_buf(),
            home: root.join("home"),
            lane_slots: 1,
            broker: None,
            tools: Arc::new(Vec::new),
            depth,
            max_depth: 1,
            rlm_dir: root.join("rlm"),
            family_dir: None,
            summarizer: None,
            advisor: None,
            plan_stale_turns: None,
            plans_dir: None,
            parent_link: None,
            wall: crate::wall::Wall::default(),
            auto_background: None,
            exits_idle: false,
            deadline: None,
            kernel_prewarm: false,
            mcp_read: None,
            sessions_dir: None,
            kernels: crate::fetch::KernelServiceMap::new(),
            compact: Default::default(),
        }
    }

    fn pane(answer: Option<AcpHandoffResult>, asked: &Asked) -> Passer {
        let seen = Arc::clone(asked);
        Arc::new(move |ask: &HandoffAsk<'_>| {
            seen.lock()
                .ok()?
                .push(format!("{} {}", ask.handoff.0, ask.line));
            answer.clone()
        })
    }

    fn opened(opened: bool, note: Option<&str>) -> Option<AcpHandoffResult> {
        let note = note.map(str::to_owned);
        Some(AcpHandoffResult { opened, note })
    }

    fn session(
        root: &std::path::Path,
        depth: u8,
        answer: Option<AcpHandoffResult>,
    ) -> (AgentSession, Asked) {
        let provider = Arc::new(crate::provider::ProviderStream::new(None));
        provider.queue_faux(vec![faux_assistant_message(
            vec![faux_text("seen")],
            StopReason::Stop,
        )]);
        let config = SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        };
        let session = AgentSession::new(config, provider);
        super::wire(&session, &wiring(root, depth));
        let asked = Asked::default();
        session.set_passer(Some(pane(answer, &asked)));
        (session, asked)
    }

    async fn hand_off(
        session: &AgentSession,
        root: &std::path::Path,
        rules: Option<Arc<crate::rules::RuleEngine>>,
        command: &str,
    ) -> ToolOutcome {
        let cancelled: yi_tools::CancelFlag = Arc::new(|| false);
        let bash = Arc::new(yi_tools::BashTool::default());
        let adapter = crate::ToolAdapter::new(bash, root.to_path_buf(), cancelled, None)
            .with_rules(rules)
            .with_spills(Some(root.join("spills")))
            .with_handoff(Arc::clone(&session.front.handoff));
        let args = json!({"command": command, "handoff": true});
        let args = args.as_object().cloned().unwrap_or_default();
        let signal = yi_loop::interrupt::InterruptSignal::default();
        adapter.execute("c1", args, &signal).await
    }

    fn said(outcome: &ToolOutcome) -> String {
        join_text(&outcome.result.content, "\n")
    }

    /// Dies with a script handed over instead of run, or a login run instead of handed over.
    #[test]
    fn a_script_is_run_and_a_login_waits_for_the_users_hands() -> TestResult {
        let root = crate::scratch::Scratch::new("yi-handoff-class")?;
        let context = yi_permission::CatastrophicContext::detect(&root);
        let class = |command: &str| super::capability(command, &context);
        for run in [
            "sh /tmp/wipe.sh",
            "cargo test -p yi-runtime",
            "curl -sS https://example.com && echo ok",
            "git push origin main",
            "rm -rf target",
            "echo ran",
        ] {
            assert_eq!(class(run), super::Capability::Run, "{run} is run");
        }
        for prompt in [
            "gh auth login",
            "cd /repo && vim Cargo.toml",
            "sudo brew services restart postgresql",
            "aws sso login --profile work",
            "git credential fill",
        ] {
            assert_eq!(
                class(prompt),
                super::Capability::Interactive,
                "{prompt} is a prompt"
            );
        }
        for secret in [
            "security find-generic-password -s github -w",
            "cat ~/.ssh/id_ed25519",
        ] {
            assert_eq!(
                class(secret),
                super::Capability::Secret,
                "{secret} is a secret"
            );
        }
        Ok(())
    }

    /// Dies with the command run, no `; exit`, the turn kept, or an unopened pane taken as handed.
    #[tokio::test]
    async fn a_hand_off_types_the_line_ends_the_turn_and_runs_nothing() -> TestResult {
        let root = crate::scratch::Scratch::new("yi-handoff-typed")?;
        let (session, asked) = session(&root, 0, opened(true, None));
        let command = "gh auth login";
        let outcome = hand_off(&session, &root, None, command).await;
        assert!(!outcome.is_error, "{}", said(&outcome));
        assert_eq!(outcome.result.terminate, Some(true));
        let n = outcome.result.details["handoff"]
            .as_u64()
            .ok_or("no hand-off number")?;
        let typed = asked.lock().map_err(|error| error.to_string())?.clone();
        assert_eq!(typed, [format!("{n} {command}; exit")]);
        let (session, _) = self::session(&root, 0, opened(false, Some("No terminal pane here.")));
        let refused = hand_off(&session, &root, None, "gh auth login").await;
        assert!(
            refused.is_error && said(&refused).contains("No terminal pane here."),
            "{}",
            said(&refused)
        );
        assert_ne!(refused.result.terminate, Some(true));
        Ok(())
    }

    /// Dies with a hand-off from a child, with no client, or past a rule that denies the command.
    #[tokio::test]
    async fn a_hand_off_is_refused_before_anything_is_sent() -> TestResult {
        let root = crate::scratch::Scratch::new("yi-handoff-refused")?;
        let (child, asked) = session(&root, 1, opened(true, None));
        let refused = hand_off(&child, &root, None, "gh auth login").await;
        assert!(
            refused.is_error && said(&refused).contains("child session"),
            "{}",
            said(&refused)
        );
        let (lone, _) = session(&root, 0, opened(true, None));
        lone.set_passer(None);
        let refused = hand_off(&lone, &root, None, "gh auth login").await;
        assert!(
            said(&refused).contains("no attached client can open a shell pane"),
            "{}",
            said(&refused)
        );
        let (gated, gated_asked) = session(&root, 0, opened(true, None));
        let rule = crate::rules::RuleDoc {
            name: "no-login".to_owned(),
            body: "never log in for the user".to_owned(),
            path: root.join("no-login.md"),
            needles: vec!["auth login".to_owned()],
            scope: crate::rules::RuleScope::Tool("bash".to_owned()),
            gap: crate::rules::RuleGap::Once,
            mode: crate::rules::RuleMode::Gate,
            paths: Vec::new(),
            after: 1,
        };
        let rules = Some(Arc::new(crate::rules::RuleEngine::new(vec![rule])));
        let denied = hand_off(&gated, &root, rules, "gh auth login").await;
        assert!(
            denied.is_error && said(&denied).contains("never log in for the user"),
            "{}",
            said(&denied)
        );
        for asked in [asked, gated_asked] {
            assert!(
                asked.lock().map_err(|error| error.to_string())?.is_empty(),
                "a refused hand-off was sent"
            );
        }
        Ok(())
    }

    fn wakes(session: &AgentSession) -> Vec<String> {
        fn strings(value: &Value, into: &mut Vec<String>) {
            match value {
                Value::String(text) if text.contains("<async_result handoff=") => {
                    into.push(text.clone())
                }
                Value::Array(items) => items.iter().for_each(|item| strings(item, into)),
                Value::Object(map) => map.values().for_each(|item| strings(item, into)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        strings(
            &serde_json::to_value(session.messages()).unwrap_or_default(),
            &mut found,
        );
        found
    }

    /// Dies with a secret reaching the model, a silent cut, or an end taken twice or unheld.
    #[tokio::test]
    async fn the_shells_end_wakes_the_session_on_the_redacted_tail() -> TestResult {
        let root = crate::scratch::Scratch::new("yi-handoff-done")?;
        let (session, _) = session(&root, 0, opened(true, None));
        let outcome = hand_off(&session, &root, None, "gh auth login").await;
        let n = outcome.result.details["handoff"]
            .as_u64()
            .ok_or("no hand-off number")?;
        let token = format!("ghp_{}", "A1b2C3d4".repeat(5));
        let mut rows: Vec<String> = (1..=40).map(|row| format!("row {row}")).collect();
        rows.push(format!("Logged in with token {token}"));
        let output = rows.join("\n");
        let ended = |handoff| AcpHandoffDone {
            session_id: String::new(),
            handoff,
            exit_code: Some(0),
            output: output.clone(),
        };
        done("", ended(n))?;
        let landed = async {
            while wakes(&session).is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(20), landed).await?;
        let wake = wakes(&session).concat();
        assert!(
            wake.contains(&format!("hand-off {n} ended (exit 0): gh auth login")),
            "{wake}"
        );
        assert!(
            !wake.contains(&token),
            "the secret reached the model: {wake}"
        );
        let lines: Vec<&str> = wake.lines().collect();
        assert!(
            lines.contains(&"row 2") && !lines.contains(&"row 1"),
            "{wake}"
        );
        let row = "[\u{2026} 40 of 41 lines (HANDOFF_TAIL 40); the rest: read(\"";
        let path = wake
            .split_once(row)
            .and_then(|(_, rest)| rest.split_once("\")]"))
            .map(|(path, _)| path);
        let kept = std::fs::read_to_string(path.ok_or_else(|| format!("no cut row: {wake}"))?)?;
        assert!(
            kept.lines().any(|line| line == "row 1") && kept.contains("Logged in with token"),
            "{kept}"
        );
        assert!(!kept.contains(&token), "the kept file holds the secret");
        let again = done("", ended(n)).err().map(|error| error.to_string());
        assert_eq!(again, Some(format!("no hand-off {n}")));
        let never = n.saturating_add(1000);
        assert_eq!(
            done("", ended(never)),
            Err(DoneError::Unknown { handoff: never })
        );
        Ok(())
    }
}
