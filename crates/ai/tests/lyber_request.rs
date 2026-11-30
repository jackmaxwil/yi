use serde_json::json;
use std::error::Error;
use yi_ai::catalog::Catalog;
use yi_ai::openai::{OpenAiOptions, build_params};
use yi_ai::refresh::{catalog_from, list_url, reachable_ids};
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

fn entry(name: &str) -> serde_json::Value {
    json!({
        "id": name,
        "name": name,
        "reasoning": false,
        "tool_call": true,
        "limit": {"context": 128000, "output": 8192},
        "cost": {"input": 1.0, "output": 2.0}
    })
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

#[test]
fn lyber_catalog_keeps_only_ids_the_key_can_reach() -> Result<(), Box<dyn Error>> {
    let models_dev = json!({"lyber": {"models": {
        "kimi-k31-pro-abliterated": entry("kimi-k31-pro-abliterated"),
        "retired-model": entry("retired-model"),
    }}});
    let list = json!({"object": "list", "data": [{"id": "kimi-k31-pro-abliterated"}]});
    let reachable = reachable_ids(&list).ok_or("lyber list shape")?;
    let written = catalog_from(&models_dev, "lyber", Some(&reachable), &Catalog::bundled());
    let by_api = written.get("openai-completions").ok_or("api key missing")?;
    assert!(by_api.get("kimi-k31-pro-abliterated").is_some());
    assert!(by_api.get("retired-model").is_none());
    Ok(())
}

#[test]
fn lyber_endpoints_are_pinned() -> Result<(), Box<dyn Error>> {
    assert_eq!(
        list_url("lyber").as_deref(),
        Some("https://api.lyber.ai/v1/models")
    );
    let models_dev = json!({"lyber": {"models": {"kimi-k31-pro-abliterated": entry("kimi-k31-pro-abliterated")}}});
    let written = catalog_from(&models_dev, "lyber", None, &Catalog::bundled());
    let model: Model =
        serde_json::from_value(written["openai-completions"]["kimi-k31-pro-abliterated"].clone())?;
    assert_eq!(model.base_url, "https://api.lyber.ai/v1");
    Ok(())
}

#[test]
fn lyber_key_variable_is_pinned() {
    assert!(yi_types::PROVIDER_KEY_VARS.contains(&("lyber", "LYBER_API_KEY")));
}
