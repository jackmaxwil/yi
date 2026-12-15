use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use yi_ai::catalog::Catalog;
use yi_types::model::Model;

static CUSTOM_PROVIDERS: OnceLock<yi_types::config::Providers> = OnceLock::new();

pub(crate) fn install(providers: &yi_types::config::Providers) {
    let _ = CUSTOM_PROVIDERS.set(providers.clone());
}

/// Invariant: Lyber has no compiled-in models; this entry stands in when config declares none.
static LYBER: LazyLock<yi_types::config::CustomProvider> =
    LazyLock::new(|| yi_types::config::CustomProvider {
        base_url: yi_ai::catalog::LYBER_BASE_URL.to_owned(),
        api: None,
        api_key_env: None,
        api_key: None,
        models: Vec::new(),
    });

fn built_in(id: &str) -> bool {
    id == "lyber" && !yi_ai::auth::is_custom(id)
}

fn provider(id: &str) -> Option<&'static yi_types::config::CustomProvider> {
    let declared = CUSTOM_PROVIDERS
        .get()
        .and_then(|providers| providers.iter().find(|(known, _)| *known == id))
        .map(|(_, provider)| provider);
    declared.or_else(|| built_in(id).then(|| &*LYBER))
}
static DISCOVERED_MODELS: LazyLock<Mutex<BTreeMap<String, Discovery>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));
static DISCOVERY_WAKE: LazyLock<Condvar> = LazyLock::new(Condvar::new);
const DISCOVERY_TTL: Duration = Duration::from_secs(30);

enum Discovery {
    Pending {
        last: Option<Arc<Vec<Model>>>,
    },
    Ready {
        models: Arc<Vec<Model>>,
    },
    Failed {
        error: String,
        at: Instant,
        last: Option<Arc<Vec<Model>>>,
    },
}

/// OpenRouter's model list omits routing variants (`:exacto`, `:nitro`): one takes its base's entry.
pub fn resolve_model(provider: &str, id: &str) -> Option<Model> {
    resolve_in(&Catalog::shared(), provider, id).or_else(|| {
        let Some(Ok(models)) = cached(provider) else {
            return None;
        };
        models.iter().find(|model| model.id == id).cloned()
    })
}

pub fn select_model(provider: &str, id: &str) -> Result<Model, String> {
    if let Some(model) = resolve_model(provider, id) {
        return Ok(model);
    }
    if !dynamic_provider(provider) {
        if let Some(model) = learn(provider, id) {
            return Ok(model);
        }
        return Err(format!("unknown model {provider}/{id} (use provider/id)"));
    }
    let unknown = || format!("unknown model {provider}/{id} (use provider/id)");
    let listed =
        discover_models(provider).map(|models| models.iter().find(|m| m.id == id).cloned());
    if let Ok(Some(model)) = listed {
        return Ok(model);
    }
    match crate::local::on_demand(provider, id) {
        None => listed.and_then(|found| found.ok_or_else(unknown)),
        Some(Err(error)) => Err(error),
        Some(Ok(())) => {
            DISCOVERED_MODELS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(provider);
            (discover_models(provider)?.iter())
                .find(|model| model.id == id)
                .cloned()
                .ok_or_else(unknown)
        }
    }
}

fn dynamic_provider(id: &str) -> bool {
    provider(id).is_some_and(|provider| provider.models.is_empty())
}

/// A provider whose catalog can be fetched: `yi_ai::refresh` names a list for it, or it is one of
/// the account-only providers that fetch answers for.
fn catalog_refreshable(provider: &str) -> bool {
    let handled =
        yi_ai::refresh::list_url(provider).is_some() || yi_ai::refresh::needs_credential(provider);
    handled
        && (!yi_ai::refresh::needs_credential(provider) || yi_ai::auth::has_credential(provider))
}

/// Invariant: one attempt per provider per cooldown, so a typo cannot pull the catalog per
/// keystroke, and the claim keeps two callers from fetching the same provider at once.
static REFRESHED_AT: LazyLock<Mutex<BTreeMap<String, Instant>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));
const REFRESH_COOLDOWN: Duration = Duration::from_secs(300);

fn claim_refresh(provider: &str) -> bool {
    let mut cache = REFRESHED_AT.lock().unwrap_or_else(PoisonError::into_inner);
    match cache.get(provider) {
        Some(at) if at.elapsed() < REFRESH_COOLDOWN => false,
        _ => {
            cache.insert(provider.to_owned(), Instant::now());
            true
        }
    }
}

/// Swappable so a test drives the miss path without a fetch; the default is the real one.
type Refresher = fn(&str) -> Result<usize, String>;
static REFRESHER: OnceLock<Refresher> = OnceLock::new();

pub fn set_refresher(refresher: Refresher) {
    let _already_set = REFRESHER.set(refresher);
}

fn refresh_catalog_now(provider: &str) -> Result<usize, String> {
    REFRESHER.get().copied().unwrap_or(fetch_catalog)(provider)
}

/// Incident: the daemon's worker outlives a refresh, so a miss is where a new model is learned.
fn fetch_catalog(provider: &str) -> Result<usize, String> {
    let dir = Catalog::cache_dir().ok_or("no catalog cache dir")?;
    if let Some(home) = yi_tools::plugin::home()
        && let Some(catalog) = crate::settings::user_config(&home).and_then(|config| config.catalog)
        && catalog.enabled == Some(false)
    {
        return Err("catalog.enabled is off".to_owned());
    }
    let proxy = proxy_from_env()?;
    let workspace = std::env::current_dir().unwrap_or_default();
    let wall = crate::Wall::default();
    for target in std::iter::once(yi_ai::refresh::MODELS_DEV.to_owned())
        .chain(yi_ai::refresh::list_url(provider))
    {
        let Ok(url) = target.parse::<yi_types::url::Url>() else {
            continue;
        };
        if let Some(refusal) = wall.check_url(&url, &workspace) {
            return Err(refusal);
        }
    }
    let key =
        yi_ai::auth::resolve(provider).map(|credential| credential.secret.expose().to_owned());
    if key.is_none() && yi_ai::refresh::needs_credential(provider) {
        return Err(yi_ai::auth::missing_message(provider));
    }
    yi_ai::refresh::refresh(dir, provider, key.as_deref(), proxy.as_ref())
}

/// The miss path a catalog provider never had: refresh once, then look again. A failed attempt
/// leaves the refusal standing, so what a typo reads does not change.
fn learn(provider: &str, id: &str) -> Option<Model> {
    if !catalog_refreshable(provider) || !claim_refresh(provider) {
        return None;
    }
    let _attempt = refresh_catalog_now(provider);
    Catalog::touch();
    resolve_model(provider, id)
}

/// A Cursor id is taken on trust only until the account's model list has been fetched: with a
/// list on disk a typo resolves to nothing, as for every other provider.
pub(crate) fn resolve_in(catalog: &Catalog, provider: &str, id: &str) -> Option<Model> {
    catalog.get(provider, id).cloned().or_else(|| {
        if provider == "cursor" && !catalog.has_provider("cursor") {
            return Some(yi_ai::cursor::model_for(id));
        }
        if provider == "antigravity"
            && let (base, Some(tier)) = yi_ai::cloudcode::split_tier(id)
            && let Some(model) = catalog.get(provider, base)
            && model.supported_efforts().contains(&tier)
        {
            return Some(model.clone());
        }
        let (base, _variant) = id.rsplit_once(':').filter(|_| provider == "openrouter")?;
        let mut model = catalog.get(provider, base)?.clone();
        model.id = id.to_owned();
        Some(model)
    })
}

fn dynamic_provider_ids() -> impl Iterator<Item = &'static str> {
    let declared = CUSTOM_PROVIDERS.get().into_iter().flat_map(|providers| {
        (providers.iter())
            .filter(|(_, provider)| provider.models.is_empty())
            .map(|(id, _)| id)
    });
    declared.chain(built_in("lyber").then_some("lyber"))
}

pub fn available_models() -> Vec<Model> {
    let mut models = Catalog::shared().models();
    for id in dynamic_provider_ids() {
        if let Ok(discovered) = discover_models(id) {
            models.extend(discovered.iter().cloned());
        }
    }
    models
}

pub fn listed_models() -> Vec<Model> {
    available_models()
}

/// Every `provider/id` a model search may offer: the catalog's models whose provider has a key.
pub fn usable_routes() -> Vec<String> {
    let usable = crate::subagent::models::usable_models(
        available_models(),
        None,
        yi_ai::auth::has_credential,
    );
    usable.iter().map(Model::route).collect()
}

pub fn pickable_models(current: &Model) -> Vec<Model> {
    crate::subagent::models::usable_models(
        available_models(),
        Some(current),
        yi_ai::auth::has_credential,
    )
}

/// Incident: the picker runs on the input thread; a cache miss must not send HTTP from it.
pub fn pickable_models_cached(current: &Model) -> Vec<Model> {
    let mut models = Catalog::shared_cached().models();
    for id in dynamic_provider_ids() {
        if let Some(Ok(discovered)) = cached(id) {
            models.extend(discovered.iter().cloned());
        }
    }
    crate::subagent::models::usable_models(models, Some(current), yi_ai::auth::has_credential)
}

pub fn dynamic_model_count(id: &str) -> Result<usize, String> {
    Ok(discover_models(id)?.len())
}

pub fn proxy_from_env() -> Result<Option<yi_ai::request::ProxyConfig>, String> {
    let var = |name: &str, fallback: &str| {
        std::env::var(name)
            .or_else(|_| std::env::var(fallback))
            .ok()
    };
    yi_ai::request::ProxyConfig::from_values(
        var("HTTPS_PROXY", "https_proxy").as_deref(),
        var("HTTP_PROXY", "http_proxy").as_deref(),
        var("NO_PROXY", "no_proxy").as_deref(),
    )
}

fn discover_models(id: &str) -> Result<Arc<Vec<Model>>, String> {
    let provider = provider(id).ok_or("unknown custom provider")?;
    // Invariant: with no Lyber key, no model list and no picker sends Lyber a request.
    if built_in(id) && !yi_ai::auth::has_credential(id) {
        return Err(yi_ai::auth::missing_message(id));
    }
    if !provider.models.is_empty() {
        return Ok(Arc::new(provider.catalog(id)));
    }
    loop {
        let mut cache = DISCOVERED_MODELS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match remembered(cache.get(id)) {
            Memory::Fresh(result) => return result,
            Memory::Pending => {
                let _waiting = DISCOVERY_WAKE
                    .wait(cache)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            Memory::Miss => {
                let last = match cache.get(id) {
                    Some(Discovery::Ready { models, .. }) => Some(Arc::clone(models)),
                    Some(Discovery::Failed { last, .. }) | Some(Discovery::Pending { last }) => {
                        last.clone()
                    }
                    None => None,
                };
                cache.insert(id.to_owned(), Discovery::Pending { last });
                break;
            }
        }
    }
    let outcome = fetch_models(id, provider).map(Arc::new);
    let last = {
        let cache = DISCOVERED_MODELS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match cache.get(id) {
            Some(Discovery::Pending { last }) => last.clone(),
            _ => None,
        }
    };
    let found = match &outcome {
        Ok(models) => Discovery::Ready {
            models: Arc::clone(models),
        },
        Err(error) => Discovery::Failed {
            error: error.clone(),
            at: Instant::now(),
            last,
        },
    };
    DISCOVERED_MODELS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(id.to_owned(), found);
    DISCOVERY_WAKE.notify_all();
    outcome
}

fn fetch_models(
    id: &str,
    provider: &yi_types::config::CustomProvider,
) -> Result<Vec<Model>, String> {
    let proxy = proxy_from_env()?;
    let bearer =
        yi_ai::auth::resolve(id).map(|credential| format!("Bearer {}", credential.secret.expose()));
    let headers: Vec<(&str, String)> = bearer
        .iter()
        .map(|value| ("Authorization", value.clone()))
        .collect();
    let base = provider.base_url.trim_end_matches('/');
    let url = match provider.api {
        Some(yi_types::config::CustomApi::AnthropicMessages) => format!("{base}/v1/models"),
        _ => format!("{base}/models"),
    };
    let response = yi_ai::request::get_json(&url, &headers, proxy.as_ref(), 8 * 1024 * 1024)?;
    let Some(data) = response.get("data").and_then(serde_json::Value::as_array) else {
        return Err(format!("{url}: model list has no data array"));
    };
    let list = yi_types::config::CustomModelList {
        data: data
            .iter()
            .filter_map(|value| serde_json::from_value(value.clone()).ok())
            .collect(),
    };
    let models = provider.discovered_catalog(id, list);
    if models.is_empty() && !data.is_empty() {
        return Err(format!("{url}: model list named no usable model"));
    }
    Ok(models)
}

enum Memory {
    Fresh(Result<Arc<Vec<Model>>, String>),
    Pending,
    Miss,
}

fn remembered(found: Option<&Discovery>) -> Memory {
    match found {
        Some(Discovery::Ready { models, .. }) => Memory::Fresh(Ok(Arc::clone(models))),
        Some(Discovery::Failed { error, at, .. }) if at.elapsed() < DISCOVERY_TTL => {
            Memory::Fresh(Err(error.clone()))
        }
        Some(Discovery::Failed { .. }) => Memory::Miss,
        Some(Discovery::Pending { .. }) => Memory::Pending,
        None => Memory::Miss,
    }
}

fn cached(id: &str) -> Option<Result<Arc<Vec<Model>>, String>> {
    let Ok(cache) = DISCOVERED_MODELS.lock() else {
        return None;
    };
    match cache.get(id)? {
        Discovery::Ready { models, .. }
        | Discovery::Pending { last: Some(models) }
        | Discovery::Failed {
            last: Some(models), ..
        } => Some(Ok(Arc::clone(models))),
        Discovery::Failed {
            error,
            at,
            last: None,
        } if at.elapsed() < DISCOVERY_TTL => Some(Err(error.clone())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_discovery_is_replayed_until_it_ages_out() {
        let id = "ttl-probe";
        let mut cache = DISCOVERED_MODELS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        cache.insert(
            id.to_owned(),
            Discovery::Failed {
                error: "down".to_owned(),
                at: Instant::now(),
                last: None,
            },
        );
        drop(cache);
        let message = match cached(id) {
            Some(Err(error)) => error,
            _ => String::new(),
        };
        assert_eq!(message, "down");
        let mut cache = DISCOVERED_MODELS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        cache.insert(
            id.to_owned(),
            Discovery::Failed {
                error: "down".to_owned(),
                at: Instant::now()
                    .checked_sub(Duration::from_secs(31))
                    .unwrap_or_else(Instant::now),
                last: None,
            },
        );
        drop(cache);
        assert!(cached(id).is_none(), "an aged failure is fetched again");
        let mut cache = DISCOVERED_MODELS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        cache.insert(
            id.to_owned(),
            Discovery::Ready {
                models: Arc::new(Vec::new()),
            },
        );
        drop(cache);
        assert!(cached(id).is_some(), "a stale list still resolves");
    }

    #[test]
    fn two_callers_share_one_models_fetch() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = std::sync::Arc::new(AtomicUsize::new(0));
        let counted = std::sync::Arc::clone(&hits);
        let release = std::sync::Arc::new(AtomicBool::new(false));
        let opened = std::sync::Arc::clone(&release);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                counted.fetch_add(1, Ordering::SeqCst);
                let mut stream = stream;
                let mut got = Vec::new();
                let mut byte = [0u8; 1];
                while got.windows(4).last() != Some(b"\r\n\r\n") && got.len() < 4096 {
                    if stream.read(&mut byte).ok() != Some(1) {
                        break;
                    }
                    got.push(byte[0]);
                }
                while !opened.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let body = r#"{"data":[{"id":"m2"}]}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        let raw = format!(
            r#"{{"providers":{{"sharegw":{{"baseUrl":"http://127.0.0.1:{port}/v1","models":[]}}}}}}"#
        );
        let (config, _) = yi_types::config::parse(&raw).unwrap();
        install(config.providers.as_ref().unwrap());
        let (send_first, first) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send_first.send(dynamic_model_count("sharegw"));
        });
        for _ in 0..100 {
            if hits.load(Ordering::SeqCst) >= 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let (send_second, second) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send_second.send(dynamic_model_count("sharegw"));
        });
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "a second caller opened its own fetch"
        );
        release.store(true, Ordering::SeqCst);
        let left = first.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        let right = second
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!((left, right), (1, 1));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    fn registered(provider: &str, id: &str) -> Model {
        let mut model = crate::faux::faux_model();
        model.provider = provider.to_owned();
        model.id = id.to_owned();
        model
    }

    fn offered(models: &[Model]) -> Vec<String> {
        (models.iter())
            .map(|model| format!("{}/{}", model.provider, model.id))
            .collect()
    }

    #[test]
    fn a_picker_drops_the_models_of_providers_without_a_credential() {
        let asked = std::cell::Cell::new(0);
        let models = vec![
            registered("anthropic", "a"),
            registered("localgw", "m1"),
            registered("anthropic", "b"),
            registered("openai", "g"),
        ];
        let current = registered("faux", "x");
        let kept = crate::subagent::models::usable_models(models, Some(&current), |provider| {
            asked.set(asked.get() + 1);
            provider == "localgw"
        });
        assert_eq!(offered(&kept), ["localgw/m1"]);
        assert_eq!(asked.get(), 3, "each provider is asked once");
    }

    #[test]
    fn a_picker_keeps_the_current_model_of_a_provider_without_a_credential() {
        let models = vec![
            registered("anthropic", "a"),
            registered("anthropic", "b"),
            registered("localgw", "m1"),
        ];
        let current = registered("anthropic", "b");
        let kept = crate::subagent::models::usable_models(models, Some(&current), |provider| {
            provider == "localgw"
        });
        assert_eq!(offered(&kept), ["anthropic/b", "localgw/m1"]);
    }

    #[test]
    fn a_picker_with_no_credential_lists_no_unrunnable_models() {
        let models = vec![registered("anthropic", "a"), registered("openai", "g")];
        let current = registered("faux", "x");
        let kept = crate::subagent::models::usable_models(models, Some(&current), |_| false);
        assert!(kept.is_empty());
    }

    #[test]
    fn a_saved_antigravity_tiered_id_resolves_to_its_family() {
        let catalog = Catalog::bundled();
        let resolved = resolve_in(&catalog, "antigravity", "gemini-4-neon-high");
        assert_eq!(
            resolved.as_ref().map(|model| model.id.as_str()),
            Some("gemini-4-neon")
        );
        assert!(resolve_in(&catalog, "antigravity", "gemini-4-carbon-xhigh").is_none());
    }
}
