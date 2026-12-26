use yi_types::exa::{ExaContents, ExaSearchRequest, ExaSearchResponse};
use yi_types::message::Usage;

use crate::auth::Secret;
use crate::request::{PostJsonError, ProxyConfig};
use crate::search::{
    SearchCitation, SearchCount, SearchEngine, SearchError, SearchProvider, SearchRequest,
    SearchResponse, SearchRoute, SearchUrl, redact,
};

const RESPONSE_CAP: usize = 8 * 1024 * 1024;
const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
pub const DEFAULT_BASE: &str = "https://api.exa.ai";

pub struct ExaSearch {
    credential: Option<Secret>,
    proxy: Option<ProxyConfig>,
    base: String,
}

impl ExaSearch {
    pub fn new(credential: Secret, proxy: Option<ProxyConfig>) -> Self {
        Self {
            credential: Some(credential),
            proxy,
            base: DEFAULT_BASE.to_owned(),
        }
    }

    pub fn live(proxy: Option<ProxyConfig>) -> Self {
        Self {
            credential: None,
            proxy,
            base: DEFAULT_BASE.to_owned(),
        }
    }

    fn key(&self) -> Result<Secret, SearchError> {
        if let Some(seed) = &self.credential {
            return Ok(Secret::new(seed.expose().to_owned()));
        }
        crate::auth::resolve_with_proxy("exa", self.proxy.as_ref())
            .map(|resolved| resolved.secret)
            .ok_or(SearchError::MissingCredential)
    }

    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into();
        self
    }
}

pub fn wire_body(request: &SearchRequest) -> Result<ExaSearchRequest, SearchError> {
    if matches!(request.mode.exa_type(), "lite") && request.max_age_hours.is_some() {
        return Err(SearchError::InvalidInput(
            "maxAgeHours is not supported with mode lite".to_owned(),
        ));
    }
    if request.domains.len() > 1_200 {
        return Err(SearchError::InvalidInput(
            "domains must contain at most 1200 entries".to_owned(),
        ));
    }
    if request.exclude_domains.len() > 1_200 {
        return Err(SearchError::InvalidInput(
            "excludeDomains must contain at most 1200 entries".to_owned(),
        ));
    }
    if let Some(objective) = request.objective.as_deref()
        && objective.chars().count() > 4_096
    {
        return Err(SearchError::InvalidInput(
            "objective must be at most 4096 characters".to_owned(),
        ));
    }
    let user_identifier = request.user_identifier.as_deref().and_then(valid_user_id);
    let contents = ExaContents {
        highlights: Some(true),
        max_age_hours: request.max_age_hours,
        livecrawl: None,
        context: None,
        extra: serde_json::Map::new(),
    };
    Ok(ExaSearchRequest {
        query: request.query.as_str().to_owned(),
        num_results: Some(request.count.get()),
        include_domains: nonempty_domains(&request.domains),
        exclude_domains: nonempty_domains(&request.exclude_domains),
        start_published_date: request.published_after.clone(),
        end_published_date: request.published_before.clone(),
        search_type: Some(request.mode.exa_type().to_owned()),
        objective: request.objective.clone(),
        user_identifier,
        contents: Some(contents),
        livecrawl: None,
        use_autoprompt: None,
        category: None,
        include_text: None,
        exclude_text: None,
        start_crawl_date: None,
        end_crawl_date: None,
        extra: serde_json::Map::new(),
    })
}

fn nonempty_domains(domains: &[crate::search::SearchDomain]) -> Option<Vec<String>> {
    if domains.is_empty() {
        None
    } else {
        Some(
            domains
                .iter()
                .map(|domain| domain.as_str().to_owned())
                .collect(),
        )
    }
}

fn valid_user_id(value: &str) -> Option<String> {
    let len = value.chars().count();
    if (1..=64).contains(&len)
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        Some(value.to_owned())
    } else {
        None
    }
}

pub fn map_response(
    body: ExaSearchResponse,
    request: &SearchRequest,
) -> Result<SearchResponse, SearchError> {
    if let Some(warnings) = body.warnings.as_ref() {
        for warning in warnings {
            let code = warning.code.as_deref().unwrap_or("warning");
            let message = warning.message.as_deref().unwrap_or("");
            eprintln!("exa warning {code}: {message}");
        }
    }
    let citations = body
        .results
        .iter()
        .map(|result| SearchCitation {
            title: result
                .title
                .clone()
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| result.url.clone()),
            url: SearchUrl::new(result.url.clone()),
            excerpt: result
                .highlights
                .as_ref()
                .map(|parts| parts.join("\n"))
                .unwrap_or_default(),
            published: result.published_date.clone(),
        })
        .collect::<Vec<_>>();
    let notices = body
        .notices
        .unwrap_or_default()
        .into_iter()
        .filter_map(|notice| notice.message.or(notice.code))
        .collect::<Vec<_>>();
    let mut usage = Usage::unknown();
    if let Some(total) = body.cost_dollars.and_then(|cost| cost.total) {
        usage.unknown = false;
        usage.cost.total = total;
    }
    let answer = if citations.is_empty() {
        format!(
            "Exa search returned no results for: {}",
            request.query.as_str()
        )
    } else {
        format!("Exa search results for: {}", request.query.as_str())
    };
    Ok(SearchResponse {
        answer,
        citations,
        route: SearchRoute::new("exa", "search"),
        engine: SearchEngine::new("exa").unwrap_or_else(|_| SearchEngine::backend("exa")),
        mode: request.mode,
        searches: SearchCount::new(1),
        upstream: Some("api.exa.ai".to_owned()),
        usage,
        notices,
        request_id: body.request_id,
    })
}

fn http_error(status: u16) -> SearchError {
    SearchError::Other(match status {
        401 | 403 => format!("web search HTTP {status}: the Exa key was refused"),
        402 => format!("web search HTTP {status}: out of credits"),
        429 => format!("web search HTTP {status}: rate limited or timed out; retry later"),
        other => format!("web search HTTP {other}"),
    })
}

impl SearchProvider for ExaSearch {
    fn search(&self, request: &SearchRequest) -> Result<SearchResponse, SearchError> {
        let credential = self.key()?;
        let wire = wire_body(request)?;
        let encoded =
            serde_json::to_string(&wire).map_err(|error| SearchError::Other(error.to_string()))?;
        let url = format!("{}/search", self.base.trim_end_matches('/'));
        let headers = [("x-api-key", credential.expose().to_owned())];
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
            PostJsonError::Http { status } => http_error(status),
            PostJsonError::Protocol(message) => SearchError::Protocol(redact(&credential, message)),
        })?;
        let parsed: ExaSearchResponse = serde_json::from_value(response).map_err(|error| {
            SearchError::Protocol(redact(
                &credential,
                format!("malformed web search response: {error}"),
            ))
        })?;
        map_response(parsed, request)
    }
}
