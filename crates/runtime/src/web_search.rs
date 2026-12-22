use std::sync::Arc;

use serde_json::{Map, Value, json};
use yi_ai::search::{
    ResultCount, SearchDomain, SearchError, SearchMode, SearchProvider, SearchQuery, SearchRequest,
};
use yi_tools::{Tool, ToolContext, ToolKind, ToolOutput, cut_row, error_output_kind, text_output};
use yi_types::event::ToolErrorKind;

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
        if let Some(key) = input
            .keys()
            .find(|key| !matches!(key.as_str(), "query" | "count" | "domains" | "mode"))
        {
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
        let domains = match input.get("domains") {
            None => Vec::new(),
            Some(Value::Array(values)) => values
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .ok_or_else(|| "domains must contain only strings".to_owned())
                        .and_then(|domain| {
                            SearchDomain::new(domain).map_err(|error| error.to_string())
                        })
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => return Err("domains must be an array of domain strings".to_owned()),
        };
        let mode = match input.get("mode") {
            None => SearchMode::default(),
            Some(Value::String(mode)) => mode
                .parse()
                .map_err(|error: SearchError| error.to_string())?,
            Some(_) => return Err("mode must be a string".to_owned()),
        };
        Ok(SearchRequest::new(query, count, domains, mode))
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

pub(crate) const GUIDE: &str = "Search current public facts, not anything on this machine: the query leaves the machine and a call costs about $0.01. Reach for it for a library's current release, a person, a price, or a spec that changed after training; the result cites its sources. Look in the tree first when the answer is there.";

pub(crate) fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "query": {"type": "string", "description": "Search question"},
            "count": {"type": "integer", "minimum": 1, "maximum": 25, "default": 5},
            "domains": {"type": "array", "items": {"type": "string"}},
            "mode": {"type": "string", "enum": ["instant", "fast", "auto", "deep-lite", "deep", "deep-reasoning"], "default": "auto"}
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
        "Search current public facts with the configured search model: its provider's own search (Anthropic, OpenAI) or OpenRouter with Exa as the default engine; the query leaves this machine and a call costs about $0.01; returns cited sources. Guide: read(\"yi://tools/web_search\")."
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
            let mut rendered = format!(
                "\n\n{}. {}\n{}\n{}",
                index.saturating_add(1),
                citation.title,
                citation.url.as_str(),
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
        });
        output.result.usage = Some(response.usage);
        output
    }
}
