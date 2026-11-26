//! The account's own model list, as the on-disk catalog. The host advertises one id per thinking
//! level; they are one model at different defaults, so a family keeps its base id.

use serde_json::{Map, Value, json};

use super::API;
use yi_types::model::{Model, ModelCost};

pub const BASE_URL: &str = "https://daily-cloudcode-pa.googleapis.com";
pub const MODELS_URL: &str =
    "https://daily-cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels";

pub fn catalog_from(list: &Value) -> Result<Value, String> {
    let models = list
        .get("models")
        .and_then(Value::as_object)
        .ok_or("antigravity: fetchAvailableModels listed no models")?;
    let mut by_id = Map::new();
    for (advertised, entry) in models {
        if !["gemini", "claude", "gpt"]
            .iter()
            .any(|family| advertised.starts_with(family))
        {
            continue;
        }
        let id = advertised.as_str();
        let mut model = base_model(id);
        if let Some(name) = entry
            .get("displayName")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
        {
            model.name = name.to_owned();
        }
        if let Some(max_tokens) = entry
            .get("maxTokens")
            .and_then(Value::as_u64)
            .filter(|max| *max > 0)
        {
            model.max_tokens = max_tokens;
        }
        if entry.get("supportsImages").and_then(Value::as_bool) == Some(false) {
            model.input = vec!["text".to_owned()];
        }
        let entry = serde_json::to_value(&model).map_err(|error| error.to_string())?;
        by_id.entry(id.to_owned()).or_insert(entry);
    }
    if by_id.is_empty() {
        return Err("antigravity: fetchAvailableModels listed nothing".to_owned());
    }
    Ok(json!({"cloudcode": by_id, "schema": crate::catalog::SCHEMA}))
}

fn base_model(id: &str) -> Model {
    Model {
        id: id.to_owned(),
        name: id.to_owned(),
        api: API.to_owned(),
        provider: "antigravity".to_owned(),
        base_url: BASE_URL.to_owned(),
        reasoning: true,
        input: vec!["text".to_owned(), "image".to_owned()],
        cost: ModelCost::free(),
        context_window: 1_048_576,
        max_tokens: 65_536,
        compat: None,
        thinking_level_map: None,
        headers: None,
        read_timeout_secs: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_advertised_id_is_kept_as_the_host_names_it() -> Result<(), Box<dyn std::error::Error>>
    {
        let catalog = catalog_from(&json!({"models": {
            "gemini-4-neon-high": {"displayName": "Gemini 4 Neon (High)", "maxTokens": 32768},
            "gemini-4-neon-low": {"displayName": "Gemini 4 Neon (Low)", "maxTokens": 32768},
            "chat_23310": {"displayName": "chat_23310"},
        }}))?;
        let entries = catalog["cloudcode"].as_object().ok_or("no cloudcode map")?;
        let ids: Vec<&String> = entries.keys().collect();
        assert_eq!(ids, ["gemini-4-neon-high", "gemini-4-neon-low"]);
        let high = entries.get("gemini-4-neon-high").ok_or("no neon high")?;
        assert_eq!(high["api"], json!("cloudcode"));
        assert_eq!(high["provider"], json!("antigravity"));
        assert_eq!(high["maxTokens"], json!(32768));
        assert_eq!(
            high["cost"]["input"],
            json!(0),
            "a subscription is not a price"
        );
        Ok(())
    }

    #[test]
    fn a_list_with_no_models_is_an_error_not_an_empty_catalog() {
        assert!(catalog_from(&json!({"models": {}})).is_err());
        assert!(catalog_from(&json!({})).is_err());
    }
}
