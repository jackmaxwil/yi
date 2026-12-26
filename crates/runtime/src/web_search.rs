use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};
use yi_ai::search::{
    ResultCount, SearchDomain, SearchEngine, SearchError, SearchMode, SearchProvider, SearchQuery,
    SearchRequest, SideSearch,
};
use yi_tools::{Tool, ToolContext, ToolKind, ToolOutput, cut_row, error_output_kind, text_output};
use yi_types::event::ToolErrorKind;
use yi_types::model::Model;

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn resolve_spec(spec: &str) -> Result<Model, String> {
    let Some((provider, id)) = spec.split_once('/') else {
        return Err(format!("unknown model {spec} (use provider/id)"));
    };
    if provider == "faux" {
        let mut model = yi_ai::faux::faux_model();
        model.id = id.to_owned();
        return Ok(model);
    }
    crate::select_model(provider, id)
}

type SidePick = (Model, bool, Option<String>, Option<Value>);

fn side_model(home: &Path) -> Result<Option<SidePick>, String> {
    let config = crate::settings::user_config(home).unwrap_or_default();
    let roles = config.models.clone().unwrap_or_default();
    let engine = config
        .web_search
        .as_ref()
        .and_then(|search| search.engine.clone());
    let routing = config.routing.clone();
    let (spec, named) = match roles.web_search {
        Some(spec) => (spec, true),
        None => match roles.primary.or(config.model) {
            Some(spec) => (spec, false),
            None => return Ok(None),
        },
    };
    let model = resolve_spec(&spec).map_err(|error| {
        format!("web search model {spec}: {error}; choose a searching model or remove the setting")
    })?;
    if !yi_ai::search::supports(&model.provider) {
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
    Ok(Some((model, named, engine, routing)))
}

fn side_search(
    home: &Path,
    proxy: Option<yi_ai::request::ProxyConfig>,
) -> Result<Option<SideSearch>, String> {
    let Some((model, _, engine, routing)) = side_model(home)? else {
        return Ok(None);
    };
    let engine = engine
        .map_or_else(|| Ok(SearchEngine::default()), SearchEngine::new)
        .map_err(|error| format!("{error}; choose a non-empty engine or remove the setting"))?;
    SideSearch::new(model, None, engine, proxy, routing)
        .map(Some)
        .map_err(|error| error.to_string())
}

pub struct LiveSearch {
    home: PathBuf,
    proxy: Option<yi_ai::request::ProxyConfig>,
}

impl LiveSearch {
    pub fn new(home: PathBuf, proxy: Option<yi_ai::request::ProxyConfig>) -> Self {
        Self { home, proxy }
    }
}

impl SearchProvider for LiveSearch {
    fn search(
        &self,
        request: &SearchRequest,
    ) -> Result<yi_ai::search::SearchResponse, SearchError> {
        if yi_ai::auth::resolve_with_proxy("exa", self.proxy.as_ref()).is_some() {
            return yi_ai::exa::ExaSearch::live(self.proxy.clone()).search(request);
        }
        match side_search(&self.home, self.proxy.clone()) {
            Ok(Some(side)) => side.search(request),
            Ok(None) => Err(SearchError::MissingCredential),
            Err(why) => Err(SearchError::Other(why)),
        }
    }
}

pub fn pick(
    home: &Path,
    proxy: Option<yi_ai::request::ProxyConfig>,
) -> Result<Option<Arc<dyn SearchProvider>>, String> {
    if yi_ai::auth::resolve_with_proxy("exa", proxy.as_ref()).is_some() {
        return Ok(Some(Arc::new(LiveSearch::new(home.to_path_buf(), proxy))));
    }
    let Some((model, _, _, _)) = side_model(home)? else {
        return Ok(None);
    };
    if yi_ai::auth::resolve_with_proxy(model.provider.as_str(), proxy.as_ref()).is_none() {
        return Ok(None);
    }
    Ok(Some(Arc::new(LiveSearch::new(home.to_path_buf(), proxy))))
}

pub fn rebind(session: &crate::session::AgentSession) {
    if session
        .tools()
        .iter()
        .any(|tool| tool.name() == "web_search")
    {
        return;
    }
    let home = home_dir();
    let proxy = crate::proxy_from_env().ok().flatten();
    let Some(provider) = pick(&home, proxy).ok().flatten() else {
        return;
    };
    session.provider().set_web_search(Some(provider.clone()));
    let mut tools = session.tools();
    let extra = session.adapters(
        vec![Arc::new(WebSearchTool::new(provider, session.screeners()))],
        None,
    );
    tools.extend(extra);
    session.set_tools(tools);
}

pub(crate) fn wire_search(
    wiring: &crate::wiring::RuntimeWiring,
    tools: &mut Vec<Arc<dyn Tool>>,
    resolver: &Arc<crate::fetch::Resolver>,
    screen: crate::classifier::Screeners,
) {
    crate::fetch::route_urls(tools, resolver);
    if let Some(provider) = wiring.provider.web_search() {
        tools.push(Arc::new(WebSearchTool::new(provider, screen)));
    }
}

impl crate::provider::ProviderStream {
    pub fn set_web_search(&self, provider: Option<Arc<dyn SearchProvider>>) {
        if let Ok(mut slot) = self.web_search.lock() {
            *slot = provider;
        }
    }

    pub(crate) fn web_search(&self) -> Option<Arc<dyn SearchProvider>> {
        self.web_search.lock().ok().and_then(|slot| slot.clone())
    }
}

pub const EXCERPT_CAP_CHARS: usize = 4_000;
pub const RESULT_CAP_CHARS: usize = 12_000;

pub struct WebSearchTool {
    provider: Arc<dyn SearchProvider>,
    screen: crate::classifier::Screeners,
}

impl WebSearchTool {
    pub fn new(provider: Arc<dyn SearchProvider>, screen: crate::classifier::Screeners) -> Self {
        Self { provider, screen }
    }

    fn request(input: &Map<String, Value>) -> Result<SearchRequest, String> {
        const ALLOWED: [&str; 9] = [
            "query",
            "count",
            "domains",
            "excludeDomains",
            "publishedAfter",
            "publishedBefore",
            "mode",
            "objective",
            "maxAgeHours",
        ];
        if let Some(key) = input.keys().find(|key| !ALLOWED.contains(&key.as_str())) {
            return Err(format!("unknown web_search argument: {key}"));
        }
        let query = SearchQuery::new(yi_tools::require_str(input, "query")?)
            .map_err(|error| error.to_string())?;
        let count = match input.get("count") {
            None => ResultCount::default(),
            Some(value) => {
                let count = value
                    .as_u64()
                    .ok_or("count must be an integer between 1 and 25")?;
                let count = u8::try_from(count).map_err(|_| "count must be between 1 and 25")?;
                ResultCount::new(count).map_err(|error| error.to_string())?
            }
        };
        let domains = domain_list(input, "domains")?;
        let exclude_domains = domain_list(input, "excludeDomains")?;
        if domains.len() > 1_200 {
            return Err("domains must contain at most 1200 entries".to_owned());
        }
        if exclude_domains.len() > 1_200 {
            return Err("excludeDomains must contain at most 1200 entries".to_owned());
        }
        let mode = match input.get("mode") {
            None => SearchMode::default(),
            Some(Value::String(mode)) => mode
                .parse()
                .map_err(|error: SearchError| error.to_string())?,
            Some(_) => return Err("mode must be a string".to_owned()),
        };
        let mut request = SearchRequest::new(query, count, domains, mode);
        request.exclude_domains = exclude_domains;
        request.published_after = optional_text(input, "publishedAfter")?;
        request.published_before = optional_text(input, "publishedBefore")?;
        request.objective = optional_text(input, "objective")?;
        if request
            .objective
            .as_deref()
            .is_some_and(|objective| objective.chars().count() > 4_096)
        {
            return Err("objective must be at most 4096 characters".to_owned());
        }
        request.max_age_hours = match input.get("maxAgeHours") {
            None => None,
            Some(value) => {
                let hours = value.as_i64().ok_or("maxAgeHours must be an integer")?;
                Some(i32::try_from(hours).map_err(|_| "maxAgeHours is out of range")?)
            }
        };
        Ok(request)
    }

    fn capped(
        text: &str,
        cap: usize,
        kept_label: &str,
        cap_name: &str,
        next: &str,
    ) -> (String, Option<String>) {
        let mut chars = text.chars();
        let kept: String = chars.by_ref().take(cap).collect();
        if chars.next().is_none() {
            return (kept, None);
        }
        let row = cut_row(cap, text.chars().count(), kept_label, cap_name, cap, next);
        (kept, Some(row))
    }

    fn excerpt(text: &str) -> (String, Option<String>) {
        Self::capped(
            text,
            EXCERPT_CAP_CHARS,
            "excerpt chars kept",
            "EXCERPT_CAP_CHARS",
            "use a narrower query or fewer results; no call returns the rest of this excerpt",
        )
    }
}

fn domain_list(input: &Map<String, Value>, key: &str) -> Result<Vec<SearchDomain>, String> {
    match input.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| format!("{key} must contain only strings"))
                    .and_then(|domain| SearchDomain::new(domain).map_err(|error| error.to_string()))
            })
            .collect(),
        Some(_) => Err(format!("{key} must be an array of domain strings")),
    }
}

fn optional_text(input: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match input.get(key) {
        None => Ok(None),
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(Some(value.clone())),
        Some(Value::String(_)) => Err(format!("{key} must not be empty")),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

pub(crate) const GUIDE: &str = "Search current public facts, not anything on this machine: the query leaves the machine and a call costs about $0.01. With an Exa key, search uses Exa; with no key, it uses today's search path. Reach for it for a library's current release, a person, a price, or a spec that changed after training; the result cites its sources. Look in the tree first when the answer is there.";

pub(crate) fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {"type": "string", "description": "Search question"},
            "count": {"type": "integer", "minimum": 1, "maximum": 25, "default": 5},
            "domains": {"type": "array", "items": {"type": "string"}},
            "excludeDomains": {"type": "array", "items": {"type": "string"}},
            "publishedAfter": {"type": "string"},
            "publishedBefore": {"type": "string"},
            "mode": {"type": "string", "enum": ["lite", "auto", "deep-lite", "deep", "instant", "fast", "deep-reasoning"], "default": "auto"},
            "objective": {"type": "string"},
            "maxAgeHours": {"type": "integer"}
        },
        "required": ["query"],
        "additionalProperties": false
    })
}

impl Tool for WebSearchTool {
    fn name(&self) -> &str {
        "web_search"
    }

    fn description(&self) -> &str {
        "Search current public facts: Exa when an Exa key is present, otherwise the configured search model's own search; the query leaves this machine and a call costs about $0.01; returns cited sources. Guide: read(\"yi://tools/web_search\")."
    }

    fn schema(&self) -> Value {
        schema()
    }

    fn table_schema(&self) -> Value {
        yi_tools::shape_only(&self.schema())
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn validate(&self, input: &Map<String, Value>) -> Result<(), String> {
        Self::request(input).map(|_| ())
    }

    fn execute(&self, input: Map<String, Value>, _context: &ToolContext) -> ToolOutput {
        let request = match Self::request(&input) {
            Ok(request) => request,
            Err(error) => return error_output_kind(error, ToolErrorKind::InvalidArgs),
        };
        let started = std::time::Instant::now();
        let response = match self.provider.search(&request) {
            Ok(response) => response,
            Err(error) => {
                let kind = match error {
                    SearchError::InvalidInput(_) => ToolErrorKind::InvalidArgs,
                    _ => ToolErrorKind::ToolError,
                };
                let (billed, route, error) = match error {
                    SearchError::Billed {
                        route,
                        usage,
                        error,
                    } => (Some(*usage), Some(route), *error),
                    error => (None, None, error),
                };
                let text = error.to_string();
                let mut output = error_output_kind(text, kind);
                output.result.usage = billed;
                if let Some(route) = route
                    && let Some(details) = output.result.details.as_object_mut()
                {
                    details.insert("provider".to_owned(), json!(route.provider()));
                    details.insert("model".to_owned(), json!(route.model()));
                    details.insert(
                        "durationMs".to_owned(),
                        json!(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)),
                    );
                }
                return output;
            }
        };
        let mut body = response.answer;
        body.push_str("\n\nCitations");
        let total = response.citations.len();
        let mut citation_cut = false;
        for (index, citation) in response.citations.iter().enumerate() {
            let (excerpt, cut) = Self::excerpt(&citation.excerpt);
            let date = citation
                .published
                .as_deref()
                .filter(|date| !date.is_empty())
                .map(|date| format!("\n{date}"))
                .unwrap_or_default();
            let mut rendered = format!(
                "\n\n{}. {}\n{}{}\n{}",
                index.saturating_add(1),
                citation.title,
                citation.url.as_str(),
                date,
                excerpt
            );
            if let Some(cut) = cut {
                rendered.push('\n');
                rendered.push_str(&cut);
            }
            let projected = body
                .chars()
                .count()
                .saturating_add(rendered.chars().count());
            if projected > RESULT_CAP_CHARS {
                let (kept, _) = Self::capped(
                    &body,
                    RESULT_CAP_CHARS,
                    "result chars kept",
                    "RESULT_CAP_CHARS",
                    "use a narrower query or a smaller count",
                );
                body = kept;
                body.push('\n');
                body.push_str(&cut_row(
                    index,
                    total,
                    "citations kept",
                    "RESULT_CAP_CHARS",
                    RESULT_CAP_CHARS,
                    "use a narrower query or a smaller count",
                ));
                citation_cut = true;
                break;
            }
            body.push_str(&rendered);
        }
        if !citation_cut {
            let (kept, cut) = Self::capped(
                &body,
                RESULT_CAP_CHARS,
                "result chars kept",
                "RESULT_CAP_CHARS",
                "use a narrower query or fewer results; no call returns the rest of this result",
            );
            body = kept;
            if let Some(cut) = cut {
                body.push('\n');
                body.push_str(&cut);
            }
        }
        if !response.notices.is_empty() {
            body.push_str("\n\nNotices");
            for notice in &response.notices {
                body.push('\n');
                body.push_str(notice);
            }
        }
        let mut output = text_output(crate::fetch::fence_screened(
            &self.screen,
            "search",
            "web_search",
            &body,
        ));
        output.result.details = json!({
            "provider": response.route.provider(),
            "model": response.route.model(),
            "engine": response.engine.as_str(),
            "mode": response.mode.as_str(),
            "citationCount": response.citations.len(),
            "costUsd": response.usage.cost.total,
            "durationMs": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            "searches": response.searches.get(),
            "upstream": response.upstream,
            "requestId": response.request_id,
        });
        output.result.usage = Some(response.usage);
        output
    }
}
