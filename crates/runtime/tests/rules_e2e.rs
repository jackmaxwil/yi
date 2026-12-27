use crate::scratch;
use scratch::Scratch;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use yi_runtime::goal::DeliverFn;
use yi_runtime::rules::{
    RuleDoc, RuleEngine, RuleGap, RuleMode, RuleScope, discover, discover_armed,
};
use yi_types::event::AgentEvent;
use yi_types::message::{AgentMessage, Content, StopReason, Usage, UserContent};
use yi_types::schedule::DeliveryMode;

type TestResult = Result<(), Box<dyn Error>>;

fn scratch(label: &str) -> Result<(Scratch, PathBuf, PathBuf), Box<dyn Error>> {
    let base = Scratch::new(&format!("yi-rules-{label}"))?;
    let home = base.join("home");
    let cwd = base.join("cwd");
    std::fs::create_dir_all(home.join(".yi/rules"))?;
    std::fs::create_dir_all(cwd.join(".yi/rules"))?;
    Ok((base, home, cwd))
}

#[test]
fn discovery_parses_shadows_and_names_skips() -> TestResult {
    let (_base, home, cwd) = scratch("discover")?;
    std::fs::write(
        home.join(".yi/rules/no-leak.md"),
        "---\ntrigger: Box::leak\nscope: tool:edit\nmode: gate\ngap: 3\n---\nNever leak; use Arc.\n",
    )?;
    std::fs::write(
        home.join(".yi/rules/shadowed.md"),
        "---\ntrigger: global-needle\n---\nglobal body\n",
    )?;
    std::fs::write(
        cwd.join(".yi/rules/shadowed.md"),
        "---\ntrigger: project-needle\n---\nproject body\n",
    )?;
    std::fs::write(cwd.join(".yi/rules/broken.md"), "no frontmatter at all\n")?;
    std::fs::write(
        cwd.join(".yi/rules/gate-on-text.md"),
        "---\ntrigger: x\nscope: text\nmode: gate\n---\nbody\n",
    )?;

    let set = discover(&cwd, &home);
    assert_eq!(set.rules.len(), 2, "no-leak + shadowed");
    let leak = set
        .rules
        .iter()
        .find(|rule| rule.name == "no-leak")
        .ok_or("no-leak missing")?;
    assert_eq!(leak.scope, RuleScope::Tool("edit".to_owned()));
    assert_eq!(leak.gap, RuleGap::AfterTurns(3));
    assert_eq!(leak.mode, RuleMode::Gate);
    assert_eq!(leak.body, "Never leak; use Arc.");

    let shadowed = set
        .rules
        .iter()
        .find(|rule| rule.name == "shadowed")
        .ok_or("shadowed missing")?;
    assert_eq!(shadowed.body, "project body", "project shadows global");

    assert_eq!(
        set.warnings.len(),
        2,
        "broken + gate-on-text are named skips"
    );
    assert!(
        set.warnings
            .iter()
            .any(|warning| warning.contains("broken.md"))
    );
    assert!(
        set.warnings
            .iter()
            .any(|warning| warning.contains("gate-on-text.md")
                && warning.contains("cannot be denied"))
    );
    Ok(())
}

fn rule(name: &str, needle: &str, scope: RuleScope, gap: RuleGap, mode: RuleMode) -> RuleDoc {
    RuleDoc {
        name: name.to_owned(),
        body: format!("{name} body: the user's own words."),
        path: PathBuf::from(format!("/rules/{name}.md")),
        needles: vec![needle.to_owned()],
        scope,
        gap,
        mode,
        paths: Vec::new(),
        after: 1,
    }
}

fn engine_with_sink(rules: Vec<RuleDoc>) -> (Arc<RuleEngine>, Arc<Mutex<Vec<String>>>) {
    let engine = Arc::new(RuleEngine::new(rules));
    let delivered: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&delivered);
    let deliver: DeliverFn = Arc::new(move |message, _mode: DeliveryMode| {
        if let AgentMessage::Custom {
            custom_type,
            content: UserContent::Text(text),
            ..
        } = message
            && custom_type == "reminder"
            && let Ok(mut queue) = sink.lock()
        {
            queue.push(text);
        }
    });
    engine.set_deliver(deliver);
    (engine, delivered)
}

pub(crate) fn assistant_saying(text: &str) -> AgentEvent {
    AgentEvent::MessageEnd {
        message: AgentMessage::Assistant {
            content: vec![Content::Text {
                text: text.to_owned(),
                text_signature: None,
            }],
            api: "faux".to_owned(),
            provider: "faux".to_owned(),
            model: "faux-1".to_owned(),
            response_model: None,
            response_id: None,
            diagnostics: None,
            usage: Usage::zero(),
            stop_reason: StopReason::Stop,
            raw_stop_reason: None,
            end_turn: None,
            deferred: None,
            error_message: None,
            timestamp: 0,
        },
    }
}

fn typed(text: &str) -> AgentMessage {
    AgentMessage::user_input(UserContent::Text(text.to_owned()), 0)
}

fn pointer_texts(messages: &[AgentMessage]) -> Vec<String> {
    messages
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Custom {
                custom_type,
                content: UserContent::Text(text),
                ..
            } if custom_type == "reminder" => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn gate_denies_once_with_the_body_then_lets_the_informed_retry_through() -> TestResult {
    let (engine, _delivered) = engine_with_sink(vec![rule(
        "no-leak",
        "Box::leak",
        RuleScope::AnyTool,
        RuleGap::Once,
        RuleMode::Gate,
    )]);
    let denial = engine
        .check_tool("edit", r#"{"patch":"let x = Box::leak(y);"}"#)
        .ok_or("first match must deny")?;
    assert!(
        denial.contains("no-leak body") && denial.contains("/rules/no-leak.md"),
        "denial carries the rule body and source as evidence: {denial}"
    );
    assert!(
        engine
            .check_tool("edit", r#"{"patch":"still Box::leak here"}"#)
            .is_none(),
        "once-gap: the informed retry proceeds"
    );
    Ok(())
}

#[test]
fn gate_with_turn_gap_rearms_after_the_gap() -> TestResult {
    let (engine, _delivered) = engine_with_sink(vec![rule(
        "no-force-push",
        "push --force",
        RuleScope::Tool("bash".to_owned()),
        RuleGap::AfterTurns(2),
        RuleMode::Gate,
    )]);
    assert!(
        engine
            .check_tool("bash", r#"{"command":"git push --force"}"#)
            .is_some()
    );
    assert!(
        engine
            .check_tool("bash", r#"{"command":"git push --force"}"#)
            .is_none(),
        "inside the gap"
    );
    engine.observe(&assistant_saying("turn one"));
    engine.observe(&assistant_saying("turn two"));
    assert!(
        engine
            .check_tool("bash", r#"{"command":"git push --force"}"#)
            .is_some(),
        "the gap elapsed in completed turns; the gate re-arms"
    );
    assert!(
        engine
            .check_tool("edit", r#"{"patch":"git push --force"}"#)
            .is_none(),
        "tool scope binds: an edit never matches a bash-scoped rule"
    );
    Ok(())
}

#[test]
fn prose_reminder_fires_verbatim_once_and_gap_rearms() -> TestResult {
    let (engine, delivered) = engine_with_sink(vec![rule(
        "no-mock-claims",
        "tests pass",
        RuleScope::Text,
        RuleGap::AfterTurns(2),
        RuleMode::Remind,
    )]);
    engine.observe(&assistant_saying("All tests pass, done."));
    engine.observe(&assistant_saying("Again: tests pass."));
    {
        let queue = delivered.lock().map_err(|_| "lock")?;
        assert_eq!(queue.len(), 1, "gap holds inside the window");
        assert!(
            queue[0].contains("no-mock-claims body"),
            "the reminder is the rule body verbatim: {}",
            queue[0]
        );
    }
    engine.observe(&assistant_saying("quiet turn"));
    engine.observe(&assistant_saying("tests pass once more"));
    let queue = delivered.lock().map_err(|_| "lock")?;
    assert_eq!(queue.len(), 2, "the gap elapsed; the rule re-arms");
    Ok(())
}

#[test]
fn tool_scoped_reminder_delivers_at_the_gate_without_denying() -> TestResult {
    let (engine, delivered) = engine_with_sink(vec![rule(
        "prefer-rg",
        "grep -r",
        RuleScope::Tool("bash".to_owned()),
        RuleGap::Once,
        RuleMode::Remind,
    )]);
    assert!(
        engine
            .check_tool("bash", r#"{"command":"grep -r foo ."}"#)
            .is_none(),
        "remind never denies"
    );
    let queue = delivered.lock().map_err(|_| "lock")?;
    assert_eq!(queue.len(), 1);
    assert!(queue[0].contains("prefer-rg body"));
    Ok(())
}

#[test]
fn a_once_reminder_rearms_after_compaction() -> TestResult {
    let (engine, delivered) = engine_with_sink(vec![rule(
        "prefer-rg",
        "grep -r",
        RuleScope::Tool("bash".to_owned()),
        RuleGap::Once,
        RuleMode::Remind,
    )]);
    assert!(
        engine
            .check_tool("bash", r#"{"command":"grep -r foo ."}"#)
            .is_none()
    );
    assert_eq!(delivered.lock().map_err(|_| "lock")?.len(), 1);
    engine.check_tool("bash", r#"{"command":"grep -r foo ."}"#);
    assert_eq!(
        delivered.lock().map_err(|_| "lock")?.len(),
        1,
        "gap: once stays spent until compaction"
    );
    engine.rearm();
    assert!(
        engine
            .check_tool("bash", r#"{"command":"grep -r foo ."}"#)
            .is_none()
    );
    assert_eq!(
        delivered.lock().map_err(|_| "lock")?.len(),
        2,
        "after rearm the same needle must remind again"
    );
    Ok(())
}

#[tokio::test]
async fn gate_rule_denies_through_the_real_adapter_before_execution() -> TestResult {
    use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
    use yi_loop::ExecutionMode;
    use yi_runtime::{AgentSession, ProviderStream, SessionConfig};
    use yi_types::model::{Model, ModelCost};

    let model = Model {
        id: "faux-1".to_owned(),
        name: "Faux".to_owned(),
        api: "faux".to_owned(),
        provider: "faux".to_owned(),
        base_url: "http://localhost:0".to_owned(),
        reasoning: false,
        input: vec!["text".to_owned()],
        cost: ModelCost::free(),
        context_window: 128_000,
        max_tokens: 16_384,
        compat: None,
        thinking_level_map: None,
        headers: None,
        read_timeout_secs: None,
    };
    let provider = Arc::new(ProviderStream::new(None));
    let mut call_args = serde_json::Map::new();
    let dir = Scratch::new("yi-rule-gate")?;
    let marker = dir.join("touched");
    call_args.insert(
        "command".to_owned(),
        serde_json::json!(format!("git push --force && touch {}", marker.display())),
    );
    provider.queue_faux(vec![
        faux_assistant_message(
            vec![faux_tool_call("call-1", "bash", call_args)],
            StopReason::ToolUse,
        ),
        faux_assistant_message(vec![faux_text("done")], StopReason::Stop),
    ]);
    let mut session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model,
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        provider,
    );
    session.set_rules_engine(Arc::new(RuleEngine::new(vec![rule(
        "no-force-push",
        "push --force",
        RuleScope::Tool("bash".to_owned()),
        RuleGap::Once,
        RuleMode::Gate,
    )])));
    session.use_tools(yi_tools::builtin_tools(), std::env::temp_dir(), None);
    let mut events = session.subscribe();
    session.prompt("push it")?;
    session.wait_idle().await;
    let mut denial = None;
    while let Ok(event) = events.try_recv() {
        if let AgentEvent::ToolExecutionEnd {
            result, is_error, ..
        } = event
        {
            assert!(is_error, "the gate must deny");
            denial = Some(
                result
                    .content
                    .iter()
                    .map(|content| match content {
                        Content::Text { text, .. } => text.clone(),
                        _ => String::new(),
                    })
                    .collect::<String>(),
            );
        }
    }
    let denial = denial.ok_or("no tool result observed")?;
    assert!(
        denial.contains("Denied by rule `no-force-push`") && denial.contains("no-force-push body"),
        "{denial}"
    );
    assert!(
        !marker.exists(),
        "the command must never have executed: the gate sits before the spawn"
    );
    Ok(())
}

#[test]
fn result_scope_fires_on_the_output_not_the_args() -> TestResult {
    let (engine, delivered) = engine_with_sink(vec![rule(
        "borrowck",
        "E0502",
        RuleScope::Result,
        RuleGap::Once,
        RuleMode::Remind,
    )]);
    assert!(
        engine
            .check_tool("bash", r#"{"command":"cargo test","path":"src/lib.rs"}"#)
            .is_none()
    );
    assert!(
        delivered.lock().map_err(|_| "lock")?.is_empty(),
        "args never carry the rustc code"
    );
    engine.check_result(
        "bash",
        r#"{"command":"cargo test","path":"src/lib.rs"}"#,
        "error[E0502]: cannot borrow `x` as mutable",
        true,
    );
    let queue = delivered.lock().map_err(|_| "lock")?;
    assert_eq!(queue.len(), 1);
    assert!(queue[0].contains("borrowck body"), "{}", queue[0]);
    Ok(())
}

#[test]
fn error_scope_skips_a_clean_result() -> TestResult {
    let (engine, delivered) = engine_with_sink(vec![rule(
        "borrowck",
        "E0502",
        RuleScope::Error,
        RuleGap::Once,
        RuleMode::Remind,
    )]);
    engine.check_result(
        "bash",
        "{}",
        "error[E0502]: mentioned in a passing log",
        false,
    );
    assert!(delivered.lock().map_err(|_| "lock")?.is_empty());
    engine.check_result("bash", "{}", "error[E0502]: cannot borrow", true);
    assert_eq!(delivered.lock().map_err(|_| "lock")?.len(), 1);
    Ok(())
}

#[test]
fn paths_and_the_needle() -> TestResult {
    let mut rust = rule(
        "borrowck",
        "E0502",
        RuleScope::Result,
        RuleGap::Once,
        RuleMode::Remind,
    );
    rust.paths = vec![yi_permission::PathGlob::new("**/*.rs")?];
    let (engine, delivered) = engine_with_sink(vec![rust]);
    engine.check_result(
        "read",
        r#"{"path":"notes.md"}"#,
        "error[E0502]: cannot borrow",
        true,
    );
    assert!(
        delivered.lock().map_err(|_| "lock")?.is_empty(),
        "wrong path"
    );
    engine.check_result(
        "read",
        r#"{"path":"src/borrow.rs"}"#,
        "error[E0502]: cannot borrow",
        true,
    );
    assert_eq!(delivered.lock().map_err(|_| "lock")?.len(), 1);
    Ok(())
}

#[test]
fn after_three_escalates_a_gate() -> TestResult {
    let mut doc = rule(
        "no-leak",
        "Box::leak",
        RuleScope::AnyTool,
        RuleGap::Once,
        RuleMode::Gate,
    );
    doc.after = 3;
    let (engine, _delivered) = engine_with_sink(vec![doc]);
    let args = r#"{"patch":"let x = Box::leak(y);"}"#;
    assert!(engine.check_tool("edit", args).is_none());
    assert!(engine.check_tool("edit", args).is_none());
    assert!(
        engine.check_tool("edit", args).is_some(),
        "third identical evidence denies"
    );
    Ok(())
}

#[test]
fn evidence_latch_is_per_path() -> TestResult {
    let (engine, delivered) = engine_with_sink(vec![rule(
        "borrowck",
        "E0502",
        RuleScope::Result,
        RuleGap::Once,
        RuleMode::Remind,
    )]);
    engine.check_result(
        "bash",
        r#"{"path":"a.rs"}"#,
        "error[E0502]: cannot borrow",
        true,
    );
    engine.check_result(
        "bash",
        r#"{"path":"a.rs"}"#,
        "error[E0502]: cannot borrow",
        true,
    );
    engine.check_result(
        "bash",
        r#"{"path":"b.rs"}"#,
        "error[E0502]: cannot borrow",
        true,
    );
    assert_eq!(
        delivered.lock().map_err(|_| "lock")?.len(),
        2,
        "same path latches; a new path is new evidence"
    );
    Ok(())
}

#[test]
fn skill_pointer_is_one_line_and_a_read_spends_it() -> TestResult {
    let (engine, _delivered) = engine_with_sink(vec![skill(
        "rust-borrowck",
        "E0502",
        RuleScope::Text,
        RuleGap::Once,
    )]);
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("fix error[E0502]: cannot borrow"))),
        ["Relevant: yi://skills/rust-borrowck (matched \"E0502\")"]
    );
    engine.rearm();
    engine.check_result(
        "read",
        r#"{"path":"/tmp/.yi/skills/rust-borrowck/SKILL.md"}"#,
        "body",
        false,
    );
    assert!(
        engine.observe_user(&typed("still error[E0502]")).is_empty(),
        "a read of the skill file spends the pointer"
    );
    Ok(())
}

/// The log leg of `skill_already_loaded` matches the whole address: a read of
/// `yi://skills/har-api` must not spend the pointer for `yi://skills/har`.
#[test]
fn a_log_read_of_an_extending_skill_name_spends_only_its_own_pointer() -> TestResult {
    let (engine, _delivered) =
        engine_with_sink(vec![skill("har", "unwrap", RuleScope::Text, RuleGap::Once)]);
    let log = Arc::new(yi_runtime::fetch::FetchLog::new());
    let longer: yi_types::url::Url = "yi://skills/har-api".parse()?;
    log.record(
        &longer,
        yi_runtime::fetch::FetchRecord {
            url: longer.to_string(),
            hash: "deadbeef".to_owned(),
            served_by: "test".to_owned(),
        },
    );
    engine.set_fetch(Arc::clone(&log));
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("unwrap this"))),
        ["Relevant: yi://skills/har (matched \"unwrap\")"],
        "a read of the longer skill must not spend the shorter one's pointer"
    );
    engine.rearm();
    let exact: yi_types::url::Url = "yi://skills/har".parse()?;
    log.record(
        &exact,
        yi_runtime::fetch::FetchRecord {
            url: exact.to_string(),
            hash: "deadbeef".to_owned(),
            served_by: "test".to_owned(),
        },
    );
    assert!(
        engine.observe_user(&typed("unwrap again")).is_empty(),
        "a read of the exact address does spend it"
    );
    Ok(())
}

fn skill(name: &str, needle: &str, scope: RuleScope, gap: RuleGap) -> RuleDoc {
    let mut doc = rule(name, needle, scope, gap, RuleMode::Remind);
    doc.body = format!("yi://skills/{name}");
    doc
}

#[test]
fn tool_output_points_to_no_skill_but_a_pasted_failure_does() -> TestResult {
    let (engine, delivered) = engine_with_sink(vec![skill(
        "debug",
        "FAILED",
        RuleScope::Result,
        RuleGap::Once,
    )]);
    engine.check_result(
        "bash",
        "{}",
        "test result: FAILED. 1 passed; 1 failed",
        false,
    );
    let seen = delivered.lock().map_err(|_| "lock")?.clone();
    assert!(
        seen.is_empty(),
        "a tool's output is not a request: {seen:?}"
    );
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("the suite says test result: FAILED"))),
        ["Relevant: yi://skills/debug (matched \"FAILED\")"]
    );
    Ok(())
}

/// #587: a probe session was pointed at skills by its own "verified" and `cargo nextest`.
#[test]
fn the_agents_own_words_point_to_no_skill_but_a_typed_request_does() -> TestResult {
    let (engine, delivered) = engine_with_sink(vec![
        skill(
            "verify",
            "verified",
            RuleScope::Text,
            RuleGap::AfterTurns(1),
        ),
        skill(
            "gate",
            "cargo nextest",
            RuleScope::Tool("bash".to_owned()),
            RuleGap::Once,
        ),
        skill("review", "verify the goal", RuleScope::Text, RuleGap::Once),
    ]);
    assert!(engine.check_tool("edit", r#"{"patch":"x"}"#).is_none());
    engine.observe(&assistant_saying("verified: the change holds"));
    let command = r#"{"command":"cargo nextest run -p yi-runtime"}"#;
    assert!(engine.check_tool("bash", command).is_none());
    engine.check_result("bash", command, "cargo nextest: 12 passed", false);
    engine.observe(&assistant_saying("next I verify the goal"));
    let seen = delivered.lock().map_err(|_| "lock")?.clone();
    assert!(
        seen.is_empty(),
        "prose, a command and its output are the agent's own words: {seen:?}"
    );
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("verify the goal"))),
        [
            "Relevant: yi://skills/review (matched \"verify the goal\")",
            "Relevant: yi://skills/verify (matched \"verified\")",
        ]
    );
    Ok(())
}

#[test]
fn only_a_message_the_user_typed_points_to_a_skill() -> TestResult {
    let (engine, _delivered) = engine_with_sink(vec![skill(
        "review",
        "verify the goal",
        RuleScope::Text,
        RuleGap::AfterTurns(1),
    )]);
    // A child's prompt and a reviewer's prompt are user-role messages a parent or the host wrote.
    let delegated = AgentMessage::task("verify the goal", 0);
    assert!(engine.observe_user(&delegated).is_empty());
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("Verify the goal"))),
        ["Relevant: yi://skills/review (matched \"verify the goal\")"],
        "a capital at the start of a sentence is the same request"
    );
    Ok(())
}

#[test]
fn a_typed_dollar_name_skips_the_latch_and_a_needle_does_not() -> TestResult {
    let mut review = skill("review", "verify the goal", RuleScope::Text, RuleGap::Once);
    review.needles.push("$review".to_owned());
    let (engine, _delivered) = engine_with_sink(vec![review]);
    let first = engine.observe_user(&typed("verify the goal"));
    let again = engine.observe_user(&typed("verify the goal"));
    assert_eq!(
        (first.len(), again.len()),
        (1, 0),
        "a needle fires once a gap"
    );
    for _ in 0..2 {
        assert_eq!(
            pointer_texts(&engine.observe_user(&typed("$review before you finish"))),
            ["Relevant: yi://skills/review (matched \"$review\")"],
            "typing the name is an explicit request, every time"
        );
    }
    Ok(())
}

#[test]
fn skill_trigger_compiles_when_the_user_did_not_claim_the_name() -> TestResult {
    let (_base, home, cwd) = scratch("skill-rule")?;
    std::fs::create_dir_all(cwd.join(".yi/skills/rust-borrowck"))?;
    std::fs::write(
        cwd.join(".yi/skills/rust-borrowck/SKILL.md"),
        "---\nname: rust-borrowck\ntrigger: E0502\nscope: error\n---\nHow to fix borrows.\n",
    )?;
    let set = discover_armed(&cwd, &home);
    let rule = set
        .rules
        .iter()
        .find(|rule| rule.name == "rust-borrowck")
        .ok_or("skill did not compile")?;
    assert_eq!(rule.body, "yi://skills/rust-borrowck");
    assert_eq!(
        rule.scope,
        RuleScope::Text,
        "a skill trigger reads what the user types"
    );
    assert!(
        set.warnings.is_empty(),
        "a dropped scope still points, so it costs the model no notice: {:?}",
        set.warnings
    );
    Ok(())
}

#[test]
fn a_skill_never_denies_and_says_so() -> TestResult {
    let (_base, home, cwd) = scratch("skill-gate")?;
    std::fs::create_dir_all(cwd.join(".yi/skills/guard"))?;
    std::fs::write(
        cwd.join(".yi/skills/guard/SKILL.md"),
        "---\nname: guard\ntrigger: rm -rf\nscope: tool:bash\nmode: gate\npaths: src/**\n---\nBody.\n",
    )?;
    let set = discover_armed(&cwd, &home);
    assert_eq!(set.warnings.len(), 1, "{:?}", set.warnings);
    assert!(
        set.warnings
            .iter()
            .all(|warning| warning.contains("guard/SKILL.md")
                && warning.contains("`mode: gate` ignored")
                && warning.contains(".yi/rules")),
        "{:?}",
        set.warnings
    );
    let engine = RuleEngine::new(set.rules);
    assert!(
        engine
            .check_tool("bash", r#"{"command":"rm -rf build","path":"src/x"}"#)
            .is_none(),
        "a skill is a pointer, never a deny"
    );
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("rm -rf build first"))),
        ["Relevant: yi://skills/guard (matched \"rm -rf\")"]
    );
    Ok(())
}

/// The D54 fire-lane corpus (`evals/fixtures/rules/lanes.jsonl`) run through the
/// real engine. The Python beside it scores the labels; this scores the matcher,
/// so a recall claim can never again be moved by editing a model of the engine.
#[test]
fn the_lane_fixture_runs_through_the_engine() -> TestResult {
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evals/fixtures/rules/lanes.jsonl");
    let corpus = std::fs::read_to_string(&fixture)?;
    let mut should = 0;
    let mut comment_fp = 0;
    let mut args_fp = 0;
    for line in corpus.lines().filter(|line| !line.trim().is_empty()) {
        let row: serde_json::Value = serde_json::from_str(line)?;
        let lane = row["lane"].as_str().ok_or("row has no lane")?;
        let haystack = row["haystack"].as_str().ok_or("row has no haystack")?;
        let needle = row["needle"].as_str().unwrap_or("E0502");
        let is_error = row["is_error"].as_bool().unwrap_or(false);
        let scope = match lane {
            "args" => RuleScope::AnyTool,
            "result" => RuleScope::Result,
            "error" => RuleScope::Error,
            "text" => RuleScope::Text,
            other => return Err(format!("unknown lane `{other}`").into()),
        };
        // A fresh engine per row: the latch is state, and rows are independent.
        let (engine, delivered) = engine_with_sink(vec![rule(
            "lane",
            needle,
            scope,
            RuleGap::Once,
            RuleMode::Remind,
        )]);
        match lane {
            "args" => {
                let _ = engine.check_tool("edit", haystack);
            }
            "result" => engine.check_result("bash", "{}", haystack, false),
            "error" => engine.check_result("bash", "{}", haystack, is_error),
            _ => engine.observe(&assistant_saying(haystack)),
        }
        let fired = delivered.lock().map_err(|_| "lock")?.len();
        if row["label"] == "should" {
            assert_eq!(fired, 1, "a should-fire row went silent: {line}");
            should += 1;
        } else if lane == "text" {
            comment_fp += fired;
        } else if lane == "args" {
            args_fp += fired;
        } else {
            assert_eq!(fired, 0, "a should-not row fired: {line}");
        }
    }
    assert_eq!(should, 2, "the corpus's should-fire rows");
    // The fixture's own notes: a literal substring cannot tell a needle in a
    // comment from one in an error. Pinned honestly rather than papered over.
    assert_eq!(comment_fp, 2, "the known text-lane comment false positives");
    assert_eq!(args_fp, 1, "the patch-comment coincidence in the args lane");
    Ok(())
}

#[test]
fn three_user_rules_all_deliver_in_one_scan() -> TestResult {
    let rules = ["no-leak", "prefer-arc", "read-the-drop"]
        .into_iter()
        .map(|name| {
            rule(
                name,
                "Box::leak",
                RuleScope::AnyTool,
                RuleGap::Once,
                RuleMode::Remind,
            )
        })
        .collect();
    let (engine, delivered) = engine_with_sink(rules);
    assert!(
        engine
            .check_tool("edit", r#"{"patch":"let x = Box::leak(y);"}"#)
            .is_none()
    );
    assert_eq!(
        delivered.lock().map_err(|_| "lock")?.len(),
        3,
        "the cap is for yi://skills/ pointers; a user's own words are never dropped"
    );
    Ok(())
}

#[test]
fn the_cap_names_the_skill_it_dropped_and_leaves_it_armed() -> TestResult {
    let pointers = ["alpha", "beta", "gamma"]
        .into_iter()
        .map(|name| skill(name, "E0502", RuleScope::Text, RuleGap::Once))
        .collect();
    let (engine, _delivered) = engine_with_sink(pointers);
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("error[E0502] three ways"))),
        [
            "Relevant: yi://skills/alpha (matched \"E0502\")",
            "Relevant: yi://skills/beta (matched \"E0502\") [+1 past the cap of 2: yi://skills/gamma]",
        ]
    );
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("error[E0502] again"))),
        ["Relevant: yi://skills/gamma (matched \"E0502\")"],
        "the dropped pointer was never latched"
    );
    Ok(())
}

#[test]
fn after_three_counts_one_needle_through_a_changing_result() -> TestResult {
    let mut doc = rule(
        "borrowck",
        "E0502",
        RuleScope::Result,
        RuleGap::Once,
        RuleMode::Remind,
    );
    doc.after = 3;
    let (engine, delivered) = engine_with_sink(vec![doc]);
    let args = r#"{"path":"src/borrow.rs"}"#;
    let body = "error[E0502]: cannot borrow `x` as mutable";
    engine.check_result("bash", args, &format!("Compiling yi v0.1.0\n{body}"), false);
    engine.check_result("bash", args, &format!("Checking yi v0.1.0\n{body}"), false);
    assert!(
        delivered.lock().map_err(|_| "lock")?.is_empty(),
        "two sightings are under the threshold"
    );
    engine.check_result("bash", args, &format!("Building yi v0.1.0\n{body}"), false);
    assert_eq!(
        delivered.lock().map_err(|_| "lock")?.len(),
        1,
        "needle and path are the evidence; the lines above them are not"
    );
    Ok(())
}

#[test]
fn a_dollar_name_in_the_prompt_points_at_the_skill_with_or_without_a_trigger() -> TestResult {
    let (_base, home, cwd) = scratch("skill-mention")?;
    std::fs::create_dir_all(cwd.join(".yi/skills/assess"))?;
    std::fs::create_dir_all(cwd.join(".yi/skills/quiet"))?;
    std::fs::write(
        cwd.join(".yi/skills/assess/SKILL.md"),
        "---\nname: assess\ntrigger: rate it\nscope: text\n---\nHow to assess.\n",
    )?;
    std::fs::write(
        cwd.join(".yi/skills/quiet/SKILL.md"),
        "---\nname: quiet\ndescription: No trigger at all.\n---\nBody.\n",
    )?;
    let set = discover_armed(&cwd, &home);
    let assess = set
        .rules
        .iter()
        .find(|rule| rule.name == "assess")
        .ok_or("assess did not compile")?;
    assert_eq!(assess.needles, ["rate it", "$assess"]);
    let quiet = set
        .rules
        .iter()
        .find(|rule| rule.name == "quiet")
        .ok_or("a skill without a trigger still answers to its name")?;
    assert_eq!(quiet.needles, vec!["$quiet".to_owned()]);
    assert_eq!(quiet.scope, RuleScope::Text);
    assert_eq!(quiet.body, "yi://skills/quiet");
    let engine = RuleEngine::new(set.rules);
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("$quiet then $assess"))),
        [
            "Relevant: yi://skills/assess (matched \"$assess\")",
            "Relevant: yi://skills/quiet (matched \"$quiet\")",
        ]
    );
    Ok(())
}

/// Dies with `$har-api` also pointing at `har`, or re-pointing at a latched `har`: a name that
/// prefixes another is its own mention only where the typed name ends. A `$` trigger that is not
/// a name still matches as written.
#[test]
fn a_typed_name_does_not_also_name_its_prefix() -> TestResult {
    let mut har = skill("har", "unwrap", RuleScope::Text, RuleGap::Once);
    har.needles.push("$har".to_owned());
    let mut api = skill("har-api", "never typed", RuleScope::Text, RuleGap::Once);
    api.needles.push("$har-api".to_owned());
    let npm = skill("npm", "$ npm i", RuleScope::Text, RuleGap::Once);
    let (engine, _delivered) = engine_with_sink(vec![har, api, npm]);
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("fix this with $har-api"))),
        ["Relevant: yi://skills/har-api (matched \"$har-api\")"]
    );
    assert_eq!(engine.observe_user(&typed("unwrap this")).len(), 1);
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("unwrap with $har-api"))),
        ["Relevant: yi://skills/har-api (matched \"$har-api\")"]
    );
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("now $har."))),
        ["Relevant: yi://skills/har (matched \"$har\")"]
    );
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("`$ npm install` fails"))),
        ["Relevant: yi://skills/npm (matched \"$ npm i\")"]
    );
    Ok(())
}

fn write_skill(root: &Path, name: &str, source: &str) -> std::io::Result<()> {
    let directory = root.join(name);
    std::fs::create_dir_all(&directory)?;
    std::fs::write(directory.join("SKILL.md"), source)
}

fn skill_notes(messages: &[AgentMessage]) -> Vec<String> {
    messages
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Custom {
                custom_type,
                content: UserContent::Text(text),
                ..
            } if custom_type == "skill" => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn routed(
    cwd: &Path,
    home: &Path,
    routing: yi_types::config::SkillRouting,
    deny_read: Vec<PathBuf>,
) -> Arc<RuleEngine> {
    let (engine, _) = engine_with_sink(discover_armed(cwd, home).rules);
    engine.configure_skills(cwd, home, routing, deny_read);
    engine
}

#[test]
fn preview_loads_an_explicit_bundled_skill_body() -> TestResult {
    let (_root, home, cwd) = scratch("preview-explicit")?;
    let manifest =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/yi/search/SKILL.md");
    let source = std::fs::read_to_string(manifest)?;
    write_skill(&home.join(".yi/skills/yi"), "search", &source)?;
    let engine = routed(
        &cwd,
        &home,
        yi_types::config::SkillRouting::Preview,
        Vec::new(),
    );
    let notes = skill_notes(&engine.observe_user(&typed("$search")));
    assert_eq!(notes.len(), 1);
    assert!(notes[0].starts_with("Loaded skill: search"));
    assert!(notes[0].contains("# Search"));
    Ok(())
}

#[test]
fn auto_loading_requires_trust_and_a_review_marker() -> TestResult {
    let (_root, home, cwd) = scratch("auto-reviewed")?;
    let source = "---\nname: land\ndescription: Commit and push work as a pull request\nmatch_phrases: |\n  action.publish: commit and pr\nauto-load: true\n---\nNever publish without the user.\n";
    write_skill(&home.join(".agents/skills"), "land", source)?;
    yi_runtime::TrustGate::new(&home).grant_skill(&home, "land", source)?;
    let engine = routed(
        &cwd,
        &home,
        yi_types::config::SkillRouting::Auto,
        Vec::new(),
    );
    assert_eq!(
        skill_notes(&engine.observe_user(&typed("commit and pr"))).len(),
        1
    );
    for marker in ["", "auto-load: true\ndisable-model-invocation: true\n"] {
        let unreviewed = source.replace("auto-load: true\n", marker);
        write_skill(&home.join(".agents/skills"), "land", &unreviewed)?;
        yi_runtime::TrustGate::new(&home).grant_skill(&home, "land", &unreviewed)?;
        let auto = yi_types::config::SkillRouting::Auto;
        let engine = routed(&cwd, &home, auto, Vec::new());
        let told = engine.observe_user(&typed("commit and pr"));
        assert!(skill_notes(&told).is_empty(), "loaded with {marker:?}");
    }
    Ok(())
}

#[test]
fn an_inferred_phrase_needs_whole_words_and_a_named_skill_loads_once() -> TestResult {
    let (_root, home, cwd) = scratch("whole-words")?;
    let land = "---\nname: land\ndescription: Commit and push work as a pull request\nmatch_phrases: |\n  action.publish: commit and pr\nauto-load: true\n---\nShip.\n";
    let debug = "---\nname: debug\ndescription: Diagnose a failing build\nmatch_phrases: |\n  ask: find the crash\nauto-load: true\n---\nDiagnose.\n";
    for (name, source) in [("land", land), ("debug", debug)] {
        write_skill(&home.join(".agents/skills"), name, source)?;
        yi_runtime::TrustGate::new(&home).grant_skill(&home, name, source)?;
    }
    let engine = routed(
        &cwd,
        &home,
        yi_types::config::SkillRouting::Auto,
        Vec::new(),
    );
    assert!(skill_notes(&engine.observe_user(&typed("commit and property values"))).is_empty());
    assert_eq!(
        skill_notes(&engine.observe_user(&typed("commit and pr"))).len(),
        1
    );
    let asked = "Explain what commit and pr means";
    engine.rearm();
    let told = engine.observe_user(&typed(asked));
    assert_eq!(
        (skill_notes(&told).len(), pointer_texts(&told).len()),
        (0, 1),
        "a phrase inside a sentence only points"
    );
    engine.rearm();
    let both = engine.observe_user(&typed("commit and pr\nfind the crash"));
    assert_eq!(
        (skill_notes(&both).len(), pointer_texts(&both).len()),
        (0, 2),
        "two requests in one message only point"
    );
    let named = engine.observe_user(&typed("use $debug: the build is failing, figure out why"));
    assert_eq!(skill_notes(&named).len(), 1);
    std::fs::create_dir_all(cwd.join(".yi/rules"))?;
    std::fs::write(
        cwd.join(".yi/rules/land.md"),
        "---\nname: land\ntrigger: zzz\n---\nMine.\n",
    )?;
    let auto = yi_types::config::SkillRouting::Auto;
    let engine = routed(&cwd, &home, auto, Vec::new());
    let named = engine.observe_user(&typed("$land"));
    assert_eq!(skill_notes(&named).len(), 1, "a rule took the skill's name");
    Ok(())
}

#[test]
fn an_untrusted_skill_does_not_load_even_when_named() -> TestResult {
    let (_root, home, cwd) = scratch("untrusted-explicit")?;
    write_skill(
        &home.join(".agents/skills"),
        "guided",
        "---\nname: guided\ndescription: Guide the work\n---\nDo the work.\n",
    )?;
    let engine = routed(
        &cwd,
        &home,
        yi_types::config::SkillRouting::Preview,
        Vec::new(),
    );
    assert!(skill_notes(&engine.observe_user(&typed("$guided"))).is_empty());
    Ok(())
}

#[test]
fn a_walled_skill_does_not_load_even_when_trusted_and_named() -> TestResult {
    let (_root, home, cwd) = scratch("walled-explicit")?;
    let source = "---\nname: guided\ndescription: Guide the work\n---\nDo the work.\n";
    write_skill(&home.join(".agents/skills"), "guided", source)?;
    yi_runtime::TrustGate::new(&home).grant_skill(&home, "guided", source)?;
    let preview = yi_types::config::SkillRouting::Preview;
    let engine = routed(&cwd, &home, preview, Vec::new());
    assert_eq!(
        skill_notes(&engine.observe_user(&typed("$guided"))).len(),
        1
    );
    let engine = routed(&cwd, &home, preview, vec![home.join(".agents/skills")]);
    assert!(skill_notes(&engine.observe_user(&typed("$guided"))).is_empty());
    let engine = routed(&cwd, &home, preview, vec![cwd.join(".yi/skills")]);
    write_skill(&cwd.join(".yi/skills"), "guided", source)?;
    yi_runtime::TrustGate::new(&home).grant_skill(&cwd, "guided", source)?;
    assert!(
        skill_notes(&engine.observe_user(&typed("$guided"))).is_empty(),
        "a file that took the name mid-session is behind the wall too"
    );
    Ok(())
}

/// Dies when phrases in the newer field are read only by the loading modes, as they were, or when
/// a pointer comes back for a skill already pointed at.
#[test]
fn a_skill_with_only_match_phrases_is_pointed_at_once_by_default() -> TestResult {
    let (_root, home, cwd) = scratch("phrases-default")?;
    let source = "---\nname: plan\ndescription: Plan the work\nmatch_phrases: |\n  action.plan: create a plan | write a plan\n  situation.stages: break into stages\n---\nPlan.\n";
    write_skill(&home.join(".yi/skills/yi"), "plan", source)?;
    let engine = RuleEngine::new(discover_armed(&cwd, &home).rules);
    let message = typed("Create a technical implementation plan");
    assert_eq!(
        pointer_texts(&engine.observe_user(&message)),
        ["Relevant: yi://skills/plan (matched \"create a plan\")"]
    );
    assert!(engine.observe_user(&message).is_empty(), "once a session");
    Ok(())
}

/// Dies when the rewriter's wording points at a skill the person never asked for: only the words
/// kept under it are theirs.
#[test]
fn a_polished_message_is_matched_on_the_persons_own_words() -> TestResult {
    let (engine, _) = engine_with_sink(vec![
        skill("plan", "create a plan", RuleScope::Text, RuleGap::Once),
        skill("debug", "find the crash", RuleScope::Text, RuleGap::Once),
    ]);
    let sent = yi_runtime::rewrite::with_original(
        "Create a $plan, then locate the fault.",
        "find the carsh\nthx",
    );
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed(&sent))),
        ["Relevant: yi://skills/debug (matched \"find the crash\")"]
    );
    Ok(())
}

/// Dies when an even match goes to a bundle by the alphabet: the repository's skill is first, then
/// Yi's own, and the rest are named past the cap.
#[test]
fn an_even_match_prefers_the_repository_then_yis_own() -> TestResult {
    let (_root, home, cwd) = scratch("phrases-order")?;
    let source = |name: &str| format!("---\nname: {name}\ntrigger: open a pr\n---\nBody.\n");
    write_skill(&home.join(".yi/skills/abundle"), "alpha", &source("alpha"))?;
    write_skill(&home.join(".yi/skills/yi"), "ship", &source("ship"))?;
    write_skill(&cwd.join(".ruler/skills"), "zeta", &source("zeta"))?;
    let engine = RuleEngine::new(discover_armed(&cwd, &home).rules);
    assert_eq!(
        pointer_texts(&engine.observe_user(&typed("open a pr"))),
        [
            "Relevant: yi://skills/zeta (matched \"open a pr\")",
            "Relevant: yi://skills/ship (matched \"open a pr\") [+1 past the cap of 2: yi://skills/alpha]",
        ]
    );
    Ok(())
}

/// Dies when a phrase points at a skill whose plugin is not installed, or at one the session's own
/// wall refuses to open.
#[test]
fn a_phrase_never_points_at_a_skill_this_session_cannot_use() -> TestResult {
    let (_root, home, cwd) = scratch("phrases-unusable")?;
    let absent =
        "---\nname: absent\nrequires: agent-browser\ntrigger: take a screenshot\n---\nBody.\n";
    let walled = "---\nname: walled\ntrigger: take a screenshot\n---\nBody.\n";
    write_skill(&home.join(".yi/skills/yi"), "absent", absent)?;
    write_skill(&home.join(".agents/skills"), "walled", walled)?;
    let pointers = yi_types::config::SkillRouting::Pointers;
    let shown = |deny: Vec<PathBuf>, text: &str| {
        pointer_texts(&routed(&cwd, &home, pointers, deny).observe_user(&typed(text)))
    };
    let wall = vec![home.join(".agents/skills")];
    assert!(shown(wall, "take a screenshot").is_empty());
    assert_eq!(
        shown(Vec::new(), "take a screenshot"),
        ["Relevant: yi://skills/walled (matched \"take a screenshot\")"]
    );
    assert_eq!(
        shown(Vec::new(), "$absent"),
        ["Relevant: yi://skills/absent (matched \"$absent\")"],
        "its name still finds it"
    );
    Ok(())
}
