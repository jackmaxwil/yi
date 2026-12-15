//! Invariant: the cache files a refresh writes are read by a process that is already running.

use std::error::Error;
use std::path::PathBuf;
use std::time::Duration;

use yi_ai::catalog::{Live, SCHEMA};

#[path = "../../types/tests/support/catalog_cache.rs"]
mod catalog_cache;

fn temp(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("yi-live-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    path
}

#[test]
fn an_entry_written_after_the_first_lookup_resolves() -> Result<(), Box<dyn Error>> {
    let dir = temp("reload");
    catalog_cache::write(&dir, "openrouter", &["vendor/known"], SCHEMA)?;
    let mut live = Live::open(Some(dir.clone()), Duration::ZERO);
    let known = live.current().get("openrouter", "vendor/known").is_some();
    let absent = live
        .current()
        .get("openrouter", "deepseek/deepseek-v4.1-flash-1214")
        .is_none();
    catalog_cache::write(
        &dir,
        "openrouter",
        &["vendor/known", "deepseek/deepseek-v4.1-flash-1214"],
        SCHEMA,
    )?;
    let learned = live
        .current()
        .get("openrouter", "deepseek/deepseek-v4.1-flash-1214")
        .is_some();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(known, "the entry that was on disk did not load");
    assert!(absent, "the cache held an entry the fixture never wrote");
    assert!(
        learned,
        "a model written after the first lookup must resolve"
    );
    Ok(())
}

#[test]
fn a_window_holds_the_last_build_until_it_elapses() -> Result<(), Box<dyn Error>> {
    let dir = temp("window");
    catalog_cache::write(&dir, "openrouter", &["vendor/known"], SCHEMA)?;
    let mut live = Live::open(Some(dir.clone()), Duration::from_secs(3600));
    assert!(live.current().get("openrouter", "vendor/known").is_some());
    catalog_cache::write(
        &dir,
        "openrouter",
        &["vendor/known", "vendor/fresh"],
        SCHEMA,
    )?;
    let held = live.current().get("openrouter", "vendor/fresh").is_none();
    live.touch();
    let seen = live.current().get("openrouter", "vendor/fresh").is_some();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(held, "a lookup inside the window read the disk");
    assert!(seen, "a writer's touch did not reach the next lookup");
    Ok(())
}

#[test]
fn a_recheck_with_nothing_new_parses_nothing() -> Result<(), Box<dyn Error>> {
    let dir = temp("generation");
    catalog_cache::write(&dir, "openrouter", &["vendor/known"], SCHEMA)?;
    let mut live = Live::open(Some(dir.clone()), Duration::ZERO);
    assert!(live.current().get("openrouter", "vendor/known").is_some());
    let first = live.generation();
    for _ in 0..3 {
        assert!(live.current().get("openrouter", "vendor/known").is_some());
    }
    let unchanged = live.generation();
    catalog_cache::write(
        &dir,
        "openrouter",
        &["vendor/known", "vendor/fresh"],
        SCHEMA,
    )?;
    assert!(live.current().get("openrouter", "vendor/fresh").is_some());
    let rebuilt = live.generation();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(unchanged, first, "a recheck with no new file rebuilt");
    assert_eq!(rebuilt, first.saturating_add(1), "one write is one rebuild");
    Ok(())
}

#[test]
fn a_deleted_cache_file_falls_back_to_the_bundled_floor() -> Result<(), Box<dyn Error>> {
    let dir = temp("deleted");
    catalog_cache::write(&dir, "openrouter", &["vendor/known"], SCHEMA)?;
    let mut live = Live::open(Some(dir.clone()), Duration::ZERO);
    assert!(live.current().get("openrouter", "vendor/known").is_some());
    std::fs::remove_file(dir.join("openrouter.json"))?;
    let dropped = live.current().get("openrouter", "vendor/known").is_none();
    let floor = live.current().get("openai", "gpt-5.6-luna").is_some();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(dropped, "a deleted file kept serving the cache-only entry");
    assert!(floor, "the bundled floor went with the cache");
    Ok(())
}
