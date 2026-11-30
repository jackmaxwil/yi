//! The kernel's `yi.browser`: pages in the page engine, driven by any CDP method a cell names,
//! so a page's every lever (viewport, scale, input, script, capture, print, network) is reachable.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use yi_browser::{Browser, BrowserEngine, Update};

/// Pages one session holds open at once; an open past it is refused, naming the close.
const MAX_PAGES: usize = 8;
/// Events kept per page between two `browser.events` reads; older ones are counted, not kept.
const MAX_EVENTS: usize = 200;
const DEFAULT_WAIT: Duration = Duration::from_secs(30);
const MAX_WAIT: Duration = Duration::from_secs(300);
const TICK: Duration = Duration::from_millis(10);

struct Page {
    browser: Browser,
    events: Vec<Value>,
    dropped: usize,
}

#[derive(Default)]
struct Pages {
    next: u64,
    open: BTreeMap<u64, Arc<Mutex<Page>>>,
}

type Shared = Arc<Mutex<Pages>>;

fn lock<T>(mutex: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, String> {
    mutex
        .lock()
        .map_err(|_| "a browser page's lock was poisoned".to_owned())
}

/// Drains the page's updates into its event list and returns the raw answers among them.
fn pump(page: &mut Page) -> Vec<(u64, Result<Value, String>)> {
    let mut answers = Vec::new();
    for update in page.browser.poll() {
        let event = match update {
            Update::Answer(id, answer) => {
                answers.push((id, answer));
                continue;
            }
            Update::Frame(_) => continue,
            Update::Url(url) => json!({"kind": "url", "url": url}),
            Update::NavigateFailed(why) => json!({"kind": "navigate_failed", "message": why}),
            Update::Skipped(why) => json!({"kind": "skipped", "message": why}),
            Update::Failed(why) => json!({"kind": "failed", "message": why}),
            Update::PageError(why) => json!({"kind": "page_error", "message": why}),
        };
        if page.events.len() >= MAX_EVENTS {
            page.events.remove(0);
            page.dropped = page.dropped.saturating_add(1);
        }
        page.events.push(event);
    }
    answers
}

fn wait_of(payload: &Map<String, Value>) -> Duration {
    payload
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .map_or(DEFAULT_WAIT, Duration::from_millis)
        .min(MAX_WAIT)
}

fn page_of(
    pages: &Shared,
    payload: &Map<String, Value>,
) -> Result<(u64, Arc<Mutex<Page>>), String> {
    let id = payload
        .get("page")
        .and_then(Value::as_u64)
        .ok_or("browser: a request names its page by the number `open` returned")?;
    let page = lock(pages)?.open.get(&id).cloned();
    page.map(|page| (id, page))
        .ok_or_else(|| format!("browser: no open page {id}; `yi.browser.pages()` lists them"))
}

fn engine_of(payload: &Map<String, Value>) -> Result<BrowserEngine, String> {
    match payload.get("engine").and_then(Value::as_str) {
        None | Some("moli") => Ok(BrowserEngine::Moli),
        Some("chrome") => Ok(BrowserEngine::Chrome),
        Some(other) => Err(format!(
            "browser: engine is `moli` or `chrome`, not `{other}`"
        )),
    }
}

/// The engine's program: a path the cell named, else the pinned one, installed on first use.
fn program(
    engine: BrowserEngine,
    home: &std::path::Path,
    path: Option<&str>,
) -> Result<PathBuf, String> {
    let pinned = match engine {
        BrowserEngine::Moli => crate::plugin::ENGINE.program(home),
        BrowserEngine::Chrome => {
            crate::plugin::Plugin::named("chrome").and_then(|p| p.program(home))
        }
    };
    let configured = path.map(PathBuf::from);
    if let Ok(found) = yi_browser::find(engine, configured.as_deref(), pinned.as_deref()) {
        return Ok(found);
    }
    if configured.is_some() {
        return Err(format!(
            "browser: no program at {}",
            path.unwrap_or_default()
        ));
    }
    let yi = std::env::current_exe().map_err(|error| format!("browser: {error}"))?;
    yi_browser::add_pinned(&yi, engine)
}

fn open(
    pages: &Shared,
    (home, shim): (&std::path::Path, &std::path::Path),
    payload: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    if lock(pages)?.open.len() >= MAX_PAGES {
        return Err(format!(
            "browser: {MAX_PAGES} pages are open (MAX_PAGES {MAX_PAGES}); close one with `await page.close()`"
        ));
    }
    let engine = engine_of(payload)?;
    let program = program(engine, home, payload.get("path").and_then(Value::as_str))?;
    let side = |key: &str, default: u64| {
        let value = payload.get(key).and_then(Value::as_u64).unwrap_or(default);
        u32::try_from(value.clamp(1, 16_384)).unwrap_or(1)
    };
    let (size, scale) = (
        (side("width", 1024), side("height", 640)),
        side("scale", 1).min(4),
    );
    let flags: Vec<String> = (payload.get("flags").and_then(Value::as_array))
        .into_iter()
        .flatten()
        .filter_map(|flag| flag.as_str().map(str::to_owned))
        .collect();
    let url = payload
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("about:blank");
    let mut browser = Browser::launch_with(
        shim,
        engine,
        &program,
        None,
        &yi_browser::profile_dir(),
        "about:blank",
        size,
        scale,
        &flags,
    )
    .map_err(|error| format!("browser: {} did not start: {error}", program.display()))?;
    browser.router.watch();
    let mut page = Page {
        browser,
        events: Vec::new(),
        dropped: 0,
    };
    let deadline = Instant::now() + wait_of(payload);
    while !page.browser.router.attached() {
        pump(&mut page);
        if let Some(failed) = page.events.iter().find(|e| e["kind"] == "failed") {
            return Err(format!(
                "browser: the page did not open: {}",
                failed["message"]
            ));
        }
        if Instant::now() > deadline {
            return Err("browser: the page did not attach before the timeout".to_owned());
        }
        std::thread::sleep(TICK);
    }
    page.browser.router.freeze();
    page.browser.navigate(url);
    let mut held = lock(pages)?;
    held.next = held.next.saturating_add(1);
    let id = held.next;
    held.open.insert(id, Arc::new(Mutex::new(page)));
    let reply =
        json!({"page": id, "engine": format!("{engine:?}").to_lowercase(), "program": program});
    Ok(reply.as_object().cloned().unwrap_or_default())
}

/// Any CDP method; `Page.navigate` to a `file://` address is served from its folder under Moli.
fn cdp(pages: &Shared, payload: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let (_, handle) = page_of(pages, payload)?;
    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .ok_or("browser.cdp: name a `method`, e.g. `Page.captureScreenshot`")?;
    let mut params = payload.get("params").cloned().unwrap_or_else(|| json!({}));
    let mut page = lock(&handle)?;
    if method == "Page.navigate"
        && let Some(url) = params.get("url").and_then(Value::as_str)
    {
        params["url"] = Value::String(page.browser.local_url(url));
    }
    let id = page.browser.router.raw(method, params);
    let deadline = Instant::now() + wait_of(payload);
    loop {
        if let Some((_, answer)) = pump(&mut page).into_iter().find(|(at, _)| *at == id) {
            let result = answer.map_err(|why| format!("{method}: {why}"))?;
            return Ok(json!({"result": result})
                .as_object()
                .cloned()
                .unwrap_or_default());
        }
        if let Some(failed) = page.events.iter().rev().find(|e| e["kind"] == "failed") {
            return Err(format!("{method}: the page is gone: {}", failed["message"]));
        }
        if Instant::now() > deadline {
            return Err(format!("{method}: no answer before the timeout"));
        }
        drop(page);
        std::thread::sleep(TICK);
        page = lock(&handle)?;
    }
}

fn events(pages: &Shared, payload: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let (_, page) = page_of(pages, payload)?;
    let mut page = lock(&page)?;
    pump(&mut page);
    let (events, dropped) = (
        std::mem::take(&mut page.events),
        std::mem::take(&mut page.dropped),
    );
    Ok(
        json!({"events": events, "dropped": dropped, "cap": MAX_EVENTS})
            .as_object()
            .cloned()
            .unwrap_or_default(),
    )
}

fn close(pages: &Shared, payload: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let (id, _) = page_of(pages, payload)?;
    let closed = lock(pages)?.open.remove(&id).is_some();
    Ok(json!({"closed": closed})
        .as_object()
        .cloned()
        .unwrap_or_default())
}

fn list(pages: &Shared) -> Result<Map<String, Value>, String> {
    let ids: Vec<u64> = lock(pages)?.open.keys().copied().collect();
    Ok(json!({"pages": ids, "cap": MAX_PAGES})
        .as_object()
        .cloned()
        .unwrap_or_default())
}

/// `browser.open`, `browser.cdp`, `browser.events`, `browser.close` and `browser.list`; each
/// runs on a blocking thread, since a page's pipe is read by polling.
pub(crate) fn register(registry: &mut crate::kernel::HostRegistry, home: PathBuf) {
    let pages: Shared = Arc::default();
    type Handler =
        fn(&Shared, &std::path::Path, &Map<String, Value>) -> Result<Map<String, Value>, String>;
    let handlers: [(&str, Handler); 5] = [
        ("browser.open", |pages, home, payload| {
            let shim = std::env::current_exe().map_err(|error| format!("browser: {error}"))?;
            open(pages, (home, &shim), payload)
        }),
        ("browser.cdp", |pages, _, payload| cdp(pages, payload)),
        ("browser.events", |pages, _, payload| events(pages, payload)),
        ("browser.close", |pages, _, payload| close(pages, payload)),
        ("browser.list", |pages, _, _| list(pages)),
    ];
    for (name, handler) in handlers {
        let (pages, home) = (Arc::clone(&pages), home.clone());
        registry.register(name, move |payload| {
            let (pages, home) = (Arc::clone(&pages), home.clone());
            Box::pin(async move {
                tokio::task::spawn_blocking(move || handler(&pages, &home, &payload))
                    .await
                    .map_err(|error| format!("browser: {error}"))?
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    /// Dies with any lever unreachable on the real engine: a file page not served, a raw
    /// method's answer lost, a page script error unreported, or a closed page still listed.
    #[test]
    #[ignore = "tier-2 journey: `just journeys`"]
    fn a_cell_drives_a_real_page_through_any_cdp_method() -> TestResult {
        let home = PathBuf::from(std::env::var("HOME")?);
        let yi = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/yi");
        let html = "<!doctype html><body><button id=b onclick=\"document.title='hit'\">Go</button>\
                    <script>setTimeout(()=>missing(),10)</script></body>";
        let file = yi_browser::page_file(html)?;
        let pages: Shared = Arc::default();
        let opened = open(
            &pages,
            (&home, &yi),
            &map(json!({
                "url": format!("file://{}", file.display()), "width": 400, "height": 200
            })),
        )?;
        let page = opened.get("page").cloned().ok_or("no page number")?;
        let ask = |method: &str, params: Value| {
            cdp(
                &pages,
                &map(json!({"page": page, "method": method, "params": params})),
            )
        };
        std::thread::sleep(Duration::from_millis(500));
        let click = ask(
            "Runtime.evaluate",
            json!({"expression": "document.getElementById('b').click(); document.title", "returnByValue": true}),
        )?;
        assert_eq!(click["result"]["result"]["value"], "hit");
        let shot = ask(
            "Page.captureScreenshot",
            json!({"format": "png", "clip": {"x": 0, "y": 0, "width": 400, "height": 200, "scale": 0.5}}),
        )?;
        assert!(
            shot["result"]["data"]
                .as_str()
                .is_some_and(|d| d.starts_with("iVBORw0KGgo"))
        );
        let refused = ask("Page.captureScreenshot", json!({"format": "webp"}));
        assert!(refused.is_err_and(|why| why.contains("not supported")));
        let seen = events(&pages, &map(json!({"page": page})))?;
        let errors: Vec<&Value> = seen["events"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e["kind"] == "page_error")
            .collect();
        assert!(!errors.is_empty(), "{seen:?}");
        close(&pages, &map(json!({"page": page})))?;
        assert_eq!(list(&pages)?["pages"], json!([]));
        Ok(())
    }
}
