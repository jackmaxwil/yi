use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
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
/// Invariant: a long-running process re-asks for a list this old, so a new model appears.
const LIST_TTL: Duration = Duration::from_secs(600);

enum Discovery {
    Pending {
        last: Option<Arc<Vec<Model>>>,
    },
    Ready {
        models: Arc<Vec<Model>>,
        at: Instant,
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

/// [`select_model`] as far as it can answer without an engine to start or a server to ask.
pub(crate) fn known_model(provider: &str, id: &str) -> Option<Result<Model, String>> {
    (resolve_model(provider, id).map(Ok))
        .or_else(|| (!dynamic_provider(provider)).then(|| Err(unknown(provider, id))))
}

fn unknown(provider: &str, id: &str) -> String {
    format!("unknown model {provider}/{id} (use provider/id)")
}

pub fn select_model(provider: &str, id: &str) -> Result<Model, String> {
    if let Some(known) = known_model(provider, id) {
        return known;
    }
    let unknown = || unknown(provider, id);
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
    models.retain(Model::show_in_picker);
    models
}

pub fn listed_models() -> Vec<Model> {
    available_models()
}

static WARMING: AtomicBool = AtomicBool::new(false);

/// Warm the discovery cache without blocking a caller that has a deadline; one at a time.
pub fn warm_routes() {
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            WARMING.store(false, Ordering::Release);
        }
    }
    if WARMING.swap(true, Ordering::AcqRel) {
        return;
    }
    let _done = Done;
    let _ = available_models();
}

/// The providers with a key whose model list is not cached, so a search cannot offer them.
pub fn unlisted_providers() -> Vec<String> {
    dynamic_provider_ids()
        .filter(|id| !matches!(cached(id), Some(Ok(_))) && yi_ai::auth::has_credential(id))
        .map(str::to_owned)
        .collect()
}

/// Every `provider/id` a settings read may offer: the catalog's models whose provider has a key,
/// plus whatever discovery already cached. It never sends HTTP: the settings pane has a deadline.
pub fn usable_routes() -> Vec<String> {
    let usable = crate::subagent::models::usable_models(
        cached_models(&Catalog::shared()),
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

/// `catalog` plus whatever discovery already cached; no provider is contacted.
fn cached_models(catalog: &Catalog) -> Vec<Model> {
    let mut models = catalog.models();
    for id in dynamic_provider_ids() {
        if let Some(Ok(discovered)) = cached(id) {
            models.extend(discovered.iter().cloned());
        }
    }
    models.retain(Model::show_in_picker);
    models
}

/// Incident: the picker runs on the input thread; a cache miss must not send HTTP from it.
pub fn pickable_models_cached(current: &Model) -> Vec<Model> {
    if dynamic_provider_ids().any(expired) {
        let _the_next_picker_tries = std::thread::Builder::new().spawn(warm_routes);
    }
    crate::subagent::models::usable_models(
        cached_models(&Catalog::shared_cached()),
        Some(current),
        yi_ai::auth::has_credential,
    )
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
    let found = stored(&outcome, last);
    DISCOVERED_MODELS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(id.to_owned(), found);
    DISCOVERY_WAKE.notify_all();
    cached(id).unwrap_or(outcome)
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

fn aged(found: Option<&Discovery>) -> bool {
    match found {
        Some(Discovery::Ready { at, .. }) => at.elapsed() >= LIST_TTL,
        Some(Discovery::Failed { at, .. }) => at.elapsed() >= DISCOVERY_TTL,
        _ => false,
    }
}

fn remembered(found: Option<&Discovery>) -> Memory {
    if aged(found) {
        return Memory::Miss;
    }
    match found {
        Some(Discovery::Ready { models, .. }) => Memory::Fresh(Ok(Arc::clone(models))),
        Some(Discovery::Failed { error, last, .. }) => {
            Memory::Fresh(last.clone().ok_or_else(|| error.clone()))
        }
        Some(Discovery::Pending { last: Some(models) }) => Memory::Fresh(Ok(Arc::clone(models))),
        Some(Discovery::Pending { last: None }) => Memory::Pending,
        None => Memory::Miss,
    }
}

fn expired(id: &str) -> bool {
    let cache = DISCOVERED_MODELS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let found = cache.get(id);
    aged(found) && !matches!(found, Some(Discovery::Failed { last: None, .. }))
}

fn stored(outcome: &Result<Arc<Vec<Model>>, String>, last: Option<Arc<Vec<Model>>>) -> Discovery {
    match outcome {
        Ok(models) if models.is_empty() && last.as_deref().is_some_and(|kept| !kept.is_empty()) => {
            Discovery::Failed {
                error: "the model list came back empty".to_owned(),
                at: Instant::now(),
                last,
            }
        }
        Ok(models) => Discovery::Ready {
            models: Arc::clone(models),
            at: Instant::now(),
        },
        Err(error) => Discovery::Failed {
            error: error.clone(),
            at: Instant::now(),
            last,
        },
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
    fn a_hidden_model_stays_out_of_the_cached_list() -> Result<(), Box<dyn std::error::Error>> {
        let bundled = Catalog::bundled().models().into_iter().next();
        let mut hidden = bundled.ok_or("an empty catalog")?;
        hidden.id = "kept-out".to_owned();
        hidden.compat = serde_json::from_str(r#"{"codex": {"visibility": "hide"}}"#)?;
        let catalog = Catalog::bundled().with_custom(&[hidden]);
        assert!(
            cached_models(&catalog)
                .iter()
                .all(|model| model.id != "kept-out")
        );
        Ok(())
    }

    #[test]
    fn a_failed_discovery_is_replayed_until_it_ages_out() {
        let id = "ttl-probe";
        let put = |entry| {
            DISCOVERED_MODELS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(id.to_owned(), entry);
        };
        let old = |ttl| Instant::now().checked_sub(ttl).unwrap_or_else(Instant::now);
        let failed = |at, last| Discovery::Failed {
            error: "down".to_owned(),
            at,
            last,
        };
        put(failed(Instant::now(), None));
        assert_eq!(cached(id).and_then(Result::err).as_deref(), Some("down"));
        put(failed(old(Duration::from_secs(31)), None));
        assert!(cached(id).is_none(), "an aged failure is fetched again");
        put(Discovery::Ready {
            models: Arc::new(Vec::new()),
            at: old(LIST_TTL),
        });
        let cache = DISCOVERED_MODELS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert!(
            matches!(remembered(cache.get(id)), Memory::Miss),
            "an aged list is fetched again"
        );
        drop(cache);
        assert!(expired(id), "an aged list is re-fetched by the picker");
        assert!(cached(id).is_some(), "a stale list still resolves");
        put(failed(Instant::now(), Some(Arc::new(Vec::new()))));
        let cache = DISCOVERED_MODELS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert!(
            matches!(remembered(cache.get(id)), Memory::Fresh(Ok(_))),
            "a failed re-fetch serves the last list"
        );
        drop(cache);
        put(failed(old(DISCOVERY_TTL), Some(Arc::new(Vec::new()))));
        assert!(expired(id), "the picker retries a failed re-fetch");
        let pending = Discovery::Pending {
            last: Some(Arc::new(Vec::new())),
        };
        assert!(
            matches!(remembered(Some(&pending)), Memory::Fresh(Ok(_))),
            "nobody waits on a re-fetch"
        );
    }

    #[test]
    fn an_empty_refetch_keeps_the_list_it_would_replace() -> Result<(), Box<dyn std::error::Error>>
    {
        let model = registered("test", "model");
        let empty = Ok(Arc::new(Vec::new()));
        assert!(
            matches!(
                stored(&empty, Some(Arc::new(vec![model]))),
                Discovery::Failed { last: Some(ref last), .. } if last.len() == 1
            ),
            "an empty re-fetch replaced the list"
        );
        assert!(
            matches!(stored(&empty, None), Discovery::Ready { .. }),
            "an empty first fetch is a valid answer"
        );
        Ok(())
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
        let (started, requests) = std::sync::mpsc::channel();
        let (resume, proceed) = std::sync::mpsc::channel();
        crate::threads::spawn(move || {
            for stream in listener.incoming().flatten() {
                let request = counted.fetch_add(1, Ordering::SeqCst).saturating_add(1);
                let mut stream = stream;
                let mut got = Vec::new();
                let mut byte = [0u8; 1];
                while got.windows(4).last() != Some(b"\r\n\r\n") && got.len() < 4096 {
                    if stream.read(&mut byte).ok() != Some(1) {
                        break;
                    }
                    got.push(byte[0]);
                }
                let _ = started.send(request);
                while !opened.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                if request == 2 && proceed.recv_timeout(Duration::from_secs(5)).is_err() {
                    break;
                }
                let body = if request == 1 {
                    r#"{"data":[{"id":"m2"}]}"#
                } else {
                    r#"{"error":"down"}"#
                };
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
        crate::threads::spawn(move || {
            let _ = send_first.send(dynamic_model_count("sharegw"));
        });
        for _ in 0..100 {
            if hits.load(Ordering::SeqCst) >= 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let (send_second, second) = std::sync::mpsc::channel();
        crate::threads::spawn(move || {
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
        assert_eq!(requests.recv_timeout(Duration::from_secs(5)).unwrap(), 1);
        a_picker_starts_a_refetch_of_an_aged_list(&requests, &resume).unwrap();
        a_failed_refetch_serves_the_last_list_to_discover_models(&requests).unwrap();
    }

    fn a_picker_starts_a_refetch_of_an_aged_list(
        requests: &std::sync::mpsc::Receiver<usize>,
        resume: &std::sync::mpsc::Sender<()>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let current = cached("sharegw")
            .ok_or("missing cached list")??
            .first()
            .ok_or("empty cached list")?
            .clone();
        {
            let mut cache = DISCOVERED_MODELS
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let Some(Discovery::Ready { at, .. }) = cache.get_mut("sharegw") else {
                return Err("missing cached list".into());
            };
            *at = Instant::now()
                .checked_sub(LIST_TTL)
                .ok_or("clock underflow")?;
        }
        let picker = pickable_models_cached(&current);
        assert!(picker.iter().any(|model| model.route() == current.route()));
        let request = requests
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "the picker did not start a re-fetch")?;
        assert_eq!(request, 2, "the picker did not start a re-fetch");
        resume.send(())?;
        let cache = DISCOVERED_MODELS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (cache, _) = DISCOVERY_WAKE
            .wait_timeout_while(cache, Duration::from_secs(5), |cache| {
                !matches!(
                    cache.get("sharegw"),
                    Some(Discovery::Failed { last: Some(_), .. })
                )
            })
            .unwrap_or_else(PoisonError::into_inner);
        assert!(
            matches!(
                cache.get("sharegw"),
                Some(Discovery::Failed { last: Some(_), .. })
            ),
            "re-fetch did not fail with the old list retained"
        );
        Ok(())
    }

    fn a_failed_refetch_serves_the_last_list_to_discover_models(
        requests: &std::sync::mpsc::Receiver<usize>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut cache = DISCOVERED_MODELS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(Discovery::Failed { at, .. }) = cache.get_mut("sharegw") else {
            return Err("missing failed re-fetch".into());
        };
        *at = Instant::now()
            .checked_sub(DISCOVERY_TTL)
            .ok_or("clock underflow")?;
        drop(cache);
        let result = discover_models("sharegw");
        assert!(
            result.is_ok(),
            "a failed re-fetch must return the last good list: {result:?}"
        );
        assert_eq!(result?.first().map(|model| model.id.as_str()), Some("m2"));
        assert_eq!(requests.recv_timeout(Duration::from_secs(5))?, 3);
        Ok(())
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
