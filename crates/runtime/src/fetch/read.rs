use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value};
use yi_tools::{Tool, ToolContext, ToolKind, ToolOutput, error_output, text_output};
use yi_types::acp_method::{AcpReadParams, AcpReadResult};
use yi_types::url::{Scheme, Url};

use super::{FetchError, Page, Resolver};
use crate::wall::Wall;

/// Incident: an unpaged `read history://<id>` of a 5 MB session put 4.86 MB in one tool result.
/// An unpaged `read local://<file>` is held to the same cap.
pub(super) const LISTING_BYTES: usize = 50 * 1024;

struct UrlRouted {
    inner: Arc<dyn Tool>,
    resolver: Arc<Resolver>,
    serve: fn(&Resolver, &Map<String, Value>, &ToolContext) -> Option<ToolOutput>,
}

fn page(input: &Map<String, Value>) -> Result<Option<Page>, String> {
    let page = Page::from_payload(input, "read")?;
    Ok(page.map(|page| Page {
        offset: page.offset.saturating_sub(1),
        ..page
    }))
}

fn unit(url: &Url) -> &'static str {
    match url.scheme() {
        Scheme::Local => "bytes",
        Scheme::History => "entries",
        Scheme::External(scheme) if super::host::serves(scheme) => "bytes",
        _ => "chars",
    }
}

/// A listing keeps whole entries up to the budget, the first clipped if it alone is over; an
/// unpaged local file keeps its first bytes. Both page by `offset`, returned beside the text.
fn capped(
    url: &Url,
    served_by: &str,
    text: String,
    input: &Map<String, Value>,
) -> (String, Option<usize>) {
    let unpaged_local = matches!(url.scheme(), Scheme::Local) && matches!(page(input), Ok(None));
    if unpaged_local && text.len() > LISTING_BYTES {
        let mut kept = text.floor_char_boundary(LISTING_BYTES);
        if served_by == FOLDER {
            let head = text.get(..kept).and_then(|head| head.rfind('\n'));
            kept = head.map_or(kept, |at| at.saturating_add(1));
        }
        let next = kept.saturating_add(1);
        let shown = format!(
            "{}\n[… {kept} of {} bytes shown · unpaged local cap {LISTING_BYTES} bytes · read {url} with offset={next} and limit to page on]",
            text.get(..kept).unwrap_or_default().trim_end_matches('\n'),
            text.len(),
        );
        return (shown, Some(next));
    }
    if !history_listing(served_by) || text.len() <= LISTING_BYTES {
        return (text, None);
    }
    let base = page(input).ok().flatten().map_or(0, |page| page.offset);
    let total = text.lines().count();
    let (mut kept, mut used) = (0usize, 0usize);
    for line in text.lines() {
        let next = used
            .saturating_add(line.len())
            .saturating_add(usize::from(kept > 0));
        if next > LISTING_BYTES && kept > 0 {
            break;
        }
        (kept, used) = (kept.saturating_add(1), next);
    }
    let shown = text.lines().take(kept).collect::<Vec<_>>().join("\n");
    let cut = shown.floor_char_boundary(LISTING_BYTES);
    let clipped = if cut < shown.len() {
        " (the last one clipped)"
    } else {
        ""
    };
    let next = (kept < total).then(|| base.saturating_add(kept).saturating_add(1));
    let tail = match next {
        Some(next) => format!("read {url} with offset={next} and limit to page on"),
        None => "the one entry alone exceeds the cap and cannot be paged smaller; its id names a \
                 whole entry read"
            .to_owned(),
    };
    let row = match offset_alone(input) {
        Some(from) => format!(
            "[… {kept} entries shown from offset {from}{clipped} · an offset with no limit reads at most {LISTING_BYTES} bytes · {tail}]"
        ),
        None => format!(
            "[… {kept} of {total} entries shown{clipped} · unpaged history cap {LISTING_BYTES} bytes · {tail}]"
        ),
    };
    (
        format!("{}\n{row}", shown.get(..cut).unwrap_or_default()),
        next,
    )
}

fn history_listing(served_by: &str) -> bool {
    matches!(served_by, "session-transcript" | "session-since")
}

/// The `offset` a read named with no `limit`, the one read whose window nobody asked for.
fn offset_alone(input: &Map<String, Value>) -> Option<&Value> {
    let named = |key| input.get(key).filter(|value| !value.is_null());
    named("offset").filter(|_| named("limit").is_none())
}

fn shown(
    resolver: &Resolver,
    (url, served_by): (&Url, &str),
    (text, next): (String, Option<usize>),
    input: &Map<String, Value>,
) -> (String, Option<usize>) {
    let more = next.map(|next| next.saturating_add(1));
    let cut_by_bytes = history_listing(served_by) && text.len() > LISTING_BYTES;
    if let Some(next) = more.filter(|_| !cut_by_bytes) {
        let unit = unit(url);
        let row = match offset_alone(input) {
            Some(from) => format!(
                "[… {} {unit} shown from offset {from} · an offset with no limit reads at most {LISTING_BYTES} {unit} · read {url} with offset={next} and limit to page on]",
                next.saturating_sub(
                    from.as_u64()
                        .and_then(|from| usize::try_from(from).ok())
                        .unwrap_or(0)
                )
            ),
            None => format!("[more from offset {next}; offset and limit count {unit} here]"),
        };
        return (format!("{text}\n{row}"), Some(next));
    }
    let (text, next) = capped(url, served_by, text, input);
    (resolver.fenced(url, text), next.or(more))
}

/// A far client's `read`: the session's own wall and the model's own cut rows, but no fetch-log
/// row, since that log is what the agent itself has seen.
pub fn read_for_client(
    resolver: &Resolver,
    params: &Value,
    broker: Option<&crate::permission::PermissionBroker>,
) -> Result<AcpReadResult, String> {
    let (none, raw) = (Map::new(), params.as_object());
    let input = raw.unwrap_or(&none);
    let page = page(input)?;
    let asked: AcpReadParams = yi_types::acp_method::parse_params(params);
    if asked.address.is_empty() {
        return Err("_yi/read takes \"address\", a string such as local://src/lib.rs".to_owned());
    }
    let url =
        (asked.address.parse::<Url>()).map_err(|error| format!("{}: {error}", asked.address))?;
    let broker = broker.ok_or(
        "_yi/read: this session has no permission broker to judge the read, and no read goes unjudged",
    )?;
    let path = match url.scheme() {
        Scheme::Local => {
            let folder = resolver.workspace().join(url.path());
            if let Some(why) = above_store(resolver.workspace(), &url, &folder) {
                return Err(format!("Permission denied: {why}"));
            }
            url.path()
        }
        _ => asked.address.as_str(),
    };
    let args = Map::from_iter([("path".to_owned(), Value::from(path))]);
    let outcome = broker.decide_unasked("read", ToolKind::Read, &args);
    if !outcome.allowed {
        return Err(format!("Permission denied: {}", outcome.reason));
    }
    let served = resolver.resolve(&url, page);
    let (text, served_by, next) = served.map_err(|error| error.to_string())?;
    let (text, next) = shown(resolver, (&url, &served_by), (text, next), input);
    Ok(AcpReadResult {
        text,
        next: next.map(|next| u64::try_from(next).unwrap_or(u64::MAX)),
        extra: Map::new(),
    })
}

pub(super) const FOLDER: &str = "workspace-folder";

/// A folder's entries, folders first with a trailing `/`, each set in name order; the folder is
/// judged as a file read is, and an entry the wall or the read gate covers is counted, never named.
pub(super) fn listing(
    wall: &Wall,
    checkout: &Path,
    url: &Url,
    dir: &Path,
) -> Result<String, FetchError> {
    if let Some(refusal) = above_store(checkout, url, dir) {
        let url = url.to_string();
        return Err(FetchError::Denied { url, refusal });
    }
    let gate = yi_permission::ReadGate::new(&yi_permission::CatastrophicContext::detect(checkout));
    let judged = gate
        .open(dir, &wall.deny_read)
        .and_then(|_| std::fs::read_dir(dir));
    let entries = judged.map_err(|error| super::opened_error(url, dir, error))?;
    let (mut rows, mut files, mut hidden, mut unread) = (Vec::new(), Vec::new(), 0_usize, 0_usize);
    for entry in entries {
        let Ok(entry) = entry else {
            unread = unread.saturating_add(1);
            continue;
        };
        let path = entry.path();
        if wall.check_read_path(&path).is_some() || gate.denies(&path) {
            hidden = hidden.saturating_add(1);
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_dir() => rows.push(format!("{name}/")),
            _ => files.push(name),
        }
    }
    rows.sort();
    files.sort();
    rows.extend(files);
    let kept = rows.len();
    let why = [
        (
            hidden,
            "behind this session's deny_read or the read gate (a key store, the workspace .git, a device)",
        ),
        (unread, "unreadable"),
    ];
    let why: Vec<String> = (why.iter().filter(|(n, _)| *n > 0))
        .map(|(n, why)| format!("{n} {why}"))
        .collect();
    if !why.is_empty() {
        let total = kept.saturating_add(hidden).saturating_add(unread);
        rows.push(format!(
            "[… {kept} of {total} entries listed · {}; no call lists them this run]",
            why.join(", ")
        ));
    }
    Ok(rows.join("\n"))
}

/// A folder the read gate refuses only for a key store below it (a HOME inside the workspace):
/// the refusal says so and how to go on, where "a protected path" read as if the folder were one.
fn above_store(checkout: &Path, url: &Url, dir: &Path) -> Option<String> {
    let gate = yi_permission::ReadGate::new(&yi_permission::CatastrophicContext::detect(checkout));
    (dir.is_dir() && gate.holds_store_below(dir)).then(|| {
        let at = url.to_string();
        let sub = format!("{}/<name>/", at.trim_end_matches('/'));
        format!("{} holds a key store below it, so no read lists it whole; list its subfolders one at a time, as {sub}", dir.display())
    })
}

pub(super) fn address(input: &Map<String, Value>) -> Option<&str> {
    let path = input.get("path")?.as_str()?;
    let (scheme, _) = path.split_once("://")?;
    (!scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_lowercase())).then_some(path)
}

fn serve_read(
    resolver: &Resolver,
    input: &Map<String, Value>,
    context: &ToolContext,
) -> Option<ToolOutput> {
    let raw = address(input)?;
    let fetched = raw
        .parse::<Url>()
        .map_err(|error| format!("{raw}: {error}"))
        .and_then(|url| {
            let page = page(input)?;
            resolver
                .fetch_page(&url, page)
                .map_err(|error| error.to_string())
        });
    Some(match fetched {
        Ok(fetched) if context.program => {
            let value = yi_types::tool_value::FetchedValue {
                url: fetched.url.to_string(),
                text: fetched.text.clone(),
                served_by: fetched.served_by.clone(),
                // The tool's `offset` is 1-based; a program feeds this straight back to it.
                next_offset: (fetched.next_offset)
                    .map(|next| u64::try_from(next.saturating_add(1)).unwrap_or(u64::MAX)),
            };
            let mut output = text_output(fetched.text);
            output.value = serde_json::to_value(value).ok();
            output
        }
        Ok(fetched) => {
            let served = (&fetched.url, fetched.served_by.as_str());
            text_output(shown(resolver, served, (fetched.text, fetched.next_offset), input).0)
        }
        Err(message) => error_output(message),
    })
}

impl Tool for UrlRouted {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn schema(&self) -> Value {
        self.inner.schema()
    }

    fn kind(&self) -> ToolKind {
        self.inner.kind()
    }

    fn kind_for(&self, input: &Map<String, Value>) -> ToolKind {
        self.inner.kind_for(input)
    }

    fn validate(&self, input: &Map<String, Value>) -> Result<(), String> {
        self.inner.validate(input)
    }

    fn execute(&self, input: Map<String, Value>, context: &ToolContext) -> ToolOutput {
        match (self.serve)(&self.resolver, &input, context) {
            Some(output) => output,
            None => self.inner.execute(input, context),
        }
    }
}

pub fn route_urls(tools: &mut [Arc<dyn Tool>], resolver: &Arc<Resolver>) {
    for tool in tools.iter_mut() {
        let serve = match tool.name() {
            "read" => serve_read,
            "grep" => super::grep::serve_grep,
            _ => continue,
        };
        *tool = Arc::new(UrlRouted {
            inner: Arc::clone(tool),
            resolver: Arc::clone(resolver),
            serve,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with a cut row that says "chars" over text paged by byte: every paged address of
    /// this machine counts bytes, as `local://` does, and only `kernel://` counts characters.
    #[test]
    fn the_unit_a_cut_row_names_is_what_the_page_counts() -> Result<(), Box<dyn std::error::Error>>
    {
        for (address, unit_named) in [
            ("local://a", "bytes"),
            ("log://worker", "bytes"),
            ("docker://containers", "bytes"),
            ("service://yi", "bytes"),
            ("job://3", "bytes"),
            ("history://main", "entries"),
            ("kernel://main/x", "chars"),
        ] {
            assert_eq!(unit(&address.parse()?), unit_named, "{address}");
        }
        Ok(())
    }
}
