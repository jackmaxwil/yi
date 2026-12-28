use yi_types::model::Model;

/// §5: an unset role falls back to the primary; an unknown one warns, naming what happens instead.
pub(crate) fn role_model(role: &str, spec: Option<String>, instead: &str) -> Option<Model> {
    let spec = spec?;
    match crate::resolve(&spec) {
        Ok(model) => Some(model),
        Err(error) => {
            eprintln!("warning: {role} model {spec}: {error}; {instead}");
            None
        }
    }
}

pub(crate) fn advisor() -> yi_runtime::advise::Advisor {
    let spec = crate::configured_roles().advisor;
    let model = role_model("advisor", spec.clone(), "the session's own model answers");
    yi_runtime::advise::Advisor {
        missing: spec.filter(|_| model.is_none()),
        model,
        thinking: (crate::config().advisor.as_ref()).and_then(|advisor| advisor.thinking),
    }
}

pub(crate) fn summarizer_model(args: &crate::Args) -> Option<Model> {
    let spec = crate::configured_roles().summarizer;
    role_model("summarizer", spec, &format!("using {}", args.model))
}

/// Naming `models.selector` turns on line selection for cut bash output (stage 9).
pub(crate) fn selector_model() -> Option<Model> {
    let spec = crate::configured_roles().selector;
    role_model("selector", spec, "the reducer's cut stands alone")
}

pub(crate) fn rewriter(
    provider: &std::sync::Arc<yi_runtime::provider::ProviderStream>,
    cwd: &std::path::Path,
    home: &std::path::Path,
) -> Option<yi_runtime::rewrite::Rewriter> {
    let spec = crate::configured_roles().rewriter;
    let model = role_model("rewriter", spec, "drafts go as typed")?;
    let shape = crate::config().rewrite.clone().unwrap_or_default();
    let effort = shape.thinking.unwrap_or(yi_types::model::Effort::Low);
    Some(yi_runtime::rewrite::Rewriter::new(
        std::sync::Arc::clone(provider),
        model,
        (effort, shape.length.unwrap_or_default()),
        shape.skill,
        (cwd.to_path_buf(), home.to_path_buf()),
    ))
}

pub(crate) fn suggester(
    provider: &std::sync::Arc<yi_runtime::provider::ProviderStream>,
) -> Option<yi_runtime::suggest::Suggester> {
    let spec = crate::configured_roles().suggester;
    let model = role_model("suggester", spec, "no next prompt is suggested")?;
    Some(yi_runtime::suggest::Suggester::new(
        std::sync::Arc::clone(provider),
        model,
    ))
}

pub(crate) fn web_search_provider(
    proxy: Option<yi_runtime::ProxyConfig>,
) -> Result<Option<std::sync::Arc<dyn yi_runtime::search::SearchProvider>>, String> {
    yi_runtime::web_search::pick(crate::home(), proxy)
}

#[cfg(test)]
mod tests {
    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn search_names_the_providers_that_can_search() {
        for provider in ["openrouter", "anthropic", "openai"] {
            assert!(
                yi_runtime::search::supports(provider),
                "{provider} must carry a search dialect"
            );
        }
        for provider in ["faux", "cursor", "kimi", "antigravity", "fireworks"] {
            assert!(
                !yi_runtime::search::supports(provider),
                "{provider} searches nothing, so it must be refused"
            );
        }
    }

    #[test]
    fn a_provider_without_search_is_refused_by_name() -> TestResult {
        let model = crate::resolve("faux/faux-1")?;
        let refused = yi_runtime::search::SideSearch::new(
            model,
            Some(yi_runtime::auth::Secret::new("x".to_owned())),
            yi_runtime::search::SearchEngine::default(),
            None,
            None,
        );
        assert!(matches!(
            refused,
            Err(yi_runtime::search::SearchError::UnsupportedProvider(provider)) if provider == "faux"
        ));
        Ok(())
    }
}
