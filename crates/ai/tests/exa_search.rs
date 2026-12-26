use std::error::Error;

use serde_json::Value;
use yi_ai::auth::Secret;
use yi_ai::exa::{ExaSearch, map_response, wire_body};
use yi_ai::search::{
    ResultCount, SearchDomain, SearchError, SearchMode, SearchProvider, SearchQuery, SearchRequest,
};
use yi_types::exa::{ExaSearchRequest, ExaSearchResponse};

const HIGHLIGHTS: &str = include_str!("fixtures/exa-search-highlights.response.json");
const NONASCII: &str = include_str!("fixtures/exa-search-nonascii.response.json");
const LEGACY: &str = include_str!("fixtures/exa-search-legacy.request.json");
const EMPTY: &str = include_str!("fixtures/exa-search-empty.response.json");

type TestResult = Result<(), Box<dyn Error>>;

fn request() -> Result<SearchRequest, Box<dyn Error>> {
    Ok(SearchRequest::new(
        SearchQuery::new("recent techniques for improving retrieval in RAG systems")?,
        ResultCount::new(2)?,
        Vec::new(),
        SearchMode::Auto,
    ))
}

fn reply(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn call(
    request: &SearchRequest,
    status: &str,
    body: &str,
) -> Result<(Result<yi_ai::search::SearchResponse, SearchError>, String), Box<dyn Error>> {
    let (port, _, served) = crate::loopback_server::serve([reply(status, body)])?;
    let provider = ExaSearch::new(Secret::new("exa-sekrit".to_owned()), None)
        .with_base(format!("http://127.0.0.1:{port}"));
    let response = provider.search(request);
    let requests = served.join().map_err(|_| "server thread panicked")?;
    let captured = requests
        .first()
        .ok_or("no request reached the server")?
        .clone();
    Ok((response, captured))
}

#[test]
fn fixtures_parse_legacy_request_fields_and_unknown_response_fields() -> TestResult {
    let legacy: ExaSearchRequest = serde_json::from_str(LEGACY)?;
    assert_eq!(legacy.query, "legacy parse");
    assert_eq!(legacy.livecrawl.as_deref(), Some("always"));
    assert_eq!(legacy.use_autoprompt, Some(true));
    assert_eq!(legacy.category.as_deref(), Some("news"));
    let encoded = serde_json::to_value(&legacy)?;
    assert!(encoded.get("livecrawl").is_none(), "{encoded}");
    assert!(encoded.get("useAutoprompt").is_none(), "{encoded}");
    assert!(encoded.get("category").is_none(), "{encoded}");

    let parsed: ExaSearchResponse = serde_json::from_str(NONASCII)?;
    let first = parsed.results.first().ok_or("missing result")?;
    assert_eq!(first.title.as_deref(), Some("Café résumé"));
    assert!(
        first
            .highlights
            .as_ref()
            .and_then(|parts| parts.first())
            .is_some_and(|text| text.contains("東京")),
        "{first:?}"
    );
    assert!(parsed.extra.contains_key("brandNewTopLevel"));
    assert!(first.extra.contains_key("unknownFutureField"));
    Ok(())
}

#[test]
fn request_building_sends_chosen_fields_and_omits_unset_ones() -> TestResult {
    let mut req = request()?;
    req.domains = vec![SearchDomain::new("arxiv.org")?];
    req.exclude_domains = vec![SearchDomain::new("example.com")?];
    req.published_after = Some("2026-01-01".to_owned());
    req.objective = Some("rank papers first".to_owned());
    let body = serde_json::to_value(wire_body(&req)?)?;
    assert_eq!(body["query"], req.query.as_str());
    assert_eq!(body["numResults"], 2);
    assert_eq!(body["includeDomains"][0], "arxiv.org");
    assert_eq!(body["excludeDomains"][0], "example.com");
    assert_eq!(body["startPublishedDate"], "2026-01-01");
    assert_eq!(body["objective"], "rank papers first");
    assert_eq!(body["type"], "auto");
    assert_eq!(body["contents"]["highlights"], true);
    assert!(body.get("maxAgeHours").is_none(), "{body}");
    assert!(body["contents"].get("maxAgeHours").is_none(), "{body}");
    assert!(body.get("endPublishedDate").is_none(), "{body}");
    assert!(body.get("livecrawl").is_none(), "{body}");
    Ok(())
}

#[test]
fn mode_map_sends_current_exa_types() -> TestResult {
    let cases = [
        (SearchMode::Auto, "auto"),
        (SearchMode::Instant, "lite"),
        (SearchMode::Fast, "lite"),
        (SearchMode::Lite, "lite"),
        (SearchMode::DeepLite, "deep-lite"),
        (SearchMode::Deep, "deep"),
        (SearchMode::DeepReasoning, "deep"),
    ];
    for (mode, expected) in cases {
        let mut req = request()?;
        req.mode = mode;
        let body = wire_body(&req)?;
        assert_eq!(body.search_type.as_deref(), Some(expected), "{mode:?}");
    }
    Ok(())
}

#[test]
fn canned_highlights_become_citations_and_the_key_stays_out() -> TestResult {
    let (response, captured) = call(&request()?, "200 OK", HIGHLIGHTS)?;
    let response = response?;
    assert!(captured.contains("x-api-key: exa-sekrit"), "{captured}");
    assert!(captured.contains("\"highlights\":true") || captured.contains("\"highlights\": true"));
    assert!(!captured.to_lowercase().contains("authorization: bearer"));
    assert!(response.answer.contains("Exa"), "{}", response.answer);
    assert_eq!(response.route.provider(), "exa");
    assert_eq!(response.citations.len(), 2);
    let second = response.citations.get(1).ok_or("second citation")?;
    assert_eq!(
        second.published.as_deref(),
        Some("2025-04-14T00:00:00.000Z")
    );
    assert!(second.excerpt.contains("RAG"));
    assert_eq!(response.notices, vec!["filters were relaxed".to_owned()]);
    assert_eq!(
        response.request_id.as_deref(),
        Some("c3174df2b9cd5afbc64cdf79f3719b19")
    );
    let rendered = format!("{response:?}");
    assert!(!rendered.contains("exa-sekrit"), "{rendered}");
    Ok(())
}

#[test]
fn zero_results_are_a_named_empty_search_not_a_protocol_error() -> TestResult {
    let (response, _) = call(&request()?, "200 OK", EMPTY)?;
    let response = response?;
    assert!(response.citations.is_empty());
    assert!(
        response.answer.contains("no results"),
        "{}",
        response.answer
    );
    Ok(())
}

#[test]
fn http_errors_are_distinct_and_never_echo_the_key() -> TestResult {
    for (status, needle) in [
        ("401 Unauthorized", "the Exa key was refused"),
        ("402 Payment Required", "out of credits"),
        ("429 Too Many Requests", "rate limited"),
    ] {
        let (response, _) = call(&request()?, status, r#"{"error":"exa-sekrit"}"#)?;
        let error = response.expect_err("status must fail").to_string();
        assert!(error.contains(needle), "{error}");
        assert!(!error.contains("exa-sekrit"), "{error}");
    }
    Ok(())
}

#[test]
fn a_malformed_body_is_a_protocol_error_without_the_key() -> TestResult {
    let (response, _) = call(&request()?, "200 OK", "not-json")?;
    let error = response.expect_err("malformed").to_string();
    assert!(
        error.contains("malformed") || error.contains("expected"),
        "{error}"
    );
    assert!(!error.contains("exa-sekrit"), "{error}");
    Ok(())
}

#[test]
fn lite_refuses_max_age_hours() -> TestResult {
    let mut req = request()?;
    req.mode = SearchMode::Lite;
    req.max_age_hours = Some(0);
    let error = wire_body(&req).expect_err("lite rejects maxAgeHours");
    assert!(error.to_string().contains("maxAgeHours"), "{error}");
    Ok(())
}

#[test]
fn a_live_exa_search_uses_a_key_written_after_the_provider_was_built() -> TestResult {
    let scratch = crate::scratch::Scratch::new("exa-live")?;
    let previous_home = std::env::var_os("HOME");
    let previous_key = std::env::var_os("EXA_API_KEY");
    unsafe {
        std::env::set_var("HOME", &*scratch);
        std::env::remove_var("EXA_API_KEY");
    }
    let provider = ExaSearch::live(None).with_base("http://127.0.0.1:1");
    let tokens = scratch.join(".yi/providers/tokens");
    std::fs::create_dir_all(&tokens)?;
    std::fs::write(
        tokens.join("exa.json"),
        r#"{"version":1,"kind":"key","access":"store-exa-key","refresh":null,"expires_ms":0}"#,
    )?;
    let (port, _, served) = crate::loopback_server::serve([reply("200 OK", HIGHLIGHTS)])?;
    let provider = provider.with_base(format!("http://127.0.0.1:{port}"));
    let response = provider.search(&request()?);
    let requests = served.join().map_err(|_| "server thread panicked")?;
    match previous_home {
        Some(value) => unsafe { std::env::set_var("HOME", value) },
        None => unsafe { std::env::remove_var("HOME") },
    }
    match previous_key {
        Some(value) => unsafe { std::env::set_var("EXA_API_KEY", value) },
        None => unsafe { std::env::remove_var("EXA_API_KEY") },
    }
    response?;
    let captured = requests.first().ok_or("no request reached the server")?;
    assert!(
        captured.contains("store-exa-key"),
        "the next search ignored the store write: {captured}"
    );
    Ok(())
}

#[test]
fn env_exa_key_resolves_before_the_store() -> TestResult {
    let previous = std::env::var("EXA_API_KEY").ok();
    unsafe { std::env::set_var("EXA_API_KEY", "env-exa-key") };
    let resolved = yi_ai::auth::resolve("exa").ok_or("env key must resolve")?;
    assert_eq!(resolved.secret.expose(), "env-exa-key");
    match previous {
        Some(value) => unsafe { std::env::set_var("EXA_API_KEY", value) },
        None => unsafe { std::env::remove_var("EXA_API_KEY") },
    }
    Ok(())
}

#[test]
fn a_live_exa_search_runs_only_when_the_key_is_present() -> TestResult {
    let Ok(key) = std::env::var("EXA_API_KEY") else {
        return Ok(());
    };
    if key.is_empty() {
        return Ok(());
    }
    let provider = ExaSearch::new(Secret::new(key), None);
    let response = provider.search(&request()?)?;
    assert!(response.answer.contains("Exa"), "{}", response.answer);
    let first = response.citations.first().ok_or("live search citation")?;
    assert!(!first.title.is_empty());
    assert!(
        first.url.as_str().starts_with("http"),
        "{}",
        first.url.as_str()
    );
    assert!(!first.excerpt.is_empty());
    Ok(())
}

#[test]
fn highlights_fixture_maps_title_url_date_and_excerpt() -> TestResult {
    let parsed: ExaSearchResponse = serde_json::from_str(HIGHLIGHTS)?;
    let mapped = map_response(parsed, &request()?)?;
    let first = mapped.citations.first().ok_or("citation")?;
    assert!(first.title.contains("Association"));
    assert!(first.url.as_str().starts_with("https://"));
    assert!(!first.excerpt.is_empty());
    let _: Value = serde_json::from_str(HIGHLIGHTS)?;
    Ok(())
}
