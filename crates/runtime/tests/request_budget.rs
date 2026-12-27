#[path = "../../types/tests/support/scratch.rs"]
mod scratch;
#[path = "support/upstream.rs"]
mod upstream;
use scratch::Scratch;
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use yi_ai::anthropic::{AnthropicOptions, Thinking, build_params};
use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_ai::openai::{self, OpenAiOptions};
use yi_runtime::{
    AgentSession, PermissionMode, ProviderStream, SessionConfig, identity_fragment, mode_fragment,
};
use yi_types::message::{AgentMessage, Content, StopReason, UserContent};
use yi_types::model::{LlmContext, Model, ModelCost, ToolDef};

type TestResult = Result<(), Box<dyn Error>>;

/// A fixed model, not a catalog lookup: the budget measures Yi's own prompt and
/// tool table, and must not move when a bundled model's metadata changes.
fn model() -> Model {
    Model {
        id: "claude-opus-4-5".to_owned(),
        name: "Opus".to_owned(),
        api: "anthropic-messages".to_owned(),
        provider: "anthropic".to_owned(),
        base_url: "https://api.anthropic.com".to_owned(),
        reasoning: true,
        input: vec!["text".to_owned()],
        cost: ModelCost::free(),
        context_window: 200_000,
        max_tokens: 32_000,
        compat: None,
        thinking_level_map: None,
        headers: None,
        read_timeout_secs: None,
    }
}

fn openai_model() -> Model {
    Model {
        id: "gpt-5".to_owned(),
        name: "GPT-5".to_owned(),
        api: "openai-completions".to_owned(),
        provider: "openai".to_owned(),
        base_url: "https://api.openai.com/v1".to_owned(),
        ..model()
    }
}

/// The fetched-catalog shape (#742): no cache flag exists, and the route alone earns the marks.
fn openrouter_model() -> Model {
    Model {
        id: "anthropic/claude-haiku-4.5".to_owned(),
        provider: "openrouter".to_owned(),
        base_url: "https://openrouter.ai/api/v1".to_owned(),
        ..openai_model()
    }
}

fn options() -> AnthropicOptions {
    AnthropicOptions {
        thinking: Thinking::Off,
        ..AnthropicOptions::default()
    }
}

/// The `documentFormats` the kernel venv's anydoc 0.2.x wheel reports, recorded
/// 2026-09-11, so the read tool's document clause joins the locked table on a
/// machine with no venv.
///
/// ponytail: the lock pins this recorded list, not the live wheel — an anydoc
/// upgrade that changes the real formats drifts silently until someone re-probes
/// the venv and edits the list. The upgrade path is a live-lane test that builds
/// the venv and asserts the wheel's list equals this one.
const RECORDED_DOCUMENT_FORMATS: [&str; 11] = [
    "doc",
    "docx (docm)",
    "odt",
    "pdf",
    "ppt (pps, pot)",
    "pptx (ppsx, ppsm, pptm)",
    "rtf",
    "epub",
    "xlsx (xls, xlsm, xlsb)",
    "ods",
    "odp",
];

/// The table a real session registers, built the way the CLI builds it:
/// `session_tools` for the builtins and `attach_runtime` for ipython, ask_user,
/// plan and todo, over scratch dirs so nothing touches the real HOME. Pricing
/// only the builtins would leave the largest tools in the prefix invisible to
/// the gate that exists to catch prefix growth, and the surface lock must pin
/// what a model call can actually name.
fn session_tool_defs() -> Result<Vec<ToolDef>, Box<dyn Error>> {
    let (_root, _, tools, _) = session_tools()?;
    Ok(tools.iter().map(|tool| tool.definition()).collect())
}

type SessionTools = Vec<std::sync::Arc<dyn yi_loop::tool::AgentTool>>;

/// The session's builtins with the recorded document formats, as yi-cli registers them.
fn recorded_tools(home: &std::path::Path) -> upstream::Tools {
    let fixed = yi_tools::Documents::fixed(
        home.to_path_buf(),
        yi_tools::Converter {
            python: std::path::PathBuf::new(),
            formats: RECORDED_DOCUMENT_FORMATS
                .iter()
                .map(|&format| format.to_owned())
                .collect(),
        },
    );
    std::sync::Arc::new(move || yi_runtime::session_tools(false, Some(fixed.clone()), None))
}

type LiveSession = (
    Scratch,
    Arc<yi_runtime::SubagentHost>,
    SessionTools,
    AgentSession,
);

fn session_tools() -> Result<LiveSession, Box<dyn Error>> {
    // attach_runtime spawns nothing with prewarm off, but lanes and hooks touch
    // tokio primitives that insist a reactor exists.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let _reactor = runtime.enter();
    let root = Scratch::new("yi-surface")?;
    let (cwd, home) = (root.join("cwd"), root.join("home"));
    std::fs::create_dir_all(&cwd)?;
    std::fs::create_dir_all(&home)?;
    let provider = Arc::new(ProviderStream::new(None));
    let search = yi_ai::catalog::Catalog::bundled()
        .get("openrouter", "deepseek/deepseek-v4-flash")
        .cloned()
        .and_then(|model| {
            yi_ai::search::SideSearch::new(
                model,
                Some(yi_ai::auth::Secret::new("x".to_owned())),
                yi_ai::search::SearchEngine::default(),
                None,
                None,
            )
            .ok()
        })
        .map(|provider| Arc::new(provider) as Arc<dyn yi_ai::search::SearchProvider>);
    provider.set_web_search(search);
    let mut session = AgentSession::new(
        SessionConfig {
            system_prompt: String::new(),
            model: model(),
            thinking_level: None,
            tool_execution: yi_runtime::ExecutionMode::Sequential,
        },
        Arc::clone(&provider),
    );
    session.set_shower(Some(std::sync::Arc::new(|_| None)));
    yi_runtime::admission::fix_roomy_sample();
    let host = yi_runtime::attach_runtime(
        &mut session,
        yi_runtime::RuntimeWiring {
            lsp: None,
            compact: Default::default(),
            provider,
            system_prompt: String::new(),
            tool_execution: yi_runtime::ExecutionMode::Sequential,
            cwd: cwd.clone(),
            home: home.clone(),
            lane_slots: 1,
            broker: None,
            tools: recorded_tools(&home),
            depth: 0,
            max_depth: 1,
            rlm_dir: root.join("rlm"),
            family_dir: None,
            summarizer: None,
            exits_idle: false,
            advisor: None,
            plan_stale_turns: None,
            plans_dir: Some(root.join("plans")),
            parent_link: None,
            wall: yi_runtime::Wall::default(),
            auto_background: None,
            deadline: None,
            kernel_prewarm: false,
            mcp_read: None,
            sessions_dir: Some(root.join("sessions")),
            kernels: yi_runtime::fetch::KernelServiceMap::new(),
        },
    );
    let tools = session.tools().to_vec();
    Ok((root, host, tools, session))
}

fn tool_defs() -> Result<Vec<ToolDef>, Box<dyn Error>> {
    static TABLE: std::sync::OnceLock<Result<Vec<ToolDef>, String>> = std::sync::OnceLock::new();
    Ok(TABLE
        .get_or_init(|| session_tool_defs().map_err(|err| err.to_string()))
        .clone()?)
}

/// The tool a session has once its settings turn it on.
fn lsp_tool() -> yi_runtime::lsp_tool::LspTool {
    let home = std::path::Path::new("");
    yi_runtime::lsp_tool::LspTool::new(yi_runtime::lsp_service::LspService::configured(None, home))
}

/// One lock line per key the model reads: each registered tool's description
/// and schema, each kernel extra a hint can name, and the identity fragment
/// that says what each tool is for. check_request_budget.py hashes the texts.
fn surface_lines() -> Result<Vec<String>, Box<dyn Error>> {
    let mut lines = Vec::new();
    for def in tool_defs()? {
        let schema = serde_json::to_string(&def.parameters)?;
        let text = format!("{}\n{schema}", def.description);
        lines.push(json!({"key": format!("tool:{}", def.name), "text": text}).to_string());
    }
    // No default session carries these: their texts are locked here and priced in no prefix.
    let show = yi_runtime::show_tool(std::sync::Arc::new(|_| None));
    let lsp: std::sync::Arc<dyn yi_tools::Tool> = std::sync::Arc::new(lsp_tool());
    for tool in [show, lsp] {
        let text = format!("{}\n{}", tool.description(), tool.schema());
        lines.push(json!({"key": format!("tool:{}", tool.name()), "text": text}).to_string());
    }
    for arg in yi_kernel::bootstrap::DEFAULT_RLM_EXTRA_UV_ARGS {
        let package = arg.split(['<', '>', '=', '!', ' ']).next().unwrap_or(arg);
        lines.push(json!({"key": format!("extra:{package}"), "text": package}).to_string());
    }
    lines.push(json!({"key": "prompt:identity", "text": identity_fragment()}).to_string());
    Ok(lines)
}

#[test]
fn the_plan_schema_has_no_covered_write_preview() -> TestResult {
    let defs = tool_defs()?;
    let plan = defs
        .iter()
        .find(|def| def.name == "plan")
        .ok_or("plan tool")?;
    assert!(
        plan.parameters
            .pointer("/properties/todos/items/properties/contract/properties/covers")
            .is_none(),
        "the model must not be offered the deleted covered-write preview"
    );
    Ok(())
}

/// The skills catalog is deliberately excluded: it is assembled from the
/// machine's global and project roots, so including it would make the budget
/// depend on what the runner has installed.
fn system_prompt() -> String {
    format!(
        "{}\n{}\n{}\n{}",
        identity_fragment(),
        yi_runtime::delegation_fragment(),
        yi_runtime::doctrine_fragment(),
        mode_fragment(PermissionMode::Ask)
    )
}

fn user(text: &str) -> AgentMessage {
    AgentMessage::user_input(UserContent::Text(text.to_owned()), 0)
}

fn assistant_call(id: &str, name: &str, arguments: Map<String, Value>) -> AgentMessage {
    faux_assistant_message(
        vec![faux_tool_call(id, name, arguments)],
        StopReason::ToolUse,
    )
}

fn tool_result(id: &str, name: &str, text: &str) -> AgentMessage {
    AgentMessage::ToolResult {
        tool_call_id: id.to_owned(),
        tool_name: name.to_owned(),
        content: vec![Content::Text {
            text: text.to_owned(),
            text_signature: None,
        }],
        details: None,
        usage: None,
        added_tool_names: None,
        is_error: false,
        timestamp: 0,
    }
}

fn context(messages: Vec<AgentMessage>) -> Result<LlmContext, Box<dyn Error>> {
    Ok(LlmContext {
        cache_ttl: yi_types::model::Ttl::Min5,
        cache_tail: true,
        system_prompt: system_prompt(),
        messages,
        transient: Vec::new(),
        schema: None,
        shared_through: None,
        reuse: yi_types::model::Reuse::Loop,
        tools: Some(tool_defs()?),
        tool_choice: None,
    })
}

fn first_turn() -> Vec<AgentMessage> {
    vec![user("read src/lib.rs and tell me what it exports")]
}

fn second_turn() -> Vec<AgentMessage> {
    let mut arguments = Map::new();
    arguments.insert("path".to_owned(), json!("src/lib.rs"));
    let mut messages = first_turn();
    messages.push(assistant_call("call-1", "read", arguments));
    messages.push(tool_result("call-1", "read", "pub mod advisor;"));
    messages.push(user("now check the tests"));
    messages
}

/// Invariant: a recorded `stable` key never moves, so the key is the hash the first formula
/// took of `json!([schema, tools, system]).to_string()`, on the life-sized context and a wide one.
#[test]
fn the_stable_key_is_the_hash_every_recorded_key_was_written_with() -> TestResult {
    use sha2::{Digest, Sha256};
    let life = context(second_turn())?;
    let mut wide = life.clone();
    (wide.system_prompt).push_str("\u{1d}système \u{1F600} \"q\" \\ /\n\t\u{7f}\u{0}\u{2028}");
    wide.schema = Some(
        json!({"zeta": 0, "alpha": 1.5, "Mid": [-0.0, 1e300, 5e-324, 0.1,
        18446744073709551615u64, -9223372036854775808i64], "é": null, "a": {"y": true}}),
    );
    (wide.tools.get_or_insert_default()).push(ToolDef {
        name: "apply_patch".to_owned(),
        description: "ünïcode \u{1F600}".to_owned(),
        parameters: json!({"type": "object", "properties": {"z": {}, "a": {}}}),
        freeform: Some(yi_types::model::FreeformFormat {
            definition: "start: /.+/\n".to_owned(),
        }),
    });
    for context in [life, wide] {
        let rendered = json!([context.schema, context.tools, context.system_prompt]).to_string();
        let digest = Sha256::digest(rendered);
        let old: String = (digest.iter().take(8))
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(context.stable_key(), old, "a recorded stable key moved");
    }
    Ok(())
}

fn prefix_bytes(params: &Value) -> Result<usize, Box<dyn Error>> {
    let system = serde_json::to_string(params.get("system").unwrap_or(&Value::Null))?;
    let tools = serde_json::to_string(params.get("tools").unwrap_or(&Value::Null))?;
    Ok(system.len().saturating_add(tools.len()))
}

/// The breakpoint moves to the newest message every turn and is not part of the prefix hash.
/// Nothing else is forgiven: a plain string that became a part to carry a mark is a different
/// prompt once OpenRouter merges it with the user message beside it (#742, live: request 3
/// read 13,900 of 22,373 tokens).
fn strip_cache_control(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("cache_control");
            for nested in map.values_mut() {
                strip_cache_control(nested);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_cache_control(item);
            }
        }
        _ => {}
    }
}

/// Every message the second turn inherits, serialized as the first turn sent
/// it. The breakpoint marker is dropped: it moves to the newest message every
/// turn and the documented cache key excludes it.
fn message_prefix(params: &Value) -> Result<Vec<String>, Box<dyn Error>> {
    let mut messages = params
        .get("messages")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    strip_cache_control(&mut messages);
    let items = messages.as_array().ok_or("messages is not an array")?;
    items
        .iter()
        .map(|message| Ok(serde_json::to_string(message)?))
        .collect()
}

/// A provider caches on an exact content prefix, so a request that re-renders
/// anything the previous turn already sent silently re-bills the whole
/// conversation while producing identical output — invisible to every other
/// gate. This is what D51 was.
fn assert_prefix_survives_a_turn(first: &Value, second: &Value) -> TestResult {
    assert_eq!(
        serde_json::to_string(first.get("system").unwrap_or(&Value::Null))?,
        serde_json::to_string(second.get("system").unwrap_or(&Value::Null))?,
        "the system block must not change between turns"
    );
    assert_eq!(
        serde_json::to_string(first.get("tools").unwrap_or(&Value::Null))?,
        serde_json::to_string(second.get("tools").unwrap_or(&Value::Null))?,
        "the tool table must not change between turns"
    );
    let (before, after) = (message_prefix(first)?, message_prefix(second)?);
    assert!(
        after.len() > before.len(),
        "the second turn must carry the first turn's messages plus its own"
    );
    for (index, sent) in before.iter().enumerate() {
        assert_eq!(
            Some(sent),
            after.get(index),
            "message {index} was re-rendered by a later turn (D51)"
        );
    }
    Ok(())
}

#[test]
fn the_anthropic_cached_prefix_survives_a_turn() -> TestResult {
    let model = model();
    let options = options();
    assert_prefix_survives_a_turn(
        &build_params(&model, &context(first_turn())?, &options),
        &build_params(&model, &context(second_turn())?, &options),
    )
}

/// OpenAI caches automatically on the same content prefix, and carries the
/// system prompt as the first message rather than its own field, so the same
/// check covers one more block there.
#[test]
fn the_openai_cached_prefix_survives_a_turn() -> TestResult {
    let model = openai_model();
    let options = OpenAiOptions {
        session_id: Some("session-1".to_owned()),
        ..OpenAiOptions::default()
    };
    assert_prefix_survives_a_turn(
        &openai::build_params(&model, &context(first_turn())?, &options),
        &openai::build_params(&model, &context(second_turn())?, &options),
    )
}

/// An Anthropic model behind OpenRouter marks its system block and newest message, never the
/// root, so the check is OpenAI's plus both marks on both turns and no OpenAI-only key.
#[test]
fn the_openrouter_cached_prefix_survives_a_turn() -> TestResult {
    let model = openrouter_model();
    let options = OpenAiOptions {
        session_id: Some("session-1".to_owned()),
        ..OpenAiOptions::default()
    };
    let first = openai::build_params(&model, &context(first_turn())?, &options);
    let second = openai::build_params(&model, &context(second_turn())?, &options);
    for params in [&first, &second] {
        let messages = params["messages"].as_array().ok_or("messages")?;
        let marked = |message: &Value| message["content"][0]["cache_control"].is_object();
        assert!(params.get("cache_control").is_none(), "{params}");
        assert!(messages.first().is_some_and(marked), "{params}");
        assert!(messages.last().is_some_and(marked), "{params}");
        assert!(params.get("prompt_cache_key").is_none());
    }
    assert_prefix_survives_a_turn(&first, &second)
}

/// The invariant the whole cache layout rests on: with no attach between two
/// requests, every cached block is byte-identical, and an attach rebuilds only
/// the block it landed in. The universal prefix (block 0) never moves, which is
/// what a fan-out of children reads.
#[test]
fn the_assembled_prefix_is_stable_across_a_turn_and_a_yard_change() -> TestResult {
    use yi_runtime::ext::{PromptState, Rank, Slot, Trust};
    use yi_types::model::SYSTEM_BLOCK_SEPARATOR;

    let mut state = PromptState::default();
    state.attach(
        Slot::new(Rank::Identity, "identity"),
        identity_fragment().to_owned(),
    );
    state.attach(
        Slot::new(Rank::Doctrine, "doctrine"),
        yi_runtime::doctrine_fragment().to_owned(),
    );
    state.attach(
        Slot::new(Rank::Mode, "permission"),
        mode_fragment(PermissionMode::Auto).to_owned(),
    );
    state.attach_external(
        "AGENTS.md",
        Trust::Untrusted,
        "run the repo's own gate",
        None,
    );

    let blocks = |state: &PromptState| -> Vec<String> {
        state
            .assemble()
            .split(SYSTEM_BLOCK_SEPARATOR)
            .map(str::to_owned)
            .collect()
    };
    let before = blocks(&state);
    assert_eq!(before.len(), 3, "universal, trusted, yard");
    assert_eq!(
        before,
        blocks(&state),
        "assembling the same state twice must produce the same bytes"
    );

    state.attach_external(
        "AGENTS.md",
        Trust::Untrusted,
        "the repository changed",
        None,
    );
    let after_yard = blocks(&state);
    assert_eq!(before[0], after_yard[0], "block 0 survives a yard change");
    assert_eq!(before[1], after_yard[1], "block 1 survives a yard change");
    assert_ne!(before[2], after_yard[2]);

    state.attach(Slot::new(Rank::Protocol, "orchestrate"), "PLAN".to_owned());
    let after_attach = blocks(&state);
    assert_eq!(
        before[0], after_attach[0],
        "a mid-session attach never rebuilds the universal prefix"
    );
    assert_ne!(before[1], after_attach[1]);
    Ok(())
}

/// chrono is banned, so the civil date is derived from the epoch by hand
/// (Howard Hinnant's civil_from_days).
fn iso_date(epoch_secs: i64) -> String {
    let days = epoch_secs.div_euclid(86_400).saturating_add(719_468);
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// How much company a marker needs before a hit counts as residue.
#[derive(Clone, Copy)]
enum Bound {
    /// A path or a date is distinctive enough that any occurrence is residue.
    Anywhere,
    /// A pid or a 7-char sha can coincide with prompt text, so no alphanumeric
    /// may sit on either side of the hit.
    Word,
    /// Incident: a username or hostname is often an ordinary English word
    /// (agent, root, build) and block 0 says "coding agent", so a hit counts
    /// only beside a path separator or an @ — the shapes residue takes.
    Neighboured,
}

fn residue(block: &str, needle: &str, bound: Bound) -> bool {
    let alnum = |ch: Option<char>| ch.is_some_and(|c: char| c.is_ascii_alphanumeric());
    let joins = |ch: Option<char>| ch.is_some_and(|c| c == '/' || c == '\\' || c == '@');
    !needle.is_empty()
        && block.match_indices(needle).any(|(at, hit)| {
            let before = block[..at].chars().next_back();
            let after = block[at.saturating_add(hit.len())..].chars().next();
            match bound {
                Bound::Anywhere => true,
                Bound::Word => !alnum(before) && !alnum(after),
                Bound::Neighboured => {
                    !alnum(before) && !alnum(after) && (joins(before) || joins(after))
                }
            }
        })
}

#[expect(
    clippy::disallowed_methods,
    reason = "the hostname and git-ref markers only exist outside the process; nothing in-tree reports them"
)]
fn command_output(program: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// Block 0 of a fully installed host: the universal prefix a fan-out of
/// children reads, assembled after the session-start effects have fired.
fn frozen_block(cwd: &std::path::Path, home: &std::path::Path) -> Result<String, Box<dyn Error>> {
    use yi_runtime::ext::{ExtOptions, install};
    use yi_types::model::SYSTEM_BLOCK_SEPARATOR;

    std::fs::create_dir_all(cwd)?;
    std::fs::create_dir_all(home)?;
    let mut host = install(ExtOptions {
        cwd: cwd.to_path_buf(),
        home: home.to_path_buf(),
        mode: PermissionMode::Ask,
        user_system: String::new(),
        schema_instruction: None,
        context_window: 128_000,
        global_skills: Vec::new(),
        pointer: None,
        source: None,
        can_delegate: true,
    });
    host.start(None, false);
    Ok(host
        .system_prompt()
        .split(SYSTEM_BLOCK_SEPARATOR)
        .next()
        .unwrap_or_default()
        .to_owned())
}

/// Block 0 only: block 1 is machine-dependent by design (the skills catalog)
/// and block 2 is the repository's own text. Two renders in one process share
/// every ambient value, so invariance and a residue scan both have to run.
#[test]
fn the_frozen_prefix_is_location_invariant_and_residue_free() -> TestResult {
    let root = Scratch::new("yi-frozen")?;
    let (cwd_a, home_a) = (root.join("alpha/work"), root.join("alpha/dwelling"));
    let (cwd_b, home_b) = (root.join("beta/elsewhere"), root.join("beta/abode"));
    let a = frozen_block(&cwd_a, &home_a)?;
    let b = frozen_block(&cwd_b, &home_b)?;

    let mut violations: Vec<String> = Vec::new();
    if a != b {
        let at = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
        let window = |text: &str| {
            let end = text.len().min(at.saturating_add(60));
            text.get(at..end).unwrap_or(text).to_owned()
        };
        violations.push(format!(
            "block 0 is not location-invariant: first difference at byte {at}\n  a: {:?}\n  b: {:?}",
            window(&a),
            window(&b)
        ));
    }

    let now = i64::try_from(yi_session::now_ms() / 1_000)?;
    let shown = |path: &std::path::Path| path.display().to_string();
    let mut markers: Vec<(String, String, Bound)> = vec![
        ("cwd (pair a)".to_owned(), shown(&cwd_a), Bound::Anywhere),
        ("home (pair a)".to_owned(), shown(&home_a), Bound::Anywhere),
        ("cwd (pair b)".to_owned(), shown(&cwd_b), Bound::Anywhere),
        ("home (pair b)".to_owned(), shown(&home_b), Bound::Anywhere),
        (
            "pid".to_owned(),
            std::process::id().to_string(),
            Bound::Word,
        ),
        ("date (utc)".to_owned(), iso_date(now), Bound::Anywhere),
        (
            "date (utc-1d)".to_owned(),
            iso_date(now.saturating_sub(86_400)),
            Bound::Anywhere,
        ),
        (
            "date (utc+1d)".to_owned(),
            iso_date(now.saturating_add(86_400)),
            Bound::Anywhere,
        ),
    ];
    for (var, bound) in [
        ("HOME", Bound::Word),
        ("USER", Bound::Neighboured),
        ("LOGNAME", Bound::Neighboured),
    ] {
        match std::env::var(var) {
            Ok(value) if value.len() >= 3 => markers.push((format!("${var}"), value, bound)),
            _ => println!("SKIP ${var} marker: unset or too short to bound"),
        }
    }
    match command_output("hostname", &[]) {
        Some(name) => markers.push(("hostname".to_owned(), name, Bound::Neighboured)),
        None => println!("SKIP hostname marker: the `hostname` command is unavailable"),
    }
    match command_output(
        "git",
        &["-C", env!("CARGO_MANIFEST_DIR"), "rev-parse", "HEAD"],
    ) {
        Some(sha) => {
            let short: String = sha.chars().take(7).collect();
            markers.push(("git HEAD (short)".to_owned(), short, Bound::Word));
            markers.push(("git HEAD".to_owned(), sha, Bound::Word));
        }
        None => println!("SKIP git-ref marker: `git rev-parse HEAD` is unavailable"),
    }

    for (label, needle, bound) in &markers {
        if residue(&a, needle, *bound) {
            violations.push(format!(
                "block 0 carries ambient residue: {label} = {needle:?}"
            ));
        }
    }
    if violations.is_empty() {
        return Ok(());
    }
    Err(violations.join("\n").into())
}

/// Incident: a per-session fence nonce sat ahead of the tool table, so a new session reused
/// at most about 7k cached tokens of another's prefix. Same repo and HOME, same bytes.
#[test]
fn two_fresh_sessions_send_the_same_system_prompt_and_tools() -> TestResult {
    use yi_runtime::ext::{ExtOptions, install};

    let root = Scratch::new("yi-twin")?;
    let (cwd, home) = (root.join("repo"), root.join("home"));
    std::fs::create_dir_all(cwd.join(".git"))?;
    std::fs::create_dir_all(&home)?;
    std::fs::write(cwd.join("AGENTS.md"), "run the repo's own gate\n")?;
    let session = || -> Result<(String, String), Box<dyn Error>> {
        let mut host = install(ExtOptions {
            cwd: cwd.clone(),
            home: home.clone(),
            mode: PermissionMode::Auto,
            user_system: String::new(),
            schema_instruction: None,
            context_window: 128_000,
            global_skills: Vec::new(),
            pointer: None,
            source: None,
            can_delegate: true,
        });
        host.start(None, false);
        std::thread::sleep(std::time::Duration::from_millis(2));
        Ok((
            host.system_prompt(),
            serde_json::to_string(&session_tool_defs()?)?,
        ))
    };
    let (first, second) = (session()?, session()?);
    assert!(first.0.contains("<<<yi-external "), "{}", first.0);
    assert_eq!(first, second);
    Ok(())
}

/// Read by scripts/guardrails/check_request_budget.py, which owns the ratchet
/// and the surface lock.
#[test]
fn report_the_prefix_size() -> TestResult {
    let params = build_params(&model(), &context(first_turn())?, &options());
    let system = serde_json::to_string(params.get("system").unwrap_or(&Value::Null))?;
    let tools = serde_json::to_string(params.get("tools").unwrap_or(&Value::Null))?;
    println!(
        "REQUEST_PREFIX system={} tools={} total={}",
        system.len(),
        tools.len(),
        prefix_bytes(&params)?
    );
    for line in surface_lines()? {
        println!("TOOL_SURFACE {line}");
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let (bare, lane, main) = runtime.block_on(async {
        tokio::join!(
            role_bodies(Workspace::Bare, 1),
            role_bodies(Workspace::Lane, 1),
            role_bodies(Workspace::Main, 1)
        )
    });
    let claude = match checkout().join("CLAUDE.md").is_file() {
        true => " claude=present",
        false => " claude=absent",
    };
    for (workspace, rows, claude) in [
        ("bare", bare?, ""),
        ("lane", lane?, ""),
        ("main", main?, claude),
    ] {
        for (role, body) in rows {
            let system = serde_json::to_string(&body["system"])?.len();
            let tools = serde_json::to_string(&body["tools"])?.len();
            println!(
                "ROLE_PREFIX workspace={workspace} role={role} system={system} tools={tools} total={}{claude}",
                system.saturating_add(tools)
            );
        }
    }
    Ok(())
}

/// Bare is a TB container's root: no instruction file, Yolo. Lane adds the tracked AGENTS.md
/// and a Cargo.toml in Auto; main adds the checkout's untracked CLAUDE.md when it has one, and
/// skills carries a project skill beside them so a catalog has something to list.
#[derive(Clone, Copy)]
enum Workspace {
    Bare,
    Lane,
    Main,
    Skills,
}

/// Each role's brief and spawn kwargs, `None` for the root's own turn. A brief is the needle
/// its request is found by, so none is a substring of another.
const ROLES: [(&str, &str, Option<&str>); 7] = [
    ("root", "Say hello to the root.", None),
    (
        "leaf",
        "Count the words of notes.txt.",
        Some(r#"{"role":"root"}"#),
    ),
    (
        "leaf_orchestrate",
        "Orchestrate a tally of notes.txt.",
        Some(r#"{"role":"root"}"#),
    ),
    (
        "reader",
        "Which line names the sea?",
        Some(r#"{"role":"reader","partition":["local://notes.txt"]}"#),
    ),
    (
        "worker",
        "Rename the sea line to grey sea.",
        Some(r#"{"role":"worker","partition":["local://notes.txt"]}"#),
    ),
    (
        "worker_editor",
        "Edit the sea line without reading it.",
        Some(r#"{"role":"worker","partition":["local://notes.txt"],"tools":["edit"]}"#),
    ),
    (
        "supervisor",
        "Split the notes into rows for readers.",
        Some(r#"{"role":"supervisor","partition":["local://notes.txt"]}"#),
    ),
];

fn checkout() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
/// Incident: a temp dir under a checkout made every bare row price that checkout's AGENTS.md,
/// 44342 bytes against a 50477 budget; a base inside a repository is refused, never fallen back on.
fn repo_free(base: PathBuf) -> Result<PathBuf, Box<dyn Error>> {
    let Some(root) = yi_tools::git_root(&base) else {
        return Ok(base);
    };
    Err(format!(
        "{} sits inside the repository at {}, which would price its AGENTS.md",
        base.display(),
        root.display()
    )
    .into())
}

#[test]
fn a_base_inside_a_repository_is_refused() -> TestResult {
    let dir = Scratch::new("yi-repo-free")?;
    std::fs::create_dir_all(dir.join(".git"))?;
    let Err(error) = repo_free(dir.to_path_buf()) else {
        return Err("a repo-bound base was accepted".into());
    };
    if !error.to_string().contains(&dir.display().to_string()) {
        return Err(format!("the refusal does not name {}: {error}", dir.display()).into());
    }
    Ok(())
}

/// Each role's first request body, from a root wired as yi wires one and children spawned
/// through its host, so a child's prefix is the one its production factory builds.
async fn role_bodies(
    workspace: Workspace,
    max_depth: u8,
) -> Result<Vec<(&'static str, Value)>, Box<dyn Error>> {
    let base = repo_free(std::env::temp_dir()).or_else(|_| repo_free(PathBuf::from("/tmp")))?;
    let scratch = Scratch::new_at(&base, "yi-role-prefix")?;
    let ws = scratch.join("ws");
    std::fs::create_dir_all(&ws)?;
    upstream::git(&ws, &["init", "-q", "-b", "main"])?;
    let mode = match workspace {
        Workspace::Bare => PermissionMode::Yolo,
        Workspace::Lane | Workspace::Main | Workspace::Skills => PermissionMode::Auto,
    };
    let broker = std::sync::Arc::new(yi_runtime::PermissionBroker::new(
        mode,
        ws.clone(),
        Vec::new(),
        None,
        tokio::sync::broadcast::channel(8).0,
    ));
    let (port, from) = upstream::stand_in(String::new())?;
    let model = Model {
        base_url: "http://anthropic.invalid".to_owned(),
        ..model()
    };
    let home = scratch.join("home");
    // Invariant: a PATH plugin moves a row by machine; the pinned ripwire sits in HOME.
    let ripwire = yi_tools::plugin::Plugin::named("ripwire").and_then(|it| it.program(&home));
    let ripwire = ripwire.ok_or("no pinned ripwire")?;
    std::fs::create_dir_all(ripwire.parent().ok_or("ripwire has no dir")?)?;
    std::fs::write(&ripwire, "")?;
    let tools = recorded_tools(&home);
    let provider = upstream::stream(&model, port, false)?;
    let (session, host) = upstream::root_at(
        &scratch,
        model,
        provider,
        Some(broker),
        true,
        tools,
        max_depth,
    )?;
    upstream::git(&ws, &["init", "-q", "-b", "main"])?;
    if !matches!(workspace, Workspace::Bare) {
        std::fs::copy(checkout().join("AGENTS.md"), ws.join("AGENTS.md"))?;
        std::fs::write(ws.join("Cargo.toml"), "[workspace]\n")?;
        upstream::git(&ws, &["add", "."])?;
        upstream::git(&ws, &["commit", "-q", "-m", "seed"])?;
    }
    if matches!(workspace, Workspace::Main) && checkout().join("CLAUDE.md").is_file() {
        std::fs::copy(checkout().join("CLAUDE.md"), ws.join("CLAUDE.md"))?;
    }
    if matches!(workspace, Workspace::Skills) {
        let skill = ws.join(".yi/skills/probe/SKILL.md");
        std::fs::create_dir_all(skill.parent().ok_or("no parent")?)?;
        std::fs::write(
            &skill,
            "---\nname: probe\ndescription: A project skill a worker cannot read.\n---\nStep one.\n",
        )?;
    }
    for (_, brief, kwargs) in ROLES {
        match kwargs {
            None => session.prompt(brief)?,
            Some(kwargs) => {
                let kwargs: Map<String, Value> = serde_json::from_str(kwargs)?;
                host.spawn(brief.to_owned(), kwargs)?;
            }
        }
    }
    let plan = session
        .tools()
        .into_iter()
        .find(|tool| tool.definition().name == "plan")
        .ok_or("the root has no plan tool")?;
    let signal = yi_loop::interrupt::InterruptSignal::default();
    let declared = plan
        .execute("plan-reader", serde_json::from_str(PLAN_READER)?, &signal)
        .await;
    if declared.is_error {
        return Err(format!("the plan refused its Reader: {:?}", declared.result.content).into());
    }
    let mut bodies = Vec::new();
    let mut rows = Vec::new();
    for (role, brief, _) in ROLES {
        rows.push((
            role,
            upstream::body_asking(&mut bodies, &from, brief).await?,
        ));
    }
    rows.push((
        "plan_reader",
        upstream::body_asking(&mut bodies, &from, "Which line names the sun?").await?,
    ));
    Ok(rows)
}

/// A plan todo delegated as roles.py's `Reader(partition=["local://notes.txt"], note=...)`
/// writes it, which the root's own engine spawns through its plan tool.
const PLAN_READER: &str = r#"{"op": "init", "goal": "read the notes", "todos": [{
    "label": "read-sun",
    "delegation": {
        "spec": {"role": "reader", "wall": {"deny_write": ["."]}},
        "accept": {"stated": "the todo's contract decides"},
        "context": ["local://notes.txt"],
        "note": "Which line names the sun?"
    }
}]}"#;

fn system_text(body: &Value) -> String {
    body["system"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| block["text"].as_str())
        .collect()
}

/// Every line of `fragment` long enough to be its own, found in `text`: `all` or `any`.
fn lines_of(fragment: &str, text: &str, all: bool) -> bool {
    let mut lines = fragment.lines().filter(|line| line.len() > 40);
    match all {
        true => lines.all(|line| text.contains(line)),
        false => lines.any(|line| text.contains(line)),
    }
}

fn role_text(rows: &[(&str, Value)], role: &str) -> Result<String, Box<dyn Error>> {
    let (_, body) = rows
        .iter()
        .find(|(name, _)| *name == role)
        .ok_or(format!("no {role} row"))?;
    Ok(system_text(body))
}

/// What a supervisor can reach is its request: its own prompt, three tools and no doctrine. An
/// edit tool here is a supervisor that changes files itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_supervisor_is_sent_its_own_prompt_and_only_read_grep_and_plan() -> TestResult {
    let rows = role_bodies(Workspace::Bare, 1).await?;
    let (_, body) =
        (rows.iter().find(|(role, _)| *role == "supervisor")).ok_or("no supervisor row")?;
    let mut tools: Vec<&str> = (body["tools"].as_array().into_iter().flatten())
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    tools.sort_unstable();
    assert_eq!(tools, ["get_context", "grep", "plan", "read"]);
    let prefix = system_text(body);
    assert!(
        prefix.starts_with(include_str!("../src/prompts/supervisor.md")),
        "the supervisor is sent its own identity: {prefix}"
    );
    assert!(
        prefix.contains(yi_runtime::skills::CHILD_POINTER),
        "{prefix}"
    );
    assert!(
        !lines_of(yi_runtime::doctrine_fragment(), &prefix, false),
        "a supervisor reads no root doctrine: {prefix}"
    );
    let seeded = body["messages"].to_string();
    assert!(
        seeded.contains("red sun"),
        "its partition is inlined: {seeded}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn every_role_prefix_is_measured_from_a_production_built_child() -> TestResult {
    let rows = role_bodies(Workspace::Bare, 1).await?;
    let text = |role: &str| role_text(&rows, role);
    let doctrine = yi_runtime::doctrine_fragment();
    let orchestrate = include_str!("../src/prompts/orchestrate.md");
    let reader = text("reader")?;
    assert!(
        reader.starts_with(include_str!("../src/prompts/reader.md")),
        "the reader is sent its own identity: {reader}"
    );
    assert_eq!(
        text("plan_reader")?,
        reader,
        "a plan Reader is sent a reader's prefix"
    );
    assert!(
        !lines_of(doctrine, &text("worker")?, false),
        "a worker reads no doctrine"
    );
    for role in ["root", "leaf", "leaf_orchestrate"] {
        assert!(
            lines_of(doctrine, &text(role)?, true),
            "{role} reads the doctrine"
        );
    }
    let pointer = yi_runtime::skills::CHILD_POINTER;
    for role in ["leaf", "leaf_orchestrate", "worker"] {
        let prefix = text(role)?;
        assert!(
            prefix.contains(pointer),
            "{role} is told where the catalog is: {prefix}"
        );
        assert!(
            !prefix.contains("<skills>"),
            "{role} is sent no catalog: {prefix}"
        );
    }
    let editor = text("worker_editor")?;
    assert!(
        !editor.contains("yi://skills"),
        "a worker with no read is pointed nowhere: {editor}"
    );
    let skilled = role_bodies(Workspace::Skills, 1).await?;
    let editor = role_text(&skilled, "worker_editor")?;
    assert!(
        !editor.contains("<skills>"),
        "a worker with no read attaches no catalog, not even a project skill's: {editor}"
    );
    let delegation = yi_runtime::delegation_fragment();
    assert!(
        lines_of(delegation, &text("root")?, true),
        "the root reads the delegation teaching"
    );
    for role in ["leaf", "leaf_orchestrate"] {
        assert!(
            !lines_of(orchestrate, &text(role)?, false),
            "{role} cannot spawn at max_depth 1, so no trigger attaches the protocol"
        );
        assert!(
            !lines_of(delegation, &text(role)?, false),
            "{role} cannot spawn at max_depth 1, so it reads no delegation teaching"
        );
    }
    Ok(())
}

/// One level deeper than the default, a root child can still spawn, so it reads what a leaf does
/// not: every delegation line, and the protocol once its brief trips the trigger.
#[tokio::test(flavor = "multi_thread")]
async fn a_root_child_that_can_still_spawn_is_sent_the_protocol_and_the_delegation_teaching()
-> TestResult {
    let rows = role_bodies(Workspace::Bare, 2).await?;
    let orchestrate = include_str!("../src/prompts/orchestrate.md");
    let delegation = yi_runtime::delegation_fragment();
    for role in ["leaf", "leaf_orchestrate"] {
        assert!(
            lines_of(delegation, &role_text(&rows, role)?, true),
            "{role} can spawn at max_depth 2, so it reads the delegation teaching"
        );
    }
    assert!(
        lines_of(orchestrate, &role_text(&rows, "leaf_orchestrate")?, true),
        "a triggered child that can spawn reads the orchestrate protocol"
    );
    assert!(
        !lines_of(orchestrate, &role_text(&rows, "leaf")?, false),
        "no trigger, no protocol"
    );
    Ok(())
}

/// Body indexes of the history messages carrying a mark, the system message left out.
fn marked_history(params: &Value) -> Vec<usize> {
    params["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, message)| !matches!(message["role"].as_str(), Some("system" | "developer")))
        .filter(|(_, message)| {
            message["content"]
                .as_array()
                .is_some_and(|parts| parts.iter().any(|part| part["cache_control"].is_object()))
        })
        .map(|(index, _)| index)
        .collect()
}

/// Pops the environment off a rendered body: it is the last message, and no part of it
/// carries a mark.
fn strip_env(params: &yi_ai::breakpoints::Encoded, turn: u32) -> Result<Value, Box<dyn Error>> {
    let mut out = params.clone().into_value();
    let messages = out["messages"].as_array_mut().ok_or("messages")?;
    let last = messages.pop().ok_or("no messages")?;
    let text = last["content"]
        .as_str()
        .or_else(|| last["content"][0]["text"].as_str())
        .unwrap_or("");
    assert!(text.contains(&format!("turn: {turn}")), "{last}");
    let marked = last["content"]
        .as_array()
        .is_some_and(|parts| parts.iter().any(|part| part["cache_control"].is_object()));
    assert!(
        !marked,
        "the environment block is never a breakpoint: {last}"
    );
    Ok(out)
}

/// The D51 invariant over a scripted tool loop, on both dialects: the environment rides
/// `transient` and renders last and bare, every history message request k sent is byte-
/// identical in request k+1, and request k+1's previous-tail mark sits exactly where request
/// k's tail mark was, so it is a read and never a write (#743).
#[test]
fn a_tool_loop_keeps_its_prefix_and_reads_the_previous_tail_on_both_dialects() -> TestResult {
    let env = |turn: u32| {
        user(&format!(
            "<environment>\ncwd: /x\nturn: {turn}\n</environment>"
        ))
    };
    let mut third = second_turn();
    let last_user = third.pop().ok_or("second turn ends with a user")?;
    third.push(faux_assistant_message(
        vec![faux_text("it exports advisor")],
        StopReason::Stop,
    ));
    third.push(last_user);
    let mut second = second_turn();
    second.truncate(3);
    let requests: Vec<LlmContext> = [first_turn(), second, third]
        .into_iter()
        .zip(1..)
        .map(|(messages, turn)| {
            let mut ctx = context(messages)?;
            ctx.transient = vec![env(turn)];
            Ok::<_, Box<dyn Error>>(ctx)
        })
        .collect::<Result<_, _>>()?;
    let anthropic: Vec<yi_ai::breakpoints::Encoded> = requests
        .iter()
        .map(|ctx| build_params(&model(), ctx, &options()))
        .collect();
    let openrouter: Vec<yi_ai::breakpoints::Encoded> = requests
        .iter()
        .map(|ctx| openai::build_params(&openrouter_model(), ctx, &OpenAiOptions::default()))
        .collect();
    for (dialect, bodies) in [("anthropic", anthropic), ("openrouter", openrouter)] {
        let prefixes: Vec<Value> = bodies
            .iter()
            .zip(1..)
            .map(|(body, turn)| strip_env(body, turn))
            .collect::<Result<_, _>>()?;
        for pair in prefixes.windows(2) {
            let (earlier, later) = (&pair[0], &pair[1]);
            assert_prefix_survives_a_turn(earlier, later)?;
            let tail = marked_history(earlier);
            let next = marked_history(later);
            assert_eq!(
                tail.last(),
                next.get(next.len().wrapping_sub(2)),
                "{dialect}: the previous tail is re-marked where it was: {tail:?} then {next:?}"
            );
            assert!(
                next.last().is_some_and(|last| Some(last) > tail.last()),
                "{dialect}: the tail moves forward: {tail:?} then {next:?}"
            );
        }
    }
    Ok(())
}

/// The session's own `read`, as the loop calls it.
fn read_through(tools: &SessionTools, path: &str) -> Result<(bool, String), Box<dyn Error>> {
    let read = tools
        .iter()
        .find(|tool| tool.definition().name == "read")
        .ok_or("no read tool")?;
    let mut input = Map::new();
    input.insert("path".to_owned(), json!(path));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let signal = yi_loop::interrupt::InterruptSignal::default();
    let outcome = runtime.block_on(read.execute("call-1", input, &signal));
    let text = match outcome.result.content.first() {
        Some(Content::Text { text, .. }) => text.clone(),
        _ => String::new(),
    };
    Ok((outcome.is_error, text))
}

/// Dies with a tool that speaks, records or acts running behind a failed call: `ask_user`, `offer`
/// and `annotate` are read-kind, and a job `wait` or a plain `ls` is read-kind for that call.
#[test]
fn only_a_lookup_runs_behind_a_failed_call() -> TestResult {
    let (_root, _, tools, _) = session_tools()?;
    let args = json!({ "on": "job", "command": "ls", "path": "a.txt" });
    let args = args.as_object().cloned().unwrap_or_default();
    let mut looks: Vec<String> = (tools.iter())
        .filter(|tool| tool.runs_after_failure(&args))
        .map(|tool| tool.name().into_owned())
        .collect();
    looks.sort();
    let lookups = [
        "get_context",
        "grep",
        "read",
        "session_search",
        "web_search",
    ];
    assert_eq!(looks, lookups);
    Ok(())
}

/// Every description the model may read: the session's tools, and `show`, which only a session
/// whose client can show things carries.
fn described(tools: &[std::sync::Arc<dyn yi_loop::tool::AgentTool>]) -> Vec<String> {
    tools
        .iter()
        .map(|tool| tool.definition().description)
        .collect()
}

/// A description that defers its guide is only honest if the session's own `read` serves the
/// address it names; the edit guide is the grammar file itself, byte for byte.
#[test]
fn every_deferred_guide_is_one_read_away() -> TestResult {
    let (root, _, tools, _) = session_tools()?;
    let mut pointed: Vec<String> = Vec::new();
    for description in described(&tools) {
        for rest in description.split("yi://tools/").skip(1) {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            let address = format!("yi://tools/{name}");
            let (failed, guide) = read_through(&tools, &address)?;
            assert!(!failed, "{address}: {guide}");
            assert!(
                guide.len() > description.len(),
                "{address} serves less than the summary pointing at it: {guide}"
            );
            if address == "yi://tools/edit" {
                let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../tools/src/hashline/prompt.md");
                assert_eq!(guide, std::fs::read_to_string(source)?);
            }
            pointed.push(address);
        }
    }
    let skill = root.join("home/.yi/skills/probe/SKILL.md");
    std::fs::create_dir_all(skill.parent().ok_or("no parent")?)?;
    std::fs::write(
        &skill,
        "---\nname: probe\ndescription: A probe.\n---\nStep one.\n",
    )?;
    let (failed, served) = read_through(&tools, "yi://skills/probe")?;
    assert!(!failed, "{served}");
    assert_eq!(served, std::fs::read_to_string(&skill)?);
    pointed.sort();
    assert_eq!(
        pointed,
        [
            "yi://tools/annotate",
            "yi://tools/answer",
            "yi://tools/ask_user",
            "yi://tools/edit",
            "yi://tools/get_context",
            "yi://tools/offer",
            "yi://tools/plan",
            "yi://tools/session_new",
            "yi://tools/session_search",
            "yi://tools/show",
            "yi://tools/todo",
            "yi://tools/wait",
            "yi://tools/web_search"
        ]
    );
    Ok(())
}

/// The surface lock holds only each tool's one-line summary, so the guide body it stopped
/// showing is pinned here: a sentence lost from a guide fails rather than shipping quiet.
#[test]
fn every_deferred_guide_body_is_locked() -> TestResult {
    use sha2::{Digest, Sha256};

    let lock = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tool_guides.txt"),
    )?;
    let (_, _, tools, _) = session_tools()?;
    let mut moved: Vec<String> = Vec::new();
    let mut pointed = 0;
    for description in described(&tools) {
        for rest in description.split("yi://tools/").skip(1) {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            let address = format!("yi://tools/{name}");
            let want = lock
                .lines()
                .find_map(|line| line.strip_prefix(&format!("{name} ")))
                .ok_or_else(|| format!("{address} has no pinned guide hash"))?;
            let (failed, guide) = read_through(&tools, &address)?;
            assert!(!failed, "{address}: {guide}");
            let got = format!("{:x}", Sha256::digest(guide.as_bytes()));
            if got != want {
                moved.push(format!("{name} {got}"));
            }
            pointed += 1;
        }
    }
    assert!(
        moved.is_empty(),
        "guide bodies moved; re-pin tests/fixtures/tool_guides.txt: {moved:?}"
    );
    assert_eq!(
        lock.lines().filter(|line| !line.trim().is_empty()).count(),
        pointed,
        "the lock names a guide no description points at"
    );
    Ok(())
}

fn without_prose(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, nested)| *key != "description" || !nested.is_string())
                .map(|(key, nested)| (key.clone(), without_prose(nested)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_prose).collect()),
        other => other.clone(),
    }
}

/// The plan table drops field prose to its guide; a type, enum, bound or required key dropped
/// with it would change what the provider validates and decodes.
#[test]
fn the_plan_table_keeps_every_key_but_the_nested_prose() -> TestResult {
    let full = yi_runtime::plan::tool::schema();
    let table = tool_defs()?
        .into_iter()
        .find(|def| def.name == "plan")
        .ok_or("no plan tool")?
        .parameters;
    assert_eq!(without_prose(&table), without_prose(&full));
    for (name, property) in table["properties"].as_object().ok_or("no properties")? {
        let mut bare = without_prose(property);
        if let (Some(own), Some(map)) = (property.get("description"), bare.as_object_mut()) {
            map.insert("description".to_owned(), own.clone());
        }
        assert_eq!(&bare, property, "{name} keeps prose below the top level");
    }
    Ok(())
}

/// Every tool a root session's model can call and every plugin is covered by a skill (a shipped
/// `SKILL.md` saying `covers:`, or a `yi://tools/` guide) or sits in `PENDING`, which only shrinks.
#[test]
fn every_model_tool_and_plugin_is_covered_by_a_skill_or_pending() -> Result<(), Box<dyn Error>> {
    const PENDING: [&str; 0] = [];
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut declared = std::collections::BTreeSet::new();
    let mut dirs = vec![repo.join("skills"), repo.join("python/skills")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.file_name().is_some_and(|name| name == "SKILL.md") {
                let text = std::fs::read_to_string(&path)?;
                if let Some(covers) = yi_runtime::skills::frontmatter(&text).get("covers") {
                    declared.extend(covers.split(',').map(|item| item.trim().to_owned()));
                }
            }
        }
    }
    let major: std::collections::BTreeSet<String> = (tool_defs()?.iter())
        .map(|def| format!("tool:{}", def.name))
        .chain([format!("tool:{}", yi_tools::Tool::name(&lsp_tool()))])
        .chain(
            yi_tools::plugin::PLUGINS
                .iter()
                .map(|plugin| format!("plugin:{}", plugin.name)),
        )
        .collect();
    let resolver = yi_runtime::fetch::Resolver::new(repo.clone(), yi_runtime::Wall::default());
    let guided = |item: &str| {
        item.strip_prefix("tool:").is_some_and(|tool| {
            (format!("yi://tools/{tool}").parse()).is_ok_and(|url| resolver.fetch(&url).is_ok())
        })
    };
    let covered = |item: &str| declared.contains(item) || guided(item);
    let missing: Vec<&String> = (major.iter())
        .filter(|item| !covered(item) && !PENDING.contains(&item.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "add a skill whose frontmatter says `covers: ` one of {missing:?}"
    );
    let gone: Vec<&&str> = PENDING
        .iter()
        .filter(|item| !major.contains(**item))
        .collect();
    assert!(
        gone.is_empty(),
        "remove {gone:?} from PENDING: no such tool or plugin"
    );
    let settled: Vec<&&str> = PENDING.iter().filter(|item| covered(item)).collect();
    assert!(
        settled.is_empty(),
        "remove {settled:?} from PENDING: it has a skill now"
    );
    let stale: Vec<&String> = declared
        .iter()
        .filter(|item| !major.contains(*item))
        .collect();
    assert!(
        stale.is_empty(),
        "a skill covers {stale:?}, which no longer exists: delete or retarget it"
    );
    Ok(())
}

/// Words only Yi's own repository can act on: a model told them in someone else's project is told
/// to run tools it does not have.
const REPOSITORY_ONLY_WORDS: [&str; 9] = [
    "crates/",
    "just check",
    "just land",
    "just refine",
    "tui-see",
    "nextest",
    "faux/faux-1",
    "yi tui --headless",
    ".ruler",
];

/// The prompt and every skill a session in another project can list name nothing of Yi's
/// repository: the doctrine and skills were distilled from its house rules, and leaked them.
#[test]
fn a_project_that_is_not_yis_is_taught_nothing_of_yis_repository() -> TestResult {
    use yi_runtime::ext::{ExtOptions, install};

    let root = Scratch::new("yi-not-yis")?;
    let (cwd, home) = (root.join("shop"), root.join("home"));
    std::fs::create_dir_all(&cwd)?;
    let bundle = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/yi");
    scratch::copy_tree(&bundle, &home.join(".yi/skills/yi"))?;
    let mut host = install(ExtOptions {
        cwd: cwd.clone(),
        home: home.clone(),
        mode: PermissionMode::Ask,
        user_system: String::new(),
        schema_instruction: None,
        context_window: 128_000,
        global_skills: Vec::new(),
        pointer: None,
        source: None,
        can_delegate: true,
    });
    host.start(None, false);
    let mut taught = vec![("the system prompt".to_owned(), host.system_prompt())];
    for skill in yi_runtime::skills::discover(&cwd, &home) {
        taught.push((skill.name.clone(), std::fs::read_to_string(&skill.path)?));
    }
    assert!(
        taught.len() > 20,
        "the bundle was listed: {} sources",
        taught.len()
    );
    let leaks: Vec<String> = (taught.iter())
        .flat_map(|(source, text)| {
            (REPOSITORY_ONLY_WORDS.iter())
                .filter(|word| text.contains(**word))
                .map(move |word| format!("{source}: {word}"))
        })
        .collect();
    assert!(
        leaks.is_empty(),
        "taught outside Yi's repository: {leaks:?}"
    );
    Ok(())
}

/// The repository root, for a resolver that only serves `yi://tools` documents.
fn repo() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A deferred tool's table entry is its schema with every below-root description gone: the
/// provider still validates the same keys, and only the prose moves to `yi://tools/<name>`.
#[test]
fn a_deferred_tool_keeps_the_shape_the_provider_validates() -> TestResult {
    let (_, _, tools, _) = session_tools()?;
    let resolver = yi_runtime::fetch::Resolver::new(repo(), yi_runtime::Wall::default());
    for tool in &tools {
        let def = tool.definition();
        if !yi_runtime::is_deferred(&def.name) {
            continue;
        }
        let address = format!("yi://tools/{}/schema", def.name);
        let full: Value = serde_json::from_str(&resolver.fetch(&address.parse()?)?.text)?;
        assert_eq!(
            def.parameters,
            yi_tools::shape_only(&full),
            "{}: the table entry is not the shape of its schema",
            def.name
        );
    }
    Ok(())
}

/// The const names exactly the tools whose table entry drops its prose, and the served schema
/// agrees: a tool that starts deferring undeclared, or a declared name no tool carries, fails.
#[test]
fn the_deferred_set_is_the_one_the_census_names() -> TestResult {
    let (_, _, tools, _) = session_tools()?;
    let resolver = yi_runtime::fetch::Resolver::new(repo(), yi_runtime::Wall::default());
    let mut named: Vec<String> = Vec::new();
    for tool in &tools {
        let def = tool.definition();
        let address = format!("yi://tools/{}/schema", def.name);
        let full = address
            .parse()
            .ok()
            .and_then(|url| resolver.fetch(&url).ok())
            .and_then(|fetched| serde_json::from_str::<Value>(&fetched.text).ok());
        let deferring = full.is_some_and(|full| full != def.parameters);
        assert_eq!(
            deferring,
            yi_runtime::is_deferred(&def.name),
            "{}: the const and the table disagree",
            def.name
        );
        if deferring {
            named.push(def.name);
        }
    }
    named.sort();
    assert_eq!(named, yi_runtime::DEFERRED.to_vec());
    Ok(())
}

/// A live session serves its own `yi://tools`, whole and shape-only, from the table it has now.
#[test]
fn a_live_session_serves_its_own_tool_index() -> TestResult {
    let (_, host, tools, session) = session_tools()?;
    let resolver = host.resolver().ok_or("no resolver")?;
    let text = resolver.fetch(&"yi://tools".parse()?)?.text;
    let (whole, shaped) = text.split_once("Shape only:").ok_or("no shape-only")?;
    for def in tools.iter().map(|tool| tool.definition()) {
        let half = if yi_runtime::is_deferred(&def.name) {
            shaped
        } else {
            whole
        };
        assert!(
            half.contains(&format!("- {}: ", def.name)),
            "{} is not in its half:\n{text}",
            def.name
        );
    }
    let keep = tools.first().cloned().ok_or("no tools")?;
    session.set_tools(vec![keep.clone()]);
    let live = resolver.fetch(&"yi://tools".parse()?)?.text;
    let kept = keep.definition().name;
    assert!(live.contains(&format!("- {kept}: ")), "{live}");
    let rows = live.lines().filter(|line| line.starts_with("- ")).count();
    assert_eq!(rows, 1, "{live}");
    let gone = tools.iter().find(|tool| tool.definition().name != kept);
    let prefix = format!("- {}: ", gone.ok_or("one tool")?.definition().name);
    assert!(!live.contains(&prefix), "{live}");
    Ok(())
}

/// A call a deferred tool refuses names the address its parameter prose moved to; a core tool's
/// refusal names nothing, because its description is already whole.
#[test]
fn a_deferred_tools_refusal_names_the_address() -> TestResult {
    let (_, _, tools, _) = session_tools()?;
    let validate = |name: &str, args: Value| -> Result<(), String> {
        let tool = tools
            .iter()
            .find(|tool| tool.definition().name == name)
            .ok_or_else(|| format!("no {name} tool"))?;
        let args = args.as_object().ok_or("not an object")?.clone();
        tool.validate(&args)
    };
    let refused = validate("ask_user", json!({}))
        .err()
        .ok_or("ask_user accepted an empty call")?;
    assert!(refused.contains("yi://tools/ask_user/schema"), "{refused}");
    let core = validate("spec", json!({}))
        .err()
        .ok_or("spec accepted an empty call")?;
    assert!(!core.contains("yi://tools/"), "{core}");
    Ok(())
}

/// A user's words reach a skill only through its phrases. `har*` copies are locked to a source
/// outside this repository (`check_skills_sync.py`), so their phrases are written there.
#[test]
fn every_skill_here_carries_phrases_that_fire_only_when_they_should() -> TestResult {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut wrong = Vec::new();
    let mut read = 0_usize;
    for dir in ["skills/yi", ".ruler/skills", ".yi/skills"] {
        for entry in std::fs::read_dir(repo.join(dir))? {
            let path = entry?.path().join("SKILL.md");
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let fields = yi_runtime::skills::frontmatter(&text);
            let name = fields.get("name").cloned().unwrap_or_default();
            if name == "har" || name.starts_with("har-") {
                continue;
            }
            read += 1;
            wrong.extend(
                (phrase_faults(&fields).into_iter()).map(|fault| format!("{name}: {fault}")),
            );
        }
    }
    assert!(read > 70, "only {read} skills read");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// What is wrong with one skill's `match_phrases:` and `near_miss:`; the bounds are the ones
/// `write-skill` teaches.
fn phrase_faults(fields: &std::collections::BTreeMap<String, String>) -> Vec<String> {
    use yi_runtime::skills::matching::{Matcher, phrases};
    let own = phrases(fields);
    let near: Vec<&str> = (fields
        .get("near_miss")
        .map(String::as_str)
        .unwrap_or_default())
    .lines()
    .map(str::trim)
    .filter(|line| !line.is_empty())
    .collect();
    let lone = own.iter().filter(|text| !text.contains(' ')).count();
    let mut faults = Vec::new();
    if !(12..=24).contains(&own.len()) {
        faults.push(format!("{} phrases, not 12 to 24", own.len()));
    }
    if lone > 3 {
        faults.push(format!("{lone} phrases of one word, not 3 at most"));
    }
    if near.len() < 4 {
        faults.push(format!("{} near misses, not 4 at least", near.len()));
    }
    let hears = |phrase: &str, line: &str| {
        !Matcher::new([("own", vec![phrase.to_owned()])])
            .hits(line)
            .is_empty()
    };
    for (at, one) in own.iter().enumerate() {
        if !hears(one, one) {
            faults.push(format!("`{one}` never fires"));
        }
        for other in own.iter().skip(at + 1) {
            if hears(one, other) && hears(other, one) {
                faults.push(format!("`{one}` and `{other}` are one phrase"));
            }
        }
    }
    let words: Vec<&str> = (own.iter()).flat_map(|text| text.split(' ')).collect();
    let matcher = Matcher::new([("own", own.clone())]);
    for line in near {
        if !words.iter().any(|word| hears(word, line)) {
            faults.push(format!("near miss shares no word with a phrase: {line}"));
        }
        for hit in matcher.hits(line) {
            faults.push(format!("`{}` fires on its near miss: {line}", hit.phrase));
        }
    }
    faults
}

/// Dies when the check above lets a thin or trigger-happy skill through, at each bound and past it.
#[test]
fn a_skill_with_too_few_phrases_or_a_firing_near_miss_is_named() {
    let faults = |count: usize, lone: usize, near: &[&str]| {
        let words = (0..count).map(|at| {
            let word = char::from(b'a' + u8::try_from(at).unwrap_or(0))
                .to_string()
                .repeat(4);
            if at < lone {
                word
            } else {
                format!("polish {word}")
            }
        });
        let rows = words.collect::<Vec<_>>().join(" | ");
        phrase_faults(&std::collections::BTreeMap::from([
            ("match_phrases".to_owned(), format!("ask: {rows}")),
            ("near_miss".to_owned(), near.join("\n")),
        ]))
    };
    let quiet = ["polish one", "polish two", "polish three", "polish four"];
    for count in [12, 24] {
        assert_eq!(faults(count, 3, &quiet), Vec::<String>::new());
    }
    assert_eq!(faults(11, 0, &quiet), ["11 phrases, not 12 to 24"]);
    assert_eq!(faults(25, 0, &quiet), ["25 phrases, not 12 to 24"]);
    assert_eq!(
        faults(12, 4, &quiet),
        ["4 phrases of one word, not 3 at most"]
    );
    assert_eq!(
        faults(12, 0, &quiet[..3]),
        ["3 near misses, not 4 at least"]
    );
    assert_eq!(
        faults(
            12,
            0,
            &[
                "polish one",
                "polish two",
                "polish three",
                "polish the llll now"
            ]
        ),
        ["`polish llll` fires on its near miss: polish the llll now"]
    );
    assert_eq!(
        faults(
            12,
            0,
            &["polish one", "polish two", "polish three", "unrelated"]
        ),
        ["near miss shares no word with a phrase: unrelated"]
    );
    let twice = "ask: file issue | file an issue | open ticket | why";
    let twice = phrase_faults(&std::collections::BTreeMap::from([
        ("match_phrases".to_owned(), twice.to_owned()),
        (
            "near_miss".to_owned(),
            "file it\nopen it\nan issue\na ticket".to_owned(),
        ),
    ]));
    assert_eq!(
        twice,
        [
            "4 phrases, not 12 to 24",
            "`file issue` and `file an issue` are one phrase",
            "`why` never fires"
        ]
    );
}
