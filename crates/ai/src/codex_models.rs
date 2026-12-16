use std::sync::OnceLock;

use serde_json::{Map, Value};

struct Catalog {
    models: Map<String, Value>,
}

static CATALOG: OnceLock<Catalog> = OnceLock::new();

fn catalog() -> &'static Catalog {
    CATALOG.get_or_init(|| {
        let parsed: Value = serde_json::from_str(include_str!("../data/codex-reasoning.json"))
            .unwrap_or(Value::Null);
        let models = parsed
            .get("models")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        Catalog { models }
    })
}

pub fn default_reasoning_effort(model_id: &str) -> Option<&'static str> {
    let catalog: &'static Catalog = catalog();
    catalog
        .models
        .get(model_id)
        .and_then(|model| model.get("defaultReasoningEffort"))
        .and_then(Value::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_codex_catalog_defaults_and_omits_unknown_models() {
        assert_eq!(default_reasoning_effort("gpt-6.3-astra"), Some("medium"));
        assert_eq!(default_reasoning_effort("gpt-6.2-astra"), Some("low"));
        assert_eq!(default_reasoning_effort("gpt-5.5"), None);
        assert_eq!(default_reasoning_effort("unknown-model"), None);
    }
}
