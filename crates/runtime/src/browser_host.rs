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
    /// Answers waiting for the call that sent them, so two calls on one page never take each
    /// other's.
    answers: BTreeMap<u64, Result<Value, String>>,
    url: String,
}

#[derive(Default)]
struct Pages {
    next: u64,
    open: BTreeMap<u64, Arc<Mutex<Page>>>,
    opening: usize,
    /// How many kernels have ended: a page opened, or a call made, for an earlier one is over.
    ended: u64,
}

type Shared = Arc<Mutex<Pages>>;

fn lock<T>(mutex: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, String> {
    mutex
        .lock()
        .map_err(|_| "a browser page's lock was poisoned".to_owned())
}

/// Drains the page's updates into its event list and its answers.
fn pump(page: &mut Page) {
    for update in page.browser.poll() {
        let event = match update {
            Update::Answer(id, answer) => {
                page.answers.insert(id, answer);
                continue;
            }
            Update::Frame(_) => continue,
            Update::Url(url) => {
                page.url.clone_from(&url);
                json!({"kind": "url", "url": url})
            }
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

/// The engine's program: the pinned one, installed on first use. Invariant: a cell never names
/// the program, since the host starts it outside the cell's sandbox.
pub(crate) fn program(engine: BrowserEngine, home: &std::path::Path) -> Result<PathBuf, String> {
    let pinned = match engine {
        BrowserEngine::Moli => crate::plugin::ENGINE.program(home),
        BrowserEngine::Chrome => {
            crate::plugin::Plugin::named("chrome").and_then(|p| p.program(home))
        }
    };
    if let Ok(found) = yi_browser::find(engine, None, pinned.as_deref()) {
        return Ok(found);
    }
    let yi = std::env::current_exe().map_err(|error| format!("browser: {error}"))?;
    yi_browser::add_pinned(&yi, engine)
}

/// Whether `text` is, or holds, the address of a local file.
pub(crate) fn names_file(text: &str) -> bool {
    let text = text.trim_start().to_ascii_lowercase();
    text.starts_with("file:") || text.contains("file://")
}

/// Invariant: the engine runs outside the cell's sandbox, so no address a cell sends may name a
/// local file; the host would read it past the sandbox's read denials.
fn refuse_files(value: &Value) -> Result<(), String> {
    match value {
        Value::String(text) => match names_file(text) {
            true => Err(
                "browser: a `file:` address is refused, as the engine reads it outside \
                     this cell's sandbox; serve the folder from a cell on 127.0.0.1 and open that"
                    .to_owned(),
            ),
            false => Ok(()),
        },
        Value::Array(items) => items.iter().try_for_each(refuse_files),
        Value::Object(fields) => fields.values().try_for_each(refuse_files),
        _ => Ok(()),
    }
}

/// A cell's extra engine flags: none for Chrome, and for Moli none `moli` in bash would ask for
/// each time (a guard weakened, credentials, a profile, a server off loopback).
fn flags_of(engine: BrowserEngine, payload: &Map<String, Value>) -> Result<Vec<String>, String> {
    let flags: Vec<String> = (payload.get("flags").and_then(Value::as_array))
        .into_iter()
        .flatten()
        .filter_map(|flag| flag.as_str().map(str::to_owned))
        .collect();
    if flags.is_empty() {
        return Ok(flags);
    }
    let argv: Vec<String> = ["moli", "serve"]
        .map(str::to_owned)
        .into_iter()
        .chain(flags.clone())
        .collect();
    match (engine, yi_permission::classify(&argv)) {
        (BrowserEngine::Chrome, _) => Err("browser: Chrome takes no flags from a cell".to_owned()),
        (BrowserEngine::Moli, yi_permission::Class::Destructive) => Err(format!(
            "browser: refused flags {flags:?}: they weaken a page's guards, carry credentials or \
             serve off this machine"
        )),
        (BrowserEngine::Moli, _) => Ok(flags),
    }
}

const ENDED: &str = "browser: the kernel this page was for has ended";

/// Takes a slot and answers how many kernels had ended. A page whose engine is gone holds none.
fn admit(pages: &Shared) -> Result<u64, String> {
    let mut held = lock(pages)?;
    held.open.retain(|_, page| {
        page.try_lock().map_or(true, |mut page| {
            pump(&mut page);
            failure(&page).is_none()
        })
    });
    if held.open.len().saturating_add(held.opening) >= MAX_PAGES {
        return Err(format!(
            "browser: {MAX_PAGES} pages are open (MAX_PAGES {MAX_PAGES}); close one with `await page.close()`"
        ));
    }
    held.opening = held.opening.saturating_add(1);
    Ok(held.ended)
}

/// Closes every page a kernel held, and names them; a call on one or an open under way stops at
/// its next look.
fn end_all(pages: &Shared) -> Vec<String> {
    let Ok(open) = lock(pages).map(|mut held| {
        held.ended = held.ended.saturating_add(1);
        std::mem::take(&mut held.open)
    }) else {
        return Vec::new();
    };
    let until = Instant::now() + Duration::from_secs(2);
    let busy = |page: &Arc<Mutex<Page>>| Arc::strong_count(page) > 1;
    while (open.values().any(busy) || lock(pages).is_ok_and(|held| held.opening > 0))
        && Instant::now() < until
    {
        std::thread::sleep(TICK);
    }
    let address = |page: &Mutex<Page>| lock(page).map(|page| page.url.clone()).unwrap_or_default();
    (open.iter())
        .map(|(id, page)| format!("browser page {id} ({})", address(page)))
        .collect()
}

fn failure(page: &Page) -> Option<&Value> {
    let failed = page.events.iter().rev().find(|e| e["kind"] == "failed");
    failed.map(|event| &event["message"])
}

fn open(
    pages: &Shared,
    programs: (&std::path::Path, &std::path::Path),
    payload: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    let ended = admit(pages)?;
    let opened = launch(pages, ended, programs, payload);
    let mut held = lock(pages)?;
    held.opening = held.opening.saturating_sub(1);
    let (page, mut reply) = opened?;
    if held.ended != ended {
        return Err(ENDED.to_owned());
    }
    held.next = held.next.saturating_add(1);
    let id = held.next;
    held.open.insert(id, Arc::new(Mutex::new(page)));
    reply.insert("page".to_owned(), Value::from(id));
    Ok(reply)
}

fn launch(
    pages: &Shared,
    ended: u64,
    (home, shim): (&std::path::Path, &std::path::Path),
    payload: &Map<String, Value>,
) -> Result<(Page, Map<String, Value>), String> {
    let engine = engine_of(payload)?;
    let flags = flags_of(engine, payload)?;
    refuse_files(payload.get("url").unwrap_or(&Value::Null))?;
    let program = program(engine, home)?;
    let side = |key: &str, default: u64| {
        let value = payload.get(key).and_then(Value::as_u64).unwrap_or(default);
        u32::try_from(value.clamp(1, 16_384)).unwrap_or(1)
    };
    let (size, scale) = (
        (side("width", 1024), side("height", 640)),
        side("scale", 1).min(4),
    );
    let url = payload
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("about:blank");
    let since = yi_tools::runs::now();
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
    browser.hold_until_exit(|pid| yi_tools::runs::started("page engine", pid, since));
    browser.router.watch();
    let mut page = Page {
        browser,
        events: Vec::new(),
        dropped: 0,
        answers: BTreeMap::new(),
        url: url.to_owned(),
    };
    let deadline = Instant::now() + wait_of(payload);
    while !page.browser.router.attached() {
        pump(&mut page);
        if let Some(why) = failure(&page) {
            return Err(format!("browser: the page did not open: {why}"));
        }
        if lock(pages)?.ended != ended {
            return Err(ENDED.to_owned());
        }
        if Instant::now() > deadline {
            return Err("browser: the page did not attach before the timeout".to_owned());
        }
        std::thread::sleep(TICK);
    }
    page.browser.router.freeze();
    page.browser.navigate(url);
    let reply = json!({"engine": format!("{engine:?}").to_lowercase(), "program": program});
    Ok((page, reply.as_object().cloned().unwrap_or_default()))
}

/// Any CDP method but one naming a local file, answered once the engine answers it.
fn cdp(pages: &Shared, payload: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .ok_or("browser.cdp: name a `method`, e.g. `Page.captureScreenshot`")?;
    let params = payload.get("params").cloned().unwrap_or_else(|| json!({}));
    refuse_files(&params)?;
    let result = ask(pages, payload, method, params)?;
    Ok(json!({"result": result})
        .as_object()
        .cloned()
        .unwrap_or_default())
}

/// The page's visible text, fenced as untrusted with the page's address: a page controls it.
fn read(pages: &Shared, payload: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let expression = "document.body ? document.body.innerText : ''";
    let params = json!({"expression": expression, "returnByValue": true});
    let answer = ask(pages, payload, "Runtime.evaluate", params)?;
    let text = answer["result"]["value"].as_str().unwrap_or_default();
    let (_, handle) = page_of(pages, payload)?;
    let url = lock(&handle)?.url.clone();
    let fenced = crate::fetch::fence_untrusted(&url, text, None);
    Ok(json!({"text": fenced})
        .as_object()
        .cloned()
        .unwrap_or_default())
}

fn ask(
    pages: &Shared,
    payload: &Map<String, Value>,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let (number, handle) = page_of(pages, payload)?;
    let ended = lock(pages)?.ended;
    let mut page = lock(&handle)?;
    let id = page.browser.router.raw(method, params);
    let deadline = Instant::now() + wait_of(payload);
    loop {
        pump(&mut page);
        if let Some(answer) = page.answers.remove(&id) {
            return answer.map_err(|why| format!("{method}: {why}"));
        }
        if let Some(why) = failure(&page) {
            let why = format!("{method}: the page is gone: {why}");
            drop(page);
            lock(pages)?.open.remove(&number);
            return Err(why);
        }
        if Instant::now() > deadline {
            return Err(format!("{method}: no answer before the timeout"));
        }
        drop(page);
        if lock(pages)?.ended != ended {
            return Err(ENDED.to_owned());
        }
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

/// `browser.open`, `browser.cdp`, `browser.read`, `browser.events`, `browser.close` and
/// `browser.list`; each runs on a blocking thread, since a page's pipe is read by polling.
pub(crate) fn register(registry: &mut crate::kernel::HostRegistry, home: PathBuf) {
    let pages: Shared = Arc::default();
    let held = Arc::clone(&pages);
    registry.on_end(move |_| end_all(&held));
    type Handler =
        fn(&Shared, &std::path::Path, &Map<String, Value>) -> Result<Map<String, Value>, String>;
    let handlers: [(&str, Handler); 6] = [
        ("browser.open", |pages, home, payload| {
            let shim = std::env::current_exe().map_err(|error| format!("browser: {error}"))?;
            open(pages, (home, &shim), payload)
        }),
        ("browser.cdp", |pages, _, payload| cdp(pages, payload)),
        ("browser.read", |pages, _, payload| read(pages, payload)),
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

    /// Dies with a cell reaching a local file or another engine flag past what bash would allow,
    /// through a host that runs the engine outside the cell's sandbox.
    #[test]
    fn a_cell_names_no_local_file_and_no_guard_weakening_flag() -> TestResult {
        for url in ["file:///etc/passwd", " FILE:///x", "view-source:file:///x"] {
            assert!(refuse_files(&json!({"url": url})).is_err(), "{url}");
        }
        let fine = json!({"targets": [{"url": "http://127.0.0.1:8/"}], "expression": "profile: 1"});
        refuse_files(&fine)?;
        let flags = |engine, flags: Value| flags_of(engine, &map(json!({ "flags": flags })));
        let blocked = flags(BrowserEngine::Moli, json!(["--block-private-networks"]))?;
        assert_eq!(blocked, ["--block-private-networks"]);
        for risky in [
            json!(["--disable-web-security"]),
            json!(["-P/tmp/profile"]),
            json!(["--host", "127.0.0.1", "--host", "0.0.0.0"]),
        ] {
            assert!(
                flags(BrowserEngine::Moli, risky.clone()).is_err(),
                "{risky}"
            );
        }
        assert!(flags(BrowserEngine::Chrome, json!(["--headless"])).is_err());
        Ok(())
    }

    /// A 3x2 PNG as Pillow writes it: the size a page's picture decodes to only when the resource is fetched.
    const PICTURE_PNG: [u8; 78] = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x02, 0x08, 0x02, 0x00, 0x00, 0x00, 0x12,
        0x16, 0xf1, 0x4d, 0x00, 0x00, 0x00, 0x15, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0x3c,
        0x21, 0x27, 0xc7, 0xc0, 0xc0, 0xc0, 0xc0, 0xc0, 0xc0, 0xc4, 0x00, 0x03, 0x00, 0x13, 0x2e,
        0x01, 0x08, 0xdb, 0x1b, 0x58, 0xa2, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
        0x42, 0x60, 0x82,
    ];
    /// Dies with any lever unreachable on the real engine: a file page, a raw method's answer, a
    /// page's picture never fetched, or a closed page still listed.
    /// closed page still listed.
    #[test]
    #[ignore = "tier-2 journey: `just journeys`"]
    fn a_cell_drives_a_real_page_through_any_cdp_method() -> TestResult {
        let home = PathBuf::from(std::env::var("HOME")?);
        let yi = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/yi");
        let picture = std::env::temp_dir().join(format!("yi-picture-{}.png", std::process::id()));
        std::fs::write(&picture, PICTURE_PNG)?;
        let served = yi_browser::Origin::serve(&picture)?;
        let html = format!(
            "<!doctype html><body><button id=b onclick=\"document.title='hit'\">Go</button>\
             <img id=picture src=\"{}\">\
             <script>setTimeout(()=>missing(),10)</script></body>",
            served.url()
        );
        let page_file = yi_browser::page_file(&html)?;
        let origin = yi_browser::Origin::serve(&page_file)?;
        let pages: Shared = Arc::default();
        let file = map(json!({"url": format!("file://{}", page_file.display())}));
        assert!(
            open(&pages, (&home, &yi), &file).is_err(),
            "a file read past the sandbox"
        );
        let opened = open(
            &pages,
            (&home, &yi),
            &map(json!({"url": origin.url(), "width": 400, "height": 200})),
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
        let mut drawn = 0;
        for _ in 0..100 {
            let seen = ask(
                "Runtime.evaluate",
                json!({"expression": "document.getElementById('picture').naturalWidth",
                       "returnByValue": true}),
            )?;
            drawn = seen["result"]["result"]["value"].as_u64().unwrap_or(0);
            if drawn > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(drawn, 3, "the page's PNG never decoded");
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
        std::fs::remove_file(&picture)?;
        Ok(())
    }
}
