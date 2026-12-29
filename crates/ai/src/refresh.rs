//! The fetched catalog: models.dev metadata, narrowed to the ids a provider's own list says a
//! key can reach, written per provider beside the bundled floor.

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value, json};
use yi_types::model::{Model, ModelCost};

use crate::catalog::{Catalog, SCHEMA};
use crate::request::{DEFAULT_READ_TIMEOUT, ProxyConfig, get_json, post_json};

pub const MODELS_DEV: &str = "https://models.dev/api.json";
pub const CAP_BYTES: usize = 16 * 1024 * 1024;
pub const DEFAULT_REFRESH_HOURS: u64 = 24;

pub const OPENAI_CODEX_MODELS: &str = "https://chatgpt.com/backend-api/codex/models";
pub const OPENAI_CODEX_BASE: &str = "https://chatgpt.com/backend-api/codex";

/// The per-provider facts models.dev does not carry: yi's adapter, its endpoint and the effort
/// ladder a new id inherits; the request shape is derived (`compat`), so no flag is copied.
fn adapter(provider: &str) -> Option<(&'static str, &'static str, Value)> {
    Some(match provider {
        "anthropic" => (
            "anthropic-messages",
            "https://api.anthropic.com",
            json!({"off": null, "xhigh": "xhigh", "max": "max"}),
        ),
        "openai" => ("openai-responses", "https://api.openai.com/v1", Value::Null),
        "openrouter" => (
            "openai-completions",
            "https://openrouter.ai/api/v1",
            json!({"off": null}),
        ),
        "fireworks" => (
            "openai-completions",
            "https://api.fireworks.ai/inference/v1",
            json!({"off": null, "minimal": "low", "xhigh": "max", "max": "max"}),
        ),
        _ => return None,
    })
}

/// Invariant: models.dev keys Fireworks as `fireworks-ai`, so a lookup by Yi's id misses it.
fn models_dev_key(provider: &str) -> &str {
    match provider {
        "fireworks" => "fireworks-ai",
        other => other,
    }
}

pub fn list_url(provider: &str) -> Option<String> {
    Some(
        match provider {
            "anthropic" => "https://api.anthropic.com/v1/models",
            "openai" => "https://api.openai.com/v1/models",
            "openrouter" => "https://openrouter.ai/api/v1/models",
            "cursor" => crate::cursor::MODELS_URL,
            "fireworks" => "https://api.fireworks.ai/inference/v1/models",
            "kimi" => return crate::kimi::api_base().map(|base| format!("{base}/models")),
            "openai-codex" => {
                return Some(format!(
                    "{OPENAI_CODEX_MODELS}?client_version={}",
                    yi_types::CODEX_CLIENT_VERSION
                ));
            }
            _ => return None,
        }
        .to_owned(),
    )
}

/// `data[].id` from a provider's own list; `None` when the shape is not that, so an unexpected
/// payload widens nothing and narrows nothing.
pub fn reachable_ids(list: &Value) -> Option<HashSet<String>> {
    let rows = list.get("data")?.as_array()?;
    Some(
        rows.iter()
            .filter_map(|row| row.get("id").and_then(Value::as_str))
            .map(str::to_owned)
            .collect(),
    )
}

fn number(value: Option<&Value>) -> serde_json::Number {
    value
        .and_then(Value::as_number)
        .cloned()
        .unwrap_or_else(|| serde_json::Number::from(0))
}

fn u64_at(value: Option<&Value>) -> u64 {
    value.and_then(Value::as_u64).unwrap_or(0)
}

/// One models.dev entry as a yi [`Model`]; `known` is the bundled entry whose compat and effort
/// ladder it keeps.
fn model_from(
    provider: &str,
    id: &str,
    entry: &Map<String, Value>,
    known: Option<&Model>,
) -> Option<Model> {
    let (api, base_url, ladder) = adapter(provider)?;
    let cost = entry.get("cost").and_then(Value::as_object);
    let limit = entry.get("limit").and_then(Value::as_object);
    let cost_json = json!({
        "input": number(cost.and_then(|c| c.get("input"))),
        "output": number(cost.and_then(|c| c.get("output"))),
        "cacheRead": number(cost.and_then(|c| c.get("cache_read"))),
        "cacheWrite": number(cost.and_then(|c| c.get("cache_write"))),
    });
    let input = entry
        .get("modalities")
        .and_then(|m| m.get("input"))
        .and_then(Value::as_array)
        .map(|kinds| {
            kinds
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_else(|| vec!["text".to_owned()]);
    Some(Model {
        id: id.to_owned(),
        name: entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_owned(),
        api: api.to_owned(),
        provider: provider.to_owned(),
        base_url: base_url.to_owned(),
        reasoning: entry
            .get("reasoning")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        input,
        cost: serde_json::from_value(cost_json).ok()?,
        context_window: u64_at(limit.and_then(|l| l.get("context"))),
        max_tokens: u64_at(limit.and_then(|l| l.get("output"))),
        compat: known.and_then(|k| k.compat.clone()),
        thinking_level_map: match known {
            Some(known) => known.thinking_level_map.clone(),
            None => (!ladder.is_null()).then_some(ladder),
        },
        headers: known.and_then(|k| k.headers.clone()),
        read_timeout_secs: known.and_then(|k| k.read_timeout_secs),
    })
}

/// Every model models.dev lists for `provider`, narrowed to `reachable` when the provider's
/// own list parsed; the result is the on-disk shape the bundled files use, `{api: {id: Model}}`.
pub fn catalog_from(
    models_dev: &Value,
    provider: &str,
    reachable: Option<&HashSet<String>>,
    bundled: &Catalog,
) -> Value {
    let mut by_id: Map<String, Value> = Map::new();
    let entries = models_dev
        .get(models_dev_key(provider))
        .and_then(|p| p.get("models"))
        .and_then(Value::as_object);
    for (id, entry) in entries.into_iter().flatten() {
        if reachable.is_some_and(|ids| !ids.contains(id)) {
            continue;
        }
        let Some(entry) = entry.as_object() else {
            continue;
        };
        if let Some(model) = model_from(provider, id, entry, bundled.get(provider, id))
            && let Ok(value) = serde_json::to_value(&model)
        {
            by_id.insert(id.clone(), value);
        }
    }
    let api = adapter(provider).map_or("", |(api, ..)| api);
    json!({ api: by_id, "schema": SCHEMA })
}

pub fn cache_path(dir: &Path, provider: &str) -> std::path::PathBuf {
    dir.join(format!("{provider}.json"))
}

pub fn age(dir: &Path, provider: &str, now: SystemTime) -> Option<Duration> {
    let modified = std::fs::metadata(cache_path(dir, provider))
        .ok()?
        .modified()
        .ok()?;
    now.duration_since(modified).ok()
}

/// Missing, older than `hours`, or written under another [`SCHEMA`].
pub fn is_stale(dir: &Path, provider: &str, hours: u64, now: SystemTime) -> bool {
    let current = || {
        std::fs::read(cache_path(dir, provider))
            .ok()
            .and_then(|data| serde_json::from_slice::<Value>(&data).ok())
            .is_some_and(|catalog| catalog.get("schema").and_then(Value::as_u64) == Some(SCHEMA))
    };
    age(dir, provider, now).is_none_or(|age| age >= Duration::from_secs(hours.saturating_mul(3600)))
        || !current()
}

pub(crate) fn write_atomic(path: &Path, value: &Value) -> Result<(), String> {
    let parent = path.parent().ok_or("cache path has no parent")?;
    std::fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, value.to_string())
        .map_err(|error| format!("{}: {error}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|error| format!("{}: {error}", path.display()))
}

/// The window Cursor's own tooltip states ("300k context window", "1M ..."): the list has no
/// numeric field for it.
fn tooltip_window(row: &Value) -> Option<u64> {
    let text = row.pointer("/tooltipData/markdownContent")?.as_str()?;
    let head = text.split("context window").next()?;
    let word = head.rsplit("<br />").next()?.trim();
    let (digits, scale) = match word.char_indices().last()? {
        (at, 'k' | 'K') => (word.get(..at)?, 1_000),
        (at, 'm' | 'M') => (word.get(..at)?, 1_000_000),
        _ => return None,
    };
    let value: f64 = digits.trim().parse().ok()?;
    (value > 0.0).then_some((value * scale as f64) as u64)
}

/// The account list as the on-disk catalog. It carries names, not prices.
pub fn cursor_catalog(list: &Value) -> Result<Value, String> {
    let rows = list
        .get("models")
        .and_then(Value::as_array)
        .ok_or("cursor: AvailableModels has no models")?;
    let mut by_id = Map::new();
    for row in rows {
        let Some(id) = row
            .get("name")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        let mut model = crate::cursor::model_for(id);
        if let Some(name) = row.get("clientDisplayName").and_then(Value::as_str)
            && !name.is_empty()
        {
            model.name = name.to_owned();
        }
        model.reasoning = row
            .get("supportsThinking")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if row.get("supportsImages").and_then(Value::as_bool) == Some(true) {
            model.input = vec!["text".to_owned(), "image".to_owned()];
        }
        if let Some(window) = tooltip_window(row) {
            model.context_window = window;
        }
        by_id.insert(
            id.to_owned(),
            serde_json::to_value(&model).map_err(|error| error.to_string())?,
        );
    }
    if by_id.is_empty() {
        return Err("cursor: AvailableModels listed nothing".to_owned());
    }
    Ok(json!({ "cursor-agent": by_id, "schema": SCHEMA }))
}

/// A provider whose list is the account's own: without a login there is nothing to fetch, which
/// is a skip, not a failed refresh.
pub fn needs_credential(provider: &str) -> bool {
    matches!(provider, "cursor" | "kimi" | "antigravity" | "openai-codex")
}

fn refresh_cursor(
    dir: &Path,
    key: Option<&str>,
    proxy: Option<&ProxyConfig>,
) -> Result<usize, String> {
    let key = key.ok_or("cursor: no credential")?;
    let list = post_json(
        crate::cursor::MODELS_URL,
        &[
            ("authorization", format!("Bearer {key}")),
            ("connect-protocol-version", "1".to_owned()),
        ],
        "{}",
        proxy,
        CAP_BYTES,
        DEFAULT_READ_TIMEOUT,
    )
    .map_err(|error| error.to_string())?;
    store_catalog(dir, "cursor", "cursor-agent", &cursor_catalog(&list)?)
}

fn refresh_antigravity(
    dir: &Path,
    key: Option<&str>,
    proxy: Option<&ProxyConfig>,
) -> Result<usize, String> {
    let key = key.ok_or("antigravity: no credential")?;
    let list = post_json(
        crate::cloudcode::MODELS_URL,
        &yi_oauth::clients::antigravity_headers(key),
        "{}",
        proxy,
        CAP_BYTES,
        DEFAULT_READ_TIMEOUT,
    )
    .map_err(|error| error.to_string())?;
    store_catalog(
        dir,
        "antigravity",
        "cloudcode",
        &crate::cloudcode::catalog_from(&list)?,
    )
}

pub fn openai_codex_catalog(list: &Value, bundled: &Catalog) -> Result<Value, String> {
    let rows = list
        .get("models")
        .and_then(Value::as_array)
        .ok_or("openai-codex: models response has no models")?;
    let mut by_id = Map::new();
    for row in rows {
        let Some(id) = row
            .get("slug")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        let model = openai_codex_model(id, row, bundled.get("openai-codex", id));
        by_id.insert(
            id.to_owned(),
            serde_json::to_value(&model).map_err(|error| error.to_string())?,
        );
    }
    if by_id.is_empty() {
        return Err("openai-codex: models response listed nothing".to_owned());
    }
    Ok(json!({ "openai-responses": by_id, "schema": SCHEMA }))
}

fn openai_codex_model(id: &str, row: &Value, known: Option<&Model>) -> Model {
    let efforts: Vec<&str> = row
        .get("supported_reasoning_levels")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.get("effort").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    let mut ladder = Map::new();
    for level in &efforts {
        if level.is_empty() {
            continue;
        }
        let wire = match *level {
            "persistent" => "disabled".to_owned(),
            "ultra" => row
                .get("multi_agent_reasoning_effort")
                .and_then(Value::as_str)
                .filter(|multi| *multi != "ultra" && efforts.contains(multi))
                .or_else(|| efforts.contains(&"max").then_some("max"))
                .or_else(|| {
                    efforts
                        .iter()
                        .rev()
                        .copied()
                        .find(|level| *level != "ultra" && *level != "persistent")
                })
                .unwrap_or("medium")
                .to_owned(),
            other => other.to_owned(),
        };
        ladder.insert((*level).to_owned(), Value::String(wire));
    }
    let mut input: Vec<String> = row
        .get("input_modalities")
        .and_then(Value::as_array)
        .map(|kinds| {
            kinds
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if input.is_empty() {
        input.push("text".to_owned());
    }
    let visibility = row
        .get("visibility")
        .and_then(Value::as_str)
        .unwrap_or("list");
    let mut meta = json!({
        "visibility": visibility,
        "supportedInApi": row.get("supported_in_api").cloned().unwrap_or(json!(true)),
        "showInPicker": visibility == "list",
        "priority": row.get("priority").cloned().unwrap_or(json!(0)),
        "description": row.get("description").cloned().unwrap_or(Value::Null),
        "defaultReasoningLevel": row.get("default_reasoning_level").cloned().unwrap_or(Value::Null),
        "supportedReasoningLevels": row.get("supported_reasoning_levels").cloned().unwrap_or(json!([])),
        "supportsReasoningSummaryParameter": row.get("supports_reasoning_summary_parameter").cloned().unwrap_or(json!(true)),
        "defaultReasoningSummary": row.get("default_reasoning_summary").cloned().unwrap_or(Value::Null),
        "supportVerbosity": row.get("support_verbosity").cloned().unwrap_or(json!(false)),
        "defaultVerbosity": row.get("default_verbosity").cloned().unwrap_or(Value::Null),
        "useResponsesLite": row.get("use_responses_lite").cloned().unwrap_or(json!(false)),
        "supportsReasoningEffortUpdates": row.get("supports_reasoning_effort_updates").cloned().unwrap_or(json!(false)),
        "multiAgentReasoningEffort": row.get("multi_agent_reasoning_effort").cloned().unwrap_or(Value::Null),
        "persistentTurnBudget": row.pointer("/model_messages/persistent_turn_budget").cloned().unwrap_or(Value::Null),
        "persistentInstructions": row.pointer("/model_messages/persistent_instructions").cloned().unwrap_or(Value::Null),
        "maxContextWindow": row.get("max_context_window").cloned().unwrap_or(Value::Null),
        "effectiveContextWindowPercent": row.get("effective_context_window_percent").and_then(Value::as_u64).unwrap_or(95),
        "autoCompactTokenLimit": row.get("auto_compact_token_limit").cloned().unwrap_or(Value::Null),
    });
    if let Some(map) = meta.as_object_mut() {
        let extra = row
            .as_object()
            .map(|object| {
                Value::Object(
                    object
                        .iter()
                        .filter(|(key, _)| {
                            !matches!(key.as_str(), "model_messages" | "base_instructions")
                        })
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect(),
                )
            })
            .unwrap_or_else(|| json!({}));
        map.insert("extra".to_owned(), extra);
    }
    let mut compat = known
        .and_then(|known| known.compat.clone())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if let Some(map) = compat.as_object_mut() {
        map.insert("codex".to_owned(), meta);
    }
    Model {
        id: id.to_owned(),
        name: row
            .get("display_name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or(id)
            .to_owned(),
        api: "openai-responses".to_owned(),
        provider: "openai-codex".to_owned(),
        base_url: OPENAI_CODEX_BASE.to_owned(),
        reasoning: !efforts.is_empty(),
        input,
        cost: known
            .map(|known| known.cost.clone())
            .unwrap_or_else(ModelCost::free),
        context_window: row
            .get("context_window")
            .and_then(Value::as_u64)
            .or_else(|| row.get("max_context_window").and_then(Value::as_u64))
            .unwrap_or(0),
        max_tokens: row
            .get("max_output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        compat: Some(compat),
        thinking_level_map: Some(Value::Object(ladder)),
        headers: known.and_then(|known| known.headers.clone()),
        read_timeout_secs: known.and_then(|known| known.read_timeout_secs),
    }
}

fn store_openai_codex(dir: &Path, list: &Value) -> Result<usize, String> {
    let catalog = openai_codex_catalog(list, &Catalog::bundled().with_cache(dir))?;
    store_catalog(dir, "openai-codex", "openai-responses", &catalog)
}

fn store_catalog(dir: &Path, provider: &str, key: &str, catalog: &Value) -> Result<usize, String> {
    let count = catalog[key].as_object().map(Map::len).unwrap_or(0);
    write_atomic(&cache_path(dir, provider), catalog)?;
    Catalog::touch();
    Ok(count)
}

fn openai_codex_list_headers(key: &str) -> Vec<(&'static str, String)> {
    let originator = yi_types::CODEX_ORIGINATOR;
    let user_agent = yi_oauth::flow::codex_client_user_agent(originator);
    let [originator, user_agent, version] = codex_client_headers(originator, &user_agent);
    let mut headers = vec![version, ("authorization", format!("Bearer {key}"))];
    if let Some(account) = yi_oauth::flow::chatgpt_account(key) {
        headers.push(("chatgpt-account-id", account));
    }
    headers.extend([originator, user_agent, ("accept", "*/*".to_owned())]);
    headers
}

pub fn codex_client_headers(originator: &str, user_agent: &str) -> [(&'static str, String); 3] {
    [
        ("originator", originator.to_owned()),
        ("user-agent", user_agent.to_owned()),
        ("version", yi_types::CODEX_CLIENT_VERSION.to_owned()),
    ]
}

fn refresh_openai_codex(
    dir: &Path,
    key: Option<&str>,
    proxy: Option<&ProxyConfig>,
) -> Result<usize, String> {
    let key = key.ok_or("openai-codex: no credential")?;
    let url = list_url("openai-codex").ok_or("openai-codex: no list URL")?;
    let list = get_json(&url, &openai_codex_list_headers(key), proxy, CAP_BYTES)
        .map_err(|error| format!("openai-codex: {error}"))?;
    store_openai_codex(dir, &list)
}
/// Fetch, narrow, write. Returns the model count written. Never touches the running process's
/// catalog: the next session reads the file.
pub fn refresh(
    dir: &Path,
    provider: &str,
    key: Option<&str>,
    proxy: Option<&ProxyConfig>,
) -> Result<usize, String> {
    match provider {
        "cursor" => return refresh_cursor(dir, key, proxy),
        "kimi" => return crate::kimi::refresh(dir, key, proxy),
        "antigravity" => return refresh_antigravity(dir, key, proxy),
        "openai-codex" => return refresh_openai_codex(dir, key, proxy),
        _ => {}
    }
    let url = list_url(provider).ok_or_else(|| format!("no adapter for provider {provider}"))?;
    let models_dev = get_json(MODELS_DEV, &[], proxy, CAP_BYTES)?;
    let headers: Vec<(&str, String)> = match (provider, key) {
        ("anthropic", Some(key)) => vec![
            ("x-api-key", key.to_owned()),
            (
                "anthropic-version",
                crate::anthropic::ANTHROPIC_VERSION.to_owned(),
            ),
        ],
        (_, Some(key)) => vec![("authorization", format!("Bearer {key}"))],
        (_, None) => Vec::new(),
    };
    let reachable = get_json(&url, &headers, proxy, CAP_BYTES)
        .ok()
        .and_then(|list| reachable_ids(&list));
    let catalog = catalog_from(
        &models_dev,
        provider,
        reachable.as_ref(),
        &Catalog::bundled().with_cache(dir),
    );
    let count: usize = catalog
        .as_object()
        .map(|by_api| {
            by_api
                .values()
                .filter_map(Value::as_object)
                .map(Map::len)
                .sum()
        })
        .unwrap_or(0);
    if count == 0 {
        return Err(format!(
            "{provider}: models.dev listed nothing reachable; cache left as is"
        ));
    }
    write_atomic(&cache_path(dir, provider), &catalog)?;
    Catalog::touch();
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundled_model(provider: &str, id: &str) -> Result<Model, Box<dyn std::error::Error>> {
        Catalog::bundled()
            .get(provider, id)
            .cloned()
            .ok_or_else(|| format!("the bundle no longer carries {provider}/{id}").into())
    }

    #[test]
    fn a_known_model_without_a_ladder_gains_none_on_refresh()
    -> Result<(), Box<dyn std::error::Error>> {
        let known = bundled_model("anthropic", "claude-haiku-4-5")?;
        let entry = Map::new();
        let model = |known| model_from("anthropic", "claude-haiku-4-5", &entry, known);
        let kept = model(Some(&known)).ok_or("anthropic no longer has an adapter")?;
        let new = model(None).ok_or("anthropic no longer has an adapter")?;
        assert_eq!(kept.thinking_level_map, None);
        assert!(new.thinking_level_map.is_some());
        Ok(())
    }

    #[test]
    fn a_refreshed_model_carries_the_deadline_the_cache_held()
    -> Result<(), Box<dyn std::error::Error>> {
        let known = bundled_model("openai", "gpt-5.6-luna")?;
        let entry = Map::new();
        let refreshed = model_from("openai", "gpt-5.6-luna", &entry, Some(&known))
            .ok_or("openai no longer has an adapter")?;
        let mut hand = known;
        hand.read_timeout_secs = Some(600);
        let kept = model_from("openai", "gpt-5.6-luna", &entry, Some(&hand))
            .ok_or("openai no longer has an adapter")?;
        assert_eq!(refreshed.read_timeout_secs, None);
        assert_eq!(kept.read_timeout_secs, Some(600));
        assert_eq!(kept.api, "openai-responses");
        Ok(())
    }
    #[test]
    fn an_antigravity_cache_under_schema_two_is_stale_inside_its_window()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("yi-refresh-schema-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let path = cache_path(&dir, "antigravity");
        std::fs::write(&path, json!({"cloudcode": {}, "schema": 2}).to_string())?;
        let written = std::fs::metadata(&path)?.modified()?;
        let hour_later = written + Duration::from_secs(3600);
        let stale_v2 = is_stale(&dir, "antigravity", 24, hour_later);
        std::fs::write(
            &path,
            json!({"cloudcode": {}, "schema": SCHEMA}).to_string(),
        )?;
        let stale_current = is_stale(&dir, "antigravity", 24, hour_later);
        std::fs::remove_dir_all(&dir)?;
        assert!(stale_v2);
        assert!(!stale_current);
        Ok(())
    }
    #[test]
    fn the_codex_model_list_request_identifies_itself_as_codex_does() {
        let claims = br#"{"https://api.openai.com/auth":{"chatgpt_account_id":"acct-list"}}"#;
        let token = format!("e30.{}.sig", yi_types::encoding::base64url_nopad(claims));
        let headers = openai_codex_list_headers(&token);
        let names: Vec<&str> = headers.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            [
                "version",
                "authorization",
                "chatgpt-account-id",
                "originator",
                "user-agent",
                "accept"
            ]
        );
        assert_eq!(headers[2].1, "acct-list");
        assert!(
            headers[4]
                .1
                .ends_with(&format!("(codex_exec; {})", yi_types::CODEX_CLIENT_VERSION))
        );
        let opaque = openai_codex_list_headers("not-a-jwt");
        assert!(!opaque.iter().any(|(name, _)| *name == "chatgpt-account-id"));
    }

    #[test]
    fn openai_codex_refresh_replaces_stale_bundled_entries_with_the_account_list()
    -> Result<(), Box<dyn std::error::Error>> {
        assert!(needs_credential("openai-codex"));
        assert!(
            list_url("openai-codex")
                .is_some_and(|url| url.starts_with("https://chatgpt.com/backend-api/codex/models"))
        );
        let refused = refresh(&std::env::temp_dir(), "openai-codex", None, None)
            .err()
            .unwrap_or_default();
        assert!(refused.contains("no credential"), "{refused}");
        assert!(openai_codex_catalog(&json!({"models": []}), &Catalog::bundled()).is_err());
        let dir = std::env::temp_dir().join(format!("yi-codex-refresh-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let list = json!({
            "models": [
                {
                    "slug": "gpt-6.3-astra",
                    "display_name": "GPT-6.3-Astra",
                    "visibility": "list",
                    "supported_in_api": true,
                    "context_window": 500000,
                    "max_context_window": 872000,
                    "effective_context_window_percent": 95,
                    "context_window_supports_experimental_context": true,
                    "priority": 1,
                    "input_modalities": ["text", "image", "audio"],
                    "default_reasoning_level": "medium",
                    "multi_agent_reasoning_effort": "max",
                    "supported_reasoning_levels": [
                        {"effort": "low"}, {"effort": "medium"}, {"effort": "high"},
                        {"effort": "xhigh"}, {"effort": "max"}, {"effort": "ultra"},
                        {"effort": "persistent"}
                    ]
                },
                {
                    "slug": "gpt-reserve",
                    "display_name": "GPT Reserve",
                    "visibility": "hide",
                    "supported_in_api": true
                }
            ]
        });
        let count = store_openai_codex(&dir, &list)?;
        assert_eq!(count, 2);
        let catalog = Catalog::bundled().with_cache(&dir);
        let astra = catalog
            .get("openai-codex", "gpt-6.3-astra")
            .ok_or("refreshed catalog has no gpt-6.3-astra")?;
        assert_eq!(astra.name, "GPT-6.3-Astra");
        assert_eq!(astra.context_window, 500_000);
        assert!(astra.input.contains(&"image".to_owned()));
        assert!(astra.input.contains(&"audio".to_owned()));
        assert_eq!(astra.max_tokens, 0);
        assert_eq!(
            astra.default_effort(),
            Some(yi_types::model::Effort::Medium)
        );
        assert_eq!(astra.usable_context_window(), 475_000);
        assert_eq!(astra.auto_compact_token_limit(), 450_000);
        assert!(
            astra
                .supported_efforts()
                .contains(&yi_types::model::Effort::Ultra)
        );
        assert!(
            astra
                .supported_efforts()
                .contains(&yi_types::model::Effort::Persistent)
        );
        assert!(
            !astra
                .supported_efforts()
                .contains(&yi_types::model::Effort::Minimal)
        );
        let ladder = astra.thinking_level_map.as_ref().ok_or("no ladder")?;
        assert_eq!(ladder.get("max"), Some(&json!("max")));
        assert_eq!(ladder.get("ultra"), Some(&json!("max")));
        assert_eq!(ladder.get("persistent"), Some(&json!("disabled")));
        let reserve = catalog
            .get("openai-codex", "gpt-reserve")
            .ok_or("hidden model dropped")?;
        assert!(!reserve.show_in_picker());
        assert!(catalog.get("openai-codex", "gpt-5.5").is_none());
        let on_disk: Value =
            serde_json::from_slice(&std::fs::read(cache_path(&dir, "openai-codex"))?)?;
        assert_eq!(on_disk["schema"], json!(SCHEMA));
        assert_eq!(
            on_disk["openai-responses"]["gpt-6.3-astra"]["contextWindow"],
            json!(500_000)
        );
        assert!(on_disk["openai-responses"].get("gpt-reserve").is_some());
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
