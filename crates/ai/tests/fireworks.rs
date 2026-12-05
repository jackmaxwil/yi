//! Fireworks as a shipped provider: its bundled floor, the route facts the request body shows and
//! the cache key a session rides.

use std::error::Error;

use serde_json::{Value, json};
use yi_ai::catalog::{Catalog, calculate_cost};
use yi_ai::openai::{OpenAiOptions, build_params};
use yi_ai::refresh::{catalog_from, list_url};
use yi_types::model::{Effort, Model};

use crate::openrouter::history_context;

type TestResult = Result<(), Box<dyn Error>>;

/// A recorded slice of models.dev's published payload, 2026-12-04: the `fireworks-ai` provider
/// with its flash model and one router.
const MODELS_DEV: &str = include_str!("fixtures/models_dev_2026-12-04.json");
const FLASH: &str = "accounts/fireworks/models/glm-5p3-flash";
const MODELS_URL: &str = "https://api.fireworks.ai/inference/v1/models";

fn bundled(id: &str) -> Result<Model, Box<dyn Error>> {
    (Catalog::bundled().get("fireworks", id).cloned())
        .ok_or_else(|| format!("the bundled catalog is missing fireworks/{id}").into())
}

fn body(model: &Model, options: OpenAiOptions) -> Value {
    build_params(model, &history_context(), &options).into_value()
}

/// A wrong base URL is a 404 every turn, and a wrong context or price is a session that compacts
/// late or bills wrong; OpenRouter's row already carries the same shape for a slash-heavy id.
#[test]
fn the_bundled_flash_entry_carries_its_route_limits_and_price() -> TestResult {
    let model = bundled(FLASH)?;
    assert_eq!(model.api, "openai-completions");
    assert_eq!(model.base_url, "https://api.fireworks.ai/inference/v1");
    assert_eq!(model.provider, "fireworks");
    assert_eq!(model.context_window, 1_048_573);
    assert_eq!(model.max_tokens, 131_072);
    assert!(model.reasoning);
    let mut usage = yi_types::message::Usage::zero();
    usage.input = 1_000_000;
    usage.output = 1_000_000;
    calculate_cost(&model, &mut usage);
    assert_eq!(usage.cost.total.as_f64(), Some(0.65));
    Ok(())
}

/// The floor is whatever the generator writes: an entry edited by hand or left behind by a
/// models.dev change is a model the refresh would not ship.
#[test]
fn the_generated_catalog_matches_the_bundled_floor() -> TestResult {
    let published: Value = serde_json::from_str(MODELS_DEV)?;
    let written = catalog_from(&published, "fireworks", None, &Catalog::bundled());
    let entries = (written.get("openai-completions").and_then(Value::as_object))
        .ok_or("catalog_from wrote no openai-completions object")?;
    assert_eq!(entries.len(), 2);
    for (id, entry) in entries {
        let floor = serde_json::to_value(bundled(id)?)?;
        assert_eq!(entry, &floor, "{id} differs from the bundled floor");
    }
    Ok(())
}

/// A Fireworks turn takes the completions shape it accepts: the effort ladder clamps Yi's two
/// extra rungs, the session id rides `prompt_cache_key`, and the system prompt stays `system`.
#[test]
fn a_fireworks_turn_sends_max_tokens_effort_and_the_session_cache_key() -> TestResult {
    let model = bundled(FLASH)?;
    let params = body(
        &model,
        OpenAiOptions {
            max_tokens: Some(4096),
            reasoning_effort: Some(Effort::XHigh),
            session_id: Some("sess-1".to_owned()),
            ..OpenAiOptions::default()
        },
    );
    assert_eq!(params["max_completion_tokens"], json!(4096));
    assert_eq!(params["reasoning_effort"], json!("max"));
    assert_eq!(params["prompt_cache_key"], json!("sess-1"));
    assert_eq!(params["messages"][0]["role"], json!("system"));
    assert!(params.get("max_tokens").is_none());
    assert!(params.get("provider").is_none());
    Ok(())
}

/// Its thinking has to go back in history for multi-turn tool use, and a turn with no effort asks
/// for none of it: an off turn sending `none` is a 400 on the models that refuse that value.
#[test]
fn a_fireworks_assistant_turn_carries_reasoning_content_back() -> TestResult {
    let model = bundled(FLASH)?;
    let thinking = body(&model, OpenAiOptions::default());
    assert!(thinking["messages"][2].get("reasoning_content").is_some());
    assert!(thinking.get("reasoning_effort").is_none());
    Ok(())
}

/// A refresh reads this URL and `yi catalog` checks it at the wall: with the arm deleted, a
/// refresh reports no adapter and the row reads `bundled only`, and cursor's own endpoint stops
/// being named at all.
#[test]
fn the_providers_with_a_model_list_name_their_urls() {
    assert_eq!(list_url("fireworks").as_deref(), Some(MODELS_URL));
    assert_eq!(
        list_url("cursor").as_deref(),
        Some(yi_ai::cursor::MODELS_URL)
    );
}

/// The other half of `yi login fireworks`: deleting the row leaves an exported key resolving to
/// nothing, so every Fireworks turn refuses while the variable is set.
#[test]
fn a_fireworks_key_has_its_environment_variable() {
    assert!(yi_types::PROVIDER_KEY_VARS.contains(&("fireworks", "FIREWORKS_API_KEY")));
}
