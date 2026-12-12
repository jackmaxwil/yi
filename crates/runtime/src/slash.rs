//! The slash verbs the solo TUI and the ACP worker both route here.

use crate::{AgentSession, PermissionMode};

/// The verbs a host advertises; `/pr` and `/base` still answer, as pointers to `/land`.
pub const SESSION_VERBS: [&str; 18] = [
    "advisor",
    "plan",
    "goal",
    "permissions",
    "compact",
    "lanes",
    "land",
    "discard",
    "heartbeat",
    "watch",
    "todo",
    "learn",
    "queue",
    "quota",
    "plugins",
    "mcp",
    "local",
    "host",
];

pub fn split(line: &str) -> (&str, &str) {
    line.split_once(char::is_whitespace)
        .map_or((line, ""), |(head, rest)| (head, rest.trim()))
}

pub fn undo(session: &AgentSession, cwd: &std::path::Path) -> String {
    if let Err(error) = crate::ensure_idle(session) {
        return format!("/undo: {error}; stop it first");
    }
    let Some(store) = session.store() else {
        return "/undo: this session has no store to read checkpoints from".to_owned();
    };
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    match crate::undo(&store, cwd, &home) {
        ref outcome @ crate::UndoOutcome::Restored { ref changes, .. } => {
            format!("/undo: {}", crate::describe_undo(changes, outcome.scoped()))
        }
        // Scoped to this session on purpose: undoing a turn the reader never saw is not what
        // the word means. An earlier session's turns stay reachable, just not from here.
        crate::UndoOutcome::NoCheckpoint => {
            "/undo: this session has taken no turn yet — `yi undo` restores an earlier session"
                .to_owned()
        }
        crate::UndoOutcome::Failed(error) => format!("/undo failed: {error}"),
    }
}

pub fn sessions_listing(listed: &[yi_types::wire::SessionMetadata]) -> String {
    if listed.is_empty() {
        return "no sessions for this directory".to_owned();
    }
    let now = yi_session::now_ms();
    listed
        .iter()
        .map(|metadata| {
            format!(
                "{}  {:>8}  {}",
                metadata.id,
                yi_session::age_label(now.saturating_sub(metadata.created_at)),
                metadata.name.as_deref().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn run(session: &AgentSession, command: &str, args: &str) -> Option<String> {
    Some(match command {
        "quota" => crate::quota_view::verb(session, args),
        "advisor" => advisor(session, args),
        "plan" => plan(session),
        "goal" => goal(session),
        "permissions" => permissions(session, args),
        "lanes" => lane_verb(session, "lanes", args),
        "land" => lane_verb(session, "land", args),
        "pr" => lane_verb(session, "pr", args),
        "base" => lane_verb(session, "base", args),
        "discard" => lane_verb(session, "discard", args),
        "heartbeat" => heartbeat(session, args),
        "watch" => watch(session, args),
        "todo" => todo(session, args),
        "learn" => learn(session, args),
        "queue" => queue(session, args),
        "plugins" | "mcp" => match std::env::var_os("HOME") {
            Some(home) => crate::manage::verb(std::path::Path::new(&home), command, args),
            None => format!("/{command}: HOME is not set"),
        },
        "host" => crate::place::host_verb(session, args),
        "local" => match yi_tools::plugin::home() {
            Some(home) => format!("/local\n{}", crate::local::verb(&home, args)),
            None => "/local: HOME is not set".to_owned(),
        },
        _ => return None,
    })
}

/// Invariant: the verb writes nothing itself; the turn it starts follows the learn skill, which
/// writes memory and the refine queue only, never a prompt, rule or skill.
pub const LEARN: &str = "/learn: read(\"yi://skills/learn\") and follow it over this session: save what should outlive it as memory, and queue at most three refine variants, each quoting the line of this session that backs it.";

/// A follow-up, not a steer: it waits for the running turn to finish, and starts one when idle.
fn queue(session: &AgentSession, args: &str) -> String {
    let text = args.trim();
    if text.is_empty() {
        return "/queue needs the message to run next".to_owned();
    }
    if session.follow_up_message(crate::session::task(text)) {
        "/queue: queued to run after this turn".to_owned()
    } else {
        "/queue: started".to_owned()
    }
}

fn learn(session: &AgentSession, args: &str) -> String {
    let text = format!("{LEARN} {args}");
    if session.status() == crate::Status::Idle && session.prompt(&text).is_ok() {
        return "/learn: reading this session for memories and refine variants".to_owned();
    }
    session.follow_up(&text);
    "/learn: queued to run after this turn".to_owned()
}

fn todo(session: &AgentSession, args: &str) -> String {
    use crate::todo::{Op, Target, TodoError, text};
    let Some(todos) = session.todos() else {
        return "/todo: no todo list is attached to this session".to_owned();
    };
    match args {
        "" => {
            todos.resync();
            text::render(&todos.list())
        }
        "clear" => {
            todos.resync();
            let total = todos.list().progress().total;
            if total == 0 {
                return "no todos to clear".to_owned();
            }
            match todos.apply_as(
                Op::Rm {
                    target: Target::All,
                },
                None,
                "user",
            ) {
                Ok(_) => format!("cleared {total} todos"),
                Err(TodoError::Mirrored { plan }) => format!(
                    "/todo clear: the list is plan {plan}'s view and stays until the plan closes (/plan shows it)"
                ),
                Err(error) => format!("/todo clear: {error}"),
            }
        }
        _ => "/todo [clear]".to_owned(),
    }
}

fn heartbeat(session: &AgentSession, args: &str) -> String {
    let Some(service) = session.heartbeat_service() else {
        return "/heartbeat: no scheduler is attached to this session".to_owned();
    };
    service
        .run(args)
        .unwrap_or_else(|error| format!("/heartbeat: {error}"))
}

fn watch(session: &AgentSession, args: &str) -> String {
    let Some(service) = session.heartbeat_service() else {
        return "/watch: no scheduler is attached to this session".to_owned();
    };
    let now_ms = yi_session::now_ms();
    let (verb, rest) = split(args.trim());
    match verb {
        "" | "list" => {
            let jobs = service.watch_jobs();
            let refs: Vec<&yi_types::schedule::Job> = jobs.iter().collect();
            crate::schedule::watcher::render_list(&refs, now_ms)
        }
        "show" if !rest.is_empty() => {
            let jobs = service.watch_jobs();
            match jobs.iter().find(|job| job.id == rest) {
                Some(job) => crate::schedule::watcher::render_detail(job, now_ms),
                None => format!("/watch: no watcher with id {rest:?} in this session"),
            }
        }
        "check" if !rest.is_empty() => {
            let todos = session.todos();
            let checker = session.checker();
            service
                .check_watcher_now(rest, todos.as_deref(), &checker, now_ms)
                .unwrap_or_else(|error| format!("/watch: {error}"))
        }
        "cancel" if !rest.is_empty() => service
            .cancel_watcher(rest, now_ms)
            .unwrap_or_else(|error| format!("/watch: {error}")),
        _ => "/watch [list | show <id> | check <id> | cancel <id>]".to_owned(),
    }
}

/// Invariant: advice promotion has no host request behind it, so this command is
/// the only writer.
fn advisor(session: &AgentSession, args: &str) -> String {
    let Some(advisor) = session.advisor() else {
        return "/advisor: no advisor is attached to this session".to_owned();
    };
    match args.split_once(char::is_whitespace) {
        Some(("promote", id)) => match crate::advisor::promote_advice(session, id.trim()) {
            Ok(path) => format!(
                "/advisor promote {}: armed now and standing in {}",
                id.trim(),
                path.display()
            ),
            Err(error) => format!("/advisor promote: {error}"),
        },
        _ if args == "promote" => {
            "/advisor promote <advice-id> — the id is in the advisory's details".to_owned()
        }
        _ => {
            let promotable = advisor.promotable();
            let listed = if promotable.is_empty() {
                "nothing to promote yet".to_owned()
            } else {
                promotable
                    .iter()
                    .rev()
                    .take(5)
                    .map(|(id, advice)| format!("  {id}  {advice}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            format!("{}\npromotable:\n{listed}", advisor.stats())
        }
    }
}

/// Invariant: the canonical plan file has one writer; this command only renders.
fn plan(session: &AgentSession) -> String {
    use crate::plan::{CanonicalPlanError, frontier_text, summary_line};
    let Some(service) = session.plan_service() else {
        return "/plan: no plan service is attached to this session".to_owned();
    };
    match service.read_plan() {
        Err(CanonicalPlanError::NoPlanOpen { .. }) => "/plan: no plan is open".to_owned(),
        Err(error) => format!("/plan: {error}"),
        Ok(plan) => match frontier_text(&plan) {
            frontier if frontier.is_empty() => summary_line(&plan),
            frontier => format!("{}\n{frontier}", summary_line(&plan)),
        },
    }
}

/// Invariant: a goal is explicit-only (§15.1), so a keystroke may read one and
/// never create one.
fn goal(session: &AgentSession) -> String {
    let Some(service) = session.goal_service() else {
        return "/goal: no goal service is attached to this session".to_owned();
    };
    match service.get() {
        Err(error) => format!("/goal: {error}"),
        Ok(goal) => {
            let field = |key: &str| {
                goal.get(key)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            };
            let number = |key: &str| goal.get(key).and_then(serde_json::Value::as_u64);
            let budget = match (number("tokensUsed"), number("tokenBudget")) {
                (Some(used), Some(budget)) => format!(" · {used}/{budget} tokens"),
                (Some(used), None) => format!(" · {used} tokens"),
                _ => String::new(),
            };
            let check = goal
                .get("check")
                .and_then(serde_json::Value::as_str)
                .map(|check| format!("\ncheck: {check}"))
                .unwrap_or_default();
            let failure = goal
                .get("checkFailure")
                .and_then(serde_json::Value::as_str)
                .map(|tail| format!("\nlast check failure:\n{tail}"))
                .unwrap_or_default();
            format!(
                "goal [{}]{budget}\n{}{check}{failure}",
                field("status"),
                field("objective")
            )
        }
    }
}

pub fn parse_mode(text: &str) -> Result<PermissionMode, &'static str> {
    match text {
        "ask" => Ok(PermissionMode::Ask),
        "auto" => Ok(PermissionMode::Auto),
        "yolo" => Ok(PermissionMode::Yolo),
        _ => Err("ask, auto, or yolo"),
    }
}

fn permissions(session: &AgentSession, args: &str) -> String {
    let Some(broker) = session.permission_broker() else {
        return "/permissions: no permission broker is attached to this session".to_owned();
    };
    if args.is_empty() {
        let kept: String = (broker.kept_rules().iter())
            .map(|rule| format!("\nkept: {rule}"))
            .collect();
        return format!(
            "permission mode: {}{kept}",
            crate::gate::mode_label(broker.mode())
        );
    }
    match parse_mode(args) {
        Ok(mode) => {
            broker.set_mode_and_fragment(mode, session);
            format!("permission mode: {}", crate::gate::mode_label(mode))
        }
        Err(want) => format!("/permissions [{want}]"),
    }
}

pub async fn compact(session: &AgentSession, args: &str) -> String {
    let Some(compactor) = session.compactor() else {
        return "/compact: compaction is not attached to this session".to_owned();
    };
    if !args.is_empty() {
        compactor.schedule_with_instructions(Some(args.to_owned()));
    }
    if session.status() == crate::Status::Running {
        compactor.schedule();
        return if args.is_empty() {
            "compaction scheduled for the end of this turn".to_owned()
        } else {
            format!("compaction scheduled for the end of this turn · {args}")
        };
    }
    match session.compact_now().await {
        Ok(crate::compaction::CompactOutcome::Summarized) => "compacted".to_owned(),
        Ok(crate::compaction::CompactOutcome::Elided(elision)) => elision.to_string(),
        Ok(crate::compaction::CompactOutcome::Busy) => {
            "compaction already in progress; queued next".to_owned()
        }
        Ok(crate::compaction::CompactOutcome::NotApplied) => "nothing to compact".to_owned(),
        Err(error) => format!("/compact: {error}"),
    }
}

/// Two verbs: `/land` ships (and with no title, reports), `/discard` throws away.
/// `/lanes` reads the pool from a lane or the trunk; `/pr` and `/base` point at `/land`.
fn lane_verb(session: &AgentSession, verb: &str, args: &str) -> String {
    let Some(lane) = session.lane() else {
        return format!("/{verb}: not inside a git repository");
    };
    let title = args.trim().trim_matches('"');
    let result = match verb {
        "lanes" => lane.lanes(),
        "land" if title.is_empty() => lane.refresh().map(|landing| landing_line(&landing)),
        "land" => lane.land(title),
        "pr" => return "/pr: `/land` with no title shows the landing".to_owned(),
        "base" => return "/base: `/land` merges main in before it pushes".to_owned(),
        _ => lane.discard(),
    };
    match result {
        Ok(text) => text,
        Err(error) => format!("/{verb}: {error}"),
    }
}

pub fn landing_line(landing: &yi_types::lane::Landing) -> String {
    use yi_types::lane::Landing;
    match landing {
        Landing::Unlanded => "unlanded".to_owned(),
        Landing::Pushed { branch } => format!("pushed {branch}, no pull request yet"),
        Landing::Open { pr, jobs, behind } => {
            let jobs = jobs
                .iter()
                .map(|job| format!("{} {}", job.name, job.state.glyph()))
                .collect::<Vec<_>>()
                .join(" · ");
            let behind = match behind {
                0 => String::new(),
                n => format!(" · main +{n}"),
            };
            format!("PR {pr} open · {jobs}{behind}")
        }
        Landing::Merged { pr } => format!("PR {pr} merged"),
    }
}

/// `/<server>:<prompt>` fetches through the one-shot CLI and attaches the
/// fenced, untrusted prompt to this turn's request tail.
pub fn mcp_prompt(
    session: &AgentSession,
    host: &crate::subagent::SubagentHost,
    command: &str,
    args: &str,
) -> Option<String> {
    if command == "mcp" {
        return None;
    }
    let (server, name) = command.split_once(':')?;
    if !entry_ok(server) || !entry_ok(name) {
        return None;
    }
    let tokens: Vec<String> = args
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    Some(run_prompt(session, host, server, name, tokens))
}

fn entry_ok(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "-_.".contains(ch))
}

fn run_prompt(
    session: &AgentSession,
    host: &crate::subagent::SubagentHost,
    server: &str,
    name: &str,
    tokens: Vec<String>,
) -> String {
    let mut argv = vec![
        "--json".to_owned(),
        format!("@{}", yi_types::mcp::default_session_name(server)),
        "prompt".to_owned(),
        name.to_owned(),
    ];
    argv.extend(tokens.iter().cloned());
    let fetched = match host.mcp_invoke(&argv) {
        Ok(text) => text,
        Err(error) if error.contains("unknown session") => {
            if host
                .mcp_invoke(&["connect".to_owned(), server.to_owned()])
                .is_err()
            {
                let line = if tokens.is_empty() {
                    format!("/{server}:{name}")
                } else {
                    format!("/{server}:{name} {}", tokens.join(" "))
                };
                return match session.prompt(&line) {
                    Ok(()) => String::new(),
                    Err(error) => format!("prompt: {error}"),
                };
            }
            match host.mcp_invoke(&argv) {
                Ok(text) => text,
                Err(error) => return error,
            }
        }
        Err(error) => return error,
    };
    let value: serde_json::Value = match serde_json::from_str(&fetched) {
        Ok(value) => value,
        Err(error) => return format!("prompt reply: {error}"),
    };
    let (body, skipped) = yi_types::mcp::prompt_text(&value);
    let slash = if tokens.is_empty() {
        format!("/{server}:{name}")
    } else {
        format!("/{server}:{name} {}", tokens.join(" "))
    };
    if body.is_empty() {
        return if skipped.is_empty() {
            "prompt returned no text".to_owned()
        } else {
            format!("skipped: {}", skipped.join(", "))
        };
    }
    let note = if skipped.is_empty() {
        String::new()
    } else {
        format!("\nskipped: {}", skipped.join(", "))
    };
    match session.prompt_mcp(&slash, &format!("mcp:{server}"), &body) {
        Ok(()) => format!("{slash}{note}"),
        Err(error) => format!("/{server}:{name}: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use yi_ai::faux::{faux_assistant_message, faux_model, faux_text};
    use yi_types::message::StopReason;

    use crate::provider::ProviderStream;
    use crate::session::{AgentSession, SessionConfig};

    fn idle_session() -> AgentSession {
        let provider = Arc::new(ProviderStream::new(None));
        provider.queue_faux(vec![faux_assistant_message(
            vec![faux_text("taken")],
            StopReason::Stop,
        )]);
        AgentSession::new(
            SessionConfig {
                system_prompt: String::new(),
                model: faux_model(),
                thinking_level: None,
                tool_execution: yi_loop::ExecutionMode::Sequential,
            },
            provider,
        )
    }

    #[tokio::test]
    async fn queue_on_an_idle_session_starts_that_message() -> Result<(), Box<dyn std::error::Error>>
    {
        let session = idle_session();
        let said = super::run(&session, "queue", "one more thing").ok_or("queue is a verb")?;
        assert_eq!(said, "/queue: started");
        session.wait_idle().await;
        let asked = format!("{:?}", session.messages());
        assert!(asked.contains("one more thing"), "{asked}");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn queue_during_a_turn_waits_until_that_turn_ends()
    -> Result<(), Box<dyn std::error::Error>> {
        let provider = Arc::new(ProviderStream::new(None));
        let reply = |text: &str| faux_assistant_message(vec![faux_text(text)], StopReason::Stop);
        provider.queue_faux_timed(vec![
            (reply("first"), std::time::Duration::from_millis(200)),
            (reply("second"), std::time::Duration::from_millis(0)),
        ]);
        let session = AgentSession::new(
            SessionConfig {
                system_prompt: String::new(),
                model: faux_model(),
                thinking_level: None,
                tool_execution: yi_loop::ExecutionMode::Sequential,
            },
            provider,
        );
        session.prompt("start")?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while session.status() != crate::Status::Running {
            assert!(
                std::time::Instant::now() < deadline,
                "the turn never started"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let said = super::run(&session, "queue", "after this").ok_or("queue is a verb")?;
        assert_eq!(said, "/queue: queued to run after this turn");
        session.wait_idle().await;
        let asked = format!("{:?}", session.messages());
        let at = |needle: &str| {
            asked
                .find(needle)
                .ok_or(format!("{needle} missing: {asked}"))
        };
        assert!(at("first")? < at("after this")?, "{asked}");
        assert!(at("after this")? < at("second")?, "{asked}");
        Ok(())
    }

    #[tokio::test]
    async fn queue_with_no_message_starts_nothing() -> Result<(), Box<dyn std::error::Error>> {
        let session = idle_session();
        let said = super::run(&session, "queue", "  ").ok_or("queue is a verb")?;
        assert_eq!(said, "/queue needs the message to run next");
        assert!(
            !format!("{:?}", session.messages()).contains("one more thing"),
            "{:?}",
            session.messages()
        );
        assert_eq!(session.status(), crate::Status::Idle);
        Ok(())
    }

    fn compactable_session(provider: Arc<ProviderStream>, keep_recent_tokens: u64) -> AgentSession {
        let mut session = AgentSession::new(
            SessionConfig {
                system_prompt: String::new(),
                model: faux_model(),
                thinking_level: None,
                tool_execution: yi_loop::ExecutionMode::Sequential,
            },
            provider,
        );
        session.enable_compaction_with(yi_context::Settings {
            enabled: true,
            reserve_tokens: yi_context::Tokens(16_384),
            keep_recent_tokens: yi_context::Tokens(keep_recent_tokens),
            ..yi_context::Settings::default()
        });
        session
    }

    #[tokio::test]
    async fn compact_on_an_idle_session_compacts_immediately()
    -> Result<(), Box<dyn std::error::Error>> {
        let provider = Arc::new(ProviderStream::new(None));
        provider.queue_faux(vec![
            faux_assistant_message(vec![faux_text(&"x".repeat(400))], StopReason::Stop),
            faux_assistant_message(vec![faux_text("## Goal\nCompacted now")], StopReason::Stop),
        ]);
        let session = compactable_session(provider, 10);
        session.prompt("first turn with enough content to trigger compaction")?;
        session.wait_idle().await;

        let said = super::compact(&session, "keep the API details").await;
        assert_eq!(said, "compacted");
        assert!(matches!(
            session.messages().first(),
            Some(yi_types::message::AgentMessage::CompactionSummary { summary, .. })
                if summary.contains("Compacted now")
        ));
        assert!(
            !session.compactor().ok_or("missing compactor")?.scheduled(),
            "an applied /compact must not leave compaction scheduled"
        );
        Ok(())
    }

    #[tokio::test]
    async fn compact_with_nothing_to_compact_does_not_schedule()
    -> Result<(), Box<dyn std::error::Error>> {
        let provider = Arc::new(ProviderStream::new(None));
        let session = compactable_session(provider, 20_000);
        let said = super::compact(&session, "").await;
        assert_eq!(said, "nothing to compact");
        assert!(
            !session.compactor().ok_or("missing compactor")?.scheduled(),
            "nothing to compact must not stay scheduled"
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn compact_during_a_turn_schedules_for_turn_end() -> Result<(), Box<dyn std::error::Error>>
    {
        let provider = Arc::new(ProviderStream::new(None));
        let reply = |text: &str| faux_assistant_message(vec![faux_text(text)], StopReason::Stop);
        provider.queue_faux_timed(vec![(
            reply("working"),
            std::time::Duration::from_millis(200),
        )]);
        let session = compactable_session(provider, 20_000);
        session.prompt("start")?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while session.status() != crate::Status::Running {
            assert!(
                std::time::Instant::now() < deadline,
                "the turn never started"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let said = super::compact(&session, "focus on errors").await;
        assert_eq!(
            said,
            "compaction scheduled for the end of this turn · focus on errors"
        );
        assert!(session.compactor().ok_or("missing compactor")?.scheduled());
        session.wait_idle().await;
        Ok(())
    }
}
