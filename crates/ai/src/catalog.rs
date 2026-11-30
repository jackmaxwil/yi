use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::Value;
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
const LYBER_DATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/lyber.zz"));

pub const PROVIDERS: [&str; 9] = yi_types::CATALOG_PROVIDERS;

/// A fetched file's top-level `"schema"`. One under another is stale and rewritten by the next
/// session; its entries still load, so a model only the fetch knows keeps resolving.
pub const SCHEMA: u64 = 3;

pub struct Catalog {
    models: HashMap<(String, String), Model>,
    /// A line per entry or file that did not load; `yi doctor` names them.
    rejected: Vec<String>,
}

static SHARED: OnceLock<Catalog> = OnceLock::new();
static CACHE_DIR: OnceLock<PathBuf> = OnceLock::new();
static CUSTOM: OnceLock<yi_types::config::Providers> = OnceLock::new();

pub(crate) fn custom_base_url(provider: &str) -> Option<&'static str> {
    (CUSTOM.get()?.iter())
        .find(|(id, _)| *id == provider)
        .map(|(_, custom)| custom.base_url.as_str())
}

impl Catalog {
    /// The bundled catalog under the cache dir's overlay and the config's own providers, parsed
    /// once per process; model lookup runs per turn and per subagent spawn.
    pub fn shared() -> &'static Self {
        SHARED.get_or_init(|| {
            let mut catalog = match CACHE_DIR.get() {
                Some(dir) => Self::bundled().with_cache(dir),
                None => Self::bundled(),
            };
            if let Some(providers) = CUSTOM.get() {
                catalog
                    .models
                    .retain(|(provider, _), _| !providers.iter().any(|(id, _)| id == provider));
                let models: Vec<Model> = providers
                    .iter()
                    .flat_map(|(id, provider)| provider.catalog(id))
                    .collect();
                catalog = catalog.with_custom(&models);
            }
            catalog
        })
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
            LYBER_DATA,
        ]) {
            let source = format!("bundled {provider}.json");
            match miniz_oxide::inflate::decompress_to_vec_zlib(packed) {
                Ok(data) => catalog.parse_catalog(&source, &data),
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
                self.parse_catalog(&path.display().to_string(), &data);
            }
        }
        self
    }

    fn parse_catalog(&mut self, source: &str, data: &[u8]) {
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
                    Ok(model) => {
                        self.models
                            .insert((model.provider.clone(), model.id.clone()), model);
                    }
                    Err(error) => self.rejected.push(format!("{source}: {id}: {error}")),
                }
            }
        }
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
        listed.sort_by(|left, right| (&left.provider, &left.id).cmp(&(&right.provider, &right.id)));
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
        assert!(std::ptr::eq(Catalog::shared(), Catalog::shared()));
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
}
