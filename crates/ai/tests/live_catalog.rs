//! Invariant: the cache files a refresh writes are read by a process that is already running.

use std::error::Error;
use std::path::PathBuf;
use std::time::Duration;

use yi_ai::catalog::{Live, SCHEMA};
#[path = "../../types/tests/support/catalog_cache.rs"]
mod catalog_cache;
#[path = "../../types/tests/support/threads.rs"]
mod threads;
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

#[cfg(unix)]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the FIFO blocks the catalog rebuild while the picker reads"
)]
fn a_picker_reads_while_a_refresh_rebuilds_the_catalog() -> Result<(), Box<dyn Error>> {
    use std::io::Write;
    use std::sync::{Arc, mpsc};
    use yi_ai::catalog::Catalog;

    let dir = temp("picker-rebuild");
    catalog_cache::write(&dir, "openrouter", &["vendor/known"], SCHEMA)?;
    let fixture = catalog_cache::write(
        &dir.join("fixture"),
        "openrouter",
        &["vendor/older"],
        SCHEMA,
    )?;
    let bytes = std::fs::read(fixture)?;
    Catalog::set_cache_dir(dir.clone());
    let before = Catalog::shared_cached();
    let path = dir.join("openrouter.json");
    std::fs::remove_file(&path)?;
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&path)
            .status()?
            .success()
    );
    Catalog::touch();
    let rebuild = crate::threads::spawn(Catalog::shared);
    let (send_writer, receive_writer) = mpsc::channel();
    let pipe = path.clone();
    crate::threads::spawn(move || {
        let _ = send_writer.send(std::fs::OpenOptions::new().write(true).open(pipe));
    });
    let mut writer = receive_writer.recv_timeout(Duration::from_secs(5))??;
    let (send_picker, receive_picker) = mpsc::channel();
    let picker = crate::threads::spawn(move || {
        let _ = send_picker.send(Catalog::shared_cached());
    });
    let during = match receive_picker.recv_timeout(Duration::from_secs(2)) {
        Ok(catalog) => catalog,
        Err(error) => {
            writer.write_all(&bytes)?;
            drop(writer);
            rebuild.join().map_err(|_| "rebuild thread panicked")?;
            picker.join().map_err(|_| "picker thread panicked")?;
            return Err(error.into());
        }
    };
    std::fs::remove_file(&path)?;
    catalog_cache::write(&dir, "openrouter", &["vendor/newer"], SCHEMA)?;
    Catalog::touch();
    let (send_newer, receive_newer) = mpsc::channel();
    let newer = crate::threads::spawn(move || {
        let _ = send_newer.send(Catalog::shared());
    });
    let published = receive_newer.recv_timeout(Duration::from_secs(2));
    writer.write_all(&bytes)?;
    drop(writer);
    let after = rebuild.join().map_err(|_| "rebuild thread panicked")?;
    picker.join().map_err(|_| "picker thread panicked")?;
    newer.join().map_err(|_| "newer rebuild thread panicked")?;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        Arc::ptr_eq(&before, &during),
        "picker did not return the last published catalog while the rebuild was blocked"
    );
    assert!(published?.get("openrouter", "vendor/newer").is_some());
    assert!(after.get("openrouter", "vendor/newer").is_some());
    assert!(
        Catalog::shared_cached()
            .get("openrouter", "vendor/newer")
            .is_some()
    );
    Ok(())
}
