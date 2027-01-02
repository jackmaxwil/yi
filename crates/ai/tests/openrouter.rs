use serde_json::json;
use std::error::Error;
use std::io::{BufReader, Write};
use std::net::TcpListener;
use yi_ai::catalog::Catalog;
use yi_ai::openai::{ChunkMapper, OpenAiOptions, build_params};
use yi_ai::request::ProxyConfig;
use yi_types::event::AssistantMessageEvent;
use yi_types::message::{
    AgentMessage, Content, ENVIRONMENT_TAG, RAW_STOP_IN_BAND_ERROR, StopReason, Usage, UserContent,
};
use yi_types::model::{Effort, LlmContext, Model, SYSTEM_BLOCK_SEPARATOR};

type TestResult = Result<(), Box<dyn Error>>;

const TARGET: &str = "deepseek/deepseek-v4-flash-0731";

fn target_model() -> Result<Model, Box<dyn Error>> {
    Catalog::bundled()
        .get("openrouter", TARGET)
        .cloned()
        .ok_or_else(|| format!("bundled catalog is missing openrouter/{TARGET}").into())
}

pub(crate) fn history_context() -> LlmContext {
    LlmContext {
        cache_ttl: yi_types::model::Ttl::Min5,
        cache_tail: true,
        system_prompt: "be terse".to_owned(),
        messages: vec![
            AgentMessage::user_input(UserContent::Text("hi".to_owned()), 0),
            AgentMessage::Assistant {
                content: vec![Content::Text {
                    text: "hello".to_owned(),
                    text_signature: None,
                }],
                api: "openai-completions".to_owned(),
                provider: "openrouter".to_owned(),
                model: TARGET.to_owned(),
                response_model: None,
                response_id: None,
                diagnostics: None,
                usage: Usage::zero(),
                stop_reason: StopReason::Stop,
                deferred: None,
                error_message: None,
                raw_stop_reason: None,
                end_turn: None,
                timestamp: 0,
            },
            AgentMessage::user_input(UserContent::Text("again".to_owned()), 0),
        ],
        transient: Vec::new(),
        schema: None,
        shared_through: None,
        reuse: yi_types::model::Reuse::Loop,
        tools: None,
        tool_choice: None,
    }
}

#[test]
fn bundled_catalog_resolves_the_dev_target_model() -> TestResult {
    let model = target_model()?;
    assert_eq!(model.api, "openai-completions");
    assert_eq!(model.base_url, "https://openrouter.ai/api/v1");
    assert!(model.reasoning);
    Ok(())
}

#[test]
fn build_params_honors_the_openrouter_compat_flags() -> TestResult {
    let model = target_model()?;
    let params = build_params(
        &model,
        &history_context(),
        &OpenAiOptions {
            reasoning_effort: Some(Effort::High),
            session_id: Some("session-1".to_owned()),
            ..OpenAiOptions::default()
        },
    );

    assert_eq!(params["messages"][0]["role"], "system");
    assert_eq!(params["reasoning"], json!({"effort": "high"}));
    assert!(params.get("reasoning_effort").is_none());
    assert!(params.get("store").is_none());
    assert!(params.get("prompt_cache_key").is_none());
    // The family's affinity key: OpenRouter keeps one session's requests on one upstream.
    assert_eq!(params["session_id"], "session-1");
    assert!(
        params.get("cache_control").is_none(),
        "an automatic-cache route gets no breakpoint"
    );
    let assistant = &params["messages"][2];
    assert_eq!(assistant["role"], "assistant");
    assert_eq!(assistant["reasoning_content"], "");
    Ok(())
}

/// A tool-loop request as the loop sends it: a three-block system prompt, a tool round trip,
/// and the per-request environment block in `transient`, rendered last.
fn tool_loop_context() -> LlmContext {
    let mut context = history_context();
    context.system_prompt = ["identity", "mode", "yard"].join(SYSTEM_BLOCK_SEPARATOR);
    // A loop request carries its tool table, as the loop sends it.
    context.tools = Some(vec![yi_types::model::ToolDef {
        name: "bash".to_owned(),
        description: "run".to_owned(),
        parameters: json!({"type": "object", "properties": {"command": {"type": "string"}}}),
        freeform: None,
    }]);
    context.messages.push(AgentMessage::Assistant {
        content: vec![Content::ToolCall {
            id: "call_1".to_owned(),
            name: "bash".to_owned(),
            arguments: serde_json::Map::from_iter([("command".to_owned(), json!("ls"))]),
            thought_signature: None,
            namespace: None,
        }],
        api: "openai-completions".to_owned(),
        provider: "openrouter".to_owned(),
        model: TARGET.to_owned(),
        response_model: None,
        response_id: None,
        diagnostics: None,
        usage: Usage::zero(),
        stop_reason: StopReason::ToolUse,
        deferred: None,
        error_message: None,
        raw_stop_reason: None,
        end_turn: None,
        timestamp: 0,
    });
    context.messages.push(AgentMessage::ToolResult {
        tool_call_id: "call_1".to_owned(),
        tool_name: "bash".to_owned(),
        content: vec![Content::Text {
            text: "Cargo.toml\nsrc".to_owned(),
            text_signature: None,
        }],
        details: None,
        usage: None,
        added_tool_names: None,
        is_error: false,
        timestamp: 0,
    });
    context.transient.push(AgentMessage::user_input(
        UserContent::Text(format!("{ENVIRONMENT_TAG}\nturn: 3\n</environment>")),
        0,
    ));
    context
}

fn marks(params: &serde_json::Value) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for (index, message) in params["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        for part in message["content"].as_array().into_iter().flatten() {
            if !part["cache_control"].is_null() {
                found.push((index, message["role"].as_str().unwrap_or("").to_owned()));
            }
        }
    }
    found
}

/// Row 91 of the dogfood ledger: a Claude id newer than the bundle comes from the fetched
/// catalog with no cache flag, and with no mark Anthropic caches nothing (#742). The
/// breakpoints sit on the system, the previous request's tail (the user turn ahead of the last reply)
/// and the tail, and the environment in `transient` stays bare (#743).
#[test]
fn a_claude_newer_than_the_bundle_marks_its_system_and_the_block_before_the_environment()
-> TestResult {
    let fetched = Model {
        id: "anthropic/claude-opus-5.5".to_owned(),
        ..model("anthropic/claude-opus-5")?
    };
    let params = build_params(&fetched, &tool_loop_context(), &OpenAiOptions::default());
    let messages = params["messages"].as_array().ok_or("messages")?;
    assert_eq!(
        marks(&params),
        [
            (0, "system".to_owned()),
            (3, "user".to_owned()),
            (5, "tool".to_owned())
        ]
    );
    assert_eq!(
        messages[0]["content"][0]["text"],
        "identity\n\nmode\n\nyard"
    );
    assert_eq!(messages[5]["content"][0]["text"], "Cargo.toml\nsrc");
    let environment = messages.last().ok_or("no environment")?;
    assert!(environment["content"].is_string(), "{environment}");
    assert!(
        params.get("cache_control").is_none(),
        "a root mark lands on the environment"
    );
    Ok(())
}

/// Every OpenRouter route gets the same three marks and never a root one: Anthropic and
/// OpenAI's explicit engines need them, the automatic ones ignore them, and Gemini keeps
/// only the system mark because it re-snapshots whatever the last mark covers.
#[test]
fn every_openrouter_route_marks_the_stable_prefix_and_never_the_environment() -> TestResult {
    let context = tool_loop_context();
    let routes: Vec<Model> = Catalog::bundled()
        .models()
        .into_iter()
        .filter(|model| model.provider == "openrouter" && model.api == "openai-completions")
        .collect();
    assert!(routes.len() > 100, "{} routes", routes.len());
    for model in routes {
        let params = build_params(&model, &context, &OpenAiOptions::default());
        let found = marks(&params);
        let last = params["messages"]
            .as_array()
            .map_or(0, Vec::len)
            .saturating_sub(1);
        assert!(params.get("cache_control").is_none(), "{}", model.id);
        assert_eq!(
            found.first().map(|(index, _)| *index),
            Some(0),
            "{}",
            model.id
        );
        assert!(
            found.iter().all(|(index, _)| *index != last),
            "{}: {found:?}",
            model.id
        );
        let expected = if model.id.contains("gemini") { 1 } else { 3 };
        assert_eq!(found.len(), expected, "{}: {found:?}", model.id);
    }
    Ok(())
}

/// OpenRouter documents `cache_control` on text parts only (#742): a turn that ends in an image
/// keeps its tail mark on its last text part, and no image part carries one.
#[test]
fn an_image_turn_marks_its_last_text_part_and_never_the_image() -> TestResult {
    let text = |text: &str| Content::Text {
        text: text.to_owned(),
        text_signature: None,
    };
    let mut context = tool_loop_context();
    context.messages.push(AgentMessage::user_input(
        UserContent::Blocks(vec![
            text("compare these"),
            text("the second is newer"),
            Content::Image {
                data: crate::images::PNG.to_owned(),
                mime_type: "image/png".to_owned(),
            },
        ]),
        0,
    ));
    let params = build_params(
        &model("anthropic/claude-haiku-4.5")?,
        &context,
        &OpenAiOptions::default(),
    );
    let messages = params["messages"].as_array().ok_or("messages")?;
    let turn = messages.len().checked_sub(2).ok_or("no turn")?;
    let marked: Vec<(usize, usize)> = messages
        .iter()
        .enumerate()
        .flat_map(|(index, message)| {
            let parts = message["content"].as_array().cloned().unwrap_or_default();
            parts
                .into_iter()
                .enumerate()
                .filter(|(_, part)| !part["cache_control"].is_null())
                .map(move |(at, _)| (index, at))
        })
        .collect();
    assert_eq!(marked.last(), Some(&(turn, 1)), "{marked:?}");
    assert_eq!(messages[turn]["content"][2]["type"], "image_url");
    Ok(())
}

#[test]
fn a_direct_openai_compatible_route_gets_no_marks_and_no_separator() -> TestResult {
    let direct = Model {
        base_url: "https://api.deepseek.com/v1".to_owned(),
        provider: "deepseek".to_owned(),
        ..target_model()?
    };
    let params = build_params(&direct, &tool_loop_context(), &OpenAiOptions::default());
    assert!(marks(&params).is_empty());
    assert_eq!(params["messages"][0]["content"], "identity\n\nmode\n\nyard");
    Ok(())
}

#[test]
fn build_params_defaults_reasoning_effort_to_none_when_unset() -> TestResult {
    let model = target_model()?;
    let params = build_params(&model, &history_context(), &OpenAiOptions::default());
    assert_eq!(params["reasoning"], json!({"effort": "none"}));
    Ok(())
}

/// Incident: a relay answered with `"usage": {}` and zero counts on a reply that had text; the turn
/// was stored as a measured zero instead of unknown.
#[test]
fn a_usage_object_that_counts_nothing_stores_the_turn_as_unknown() -> TestResult {
    let model = target_model()?;
    for usage in [
        json!({}),
        json!({"prompt_tokens": 0, "completion_tokens": 0}),
    ] {
        let mut mapper = ChunkMapper::new(&model);
        mapper.push_chunk(&json!({"id": "g", "choices": [{"delta": {"content": "hi"}}]}));
        mapper.push_chunk(
            &json!({"id": "g", "choices": [{"delta": {}, "finish_reason": "stop"}],
                                  "usage": usage}),
        );
        let events = mapper.finish();
        let Some(yi_types::event::AssistantMessageEvent::Done {
            message: AgentMessage::Assistant { usage: stored, .. },
            ..
        }) = events.last()
        else {
            return Err(format!("expected done event: {:?}", events.last()).into());
        };
        assert!(stored.unknown, "{usage}: {stored:?}");
    }
    Ok(())
}

#[test]
fn chunk_mapper_captures_openrouter_reasoning_deltas_and_cached_usage() -> TestResult {
    let model = target_model()?;
    let mut mapper = ChunkMapper::new(&model);
    for chunk in [
        json!({"id": "gen-1", "choices": [{"delta": {"reasoning": "thinking about it"}}]}),
        json!({"id": "gen-1", "choices": [{"delta": {"content": "the answer"}}]}),
        json!({"id": "gen-1", "choices": [{"delta": {}, "finish_reason": "stop"}],
               "usage": {"prompt_tokens": 100, "completion_tokens": 20, "cost": 0.000123,
                          "prompt_tokens_details": {"cached_tokens": 60}}}),
    ] {
        mapper.push_chunk(&chunk);
    }
    let events = mapper.finish();
    let Some(yi_types::event::AssistantMessageEvent::Done { reason, message }) = events.last()
    else {
        return Err(format!("expected done event: {:?}", events.last()).into());
    };
    let AgentMessage::Assistant { content, usage, .. } = message else {
        return Err("expected assistant message".into());
    };
    assert_eq!(*reason, StopReason::Stop);
    assert!(content.iter().any(|block| matches!(
        block,
        Content::Thinking { thinking, thinking_signature, .. }
            if thinking == "thinking about it" && thinking_signature.as_deref() == Some("reasoning")
    )));
    assert!(content.iter().any(|block| matches!(
        block,
        Content::Text { text, .. } if text == "the answer"
    )));
    assert_eq!(usage.cache_read, 60);
    assert_eq!(usage.input, 40);
    assert_eq!(usage.output, 20);
    assert_eq!(
        usage.cost.total.as_f64(),
        Some(0.000123),
        "the account charge outranks the catalog estimate"
    );
    Ok(())
}

/// Dies with a $0 write beside a $0.05 charge: Bedrock bills Kimi's cache writes, which the
/// catalog cannot price, so the write is what the charge leaves after the parts it can price.
/// The usage chunk is the one Bedrock answered a 9,874-token Kimi probe with on 2026-12-07.
#[test]
fn an_unpriced_cache_write_takes_the_rest_of_the_charge() -> TestResult {
    let model = model("moonshotai/kimi-k2.6")?;
    let mut mapper = ChunkMapper::new(&model);
    for chunk in [
        json!({"id": "gen-1", "choices": [{"delta": {"content": "OK"}}]}),
        json!({"id": "gen-1", "provider": "Amazon Bedrock",
               "choices": [{"delta": {}, "finish_reason": "stop"}],
               "usage": {"prompt_tokens": 9874, "completion_tokens": 64, "cost": 0.050003,
                          "prompt_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 9867},
                          "cost_details": {"upstream_inference_prompt_cost": 0.049363,
                                           "upstream_inference_completions_cost": 0.00064}}}),
    ] {
        mapper.push_chunk(&chunk);
    }
    let Some(yi_types::event::AssistantMessageEvent::Done { message, .. }) = mapper.finish().pop()
    else {
        return Err("expected a done event".into());
    };
    let AgentMessage::Assistant { usage, .. } = message else {
        return Err("expected an assistant message".into());
    };
    let part = |number: &serde_json::Number| number.as_f64().unwrap_or(f64::NAN);
    let cost = &usage.cost;
    let sum =
        part(&cost.input) + part(&cost.output) + part(&cost.cache_read) + part(&cost.cache_write);
    assert_eq!(usage.cache_write, 9867);
    assert!(part(&cost.cache_write) > 0.049, "{cost:?}");
    assert!(
        (sum - 0.050003).abs() < 1e-9,
        "the parts add up to the charge: {cost:?}"
    );
    assert!(
        (part(&cost.output) - 0.00064).abs() < 1e-12,
        "the output is the host's completions cost: {cost:?}"
    );
    Ok(())
}

/// Dies when the catalog's Kimi input rate stands in for what InferenceNet billed: $0.0731646
/// for 27,098 uncached K3.1 Pro prompt tokens on 2026-12-07; the bundled catalog carries K2.6.
#[test]
fn the_hosts_own_prompt_and_completion_costs_set_the_parts() -> TestResult {
    let model = model("moonshotai/kimi-k2.6")?;
    let mut mapper = ChunkMapper::new(&model);
    for chunk in [
        json!({"id": "gen-1", "choices": [{"delta": {"content": "OK"}}]}),
        json!({"id": "gen-1", "provider": "InferenceNet",
               "choices": [{"delta": {}, "finish_reason": "stop"}],
               "usage": {"prompt_tokens": 27098, "completion_tokens": 87, "cost": 0.0743391,
                          "prompt_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 0},
                          "cost_details": {"upstream_inference_prompt_cost": 0.0731646,
                                           "upstream_inference_completions_cost": 0.0011745}}}),
    ] {
        mapper.push_chunk(&chunk);
    }
    let Some(yi_types::event::AssistantMessageEvent::Done { message, .. }) = mapper.finish().pop()
    else {
        return Err("expected a done event".into());
    };
    let AgentMessage::Assistant { usage, .. } = message else {
        return Err("expected an assistant message".into());
    };
    let part = |number: &serde_json::Number| number.as_f64().unwrap_or(f64::NAN);
    let cost = &usage.cost;
    assert!((part(&cost.input) - 0.0731646).abs() < 1e-12, "{cost:?}");
    assert!((part(&cost.output) - 0.0011745).abs() < 1e-12, "{cost:?}");
    assert_eq!(
        (part(&cost.cache_read), part(&cost.cache_write)),
        (0.0, 0.0)
    );
    Ok(())
}

/// The 429 OpenRouter sent a DeepSeek nitro request on 2026-11-29, `user_id` scrubbed.
const BASETEN_429: &str = r#"HTTP 429: {"error":{"message":"Provider returned error","code":429,"metadata":{"raw":"deepseek/deepseek-v4.1-flash-1017 is temporarily rate-limited upstream. Please retry shortly, or add your own provider key to use your own limits: https://openrouter.ai/workspaces/default/byok","provider_name":"BaseTen","is_byok":false,"provider_error_code":"rate_limit_exceeded","limit_source":"upstream_provider_shared_pool","retry_after_seconds":3,"headers":{"Retry-After":"3"}}},"user_id":"user_scrubbed"}"#;

/// Dies with an anonymous refusal: a status error before the stream names the host OpenRouter
/// blamed, so the fold can count it against that host; a body naming none adds nothing.
#[test]
fn a_refusal_before_the_stream_names_its_upstream() -> TestResult {
    let model = target_model()?;
    let upstream = |text: &str| {
        let mut output = yi_ai::request::empty_assistant(&model);
        yi_ai::request::fail_message(&mut output, text);
        match output {
            AgentMessage::Assistant { diagnostics, .. } => diagnostics
                .into_iter()
                .flatten()
                .find(|d| d.diagnostic_type == "upstream")
                .and_then(|d| d.details?.get("provider")?.as_str().map(str::to_owned)),
            _ => None,
        }
    };
    assert_eq!(upstream(BASETEN_429).as_deref(), Some("BaseTen"));
    assert_eq!(
        upstream(&format!("{BASETEN_429} (resent once after: HTTP 502)")).as_deref(),
        Some("BaseTen")
    );
    assert_eq!(
        upstream(r#"HTTP 400: {"error":{"message":"bad","code":400}}"#),
        None
    );
    Ok(())
}

/// Dies without the order: a pinned upstream rides `provider.order` on a routed base only,
/// never over an order the config set, and never as a slug a reply could smuggle.
#[test]
fn a_pinned_upstream_rides_the_provider_order() -> TestResult {
    let model = target_model()?;
    let pinned = |pin: &str, routing: Option<serde_json::Value>| OpenAiOptions {
        pin: Some(pin.to_owned()),
        routing,
        ..OpenAiOptions::default()
    };
    let provider = |options: &OpenAiOptions| {
        build_params(&model, &history_context(), options)
            .get("provider")
            .cloned()
    };
    assert_eq!(
        provider(&pinned("Amazon Bedrock", None)),
        Some(json!({"order": ["amazon-bedrock"]}))
    );
    assert_eq!(
        provider(&pinned("Amazon Bedrock", Some(json!({"sort": "price"})))),
        Some(json!({"sort": "price", "order": ["amazon-bedrock"]}))
    );
    let owned = json!({"order": ["anthropic"]});
    assert_eq!(
        provider(&pinned("Amazon Bedrock", Some(owned.clone()))),
        Some(owned),
        "a configured order is the owner's"
    );
    assert_eq!(provider(&pinned(r#"x", ["a"]"#, None)), None);
    let mut elsewhere = model.clone();
    elsewhere.base_url = "https://api.openai.com/v1".to_owned();
    assert!(
        build_params(
            &elsewhere,
            &history_context(),
            &pinned("Amazon Bedrock", None)
        )
        .get("provider")
        .is_none(),
        "a base that routes nothing cannot carry the pin"
    );
    Ok(())
}

/// Dies with the host still served: a skipped upstream joins `provider.ignore` beside the
/// config's own, and never where the config names its hosts.
#[test]
fn an_avoided_upstream_rides_the_provider_ignore() -> TestResult {
    let model = target_model()?;
    let avoided = |routing: Option<serde_json::Value>| OpenAiOptions {
        avoid: vec!["Amazon Bedrock".to_owned()],
        routing,
        ..OpenAiOptions::default()
    };
    let provider = |options: &OpenAiOptions| {
        build_params(&model, &history_context(), options)
            .get("provider")
            .cloned()
    };
    assert_eq!(
        provider(&avoided(None)),
        Some(json!({"ignore": ["amazon-bedrock"]}))
    );
    assert_eq!(
        provider(&avoided(Some(
            json!({"data_collection": "deny", "ignore": ["novita"]})
        ))),
        Some(json!({"data_collection": "deny", "ignore": ["novita", "amazon-bedrock"]}))
    );
    assert_eq!(
        provider(&avoided(Some(json!({"ignore": ["amazon-bedrock"]})))),
        Some(json!({"ignore": ["amazon-bedrock"]})),
        "a host already skipped is not listed twice"
    );
    for owned in [
        json!({"order": ["amazon-bedrock"]}),
        json!({"only": ["amazon-bedrock"]}),
    ] {
        assert_eq!(
            provider(&avoided(Some(owned.clone()))),
            Some(owned),
            "hosts the config names are the owner's"
        );
    }
    Ok(())
}

/// Dies with the tail marked: a suspended tail leaves the marks before it alone.
#[test]
fn a_suspended_tail_mark_keeps_the_marks_before_it_only() -> TestResult {
    let model = target_model()?;
    let mut suspended_context = history_context();
    suspended_context.cache_tail = false;
    let marked = build_params(&model, &history_context(), &OpenAiOptions::default());
    let suspended = build_params(&model, &suspended_context, &OpenAiOptions::default());
    let tail_marked = |params: &serde_json::Value| {
        params["messages"]
            .as_array()
            .and_then(|messages| messages.last())
            .is_some_and(|message| message.to_string().contains("cache_control"))
    };
    assert!(tail_marked(&marked), "{marked}");
    assert!(!tail_marked(&suspended), "{suspended}");
    assert!(
        suspended["messages"][0]
            .to_string()
            .contains("cache_control"),
        "the system end still marks: {suspended}"
    );
    Ok(())
}

fn model(id: &str) -> Result<Model, Box<dyn Error>> {
    Catalog::bundled()
        .get("openrouter", id)
        .cloned()
        .ok_or_else(|| format!("bundled catalog is missing openrouter/{id}").into())
}

#[test]
fn build_params_omits_reasoning_for_a_mandatory_reasoning_model() -> TestResult {
    let model = model("z-ai/glm-5.3-flash")?;
    let params = build_params(&model, &history_context(), &OpenAiOptions::default());
    assert!(params.get("reasoning").is_none());
    Ok(())
}

#[test]
fn build_params_maps_efforts_the_model_does_not_support() -> TestResult {
    let model = model("z-ai/glm-5.3-flash")?;
    let params = build_params(
        &model,
        &history_context(),
        &OpenAiOptions {
            reasoning_effort: Some(Effort::Medium),
            ..OpenAiOptions::default()
        },
    );
    assert_eq!(params["reasoning"], json!({"effort": "low"}));
    Ok(())
}

#[test]
fn a_null_non_off_level_clamps_instead_of_being_sent_verbatim() -> TestResult {
    let mut model = model("z-ai/glm-5.3-flash")?;
    model.thinking_level_map = Some(json!({
        "off": null, "minimal": null, "low": "low", "medium": null,
        "high": "high", "xhigh": null, "max": null,
    }));
    assert_eq!(model.supported_efforts(), vec![Effort::Low, Effort::High]);
    let params = build_params(
        &model,
        &history_context(),
        &OpenAiOptions {
            reasoning_effort: Some(model.clamp_effort(Effort::XHigh)),
            ..OpenAiOptions::default()
        },
    );
    assert_eq!(params["reasoning"], json!({"effort": "high"}));
    Ok(())
}

/// D159's throughput preference rode every request and may have narrowed Auto Exacto's hosts; now
/// only config names a provider object, and a schema asks for hosts that take `response_format`.
#[test]
fn openrouter_names_a_provider_only_for_config_or_a_schema() -> TestResult {
    let model = target_model()?;
    let context = history_context();
    let built =
        |options: &OpenAiOptions, context: &LlmContext| build_params(&model, context, options);
    assert!(
        built(&OpenAiOptions::default(), &context)
            .get("provider")
            .is_none()
    );
    let configured = OpenAiOptions {
        routing: Some(json!({"sort": "price", "ignore": ["wafer"]})),
        ..OpenAiOptions::default()
    };
    assert_eq!(
        built(&configured, &context)["provider"],
        json!({"sort": "price", "ignore": ["wafer"]})
    );
    let cleared = OpenAiOptions {
        routing: Some(json!({})),
        ..OpenAiOptions::default()
    };
    assert_eq!(built(&cleared, &context)["provider"], json!({}));
    let asked = LlmContext {
        schema: Some(json!({"type": "object"})),
        ..history_context()
    };
    assert_eq!(
        built(&OpenAiOptions::default(), &asked)["provider"],
        json!({"require_parameters": true})
    );
    assert_eq!(
        built(&configured, &asked)["provider"],
        json!({"sort": "price", "ignore": ["wafer"], "require_parameters": true})
    );
    let odd = OpenAiOptions {
        routing: Some(json!("price")),
        ..OpenAiOptions::default()
    };
    assert_eq!(
        built(&odd, &asked)["provider"],
        json!({"require_parameters": true}),
        "a non-object routing cannot drop the schema's hosts"
    );
    let mut elsewhere = model.clone();
    elsewhere.base_url = "https://api.openai.com/v1".to_owned();
    assert!(
        build_params(&elsewhere, &asked, &OpenAiOptions::default())
            .get("provider")
            .is_none()
    );
    Ok(())
}

/// Row 0028 paid twice the catalog on an upstream nothing recorded: every chunk names the
/// upstream OpenRouter routed to, and the message keeps it once.
#[test]
fn a_chunk_that_names_its_upstream_leaves_one_upstream_diagnostic() -> TestResult {
    let model = target_model()?;
    let mut mapper = ChunkMapper::new(&model);
    for chunk in [
        json!({"id": "gen-1", "provider": "Z.AI", "choices": [{"delta": {"content": "the answer"}}]}),
        json!({"id": "gen-1", "provider": "Z.AI", "choices": [{"delta": {}, "finish_reason": "stop"}],
               "usage": {"prompt_tokens": 10, "completion_tokens": 2}}),
    ] {
        let _ = mapper.push_chunk(&chunk);
    }
    let Some(yi_types::event::AssistantMessageEvent::Done { message, .. }) = mapper.finish().pop()
    else {
        return Err("expected a done event".into());
    };
    let AgentMessage::Assistant { diagnostics, .. } = message else {
        return Err("expected an assistant message".into());
    };
    let notes = diagnostics.ok_or("the upstream is kept as a diagnostic")?;
    let upstreams: Vec<_> = notes
        .iter()
        .filter(|note| note.diagnostic_type == "upstream")
        .map(|note| {
            note.details
                .as_ref()
                .and_then(|details| details.get("provider"))
        })
        .collect();
    assert_eq!(upstreams, [Some(&json!("Z.AI"))], "{notes:?}");
    Ok(())
}

#[test]
fn a_mid_stream_error_chunk_names_the_upstream_and_the_code() -> TestResult {
    let model = target_model()?;
    let mut mapper = ChunkMapper::new(&model);
    let _ =
        mapper.push_chunk(&json!({"id": "gen-1", "choices": [{"delta": {"reasoning": "hmm"}}]}));
    let events = mapper.push_chunk(&json!({
        "id": "gen-1", "provider": "Wafer",
        "error": {"code": 502, "message": "upstream closed the stream", "metadata": {"error_type": "provider_timeout", "provider_code": "E_TIMEOUT"}},
        "choices": [{"index": 0, "delta": {"content": ""}, "finish_reason": "error", "native_finish_reason": null}]
    }));
    let _ = events;
    let done = mapper.finish();
    let message = match done.last() {
        Some(yi_types::event::AssistantMessageEvent::Error { error, .. }) => error.clone(),
        Some(yi_types::event::AssistantMessageEvent::Done { message, .. }) => message.clone(),
        other => return Err(format!("no terminal event: {other:?}").into()),
    };
    let AgentMessage::Assistant {
        stop_reason,
        error_message,
        ..
    } = message
    else {
        return Err("not an assistant message".into());
    };
    assert_eq!(stop_reason, StopReason::Error);
    let text = error_message.ok_or("an error chunk carries its message")?;
    assert_eq!(
        text,
        r#"upstream closed the stream (upstream Wafer, code 502): {"error":{"code":502,"message":"upstream closed the stream","metadata":{"error_type":"provider_timeout","provider_code":"E_TIMEOUT"}}}"#
    );
    Ok(())
}

/// A 402 inside the stream keeps its body as a refused request's does, so a reader tells the
/// in-flight budget from spent credits by `metadata.reason`. The chunk is OpenRouter's documented
/// mid-stream error carrying its documented 402 (OpenRouter API reference, retrieved 2026-12-10).
#[test]
fn a_mid_stream_402_keeps_its_metadata() -> TestResult {
    let model = target_model()?;
    let error = json!({"code": 402,
        "message": "This request would exceed your available credits given your current in-flight requests. Retry after in-flight requests settle, or add credits.",
        "metadata": {"reason": "in_flight_budget_exhausted", "limit_source": "openrouter_in_flight_budget",
            "remedy_hint": "Retry after your in-flight requests settle (see the Retry-After header). Adding credits at https://openrouter.ai/settings/credits raises your in-flight budget, up to a capped ceiling."}});
    let mut mapper = ChunkMapper::new(&model);
    drop(mapper.push_chunk(&json!({
        "id": "gen-abc123", "object": "chat.completion.chunk", "created": 1234567890,
        "model": "openai/gpt-4o", "provider": "OpenAI", "error": error,
        "choices": [{"index": 0, "delta": {"content": ""}, "finish_reason": "error"}]
    })));
    let message = match mapper.finish().pop() {
        Some(AssistantMessageEvent::Error { error, .. }) => error,
        other => return Err(format!("no error event: {other:?}").into()),
    };
    let AgentMessage::Assistant { error_message, .. } = message else {
        return Err("not an assistant message".into());
    };
    let text = error_message.ok_or("an error chunk carries its message")?;
    let (head, body) = text.split_once("): ").ok_or("no body after the summary")?;
    assert_eq!(
        head,
        "This request would exceed your available credits given your current in-flight requests. Retry after in-flight requests settle, or add credits. (upstream OpenAI, code 402"
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(body)?,
        json!({"error": error})
    );
    Ok(())
}

/// One HTTP/1.1 exchange on the loopback proxy: the request is read whole and `reply`
/// answers it as a sized body.
fn answer(listener: &TcpListener, content_type: &str, reply: &str) -> std::io::Result<()> {
    write!(
        accept_request(listener)?,
        "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
        reply.len()
    )
}

fn accept_request(listener: &TcpListener) -> std::io::Result<std::net::TcpStream> {
    let (stream, _) = listener.accept()?;
    let mut reader = BufReader::new(stream);
    crate::loopback::read_request(&mut reader);
    Ok(reader.into_inner())
}

/// Binds a loopback stand-in and spawns a detached server thread answering the two-exchange
/// OpenRouter wire: the SSE stream whose second chunk carries the in-band error, then the
/// generation record. The thread is never joined: a turn left unsettled never asks for it.
fn settled_stand_in(
    tag: &str,
    chunk_provider: Option<&str>,
) -> std::io::Result<(u16, serde_json::Value)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let stream_body: String = [
        json!({"id": tag, "provider": chunk_provider, "choices": [{"index": 0, "delta": {"reasoning": "hmm"}}]}),
        json!({"id": tag, "provider": chunk_provider,
               "error": {"code": 502, "message": "Internal Server Error", "metadata": {"error_type": "server_error"}},
               "choices": [{"index": 0, "delta": {"content": ""}, "finish_reason": "error"}]}),
    ]
    .iter()
    .map(|chunk| format!("data: {chunk}\n\n"))
    .collect();
    let record = json!({"data": {"tokens_prompt": 5200, "tokens_completion": 900,
        "native_tokens_reasoning": 900, "total_cost": 0.0004, "provider_name": "Wafer"}});
    let record_body = record.to_string();
    crate::threads::spawn(move || -> std::io::Result<()> {
        answer(&listener, "text/event-stream", &stream_body)?;
        answer(&listener, "application/json", &record_body)
    });
    Ok((port, record))
}

/// D175: an in-band error chunk ends the stream with no usage chunk and no transport fault,
/// so the turn is settled from the generation record like a dropped one. Settlement exists
/// only on an `openrouter.ai` base URL; this one cannot resolve, and the loopback proxy
/// answers both the stream and the record.
#[tokio::test]
async fn an_in_band_error_chunk_is_settled_from_the_record() -> TestResult {
    let (port, _) = settled_stand_in("gen-1", Some("Wafer"))?;

    let mut model = target_model()?;
    model.base_url = "http://openrouter.ai.invalid/api/v1".to_owned();
    let options = OpenAiOptions {
        proxy: ProxyConfig::from_values(Some(&format!("http://127.0.0.1:{port}")), None, None)?,
        ..OpenAiOptions::default()
    };
    let mut events = yi_ai::openai::stream(&model, &history_context(), &options, "sk-test");
    let mut last = None;
    while let Some(event) = events.recv().await {
        last = Some(event);
    }
    let Some(AssistantMessageEvent::Error { error, .. }) = last else {
        return Err(format!("expected an error event: {last:?}").into());
    };
    let AgentMessage::Assistant {
        usage,
        error_message,
        raw_stop_reason,
        ..
    } = error
    else {
        return Err("not an assistant message".into());
    };
    assert_eq!(raw_stop_reason.as_deref(), Some(RAW_STOP_IN_BAND_ERROR));
    assert_eq!(
        error_message.as_deref(),
        Some(
            r#"Internal Server Error (upstream Wafer, code 502): {"error":{"code":502,"message":"Internal Server Error","metadata":{"error_type":"server_error"}}}"#
        )
    );
    assert!(
        !usage.unknown,
        "the in-band error turn is settled from the record"
    );
    assert_eq!((usage.input, usage.output), (5200, 900));
    assert_eq!(usage.cost.total.as_f64(), Some(0.0004));
    Ok(())
}

/// Incident: a turn owed a settlement waited 3 + 5 + 8 + 12 s for the generation record before
/// it ended. With a hook it ends at once and the record's usage arrives through the hook.
#[tokio::test]
async fn a_hooked_turn_ends_before_its_record_is_fetched() -> TestResult {
    let (port, _) = settled_stand_in("gen-2", Some("Wafer"))?;

    let (booked, settled) = std::sync::mpsc::channel();
    let hook = move |usage, _upstream| {
        let _receiver_gone = booked.send(usage);
    };
    let mut model = target_model()?;
    model.base_url = "http://openrouter.ai.invalid/api/v1".to_owned();
    let options = OpenAiOptions {
        proxy: ProxyConfig::from_values(Some(&format!("http://127.0.0.1:{port}")), None, None)?,
        settle: Some(yi_ai::settle::Settle(std::sync::Arc::new(hook))),
        ..OpenAiOptions::default()
    };
    let mut events = yi_ai::openai::stream(&model, &history_context(), &options, "sk-test");
    let ended = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        let mut last = None;
        while let Some(event) = events.recv().await {
            last = Some(event);
        }
        last
    })
    .await
    .map_err(|_| "the turn waited for its generation record")?;
    let Some(AssistantMessageEvent::Error { error, .. }) = ended else {
        return Err(format!("expected an error event: {ended:?}").into());
    };
    let AgentMessage::Assistant { usage, .. } = error else {
        return Err("not an assistant message".into());
    };
    assert!(
        usage.unknown,
        "the turn ended before its record could be read"
    );
    let usage = settled.recv_timeout(std::time::Duration::from_secs(20))?;
    assert_eq!((usage.input, usage.output), (5200, 900));
    assert_eq!(usage.cost.total.as_f64(), Some(0.0004));
    Ok(())
}

/// Incident: a one-shot run exits when its turn ends, before the detached settlement lands, and
/// lost the cut turn's cost; a record that names an upstream no chunk named lost that label too.
#[tokio::test]
async fn a_drain_waits_for_the_settlement_and_it_names_the_upstream() -> TestResult {
    let (port, _) = settled_stand_in("gen-3", None)?;

    let (booked, settled) = std::sync::mpsc::channel();
    let hook = move |usage, upstream| {
        let _receiver_gone = booked.send((usage, upstream));
    };
    let mut model = target_model()?;
    model.base_url = "http://openrouter.ai.invalid/api/v1".to_owned();
    let options = OpenAiOptions {
        proxy: ProxyConfig::from_values(Some(&format!("http://127.0.0.1:{port}")), None, None)?,
        settle: Some(yi_ai::settle::Settle(std::sync::Arc::new(hook))),
        ..OpenAiOptions::default()
    };
    let mut events = yi_ai::openai::stream(&model, &history_context(), &options, "sk-test");
    let mut last = None;
    while let Some(event) = events.recv().await {
        last = Some(event);
    }
    let Some(AssistantMessageEvent::Error { error, .. }) = last else {
        return Err(format!("expected an error event: {last:?}").into());
    };
    let AgentMessage::Assistant { diagnostics, .. } = error else {
        return Err("not an assistant message".into());
    };
    assert!(
        diagnostics
            .iter()
            .flatten()
            .all(|note| note.diagnostic_type != "upstream"),
        "no chunk named the upstream, so the entry cannot carry it"
    );
    tokio::task::spawn_blocking(|| yi_ai::settle::drain(None)).await?;
    let (usage, upstream) = settled.try_recv()?;
    assert_eq!((usage.input, usage.output), (5200, 900));
    assert_eq!(upstream.as_deref(), Some("Wafer"));
    Ok(())
}

/// An abort cuts the stream before its usage chunk, so an OpenRouter turn is settled from the
/// generation record like a reasoning cut; the stand-in holds its second chunk until the abort.
#[tokio::test]
async fn an_aborted_turn_is_settled_from_the_record() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let (go, held) = std::sync::mpsc::channel::<()>();
    crate::threads::spawn(move || -> std::io::Result<()> {
        let chunk =
            json!({"id": "gen-4", "choices": [{"index": 0, "delta": {"reasoning": "hmm"}}]});
        let mut stream = accept_request(&listener)?;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: {chunk}\n\n"
        )?;
        stream.flush()?;
        let _aborted = held.recv();
        // Incident: a pump that read the cut first had closed the socket, so this write hit
        // EPIPE and its `?` ended the stand-in before it served the record.
        let _cut_may_have_closed = write!(stream, "data: {chunk}\n\n");
        drop(stream);
        let record = json!({"data": {"tokens_prompt": 5200, "tokens_completion": 900, "total_cost": 0.0004}});
        answer(&listener, "application/json", &record.to_string())
    });
    let (booked, settled) = std::sync::mpsc::channel();
    let hook = move |usage, _upstream| {
        let _receiver_gone = booked.send(usage);
    };
    let signal = yi_loop::interrupt::InterruptSignal::default();
    let mut model = target_model()?;
    model.base_url = "http://openrouter.ai.invalid/api/v1".to_owned();
    let options = OpenAiOptions {
        proxy: ProxyConfig::from_values(Some(&format!("http://127.0.0.1:{port}")), None, None)?,
        stop: Some(signal.cut_flag()),
        settle: Some(yi_ai::settle::Settle(std::sync::Arc::new(hook))),
        ..OpenAiOptions::default()
    };
    let mut events = yi_ai::openai::stream(&model, &history_context(), &options, "sk-test");
    while let Some(event) = events.recv().await {
        if matches!(event, AssistantMessageEvent::ThinkingDelta { .. }) && !signal.is_fired() {
            signal.fire();
            go.send(())?;
        }
    }
    let usage = settled.recv_timeout(std::time::Duration::from_secs(20))?;
    assert_eq!((usage.input, usage.output), (5200, 900));
    Ok(())
}

/// OpenRouter's documented reasoning stream: one detail per index, its text sent in pieces, and
/// the tool call beside it carrying Gemini's thought signature under `extra_content`.
fn reasoning_chunks() -> Vec<serde_json::Value> {
    vec![
        json!({
            "id": "gen-1525",
            "provider": "Google",
            "choices": [{"index": 0, "delta": {
                "reasoning": "I should list",
                "reasoning_details": [{
                    "type": "reasoning.text",
                    "text": "I should list",
                    "signature": "c2lnbmF0dXJl",
                    "format": "google-gemini-v1",
                    "index": 0,
                }],
            }}],
        }),
        json!({
            "choices": [{"index": 0, "delta": {
                "reasoning": " the files",
                "reasoning_details": [{
                    "type": "reasoning.text",
                    "text": " the files",
                    "index": 0,
                }],
            }}],
        }),
        json!({
            "choices": [{"index": 0, "delta": {"tool_calls": [{
                "index": 0,
                "id": "call_1",
                "type": "function",
                "function": {"name": "bash", "arguments": "{\"command\":\"ls\"}"},
                "extra_content": {"google": {"thought_signature": "dGhvdWdodA=="}},
            }]}, "finish_reason": "tool_calls"}],
        }),
    ]
}

fn reasoning_details() -> serde_json::Value {
    json!([{
        "type": "reasoning.text",
        "text": "I should list the files",
        "signature": "c2lnbmF0dXJl",
        "format": "google-gemini-v1",
        "index": 0,
    }])
}

/// Locates the assistant tool-call message after appending a reply and optional follow-up.
fn second_request_for(
    model: &Model,
    message: &AgentMessage,
    follow_up: Option<AgentMessage>,
) -> Result<serde_json::Value, Box<dyn Error>> {
    let mut context = history_context();
    context.messages.push(message.clone());
    if let Some(follow_up) = follow_up {
        context.messages.push(follow_up);
    }
    let params = build_params(model, &context, &OpenAiOptions::default());
    params["messages"]
        .as_array()
        .and_then(|messages| {
            messages
                .iter()
                .find(|message| message.get("tool_calls").is_some())
        })
        .cloned()
        .ok_or_else(|| format!("no assistant tool-call message in {params}").into())
}

/// The reply the loop gets, mapped, then handed back as history for the turn after the tool.
fn reply_and_second_request() -> Result<serde_json::Value, Box<dyn Error>> {
    let model = target_model()?;
    let mut mapper = ChunkMapper::new(&model);
    for chunk in reasoning_chunks() {
        mapper.push_chunk(&chunk);
    }
    let events = mapper.finish();
    let Some(AssistantMessageEvent::Done { message, .. }) = events.last() else {
        return Err(format!("expected a done turn: {events:?}").into());
    };
    second_request_for(
        &model,
        message,
        Some(AgentMessage::ToolResult {
            tool_call_id: "call_1".to_owned(),
            tool_name: "bash".to_owned(),
            content: vec![Content::Text {
                text: "Cargo.toml".to_owned(),
                text_signature: None,
            }],
            details: None,
            usage: None,
            added_tool_names: None,
            is_error: false,
            timestamp: 1,
        }),
    )
}

#[test]
fn the_second_request_carries_the_reply_reasoning_details_byte_for_byte() -> TestResult {
    let assistant = reply_and_second_request()?;
    assert_eq!(
        assistant["reasoning_details"].to_string(),
        reasoning_details().to_string()
    );
    Ok(())
}

#[test]
fn the_tool_call_keeps_geminis_thought_signature_on_the_next_request() -> TestResult {
    let assistant = reply_and_second_request()?;
    assert_eq!(
        assistant["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
        "dGhvdWdodA=="
    );
    Ok(())
}

#[test]
fn a_stored_reasoning_turn_keeps_one_copy_and_still_carries_its_details() -> TestResult {
    let model = target_model()?;
    let mut mapper = ChunkMapper::new(&model);
    for chunk in reasoning_chunks() {
        mapper.push_chunk(&chunk);
    }
    let events = mapper.finish();
    let Some(AssistantMessageEvent::Done { message, .. }) = events.last() else {
        return Err(format!("expected a done turn: {events:?}").into());
    };
    let stored = serde_json::to_string(message)?;
    assert_eq!(
        stored.matches("I should list the files").count(),
        2,
        "{stored}"
    );
    let loaded: AgentMessage = serde_json::from_str(&stored)?;
    let assistant = second_request_for(&model, &loaded, None)?;
    assert_eq!(
        assistant["reasoning_details"].to_string(),
        reasoning_details().to_string()
    );
    Ok(())
}

/// A turn whose reasoning arrived only as an encrypted detail: no prose field ever opens the
/// thinking block, so the sealed details have to place it.
#[test]
fn an_encrypted_detail_with_no_reasoning_text_still_opens_the_thinking_block() -> TestResult {
    let model = target_model()?;
    let mut mapper = ChunkMapper::new(&model);
    mapper.push_chunk(&json!({
        "id": "gen-1526",
        "choices": [{"index": 0, "delta": {
            "reasoning_details": [{
                "type": "reasoning.encrypted",
                "data": "ZW5jcnlwdGVk",
                "index": 0,
            }],
        }}],
    }));
    mapper.push_chunk(&json!({
        "choices": [{"index": 0, "delta": {"tool_calls": [{
            "index": 0,
            "id": "call_1",
            "type": "function",
            "function": {"name": "bash", "arguments": "{\"command\":\"ls\"}"},
        }]}, "finish_reason": "tool_calls"}],
    }));
    let events = mapper.finish();
    let Some(AssistantMessageEvent::Done { message, .. }) = events.last() else {
        return Err(format!("expected a done turn: {events:?}").into());
    };
    let AgentMessage::Assistant { content, .. } = message else {
        return Err(format!("expected an assistant turn: {message:?}").into());
    };
    let sealed = content.iter().find_map(|block| match block {
        Content::Thinking {
            thinking,
            thinking_signature,
            ..
        } => Some((thinking, thinking_signature)),
        _ => None,
    });
    let Some((thinking, Some(signature))) = sealed else {
        return Err(format!("expected a sealed thinking block: {message:?}").into());
    };
    assert!(thinking.is_empty());
    let carry: serde_json::Value = serde_json::from_str(signature)?;
    assert_eq!(
        carry["details"],
        json!([{"type": "reasoning.encrypted", "data": "ZW5jcnlwdGVk", "index": 0}])
    );
    let mut carried = message.clone();
    if let AgentMessage::Assistant { content, .. } = &mut carried
        && let Some(Content::Thinking {
            thinking_signature, ..
        }) = content
            .iter_mut()
            .find(|block| matches!(block, Content::Thinking { .. }))
    {
        *thinking_signature = Some("not-json".to_owned());
    }
    let assistant = second_request_for(&model, &carried, None)?;
    assert_eq!(
        assistant["reasoning_details"],
        json!([{"type": "reasoning.encrypted", "data": "ZW5jcnlwdGVk", "index": 0}]),
        "{assistant}"
    );
    Ok(())
}
