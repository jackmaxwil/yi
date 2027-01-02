//! A provider's `/v1/models` list read into the catalog's model entries.

use crate::config::{
    CustomCost, CustomInput, CustomModel, CustomModelList, CustomProvider, DiscoveredCustomLimit,
};

/// Invariant: a level the list's `variants` omits maps to null, so it is unsupported rather than
/// defaulted; `off` is left out because a variants table only names thinking levels.
fn discovered_level_map(variants: &serde_json::Value) -> Option<serde_json::Value> {
    let variants = variants.as_object().filter(|map| !map.is_empty())?;
    Some(crate::model::Effort::level_map(
        crate::model::Effort::ALL
            .into_iter()
            .filter(|effort| *effort != crate::model::Effort::Off)
            .map(|effort| {
                let sent = variants
                    .get(effort.as_str())
                    .and_then(|variant| variant.get("reasoningEffort"))
                    .and_then(serde_json::Value::as_str);
                (effort, sent)
            }),
    ))
}

/// Lyber's offered efforts and aliases as a level map; its `none` is `off`.
fn lyber_level_map(lyber: &serde_json::Value) -> Option<serde_json::Value> {
    let options = lyber.get("reasoning_effort_options")?.as_array()?;
    let offered = |name: &str| options.iter().any(|option| option.as_str() == Some(name));
    if !(options.iter()).any(|option| option.as_str().is_some_and(|name| name != "none")) {
        return None;
    }
    let aliases = lyber.get("reasoning_effort_aliases");
    Some(crate::model::Effort::level_map(
        crate::model::Effort::ALL.into_iter().map(|effort| {
            let name = match effort {
                crate::model::Effort::Off => "none",
                _ => effort.as_str(),
            };
            let sent = offered(name).then_some(name).or_else(|| {
                let alias = aliases.and_then(|aliases| aliases.get(name)?.as_str());
                alias.filter(|alias| offered(alias))
            });
            (effort, sent)
        }),
    ))
}

/// Lyber bills micro-USDC per million tokens; [`CustomCost`] is dollars per million.
fn lyber_cost(billing: &serde_json::Value) -> CustomCost {
    let rate = |kind: &str| {
        let micro = billing.get(format!("{kind}_micro_usdc_per_million_tokens"))?;
        serde_json::Number::from_f64(micro.as_f64().filter(|micro| *micro >= 0.0)? / 1e6)
    };
    CustomCost {
        input: rate("input"),
        output: rate("output"),
        cache_read: rate("cached_input"),
        cache_write: None,
    }
}

/// The first limit a model list advertises positively; a zero is a sentinel, not a cap, so it
/// falls through to the next field rather than ending the chain.
fn advertised(values: impl IntoIterator<Item = Option<u64>>) -> Option<u64> {
    values.into_iter().flatten().find(|tokens| *tokens > 0)
}

impl CustomProvider {
    pub fn discovered_catalog(&self, id: &str, list: CustomModelList) -> Vec<crate::model::Model> {
        let mut provider = self.clone();
        provider.models = list
            .data
            .into_iter()
            .filter_map(|model| {
                let limit = model.limit.unwrap_or(DiscoveredCustomLimit {
                    context: None,
                    output: None,
                });
                let context_window = advertised([
                    model.context_window,
                    limit.context,
                    model.context_length,
                    model.max_model_len,
                ]);
                let lyber = model.lyber.unwrap_or_default();
                let max_tokens = advertised([
                    model.max_tokens,
                    model.max_output_tokens,
                    limit.output,
                    lyber
                        .get("max_output_tokens")
                        .and_then(serde_json::Value::as_u64),
                ])
                .or(context_window);
                if model.id.is_empty() {
                    return None;
                }
                let sees_images = (model.capabilities.and_then(|caps| caps.image_input))
                    .unwrap_or(false)
                    || lyber.get("image_input") == Some(&serde_json::Value::Bool(true));
                let input = model
                    .input
                    .or_else(|| sees_images.then_some(vec![CustomInput::Text, CustomInput::Image]));
                let lyber_levels = lyber_level_map(&lyber);
                Some(CustomModel {
                    id: model.id,
                    name: model.name,
                    reasoning: model.reasoning.or(lyber_levels.as_ref().map(|_| true)),
                    thinking_level_map: (model.variants.as_ref())
                        .and_then(discovered_level_map)
                        .or(lyber_levels),
                    input,
                    cost: model.billing.as_ref().map(lyber_cost),
                    context_window,
                    max_tokens,
                    read_timeout_secs: None,
                })
            })
            .collect();
        provider.catalog(id)
    }
}
