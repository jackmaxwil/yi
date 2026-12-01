//! The model's check on what it drew: each `html` or `svg` fence of a final reply is loaded in
//! the page engine, and one that threw or drew nothing goes back to the model once.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::json;
use yi_browser::{Browser, BrowserEngine, Update};

/// How long a page gets to attach, load and run its scripts before it is judged.
const SETTLE: Duration = Duration::from_millis(1500);
const ATTACH: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(10);
/// Characters of errors one fence reports; the rest is named in the cut.
const MAX_ERRORS: usize = 2_048;
/// Fences judged at once, each in its own engine; the stop hook blocks its run until all answer.
const MAX_JUDGED: usize = 4;

/// Whether a page shows anything: visible text, or an element with an area.
const DRAWN: &str = "(() => { const b = document.body; if (!b) return false; \
if (b.innerText.trim().length) return true; \
return [...b.querySelectorAll('*')].some(e => { const r = e.getBoundingClientRect(); \
return r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== 'hidden'; }); })()";

/// What is wrong with one fence's page, or None when it drew and threw nothing; a page the
/// engine never judged says so. Invariant: the page loads only after its listener is installed.
fn judge(shim: &Path, program: &Path, mime: &str, body: &str) -> Option<String> {
    let page = match yi_browser::page_file(&yi_browser::page_html(mime, body)) {
        Ok(page) => page,
        Err(error) => {
            return Some(format!(
                "not checked: the page could not be written: {error}"
            ));
        }
    };
    let url = format!("file://{}", page.display());
    let profile = yi_browser::profile_dir();
    let launched = Browser::launch(
        shim,
        BrowserEngine::Moli,
        program,
        None,
        &profile,
        "about:blank",
        (800, 450),
        1,
    );
    let mut browser = match launched {
        Ok(browser) => browser,
        Err(error) => {
            return Some(format!(
                "not checked: the page engine did not start: {error}"
            ));
        }
    };
    browser.router.watch();
    let (mut errors, mut drawn_id, mut drawn) = (Vec::new(), None, None);
    let started = Instant::now();
    let (mut settled_at, mut navigated) = (None, false);
    while started.elapsed() < ATTACH.saturating_add(SETTLE) {
        for update in browser.poll() {
            match update {
                Update::PageError(why) => errors.push(why),
                Update::Failed(why) => return Some(format!("the page engine stopped: {why}")),
                Update::Answer(id, answer) if Some(id) == drawn_id => {
                    drawn = Some(answer.map(|v| v["result"]["value"].as_bool()));
                }
                _ => {}
            }
        }
        if browser.router.attached() && !navigated {
            browser.navigate(&url);
            (navigated, settled_at) = (true, Some(Instant::now()));
        }
        if drawn_id.is_none() && settled_at.is_some_and(|at| at.elapsed() >= SETTLE) {
            let ask = json!({"expression": DRAWN, "returnByValue": true});
            drawn_id = Some(browser.router.raw("Runtime.evaluate", ask));
        }
        if drawn.is_some() {
            break;
        }
        std::thread::sleep(TICK);
    }
    let verdict = match drawn {
        Some(Ok(Some(true))) => None,
        Some(Ok(Some(false))) => {
            Some("the page drew nothing: no visible text and no element with an area".to_owned())
        }
        Some(Ok(None)) => Some("not checked: the engine's answer held no verdict".to_owned()),
        Some(Err(why)) => Some(format!("not checked: the engine refused the check: {why}")),
        None => Some(format!(
            "not checked: the page engine gave no verdict within {} s",
            ATTACH.saturating_add(SETTLE).as_secs()
        )),
    };
    if errors.is_empty() && verdict.is_none() {
        return None;
    }
    let mut said = errors.join("\n");
    if let Some(verdict) = verdict {
        said.push('\n');
        said.push_str(&verdict);
    }
    let total = said.chars().count();
    if total > MAX_ERRORS {
        said = said.chars().take(MAX_ERRORS).collect();
        said.push_str(&format!(
            "\n[… {MAX_ERRORS} of {total} characters kept (MAX_ERRORS {MAX_ERRORS})]"
        ));
    }
    Some(said.trim().to_owned())
}

/// The follow-up a reply earns, or None when every fence drew cleanly (or none exists).
pub(crate) fn check(shim: &Path, program: &Path, reply: &str) -> Option<String> {
    let fences: Vec<(usize, (&str, String))> = (yi_browser::visual_fences(reply).into_iter())
        .enumerate()
        .filter(|(_, (_, body))| body.chars().count() <= yi_browser::MAX_FENCE)
        .collect();
    let judged = fences.iter().take(MAX_JUDGED);
    let mut found: Vec<String> = std::thread::scope(|scope| {
        let running: Vec<_> = judged
            .map(|(n, (mime, body))| {
                let kind = if *mime == "image/svg+xml" {
                    "svg"
                } else {
                    "html"
                };
                let n = n.saturating_add(1);
                scope.spawn(move || {
                    judge(shim, program, mime, body).map(|why| format!("{kind} fence {n}: {why}"))
                })
            })
            .collect();
        (running.into_iter())
            .filter_map(|run| run.join().ok().flatten())
            .collect()
    });
    if found.is_empty() {
        return None;
    }
    if fences.len() > MAX_JUDGED {
        found.push(format!(
            "[… {MAX_JUDGED} of {} fences checked (MAX_JUDGED {MAX_JUDGED}); the rest were not]",
            fences.len()
        ));
    }
    Some(format!(
        "Your reply's visual did not render cleanly in the page engine (Moli; canvas charts \
         draw blank there, SVG ones draw):\n{}\nFix it in a new reply, or say why it stands; \
         this check runs once per reply.",
        found.join("\n")
    ))
}

/// A fence drawn by the installed Moli at `size` pixels, as base64 PNG; None with no Moli, or
/// when the page does not answer within the attach and settle time.
/// A fence drawn by the installed Moli `width` CSS pixels wide at twice the pixels, cropped to
/// what it drew, as base64 PNG; None with no Moli or when the page does not answer in time.
pub fn snapshot(mime: &str, body: &str, width: u32) -> Option<String> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let (shim, program) = engine(&home)?;
    let page = yi_browser::page_file(&yi_browser::page_html(mime, body)).ok()?;
    let url = format!("file://{}", page.display());
    let profile = yi_browser::profile_dir();
    let size = (width.clamp(64, 2000), 2000);
    let mut browser = Browser::launch(
        &shim,
        BrowserEngine::Moli,
        &program,
        None,
        &profile,
        "about:blank",
        size,
        2,
    )
    .ok()?;
    browser.router.freeze();
    let (started, mut loaded) = (Instant::now(), None);
    let (mut measured, mut shot) = (None, None);
    while started.elapsed() < ATTACH.saturating_add(SETTLE).saturating_add(SETTLE) {
        for update in browser.poll() {
            match update {
                Update::Failed(_) => return None,
                Update::Answer(id, answer) if Some(id) == measured => {
                    let found = answer.ok().map(|v| v["result"]["value"].clone());
                    let side = |at: usize, default: f64| {
                        (found.as_ref())
                            .and_then(|v| v[at].as_f64())
                            .unwrap_or(default)
                    };
                    let full = (f64::from(size.0), 300.0);
                    let clip = json!({"x": side(0, 0.0), "y": side(1, 0.0),
                        "width": side(2, full.0).max(1.0), "height": side(3, full.1).max(1.0),
                        "scale": 1});
                    let ask = json!({"format": "png", "clip": clip, "captureBeyondViewport": true});
                    shot = Some(browser.router.raw("Page.captureScreenshot", ask));
                }
                Update::Answer(id, answer) if Some(id) == shot => {
                    return answer.ok()?["data"].as_str().map(str::to_owned);
                }
                _ => {}
            }
        }
        if browser.router.attached() && loaded.is_none() {
            browser.navigate(&url);
            loaded = Some(Instant::now());
        }
        if measured.is_none() && loaded.is_some_and(|at| at.elapsed() >= SETTLE) {
            let ask = json!({"expression": EXTENT, "returnByValue": true});
            measured = Some(browser.router.raw("Runtime.evaluate", ask));
        }
        std::thread::sleep(TICK);
    }
    None
}

/// The box every drawn element of the page fits in, `[x, y, width, height]` in CSS pixels.
const EXTENT: &str = "(() => { let r = null; for (const e of document.body.querySelectorAll('*')) { \
const b = e.getBoundingClientRect(); if (b.width < 1 || b.height < 1) continue; \
r = r ? [Math.min(r[0], b.left), Math.min(r[1], b.top), Math.max(r[2], b.right), Math.max(r[3], b.bottom)] \
: [b.left, b.top, b.right, b.bottom]; } \
return r && [Math.max(0, r[0]), Math.max(0, r[1]), r[2] - Math.max(0, r[0]), r[3] - Math.max(0, r[1])]; })()";

/// The engine the check uses: the pinned Moli when installed; the check never installs it.
pub(crate) fn engine(home: &Path) -> Option<(PathBuf, PathBuf)> {
    let program = crate::plugin::ENGINE.installed(home)?;
    let shim = std::env::current_exe().ok()?;
    Some((shim, program))
}

/// Chained after the stop gate: a final reply whose html or svg fence threw or drew nothing in
/// the page engine earns one follow-up per run; with no installed Moli nothing is checked.
pub(crate) fn wire(config: &mut yi_loop::LoopConfig) {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let Some((shim, program)) = home.and_then(|home| engine(&home)) else {
        return;
    };
    chain(config, move |reply| check(&shim, &program, reply));
}

fn chain(
    config: &mut yi_loop::LoopConfig,
    check: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
) {
    let inner = config.intercept_stop.take();
    let sent = std::sync::atomic::AtomicBool::new(false);
    config.intercept_stop = Some(Box::new(move |snapshot| {
        if let Some(message) = inner.as_ref().and_then(|inner| inner(snapshot)) {
            return Some(message);
        }
        if sent.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        let yi_types::message::AgentMessage::Assistant { content, .. } = snapshot.message else {
            return None;
        };
        let reply: String = (content.iter())
            .filter_map(|block| match block {
                yi_types::message::Content::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let said = check(&reply)?;
        sent.store(true, std::sync::atomic::Ordering::SeqCst);
        Some(crate::session::host_text(
            yi_types::message::HostSource::Notice,
            &said,
        ))
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Dies with a broken visual never sent back, sent back on every stop of a run (a loop the
    /// model cannot leave), or put ahead of the stop gate it is chained behind.
    #[test]
    fn a_broken_visual_is_sent_back_once_a_run_behind_the_stop_gate() -> TestResult {
        let mut config = yi_loop::LoopConfig::new(yi_ai::faux::faux_model());
        let gate_due = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let gate = std::sync::Arc::clone(&gate_due);
        config.intercept_stop = Some(Box::new(move |_| {
            gate.swap(false, std::sync::atomic::Ordering::SeqCst)
                .then(|| crate::session::user_input("finish the plan"))
        }));
        chain(&mut config, |reply| {
            reply
                .contains("```html")
                .then(|| "html fence 1: uncaught: boom".to_owned())
        });
        let hook = config.intercept_stop.as_ref().ok_or("no hook")?;
        let reply = yi_ai::faux::faux_assistant_message(
            vec![yi_ai::faux::faux_text(
                "Chart:\n\n```html\n<script>boom()</script>\n```\n",
            )],
            yi_types::message::StopReason::Stop,
        );
        let ask = |message: &yi_types::message::AgentMessage| {
            hook(&yi_loop::TurnSnapshot {
                message,
                tool_results: &[],
            })
        };
        let first = ask(&reply).ok_or("the stop gate's turn was lost")?;
        assert!(!format!("{first:?}").contains("boom"), "{first:?}");
        let second = ask(&reply).ok_or("a broken visual passed")?;
        assert!(
            format!("{second:?}").contains("uncaught: boom"),
            "{second:?}"
        );
        assert!(ask(&reply).is_none(), "sent back twice in one run");
        Ok(())
    }

    /// Dies with a broken chart passed as drawn, a clean one sent back, or a plain reply checked.
    #[test]
    #[ignore = "tier-2 journey: `just journeys`"]
    fn a_fence_that_throws_or_draws_nothing_comes_back_and_a_clean_one_does_not() -> TestResult {
        let home = PathBuf::from(std::env::var("HOME")?);
        let program = crate::plugin::ENGINE
            .installed(&home)
            .ok_or("moli not installed")?;
        let shim = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/yi");
        let clean = "Chart:\n\n```svg\n<svg width=\"100\" height=\"50\"><rect width=\"80\" height=\"40\" fill=\"#4a9\"/></svg>\n```\n";
        assert_eq!(check(&shim, &program, clean), None);
        let thrown = "```html\n<div id=c></div><script>missing()</script>\n```\n";
        let said = check(&shim, &program, thrown).ok_or("a throwing page passed")?;
        assert!(
            said.contains("html fence 1") && said.contains("missing"),
            "{said}"
        );
        let blank = "```html\n<div></div>\n```\n";
        let said = check(&shim, &program, blank).ok_or("a blank page passed")?;
        assert!(said.contains("drew nothing"), "{said}");
        assert_eq!(check(&shim, &program, "no fences here"), None);
        Ok(())
    }
}
