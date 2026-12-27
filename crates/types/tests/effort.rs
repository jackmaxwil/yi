use std::str::FromStr;

use serde_json::json;
use yi_types::model::{Effort, Model, ModelCost, UnknownEffort};

fn model(reasoning: bool, map: Option<serde_json::Value>) -> Model {
    Model {
        id: "m".to_owned(),
        name: "M".to_owned(),
        api: "openai-completions".to_owned(),
        provider: "p".to_owned(),
        base_url: String::new(),
        reasoning,
        input: vec!["text".to_owned()],
        cost: ModelCost::free(),
        context_window: 1000,
        max_tokens: 100,
        compat: None,
        thinking_level_map: map,
        headers: None,
        read_timeout_secs: None,
    }
}

#[test]
fn non_reasoning_model_advertises_only_off() {
    assert_eq!(model(false, None).supported_efforts(), vec![Effort::Off]);
}

#[test]
fn absent_map_hides_the_advanced_tiers() {
    assert_eq!(
        model(true, None).supported_efforts(),
        vec![
            Effort::Off,
            Effort::Minimal,
            Effort::Low,
            Effort::Medium,
            Effort::High
        ]
    );
}

#[test]
fn null_excludes_and_advanced_tiers_are_opt_in() {
    let fable = model(
        true,
        Some(json!({"off": null, "xhigh": "xhigh", "max": "max"})),
    );
    assert_eq!(
        fable.supported_efforts(),
        vec![
            Effort::Minimal,
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::XHigh,
            Effort::Max
        ]
    );
}

#[test]
fn every_level_null_still_yields_a_level() {
    let map = json!({
        "off": null, "minimal": null, "low": null,
        "medium": null, "high": null, "xhigh": null, "max": null
    });
    assert_eq!(
        model(true, Some(map)).supported_efforts(),
        vec![Effort::Off]
    );
}

#[test]
fn clamp_prefers_the_next_level_up() {
    let sparse = model(
        true,
        Some(json!({"minimal": null, "low": null, "medium": null})),
    );
    assert_eq!(sparse.clamp_effort(Effort::Low), Effort::High);
}

#[test]
fn clamp_falls_back_down_when_nothing_is_higher() {
    let capped = model(true, None);
    assert_eq!(capped.clamp_effort(Effort::Max), Effort::High);
}

#[test]
fn clamp_is_identity_on_an_advertised_level() {
    assert_eq!(
        model(true, None).clamp_effort(Effort::Medium),
        Effort::Medium
    );
}

#[test]
fn parse_round_trips_every_level() {
    for effort in Effort::ALL {
        assert_eq!(Effort::from_str(effort.as_str()), Ok(effort));
    }
}

#[test]
fn parse_rejects_an_unknown_level_by_name() {
    assert_eq!(
        Effort::from_str("extreme"),
        Err(UnknownEffort("extreme".to_owned()))
    );
}

#[test]
fn only_the_top_two_tiers_are_advanced() {
    let advanced: Vec<Effort> = Effort::ALL
        .into_iter()
        .filter(|effort| effort.is_advanced())
        .collect();
    assert_eq!(
        advanced,
        vec![
            Effort::XHigh,
            Effort::Max,
            Effort::Ultra,
            Effort::Persistent
        ]
    );
}

#[test]
fn discovered_variants_advertise_xhigh_and_max() -> Result<(), Box<dyn std::error::Error>> {
    let provider: yi_types::config::CustomProvider =
        serde_json::from_value(json!({"baseUrl": "http://127.0.0.1:1/v1"}))?;
    let list: yi_types::config::CustomModelList = serde_json::from_value(json!({"data": [
        {"id": "opus", "reasoning": true, "variants": {
            "low": {"reasoningEffort": "low"}, "medium": {"reasoningEffort": "medium"},
            "high": {"reasoningEffort": "high"}, "xhigh": {"reasoningEffort": "xhigh"},
            "max": {"reasoningEffort": "max"}}},
        {"id": "plain", "reasoning": true},
        {"id": "dumb"}
    ]}))?;
    let models = provider.discovered_catalog("relay", list);
    let efforts = |index: usize| models.get(index).map(Model::supported_efforts);
    assert_eq!(
        efforts(0),
        Some(vec![
            Effort::Off,
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::XHigh,
            Effort::Max
        ])
    );
    assert_eq!(
        efforts(1).map(|levels| levels.contains(&Effort::Max)),
        Some(false)
    );
    assert_eq!(efforts(2), Some(vec![Effort::Off]));
    Ok(())
}

/// Splash 1.7.4's `/v1/models` for Inkling, captured live: its window is `context_length`, and a
/// session that read none would compact at the catalog default far below 1M.
#[test]
fn a_served_context_length_is_the_discovered_window() -> Result<(), Box<dyn std::error::Error>> {
    let provider: yi_types::config::CustomProvider = serde_json::from_value(
        json!({"baseUrl": "http://127.0.0.1:8740", "api": "anthropic-messages"}),
    )?;
    let list: yi_types::config::CustomModelList = serde_json::from_value(json!({"data": [
        {"id": "nokeepai/Inkling-2-Mini-Unbound-GGUF:v3.1-Q4_K_M", "object": "model", "created": 0,
         "owned_by": "splash", "max_model_len": 1010000, "context_length": 1010000, "vision": true,
         "input_modalities": ["text", "image", "pdf"],
         "reasoning": {"thinks": true, "efforts": ["minimal", "low", "medium", "high", "xhigh"], "default": "high"}},
        {"id": "vllm", "max_model_len": 32768}
    ]}))?;
    let models = provider.discovered_catalog("splash", list);
    let windows: Vec<u64> = models.iter().map(|model| model.context_window).collect();
    assert_eq!(windows, [1_010_000, 32_768]);
    Ok(())
}
