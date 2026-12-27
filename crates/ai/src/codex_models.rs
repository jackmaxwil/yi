const DEFAULT_REASONING_EFFORT: &[(&str, &str)] = &[
    ("codex-auto-review", "medium"),
    ("gpt-5.6-luna", "medium"),
    ("gpt-5.6-sol", "low"),
    ("gpt-5.6-terra", "medium"),
    ("gpt-6-astra", "medium"),
    ("gpt-6-luna", "medium"),
    ("gpt-6-sol", "medium"),
    ("gpt-6.1-sol", "low"),
    ("gpt-6.1-terra", "low"),
    ("gpt-6.2-astra", "low"),
    ("gpt-6.2-sol", "low"),
    ("gpt-6.3-astra", "medium"),
    ("gpt-reserve", "medium"),
];

pub fn default_reasoning_effort(model_id: &str) -> Option<&'static str> {
    DEFAULT_REASONING_EFFORT
        .iter()
        .find(|(id, _)| *id == model_id)
        .map(|(_, effort)| *effort)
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
