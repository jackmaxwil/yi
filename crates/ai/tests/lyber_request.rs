use serde_json::json;
use std::error::Error;
use yi_ai::openai::{OpenAiOptions, build_params};
use yi_types::message::{AgentMessage, UserContent};
use yi_types::model::{LlmContext, Model, ModelCost, Reuse, Ttl};

fn model(provider: &str) -> Model {
    let zero = serde_json::Number::from(0u64);
    Model {
        id: "kimi-k31-pro-abliterated".to_owned(),
        name: "Kimi".to_owned(),
        api: "openai-completions".to_owned(),
        provider: provider.to_owned(),
        base_url: "https://api.lyber.ai/v1".to_owned(),
        reasoning: false,
        input: vec!["text".to_owned()],
        cost: ModelCost {
            input: zero.clone(),
            output: zero.clone(),
            cache_read: zero.clone(),
            cache_write: zero,
            tiers: None,
        },
        context_window: 128_000,
        max_tokens: 8_192,
        compat: None,
        thinking_level_map: None,
        headers: None,
        read_timeout_secs: None,
    }
}

fn context() -> LlmContext {
    LlmContext {
        cache_ttl: Ttl::Min5,
        cache_tail: true,
        system_prompt: String::new(),
        messages: vec![AgentMessage::user_input(
            UserContent::Text("hi".to_owned()),
            0,
        )],
        transient: Vec::new(),
        schema: Some(json!({"type": "object", "properties": {"a": {"type": "string"}}})),
        shared_through: None,
        reuse: Reuse::Loop,
        tools: None,
        tool_choice: None,
    }
}

#[test]
fn lyber_request_omits_response_format() -> Result<(), Box<dyn Error>> {
    let params = build_params(&model("lyber"), &context(), &OpenAiOptions::default());
    assert!(params.get("response_format").is_none());
    Ok(())
}

#[test]
fn other_provider_keeps_response_format() -> Result<(), Box<dyn Error>> {
    let params = build_params(&model("openai"), &context(), &OpenAiOptions::default());
    assert!(params.get("response_format").is_some());
    Ok(())
}

#[test]
fn custom_lyber_endpoint_keeps_response_format() {
    let mut custom = model("lyber");
    custom.base_url = "http://127.0.0.1:1/v1".to_owned();
    let params = build_params(&custom, &context(), &OpenAiOptions::default());
    assert!(params.get("response_format").is_some());
}

/// Lyber thinks at its own default when the field is absent, so `off` has to say `none`.
#[test]
fn a_turned_off_effort_sends_the_mapped_off_level() {
    let mut thinker = model("lyber");
    thinker.reasoning = true;
    thinker.thinking_level_map = Some(json!({"off": "none"}));
    let params = build_params(&thinker, &context(), &OpenAiOptions::default());
    assert_eq!(params.get("reasoning_effort"), Some(&json!("none")));
}

#[test]
fn a_turned_off_effort_on_another_provider_sends_nothing() {
    let mut thinker = model("openai");
    thinker.id = "plain-model".to_owned();
    thinker.base_url = "https://api.openai.com/v1".to_owned();
    thinker.reasoning = true;
    thinker.thinking_level_map = Some(json!({"off": "none"}));
    let params = build_params(&thinker, &context(), &OpenAiOptions::default());
    assert!(params.get("reasoning_effort").is_none());
}

#[test]
fn lyber_key_variable_is_pinned() {
    assert!(yi_types::PROVIDER_KEY_VARS.contains(&("lyber", "LYBER_API_KEY")));
}
