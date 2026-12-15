//! Invariant: a miss on a catalog provider refreshes once, and the picker never fetches.

use std::error::Error;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use yi_ai::catalog::SCHEMA;

#[path = "../../types/tests/support/catalog_cache.rs"]
mod catalog_cache;

static REFRESHES: AtomicUsize = AtomicUsize::new(0);
static CACHE: OnceLock<PathBuf> = OnceLock::new();

fn temp(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("yi-learn-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    path
}

fn stub(provider: &str) -> Result<usize, String> {
    if provider != "openrouter" {
        return Err(format!("the stub knows no {provider}"));
    }
    REFRESHES.fetch_add(1, Ordering::SeqCst);
    let dir = CACHE.get().ok_or("no cache dir")?;
    catalog_cache::write(
        dir,
        "openrouter",
        &["vendor/known", "deepseek/deepseek-v4.1-flash-1214"],
        SCHEMA,
    )?;
    Ok(2)
}

#[test]
fn a_miss_on_a_catalog_provider_learns_the_model_once() -> Result<(), Box<dyn Error>> {
    let dir = temp("once");
    catalog_cache::write(&dir, "openrouter", &["vendor/known"], SCHEMA)?;
    let _first = CACHE.set(dir.clone());
    yi_runtime::set_catalog_cache_dir(dir.clone());
    yi_runtime::set_refresher(stub);
    let new = "deepseek/deepseek-v4.1-flash-1214";

    let google = yi_runtime::select_model("google", "gemini-no-such-model").err();
    let fetched_after_google = REFRESHES.load(Ordering::SeqCst);

    let model = yi_runtime::select_model("openrouter", new)?;
    let fetched_after_openrouter = REFRESHES.load(Ordering::SeqCst);

    let typo = yi_runtime::select_model("openrouter", "no-such-model").err();
    let fetched_after_typo = REFRESHES.load(Ordering::SeqCst);

    yi_runtime::pickable_models_cached(&model);
    let fetched_after_picker = REFRESHES.load(Ordering::SeqCst);

    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        google.as_deref(),
        Some("unknown model google/gemini-no-such-model (use provider/id)"),
        "a provider with no list adapter kept its refusal"
    );
    assert_eq!(fetched_after_google, 0, "google is not fetchable");
    assert_eq!(model.id, new, "the miss did not learn the refreshed model");
    assert_eq!(fetched_after_openrouter, 1, "one miss, one fetch");
    assert_eq!(
        typo.as_deref(),
        Some("unknown model openrouter/no-such-model (use provider/id)"),
        "a failed learn keeps the refusal a typo reads"
    );
    assert_eq!(fetched_after_typo, 1, "the cooldown did not hold");
    assert_eq!(fetched_after_picker, 1, "the picker fetched");
    Ok(())
}
