//! The account's own model list, as the on-disk catalog. The host advertises one id per thinking
//! tier; each family collapses to its base id with `thinking_level_map` holding the wire ids.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::API;
use yi_types::model::{Effort, Model, ModelCost};

pub const BASE_URL: &str = "https://daily-cloudcode-pa.googleapis.com";
pub const MODELS_URL: &str =
    "https://daily-cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels";

pub fn split_tier(id: &str) -> (&str, Option<Effort>) {
    for effort in Effort::ALL.into_iter().skip(1) {
        if let Some(base) = id
            .strip_suffix(effort.as_str())
            .and_then(|stem| stem.strip_suffix('-'))
            && !base.is_empty()
        {
            return (base, Some(effort));
        }
    }
    (id, None)
}

fn family_name(display: &str) -> &str {
    display
        .rsplit_once(" (")
        .filter(|(_, tail)| tail.ends_with(')'))
        .map_or(display, |(head, _)| head)
}

struct Family {
    model: Model,
    tiers: BTreeMap<Effort, String>,
    max_tokens: Option<u64>,
    images: bool,
    thinks: bool,
}

pub fn catalog_from(list: &Value) -> Result<Value, String> {
    let models = list
        .get("models")
        .and_then(Value::as_object)
        .ok_or("antigravity: fetchAvailableModels listed no models")?;
    let mut families: BTreeMap<String, Family> = BTreeMap::new();
    for (advertised, entry) in models {
        if !["gemini", "claude", "gpt"]
            .iter()
            .any(|family| advertised.starts_with(family))
        {
            continue;
        }
        let (base, tier) = split_tier(advertised);
        let family = families.entry(base.to_owned()).or_insert_with(|| Family {
            model: base_model(base),
            tiers: BTreeMap::new(),
            max_tokens: None,
            images: false,
            thinks: false,
        });
        if family.model.name == family.model.id
            && let Some(name) = entry
                .get("displayName")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
        {
            family.model.name = if tier.is_some() {
                family_name(name).to_owned()
            } else {
                name.to_owned()
            };
        }
        if let Some(max_tokens) = entry
            .get("maxTokens")
            .and_then(Value::as_u64)
            .filter(|max| *max > 0)
        {
            family.max_tokens = Some(
                family
                    .max_tokens
                    .map_or(max_tokens, |prev| prev.max(max_tokens)),
            );
        }
        if entry.get("supportsImages").and_then(Value::as_bool) != Some(false) {
            family.images = true;
        }
        if entry.get("supportsThinking").and_then(Value::as_bool) != Some(false) {
            family.thinks = true;
        }
        if let Some(effort) = tier {
            family.tiers.insert(effort, advertised.clone());
        }
    }
    let mut by_id = Map::new();
    for (id, mut family) in families {
        if let Some(max_tokens) = family.max_tokens {
            family.model.max_tokens = max_tokens;
        }
        if !family.images {
            family.model.input = vec!["text".to_owned()];
        }
        if !family.tiers.is_empty() {
            family.model.reasoning = true;
            family.model.thinking_level_map =
                Some(Effort::level_map(Effort::ALL.into_iter().map(|effort| {
                    (effort, family.tiers.get(&effort).map(String::as_str))
                })));
        } else {
            family.model.reasoning = family.thinks;
        }
        let entry = serde_json::to_value(&family.model).map_err(|error| error.to_string())?;
        by_id.insert(id, entry);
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
    fn tiered_ids_collapse_into_one_family_with_a_level_map()
    -> Result<(), Box<dyn std::error::Error>> {
        let catalog = catalog_from(&json!({"models": {
            "gemini-4-neon-high": {"displayName": "Gemini 4 Neon (High)", "maxTokens": 32768},
            "gemini-4-neon-low": {"displayName": "Gemini 4 Neon (Low)", "maxTokens": 32768},
            "gemini-4-neon-xhigh": {"displayName": "Gemini 4 Neon (XHigh)", "maxTokens": 32768},
            "gpt-oss-120b-medium": {"displayName": "GPT-OSS 120B (Medium)"},
            "gemini-3.1-flash-image": {"displayName": "Gemini 3.1 Flash Image", "supportsThinking": false},
            "chat_23310": {"displayName": "chat_23310"},
        }}))?;
        let entries = catalog["cloudcode"].as_object().ok_or("no cloudcode map")?;
        let ids: Vec<&String> = entries.keys().collect();
        assert_eq!(
            ids,
            ["gemini-3.1-flash-image", "gemini-4-neon", "gpt-oss-120b"]
        );
        let neon: Model =
            serde_json::from_value(entries.get("gemini-4-neon").ok_or("no neon")?.clone())?;
        assert_eq!(neon.name, "Gemini 4 Neon");
        assert_eq!(neon.api, "cloudcode");
        assert_eq!(neon.provider, "antigravity");
        assert_eq!(neon.max_tokens, 32768);
        assert_eq!(neon.cost.input, 0.into(), "a subscription is not a price");
        assert_eq!(
            neon.supported_efforts(),
            vec![Effort::Low, Effort::High, Effort::XHigh]
        );
        assert_eq!(
            neon.thinking_level_map
                .as_ref()
                .and_then(|map| map.get("high"))
                .and_then(Value::as_str),
            Some("gemini-4-neon-high")
        );
        let oss: Model =
            serde_json::from_value(entries.get("gpt-oss-120b").ok_or("no oss")?.clone())?;
        assert_eq!(oss.name, "GPT-OSS 120B");
        assert_eq!(oss.supported_efforts(), vec![Effort::Medium]);
        let image: Model = serde_json::from_value(
            entries
                .get("gemini-3.1-flash-image")
                .ok_or("no image")?
                .clone(),
        )?;
        assert!(!image.reasoning);
        assert_eq!(image.supported_efforts(), vec![Effort::Off]);
        Ok(())
    }

    #[test]
    fn a_list_with_no_models_is_an_error_not_an_empty_catalog() {
        assert!(catalog_from(&json!({"models": {}})).is_err());
        assert!(catalog_from(&json!({})).is_err());
    }
}
