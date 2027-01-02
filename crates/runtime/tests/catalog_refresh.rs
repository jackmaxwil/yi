use std::error::Error;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[path = "../../types/tests/support/catalog_cache.rs"]
mod catalog_cache;

#[test]
fn a_catalog_miss_never_fetches_and_a_written_model_resolves() -> Result<(), Box<dyn Error>> {
    if std::env::var_os("CATALOG_MISS_PROBE").is_some() {
        let home = std::path::PathBuf::from(std::env::var_os("HOME").ok_or("no home")?);
        let dir = home.join(".yi/catalog");
        let file = catalog_cache::write(&dir, "openrouter", &["vendor/known"], 3)?;
        yi_runtime::set_catalog_cache_dir(dir.clone());
        let known = yi_runtime::select_model("openrouter", "vendor/known")?;
        assert_eq!(known.id, "vendor/known");
        let before = std::fs::read(&file)?;
        let unknown = "unknown model openrouter/vendor/new (use provider/id)";
        assert_eq!(
            yi_runtime::select_model("openrouter", "vendor/new")
                .err()
                .as_deref(),
            Some(unknown)
        );
        assert_eq!(
            yi_runtime::select_model("openrouter", "vendor/new")
                .err()
                .as_deref(),
            Some(unknown)
        );
        assert_eq!(
            yi_runtime::select_model("openai", "missing-test-model")
                .err()
                .as_deref(),
            Some("unknown model openai/missing-test-model (use provider/id)")
        );
        assert_eq!(std::fs::read(&file)?, before);
        catalog_cache::write(&dir, "openrouter", &["vendor/known", "vendor/new"], 3)?;
        yi_ai::catalog::Catalog::touch();
        let learned = yi_runtime::select_model("openrouter", "vendor/new")?;
        assert_eq!(learned.id, "vendor/new");
        assert_eq!(learned.provider, "openrouter");
        assert_eq!(
            yi_runtime::select_model("openrouter", "vendor/known")?.id,
            "vendor/known"
        );
        assert_eq!(
            yi_runtime::select_model("openrouter", "vendor/typo")
                .err()
                .as_deref(),
            Some("unknown model openrouter/vendor/typo (use provider/id)")
        );
        return Ok(());
    }
    let scratch = crate::scratch::Scratch::new("catalog-miss")?;
    let home = scratch.home()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let hits = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let counted = Arc::clone(&hits);
    let stopped = Arc::clone(&stop);
    let server = crate::threads::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            if stopped.load(Ordering::SeqCst) {
                break;
            }
            counted.fetch_add(1, Ordering::SeqCst);
            let _ = stream.write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    let proxy = format!("http://{address}");
    let mut results = Vec::new();
    for enabled in [true, false] {
        std::fs::write(
            home.join(".yi/config.json"),
            format!(r#"{{"catalog":{{"enabled":{enabled}}}}}"#),
        )?;
        results.push(
            yi_tools::command(std::env::current_exe()?)
                .args([
                    "--exact",
                    "catalog_refresh::a_catalog_miss_never_fetches_and_a_written_model_resolves",
                    "--nocapture",
                ])
                .env("CATALOG_MISS_PROBE", "1")
                .env("HOME", &home)
                .env("HTTPS_PROXY", &proxy)
                .env("https_proxy", &proxy)
                .env("HTTP_PROXY", &proxy)
                .env("http_proxy", &proxy)
                .env("NO_PROXY", "")
                .env("no_proxy", "")
                .output()?,
        );
    }
    stop.store(true, Ordering::SeqCst);
    drop(TcpStream::connect(address)?);
    server.join().map_err(|_| "proxy thread panicked")?;
    for result in results {
        assert!(
            result.status.success(),
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "a catalog miss reached the proxy"
    );
    Ok(())
}
