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

/// Whether a page shows anything: visible text, or an element with an area.
const DRAWN: &str = "(() => { const b = document.body; if (!b) return false; \
if (b.innerText.trim().length) return true; \
return [...b.querySelectorAll('*')].some(e => { const r = e.getBoundingClientRect(); \
return r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== 'hidden'; }); })()";

/// What is wrong with one fence's page, or None when it drew and threw nothing. Invariant: the
/// page loads only after its listener is installed, or an error in its first script is missed.
fn judge(shim: &Path, program: &Path, mime: &str, body: &str) -> Option<String> {
    let page = yi_browser::page_file(&yi_browser::page_html(mime, body)).ok()?;
    let url = format!("file://{}", page.display());
    let profile = yi_browser::profile_dir();
    let mut browser = Browser::launch(
        shim,
        BrowserEngine::Moli,
        program,
        None,
        &profile,
        "about:blank",
        (800, 450),
        1,
    )
    .ok()?;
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
                    drawn = Some(answer.ok().and_then(|v| v["result"]["value"].as_bool()));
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
    let blank = matches!(drawn, Some(Some(false)));
    if errors.is_empty() && !blank {
        return None;
    }
    let mut said = errors.join("\n");
    if blank {
        said.push_str("\nthe page drew nothing: no visible text and no element with an area");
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
    let fences = yi_browser::visual_fences(reply);
    let found: Vec<String> = fences
        .iter()
        .enumerate()
        .filter(|(_, (_, body))| body.chars().count() <= yi_browser::MAX_FENCE)
        .filter_map(|(n, (mime, body))| {
            let kind = if *mime == "image/svg+xml" {
                "svg"
            } else {
                "html"
            };
            judge(shim, program, mime, body).map(|why| format!("{kind} fence {}: {why}", n + 1))
        })
        .collect();
    (!found.is_empty()).then(|| {
        format!(
            "Your reply's visual did not render cleanly in the page engine (Moli; canvas charts \
             draw blank there, SVG ones draw):\n{}\nFix it in a new reply, or say why it stands; \
             this check runs once per reply.",
            found.join("\n")
        )
    })
}

/// The engine the check uses: the pinned Moli when installed; the check never installs it.
pub(crate) fn engine(home: &Path) -> Option<(PathBuf, PathBuf)> {
    let program = crate::plugin::ENGINE.installed(home)?;
    let shim = std::env::current_exe().ok()?;
    Some((shim, program))
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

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
