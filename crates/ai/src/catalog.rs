use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Map, Value};
use yi_types::model::Model;

/// Deflated by `build.rs`. [`Catalog::bundled`] inflates them once, behind its `OnceLock`.
const ANTHROPIC_DATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/anthropic.zz"));
const OPENAI_DATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/openai.zz"));
const OPENROUTER_DATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/openrouter.zz"));
const CODEX_DATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/openai-codex.zz"));
const GOOGLE_DATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/google.zz"));
const CURSOR_DATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cursor.zz"));
const KIMI_DATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/kimi.zz"));
const ANTIGRAVITY_DATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/antigravity.zz"));
const FIREWORKS_DATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fireworks.zz"));

pub const PROVIDERS: [&str; 9] = yi_types::CATALOG_PROVIDERS;

pub const LYBER_BASE_URL: &str = "https://api.lyber.ai/v1";

/// A fetched file's top-level `"schema"`. One under another is stale and rewritten by the next
/// session; its entries still load, so a model only the fetch knows keeps resolving.
pub const SCHEMA: u64 = 3;

pub struct Catalog {
    models: HashMap<(String, String), Model>,
    /// A line per entry or file that did not load; `yi doctor` names them.
    rejected: Vec<String>,
}

/// Invariant: a lookup serves the last build until a recheck finds the files unchanged; the
/// window bounds what a turn pays and how long a refresh written by another process waits.
pub const RECHECK: Duration = Duration::from_secs(2);

static SHARED: LazyLock<Mutex<Live>> = LazyLock::new(|| Mutex::new(Live::open(None, RECHECK)));
static CACHE_DIR: OnceLock<PathBuf> = OnceLock::new();
static CUSTOM: OnceLock<yi_types::config::Providers> = OnceLock::new();

pub(crate) fn custom_base_url(provider: &str) -> Option<&'static str> {
    (CUSTOM.get()?.iter())
        .find(|(id, _)| *id == provider)
        .map(|(_, custom)| custom.base_url.as_str())
}

#[derive(PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

fn stamps(dir: Option<&Path>) -> Vec<Stamp> {
    let Some(dir) = dir else {
        return Vec::new();
    };
    (PROVIDERS.iter())
        .map(|provider| {
            let found = std::fs::metadata(crate::refresh::cache_path(dir, provider));
            Stamp {
                len: found.as_ref().map_or(0, std::fs::Metadata::len),
                modified: found.ok().and_then(|meta| meta.modified().ok()),
            }
        })
        .collect()
}

fn build(dir: Option<&Path>) -> Catalog {
    let floor = match dir {
        Some(dir) => Catalog::bundled().with_cache(dir),
        None => Catalog::bundled(),
    };
    let models: Vec<Model> = (CUSTOM.get().into_iter())
        .flat_map(|providers| providers.iter())
        .flat_map(|(id, provider)| provider.catalog(id))
        .collect();
    floor.with_custom(&models)
}

/// Invariant: a cache file's stamp decides a rebuild, so a refresh another process wrote reaches
/// this one without a restart, and a lookup with nothing new on disk parses nothing.
pub struct Live {
    catalog: Arc<Catalog>,
    stamps: Vec<Stamp>,
    at: Instant,
    force: bool,
    window: Duration,
    dir: Option<PathBuf>,
    generation: u64,
}

struct Recheck {
    dir: Option<PathBuf>,
    found: Vec<Stamp>,
    generation: u64,
}

impl Live {
    pub fn open(dir: Option<PathBuf>, window: Duration) -> Self {
        let dir = dir.or_else(|| CACHE_DIR.get().cloned());
        Self {
            catalog: Arc::new(build(dir.as_deref())),
            stamps: stamps(dir.as_deref()),
            at: Instant::now(),
            force: false,
            window,
            dir,
            generation: 0,
        }
    }

    /// Invariant: no disk read, because the model picker asks on the input thread.
    pub fn cached(&self) -> Arc<Catalog> {
        Arc::clone(&self.catalog)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn current(&mut self) -> Arc<Catalog> {
        if let Some(recheck) = self.due() {
            self.install(recheck.found, build(recheck.dir.as_deref()));
        }
        self.cached()
    }

    fn due(&mut self) -> Option<Recheck> {
        if !self.force && self.at.elapsed() < self.window {
            return None;
        }
        self.force = false;
        self.at = Instant::now();
        let found = stamps(self.dir.as_deref());
        if found == self.stamps {
            return None;
        }
        self.generation = self.generation.saturating_add(1);
        Some(Recheck {
            dir: self.dir.clone(),
            found,
            generation: self.generation,
        })
    }

    fn install(&mut self, found: Vec<Stamp>, catalog: Catalog) {
        self.catalog = Arc::new(catalog);
        self.stamps = found;
    }

    /// The next `current` rechecks, for the process that just landed a cache file.
    pub fn touch(&mut self) {
        self.force = true;
    }
}

impl Catalog {
    /// The catalog this process serves, rechecked at most once a window.
    pub fn shared() -> Arc<Self> {
        let recheck = SHARED.lock().unwrap_or_else(PoisonError::into_inner).due();
        if let Some(recheck) = recheck {
            let built = build(recheck.dir.as_deref());
            let mut live = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
            if live.generation == recheck.generation {
                live.install(recheck.found, built);
            }
            return live.cached();
        }
        Self::shared_cached()
    }

    pub fn shared_cached() -> Arc<Self> {
        SHARED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .cached()
    }

    /// The next lookup rechecks the cache files, for the process that just wrote one.
    pub fn touch() {
        SHARED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .touch();
    }

    /// Set before the first lookup, beside [`Catalog::set_cache_dir`].
    pub fn set_custom(providers: &yi_types::config::Providers) {
        let _already_set = CUSTOM.set(providers.clone());
    }

    /// Invariant: applied after the cache, so no fetched file can replace or drop a model the
    /// user declared; a refresh only ever writes the built-in providers' files.
    #[must_use]
    pub fn with_custom(mut self, models: &[Model]) -> Self {
        for model in models {
            self.models
                .insert((model.provider.clone(), model.id.clone()), model.clone());
        }
        self
    }

    /// Set before the first lookup; `yi --version` never looks up, so it never reads a cache.
    pub fn set_cache_dir(dir: PathBuf) {
        let _already_set = CACHE_DIR.set(dir);
    }

    pub fn cache_dir() -> Option<&'static Path> {
        CACHE_DIR.get().map(PathBuf::as_path)
    }

    pub fn bundled() -> Self {
        let mut catalog = Self {
            models: HashMap::new(),
            rejected: Vec::new(),
        };
        for (provider, packed) in PROVIDERS.into_iter().zip([
            ANTHROPIC_DATA,
            OPENAI_DATA,
            OPENROUTER_DATA,
            CODEX_DATA,
            GOOGLE_DATA,
            CURSOR_DATA,
            KIMI_DATA,
            ANTIGRAVITY_DATA,
            FIREWORKS_DATA,
        ]) {
            let source = format!("bundled {provider}.json");
            match miniz_oxide::inflate::decompress_to_vec_zlib(packed) {
                Ok(data) => catalog.parse_catalog(&source, &data, false),
                Err(error) => catalog.rejected.push(format!("{source}: {error:?}")),
            }
        }
        catalog
    }

    /// Invariant: a cache entry overrides the bundled one by `(provider, id)` and a missing or
    /// unreadable cache file changes nothing, so the bundled set is the floor, never shrunk.
    pub fn with_cache(mut self, dir: &Path) -> Self {
        for provider in PROVIDERS {
            let path = dir.join(format!("{provider}.json"));
            if let Ok(data) = std::fs::read(&path) {
                self.parse_catalog(&path.display().to_string(), &data, true);
            }
        }
        self
    }

    fn parse_catalog(&mut self, source: &str, data: &[u8], cached: bool) {
        let by_api = match serde_json::from_slice::<Value>(data) {
            Ok(Value::Object(by_api)) => by_api,
            Ok(_) => return self.rejected.push(format!("{source}: not a JSON object")),
            Err(error) => return self.rejected.push(format!("{source}: {error}")),
        };
        for (api, value) in by_api {
            let by_model = match value {
                Value::Object(map) => map,
                _ if api == "schema" => continue,
                _ => {
                    self.rejected
                        .push(format!("{source}: {api}: not an object"));
                    continue;
                }
            };
            for (id, entry) in by_model {
                // A refresh writes an entry it could not map as its reason, so doctor names it.
                if let Value::String(reason) = &entry {
                    self.rejected.push(format!("{source}: {id}: {reason}"));
                    continue;
                }
                match serde_json::from_value::<Model>(entry) {
                    // Invariant: the cursor-agent wire bounds its own wait, so the field is refused.
                    Ok(model)
                        if model.api == "cursor-agent" && model.read_timeout_secs.is_some() =>
                    {
                        self.rejected.push(format!(
                            "{source}: {id}: readTimeoutSecs is not a cursor-agent deadline"
                        ));
                    }
                    Ok(mut model) => {
                        if cached {
                            self.restore_codex_metadata(&mut model);
                        }
                        self.models
                            .insert((model.provider.clone(), model.id.clone()), model);
                    }
                    Err(error) => self.rejected.push(format!("{source}: {id}: {error}")),
                }
            }
        }
    }

    fn restore_codex_metadata(&mut self, model: &mut Model) {
        if model.provider != "openai-codex" || model.codex_meta().is_some() {
            return;
        }
        let Some(codex) = self
            .models
            .get(&(model.provider.clone(), model.id.clone()))
            .and_then(|floor| floor.compat.as_ref())
            .and_then(|compat| compat.get("codex"))
            .cloned()
        else {
            return;
        };
        let mut compat = match model.compat.take() {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        compat.insert("codex".to_owned(), codex);
        model.compat = Some(Value::Object(compat));
    }

    pub fn rejected(&self) -> &[String] {
        &self.rejected
    }

    pub fn get(&self, provider: &str, id: &str) -> Option<&Model> {
        self.models.get(&(provider.to_owned(), id.to_owned()))
    }

    pub fn has_provider(&self, provider: &str) -> bool {
        self.models.keys().any(|(held, _)| held == provider)
    }

    pub fn models(&self) -> Vec<Model> {
        let mut listed: Vec<Model> = self.models.values().cloned().collect();
        listed.sort_by(|left, right| {
            (&left.provider, left.priority(), &left.id).cmp(&(
                &right.provider,
                right.priority(),
                &right.id,
            ))
        });
        listed
    }

    pub fn len(&self) -> usize {
        self.models.len()
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }
}

pub fn calculate_cost(model: &Model, usage: &mut yi_types::message::Usage) {
    let as_f64 = |number: &serde_json::Number| number.as_f64().unwrap_or(0.0);
    let input_tokens = usage
        .input
        .saturating_add(usage.cache_read)
        .saturating_add(usage.cache_write);
    let mut rates = (
        as_f64(&model.cost.input),
        as_f64(&model.cost.output),
        as_f64(&model.cost.cache_read),
        as_f64(&model.cost.cache_write),
    );
    let mut matched: i128 = -1;
    for tier in model.cost.tiers.as_deref().unwrap_or_default() {
        if i128::from(input_tokens) > i128::from(tier.input_tokens_above)
            && i128::from(tier.input_tokens_above) > matched
        {
            rates = (
                as_f64(&tier.input),
                as_f64(&tier.output),
                as_f64(&tier.cache_read),
                as_f64(&tier.cache_write),
            );
            matched = i128::from(tier.input_tokens_above);
        }
    }
    let long_write = usage.cache_write1h.unwrap_or(0) as f64;
    let short_write = (usage.cache_write as f64) - long_write;
    let per = 1_000_000.0;
    let number = |value: f64| {
        serde_json::Number::from_f64(value).unwrap_or_else(|| serde_json::Number::from(0u64))
    };
    let input_cost = rates.0 / per * usage.input as f64;
    let output_cost = rates.1 / per * usage.output as f64;
    let cache_read_cost = rates.2 / per * usage.cache_read as f64;
    let cache_write_cost = (rates.3 * short_write + rates.0 * 2.0 * long_write) / per;
    usage.cost.input = number(input_cost);
    usage.cost.output = number(output_cost);
    usage.cost.cache_read = number(cache_read_cost);
    usage.cost.cache_write = number(cache_write_cost);
    usage.cost.total = number(input_cost + output_cost + cache_read_cost + cache_write_cost);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_catalog_is_parsed_once_and_matches_a_fresh_parse() {
        assert!(Arc::ptr_eq(&Catalog::shared(), &Catalog::shared()));
        assert_eq!(Catalog::shared().len(), Catalog::bundled().len());
    }

    #[test]
    fn bundled_catalog_loads_models() {
        let catalog = Catalog::bundled();
        assert!(!catalog.is_empty());
        assert!(catalog.get("anthropic", "claude-opus-4-5").is_some() || catalog.len() > 3);
        assert_eq!(
            catalog
                .get("openai", "gpt-5.6-luna")
                .map(|model| model.api.as_str()),
            Some("openai-responses")
        );
    }

    #[test]
    fn the_google_catalog_carries_gemini_4() -> Result<(), Box<dyn std::error::Error>> {
        let catalog = Catalog::bundled();
        for id in [
            "gemini-4-hydrogen",
            "gemini-4-carbon",
            "gemini-4-neon",
            "gemini-4-argon",
            "gemini-3.8-flash",
        ] {
            let model = catalog
                .get("google", id)
                .ok_or(format!("google/{id} is not in the bundled catalog"))?;
            assert_eq!(model.api, "openai-completions");
            assert_eq!(model.context_window, 1_048_576);
            assert!(model.reasoning, "google/{id} must reach reasoning_effort");
        }
        let carbon = catalog
            .get("google", "gemini-4-carbon")
            .ok_or("google/gemini-4-carbon")?;
        let mut usage = yi_types::message::Usage::zero();
        usage.input = 1_000_000;
        usage.output = 1_000_000;
        calculate_cost(carbon, &mut usage);
        assert_eq!(usage.cost.total.as_f64(), Some(12.0));
        Ok(())
    }

    #[test]
    fn the_antigravity_catalog_exposes_base_families_with_their_tiers()
    -> Result<(), Box<dyn std::error::Error>> {
        let catalog = Catalog::bundled();
        let neon = catalog
            .get("antigravity", "gemini-4-neon")
            .ok_or("antigravity/gemini-4-neon is missing")?;
        assert_eq!(neon.name, "Gemini 4 Neon");
        assert_eq!(
            neon.supported_efforts(),
            vec![
                yi_types::model::Effort::Low,
                yi_types::model::Effort::Medium,
                yi_types::model::Effort::High,
                yi_types::model::Effort::XHigh,
            ]
        );
        assert!(catalog.get("antigravity", "gemini-4-neon-high").is_none());
        Ok(())
    }

    /// Invariant: a cache row written before the codex metadata block existed hides the bundled
    /// shape; loading restores the bundled block, keeps fetched and custom rows, and stays offline.
    #[test]
    fn a_stale_codex_catalog_entry_gains_bundled_metadata_and_keeps_newer_and_custom_entries()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("yi-codex-catalog-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let bundled = Catalog::bundled();
        let floor = bundled
            .get("openai-codex", "gpt-6.3-astra")
            .ok_or("bundled gpt-6.3-astra")?;
        let mut stale = serde_json::to_value(floor)?;
        if let Some(row) = stale.as_object_mut() {
            row.remove("compat");
            row.insert("contextWindow".to_owned(), serde_json::json!(123_456));
        }
        let mut fetched = serde_json::to_value(floor)?;
        if let Some(row) = fetched.as_object_mut() {
            row.insert("id".to_owned(), serde_json::json!("gpt-7-fresh"));
            row.insert("name".to_owned(), serde_json::json!("GPT-7 Fresh"));
            if let Some(meta) = row
                .get_mut("compat")
                .and_then(|compat| compat.get_mut("codex"))
                .and_then(Value::as_object_mut)
            {
                meta.insert("useResponsesLite".to_owned(), serde_json::json!(false));
            }
        }
        std::fs::write(
            dir.join("openai-codex.json"),
            serde_json::json!({
                "openai-responses": {
                    "gpt-6.3-astra": stale,
                    "gpt-7-fresh": fetched
                },
                "schema": SCHEMA
            })
            .to_string(),
        )?;
        let catalog = Catalog::bundled().with_cache(&dir);
        let restored = catalog
            .get("openai-codex", "gpt-6.3-astra")
            .ok_or("restored gpt-6.3-astra")?;
        assert_eq!(restored.context_window, 123_456);
        assert!(restored.use_responses_lite());
        assert_eq!(restored.compat, floor.compat);
        let fresh = catalog
            .get("openai-codex", "gpt-7-fresh")
            .ok_or("fetched gpt-7-fresh")?;
        assert!(!fresh.use_responses_lite(), "the fetched block wins");
        let mut custom = floor.clone();
        custom.name = "Custom Astra".to_owned();
        let overlaid = Catalog::bundled().with_cache(&dir).with_custom(&[custom]);
        assert_eq!(
            overlaid
                .get("openai-codex", "gpt-6.3-astra")
                .map(|model| model.name.as_str()),
            Some("Custom Astra")
        );
        assert!(bundled.get("openai-codex", "gpt-6.3-astra").is_some());
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
