use serde_json::{Value, json};
use yi_types::message::Usage;
use yi_types::model::Model;

pub use crate::exa::ExaSearch;

use crate::auth::Secret;
use crate::request::{PostJsonError, ProxyConfig};

const RESPONSE_CAP: usize = 8 * 1024 * 1024;
const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
const INSTRUCTION: &str = "Perform exactly one web search for the user's query, then answer in at most 150 words using only what the search returned, citing each claim with a markdown link to its source.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery(String);

impl SearchQuery {
    pub fn new(value: impl Into<String>) -> Result<Self, SearchError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(SearchError::InvalidInput(
                "query must not be empty".to_owned(),
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResultCount(u8);

impl ResultCount {
    pub fn new(value: u8) -> Result<Self, SearchError> {
        if !(1..=25).contains(&value) {
            return Err(SearchError::InvalidInput(
                "count must be between 1 and 25".to_owned(),
            ));
        }
        Ok(Self(value))
    }

    pub fn get(self) -> u8 {
        self.0
    }
}

impl Default for ResultCount {
    fn default() -> Self {
        Self(5)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchDomain(String);

impl SearchDomain {
    pub fn new(value: impl Into<String>) -> Result<Self, SearchError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(SearchError::InvalidInput(
                "domains must contain only non-empty strings".to_owned(),
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchEngine(String);

impl SearchEngine {
    pub fn new(value: impl Into<String>) -> Result<Self, SearchError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(SearchError::InvalidInput(
                "webSearch.engine must not be empty".to_owned(),
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl SearchEngine {
    pub(crate) fn backend(provider: &str) -> Self {
        Self(provider.to_owned())
    }
}

impl Default for SearchEngine {
    fn default() -> Self {
        Self("exa".to_owned())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SearchMode {
    Instant,
    Fast,
    Lite,
    #[default]
    Auto,
    DeepLite,
    Deep,
    DeepReasoning,
}

impl SearchMode {
    pub const ALL: [Self; 7] = [
        Self::Instant,
        Self::Fast,
        Self::Lite,
        Self::Auto,
        Self::DeepLite,
        Self::Deep,
        Self::DeepReasoning,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Instant => "instant",
            Self::Fast => "fast",
            Self::Lite => "lite",
            Self::Auto => "auto",
            Self::DeepLite => "deep-lite",
            Self::Deep => "deep",
            Self::DeepReasoning => "deep-reasoning",
        }
    }

    pub fn exa_type(self) -> &'static str {
        match self {
            Self::Instant | Self::Fast | Self::Lite => "lite",
            Self::Auto => "auto",
            Self::DeepLite => "deep-lite",
            Self::Deep | Self::DeepReasoning => "deep",
        }
    }
}

impl std::str::FromStr for SearchMode {
    type Err = SearchError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|mode| mode.as_str() == value)
            .ok_or_else(|| {
                SearchError::InvalidInput(format!(
                    "mode must be lite, auto, deep-lite, deep, or a legacy instant, fast or deep-reasoning; got {value}"
                ))
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    OpenRouter,
    Anthropic,
    OpenAi,
    Google,
}

impl Dialect {
    pub fn of(provider: &str) -> Option<Self> {
        match provider {
            "openrouter" => Some(Self::OpenRouter),
            "anthropic" => Some(Self::Anthropic),
            "openai" => Some(Self::OpenAi),
            "google" => Some(Self::Google),
            _ => None,
        }
    }
}

pub fn supports(provider: &str) -> bool {
    Dialect::of(provider).is_some()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchUrl(String);

impl SearchUrl {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone)]
pub struct SearchRequest {
    pub query: SearchQuery,
    pub count: ResultCount,
    pub domains: Vec<SearchDomain>,
    pub mode: SearchMode,
    pub exclude_domains: Vec<SearchDomain>,
    pub published_after: Option<String>,
    pub published_before: Option<String>,
    pub objective: Option<String>,
    pub max_age_hours: Option<i32>,
    pub user_identifier: Option<String>,
}

impl SearchRequest {
    pub fn new(
        query: SearchQuery,
        count: ResultCount,
        domains: Vec<SearchDomain>,
        mode: SearchMode,
    ) -> Self {
        Self {
            query,
            count,
            domains,
            mode,
            exclude_domains: Vec::new(),
            published_after: None,
            published_before: None,
            objective: None,
            max_age_hours: None,
            user_identifier: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SearchCitation {
    pub title: String,
    pub url: SearchUrl,
    pub excerpt: String,
    pub published: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchRoute {
    provider: String,
    model: String,
}

impl SearchRoute {
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
        }
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn model(&self) -> &str {
        &self.model
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchCount(u64);

impl SearchCount {
    pub fn new(value: u64) -> Self {
        Self(value)
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone)]
pub struct SearchResponse {
    pub answer: String,
    pub citations: Vec<SearchCitation>,
    pub route: SearchRoute,
    pub engine: SearchEngine,
    pub mode: SearchMode,
    pub searches: SearchCount,
    pub upstream: Option<String>,
    pub usage: Usage,
    pub notices: Vec<String>,
    pub request_id: Option<String>,
}

fn http_advice(status: u16) -> String {
    let advice = match status {
        400 | 401 | 403 | 404 => "check webSearch.engine, the model id, and the OpenRouter key",
        402 => "out of credits",
        408 | 429 | 500..=599 => "rate limited, timed out or failed upstream; retry later",
        _ => return String::new(),
    };
    format!(": {advice}")
}

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("invalid web search request: {0}")]
    InvalidInput(String),
    #[error("web search is unavailable: no credential resolved for its model's provider")]
    MissingCredential,
    #[error(
        "web search needs a searching provider and {0} has none: set models.webSearch to an openrouter/, anthropic/ or openai/ model"
    )]
    UnsupportedProvider(String),
    #[error("web search transport failed: {0}")]
    Transport(String),
    #[error("web search HTTP {status}{}", http_advice(*status))]
    Http { status: u16 },
    #[error("malformed web search response: {0}")]
    Protocol(String),
    #[error("web search returned no citations")]
    NoCitations,
    #[error("{error}")]
    Billed {
        route: SearchRoute,
        error: Box<SearchError>,
        usage: Box<Usage>,
    },
    #[error("{0}")]
    Other(String),
}

pub trait SearchProvider: Send + Sync {
    fn search(&self, request: &SearchRequest) -> Result<SearchResponse, SearchError>;
}

pub(crate) fn redact(credential: &Secret, text: String) -> String {
    text.replace(credential.expose(), "***")
}

pub struct SideSearch {
    model: Model,
    credential: Option<Secret>,
    engine: SearchEngine,
    proxy: Option<ProxyConfig>,
    routing: Option<Value>,
    dialect: Dialect,
}

impl SideSearch {
    pub fn new(
        model: Model,
        credential: Option<Secret>,
        engine: SearchEngine,
        proxy: Option<ProxyConfig>,
        routing: Option<Value>,
    ) -> Result<Self, SearchError> {
        let dialect = Dialect::of(&model.provider)
            .ok_or_else(|| SearchError::UnsupportedProvider(model.provider.clone()))?;
        Ok(Self {
            model,
            credential,
            engine,
            proxy,
            routing,
            dialect,
        })
    }

    fn key(&self) -> Result<Secret, SearchError> {
        if let Some(seed) = &self.credential {
            return Ok(Secret::new(seed.expose().to_owned()));
        }
        crate::auth::resolve_with_proxy(self.model.provider.as_str(), self.proxy.as_ref())
            .map(|resolved| resolved.secret)
            .ok_or(SearchError::MissingCredential)
    }

    fn route(&self) -> SearchRoute {
        SearchRoute::new(self.model.provider.clone(), self.model.id.clone())
    }

    fn billed(&self, error: SearchError, usage: Usage) -> SearchError {
        SearchError::Billed {
            route: self.route(),
            error: Box::new(error),
            usage: Box::new(usage),
        }
    }

    fn engine_label(&self) -> SearchEngine {
        match self.dialect {
            Dialect::OpenRouter => self.engine.clone(),
            Dialect::Anthropic | Dialect::OpenAi | Dialect::Google => {
                SearchEngine::backend(self.model.provider.as_str())
            }
        }
    }

    fn parse(&self, body: Value, request: &SearchRequest) -> Result<SearchResponse, SearchError> {
        let parsed_usage = body
            .get("usage")
            .map(|usage| crate::openai::parse_chunk_usage(usage, &self.model))
            .unwrap_or_else(Usage::unknown);
        let found = match self.dialect {
            Dialect::OpenRouter => Self::openrouter(&body),
            Dialect::Anthropic => Self::anthropic(&body),
            Dialect::OpenAi => Self::openai(&body),
            Dialect::Google => Self::google(&body),
        }
        .map_err(|error| self.billed(error, parsed_usage.clone()))?;
        let mut citations = found.citations;
        if citations.is_empty() {
            citations = links_in(&found.answer);
        }
        if citations.is_empty() {
            return Err(self.billed(SearchError::NoCitations, parsed_usage));
        }
        Ok(SearchResponse {
            answer: found.answer,
            citations,
            route: self.route(),
            engine: self.engine_label(),
            mode: request.mode,
            searches: SearchCount::new(found.searches.unwrap_or(1)),
            upstream: body
                .get("provider")
                .and_then(Value::as_str)
                .map(str::to_owned),
            usage: parsed_usage,
            notices: Vec::new(),
            request_id: None,
        })
    }

    fn openrouter(body: &Value) -> Result<Found, SearchError> {
        let message = body
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| choices.first())
            .and_then(|choice| choice.get("message"))
            .ok_or_else(|| SearchError::Protocol("choices[0].message is missing".to_owned()))?;
        let answer = message
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| SearchError::Protocol("message.content is missing".to_owned()))?
            .to_owned();
        let citations = message
            .get("annotations")
            .and_then(Value::as_array)
            .map_or_else(Vec::new, |items| from_annotations(items, true));
        let searches = body.get("usage").and_then(|usage| {
            usage
                .get("server_tool_use_details")
                .or_else(|| usage.get("server_tool_use"))
                .and_then(|details| details.get("web_search_requests"))
                .and_then(Value::as_u64)
        });
        Ok(Found {
            answer,
            citations,
            searches,
        })
    }

    fn anthropic(body: &Value) -> Result<Found, SearchError> {
        let blocks = body
            .get("content")
            .and_then(Value::as_array)
            .ok_or_else(|| SearchError::Protocol("content is missing".to_owned()))?;
        let mut answer = String::new();
        let mut citations = Vec::new();
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        answer.push_str(text);
                    }
                    for item in block
                        .get("citations")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if let Some(url) = item.get("url").and_then(Value::as_str) {
                            citations.push(cite(
                                item.get("title").and_then(Value::as_str),
                                url,
                                item.get("cited_text").and_then(Value::as_str),
                            ));
                        }
                    }
                }
                Some("web_search_tool_result") => {
                    for item in block
                        .get("content")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if item.get("type").and_then(Value::as_str) != Some("web_search_result") {
                            continue;
                        }
                        if let Some(url) = item.get("url").and_then(Value::as_str) {
                            citations.push(cite(
                                item.get("title").and_then(Value::as_str),
                                url,
                                None,
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
        let searches = body
            .get("usage")
            .and_then(|usage| usage.get("server_tool_use"))
            .and_then(|details| details.get("web_search_requests"))
            .and_then(Value::as_u64);
        Ok(Found {
            answer,
            citations: unique(citations),
            searches,
        })
    }

    fn openai(body: &Value) -> Result<Found, SearchError> {
        let output = body
            .get("output")
            .and_then(Value::as_array)
            .ok_or_else(|| SearchError::Protocol("output is missing".to_owned()))?;
        let mut answer = String::new();
        let mut citations = Vec::new();
        let mut searches = 0_u64;
        for item in output {
            match item.get("type").and_then(Value::as_str) {
                Some("web_search_call") => searches = searches.saturating_add(1),
                Some("message") => {
                    for part in item
                        .get("content")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if let Some(text) = part.get("text").and_then(Value::as_str) {
                            answer.push_str(text);
                        }
                        if let Some(items) = part.get("annotations").and_then(Value::as_array) {
                            citations.extend(from_annotations(items, false));
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(Found {
            answer,
            citations: unique(citations),
            searches: Some(searches),
        })
    }

    fn google(body: &Value) -> Result<Found, SearchError> {
        let candidate = body
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|candidates| candidates.first())
            .ok_or_else(|| SearchError::Protocol("candidates[0] is missing".to_owned()))?;
        let mut answer = String::new();
        for part in candidate
            .get("content")
            .and_then(|content| content.get("parts"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                answer.push_str(text);
            }
        }
        let metadata = candidate.get("groundingMetadata");
        let mut citations = Vec::new();
        for chunk in metadata
            .and_then(|metadata| metadata.get("groundingChunks"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(web) = chunk.get("web") else {
                continue;
            };
            if let Some(uri) = web.get("uri").and_then(Value::as_str) {
                citations.push(cite(web.get("title").and_then(Value::as_str), uri, None));
            }
        }
        let searches = metadata
            .and_then(|metadata| metadata.get("webSearchQueries"))
            .and_then(Value::as_array)
            .map(|queries| u64::try_from(queries.len()).unwrap_or(u64::MAX));
        Ok(Found {
            answer,
            citations: unique(citations),
            searches,
        })
    }

    fn domains(request: &SearchRequest) -> Option<serde_json::Value> {
        if request.domains.is_empty() {
            return None;
        }
        Some(json!(
            request
                .domains
                .iter()
                .map(SearchDomain::as_str)
                .collect::<Vec<_>>()
        ))
    }

    fn wire(&self, request: &SearchRequest, credential: &Secret) -> WireRequest {
        let bearer = || format!("Bearer {}", credential.expose());
        let url = |suffix: &str| format!("{}{suffix}", self.model.base_url.trim_end_matches('/'));
        match self.dialect {
            Dialect::OpenRouter => {
                let mut parameters = json!({
                    "engine": self.engine.as_str(),
                    "mode": request.mode.as_str(),
                    "max_results": request.count.get(),
                    "max_total_results": request.count.get(),
                    "max_uses": 1,
                });
                if let Some(domains) = Self::domains(request) {
                    parameters["allowed_domains"] = domains;
                }
                let mut body = json!({
                    "model": self.model.id,
                    "stream": false,
                    "messages": [
                        {"role": "system", "content": INSTRUCTION},
                        {"role": "user", "content": request.query.as_str()},
                    ],
                    "tools": [{"type": "openrouter:web_search", "parameters": parameters}],
                });
                let options = crate::openai::OpenAiOptions {
                    routing: self.routing.clone(),
                    ..Default::default()
                };
                if let Some(routing) = crate::openai::routing_params(&self.model, &options, false) {
                    body["provider"] = routing;
                }
                WireRequest {
                    body,
                    url: url("/chat/completions"),
                    headers: vec![("authorization", bearer())],
                }
            }
            Dialect::Anthropic => {
                let mut tool = json!({
                    "type": "web_search_20250305",
                    "name": "web_search",
                    "max_uses": 1,
                });
                if let Some(domains) = Self::domains(request) {
                    tool["allowed_domains"] = domains;
                }
                let body = json!({
                    "model": self.model.id,
                    "max_tokens": 1024,
                    "system": INSTRUCTION,
                    "messages": [{"role": "user", "content": request.query.as_str()}],
                    "tools": [tool],
                });
                WireRequest {
                    body,
                    url: url("/v1/messages"),
                    headers: vec![
                        ("x-api-key", credential.expose().to_owned()),
                        ("anthropic-version", "2023-06-01".to_owned()),
                    ],
                }
            }
            Dialect::Google => {
                let body = json!({
                    "systemInstruction": {"parts": [{"text": INSTRUCTION}]},
                    "contents": [{"role": "user", "parts": [{"text": request.query.as_str()}]}],
                    "tools": [{"google_search": {}}],
                });
                WireRequest {
                    body,
                    url: url(&format!("/models/{}:generateContent", self.model.id)),
                    headers: vec![("x-goog-api-key", credential.expose().to_owned())],
                }
            }
            Dialect::OpenAi => {
                let mut tool = json!({"type": "web_search"});
                if let Some(domains) = Self::domains(request) {
                    tool["filters"] = json!({"allowed_domains": domains});
                }
                let body = json!({
                    "model": self.model.id,
                    "instructions": INSTRUCTION,
                    "input": request.query.as_str(),
                    "tools": [tool],
                    "store": false,
                });
                WireRequest {
                    body,
                    url: url("/responses"),
                    headers: vec![("authorization", bearer())],
                }
            }
        }
    }
}

struct WireRequest {
    body: Value,
    url: String,
    headers: Vec<(&'static str, String)>,
}

struct Found {
    answer: String,
    citations: Vec<SearchCitation>,
    searches: Option<u64>,
}

fn cite(title: Option<&str>, url: &str, excerpt: Option<&str>) -> SearchCitation {
    SearchCitation {
        title: title.unwrap_or(url).to_owned(),
        url: SearchUrl::new(url),
        excerpt: excerpt.unwrap_or_default().to_owned(),
        published: None,
    }
}

fn from_annotations(items: &[Value], nested: bool) -> Vec<SearchCitation> {
    items
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("url_citation"))
        .filter_map(|item| {
            let source = if nested {
                item.get("url_citation")?
            } else {
                item
            };
            let url = source.get("url").and_then(Value::as_str)?;
            Some(cite(
                source.get("title").and_then(Value::as_str),
                url,
                source.get("content").and_then(Value::as_str),
            ))
        })
        .collect()
}

fn unique(citations: Vec<SearchCitation>) -> Vec<SearchCitation> {
    let mut out: Vec<SearchCitation> = Vec::new();
    for citation in citations {
        match out
            .iter_mut()
            .find(|seen| seen.url.as_str() == citation.url.as_str())
        {
            Some(seen) if citation.excerpt.len() > seen.excerpt.len() => *seen = citation,
            Some(_) => {}
            None => out.push(citation),
        }
    }
    out
}

fn links_in(answer: &str) -> Vec<SearchCitation> {
    let mut found: Vec<SearchCitation> = Vec::new();
    let mut rest = answer;
    while let Some((before, after)) = rest.split_once("](") {
        let Some((url, tail)) = after.split_once(')') else {
            break;
        };
        let url = url.trim();
        if (url.starts_with("https://") || url.starts_with("http://"))
            && !found.iter().any(|seen| seen.url.as_str() == url)
        {
            let label = before.rsplit_once('[').map_or("", |(_, label)| label);
            found.push(cite(
                Some(label).filter(|label| !label.is_empty()),
                url,
                None,
            ));
        }
        rest = tail;
    }
    found
}

impl SearchProvider for SideSearch {
    fn search(&self, request: &SearchRequest) -> Result<SearchResponse, SearchError> {
        let credential = self.key()?;
        let WireRequest { body, url, headers } = self.wire(request, &credential);
        let encoded =
            serde_json::to_string(&body).map_err(|error| SearchError::Other(error.to_string()))?;
        let response = crate::request::post_json(
            &url,
            &headers,
            &encoded,
            self.proxy.as_ref(),
            RESPONSE_CAP,
            READ_TIMEOUT,
        )
        .map_err(|error| match error {
            PostJsonError::Transport(message) => {
                SearchError::Transport(redact(&credential, message))
            }
            PostJsonError::Http { status } => SearchError::Http { status },
            PostJsonError::Protocol(message) => self.billed(
                SearchError::Protocol(redact(&credential, message)),
                Usage::unknown(),
            ),
        })?;
        self.parse(response, request)
    }
}
