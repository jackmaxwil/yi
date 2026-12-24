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

/// Naming `models.advisor` is what turns the LLM reviewer on (D28/D50).
pub(crate) fn advisor_model() -> Option<Model> {
    let spec = crate::configured_roles().advisor;
    role_model("advisor", spec, "the advisor stays silent")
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
    if let Some(credential) = yi_runtime::auth::resolve_with_proxy("exa", proxy.as_ref()) {
        let provider = yi_runtime::search::ExaSearch::new(credential.secret, proxy);
        return Ok(Some(std::sync::Arc::new(provider)));
    }
    let roles = crate::configured_roles();
    let engine = crate::config()
        .web_search
        .as_ref()
        .and_then(|search| search.engine.clone());
    let routing = crate::config().routing.clone();
    let (spec, named) = match roles.web_search {
        Some(spec) => (spec, true),
        None => match roles.primary {
            Some(spec) => (spec, false),
            None => return Ok(None),
        },
    };
    let model = crate::resolve(&spec).map_err(|error| {
        format!("web search model {spec}: {error}; choose a searching model or remove the setting")
    })?;
    if !yi_runtime::search::supports(&model.provider) {
        let reason = format!(
            "{} has no web search: name a searching model in models.webSearch (openrouter/, anthropic/ or openai/)",
            model.provider
        );
        return if named {
            Err(format!("models.webSearch names {spec} and {reason}"))
        } else {
            eprintln!("warning: web search stays off, {reason}");
            Ok(None)
        };
    }
    let Some(credential) =
        yi_runtime::auth::resolve_with_proxy(model.provider.as_str(), proxy.as_ref())
            .map(|resolved| resolved.secret)
    else {
        return Ok(None);
    };
    build_web_search(model, credential, engine, proxy, routing)
}

fn build_web_search(
    model: Model,
    credential: yi_runtime::auth::Secret,
    engine: Option<String>,
    proxy: Option<yi_runtime::ProxyConfig>,
    routing: Option<serde_json::Value>,
) -> Result<Option<std::sync::Arc<dyn yi_runtime::search::SearchProvider>>, String> {
    let engine = engine
        .map_or_else(
            || Ok(yi_runtime::search::SearchEngine::default()),
            yi_runtime::search::SearchEngine::new,
        )
        .map_err(|error| format!("{error}; choose a non-empty engine or remove the setting"))?;
    let provider =
        yi_runtime::search::SideSearch::new(model, Some(credential), engine, proxy, routing)
            .map_err(|error| error.to_string())?;
    Ok(Some(std::sync::Arc::new(provider)))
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
