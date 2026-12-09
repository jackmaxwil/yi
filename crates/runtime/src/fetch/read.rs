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
const LISTING_BYTES: usize = 50 * 1024;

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
        let kept = text.floor_char_boundary(LISTING_BYTES);
        let next = kept.saturating_add(1);
        let shown = format!(
            "{}\n[… {kept} of {} bytes shown · unpaged local cap {LISTING_BYTES} bytes · read {url} with offset={next} and limit to page on]",
            text.get(..kept).unwrap_or_default(),
            text.len(),
        );
        return (shown, Some(next));
    }
    let listing = matches!(served_by, "session-transcript" | "session-since");
    if !listing || text.len() <= LISTING_BYTES {
        return (text, None);
    }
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
    let next = (kept < total).then(|| kept.saturating_add(1));
    let tail = match next {
        Some(next) => format!("read {url} with offset={next} and limit to page on"),
        None => "the one entry alone exceeds the cap and cannot be paged smaller; its id names a \
                 whole entry read"
            .to_owned(),
    };
    let shown = format!(
        "{}\n[… {kept} of {total} entries shown{clipped} · unpaged history cap {LISTING_BYTES} bytes · {tail}]",
        shown.get(..cut).unwrap_or_default(),
    );
    (shown, next)
}

fn shown(
    resolver: &Resolver,
    (url, served_by): (&Url, &str),
    (text, next): (String, Option<usize>),
    input: &Map<String, Value>,
) -> (String, Option<usize>) {
    if let Some(next) = next.map(|next| next.saturating_add(1)) {
        let row = format!(
            "[more from offset {next}; offset and limit count {} here]",
            unit(url)
        );
        return (format!("{text}\n{row}"), Some(next));
    }
    let (text, next) = capped(url, served_by, text, input);
    (resolver.fenced(url, text), next)
}

/// A far client's `read`: the session's own wall and the model's own cut rows, but no fetch-log
/// row, since that log is what the agent itself has seen.
pub fn read_for_client(resolver: &Resolver, params: &Value) -> Result<AcpReadResult, String> {
    let (none, raw) = (Map::new(), params.as_object());
    let input = raw.unwrap_or(&none);
    let page = page(input)?;
    let asked: AcpReadParams = yi_types::acp_method::parse_params(params);
    let url =
        (asked.address.parse::<Url>()).map_err(|error| format!("{}: {error}", asked.address))?;
    let served = resolver.resolve(&url, page);
    let (text, served_by, next) = served.map_err(|error| error.to_string())?;
    let (text, next) = shown(resolver, (&url, &served_by), (text, next), input);
    Ok(AcpReadResult {
        text,
        next: next.map(|next| u64::try_from(next).unwrap_or(u64::MAX)),
        extra: Map::new(),
    })
}

/// A folder's entries, folders first with a trailing `/`, each set in name order; an entry the
/// wall's `deny_read` covers is counted in a row, never named.
pub(super) fn listing(wall: &Wall, url: &Url, dir: &Path) -> Result<String, FetchError> {
    let entries = std::fs::read_dir(dir).map_err(|error| FetchError::Backend {
        url: url.to_string(),
        message: error.to_string(),
    })?;
    let (mut rows, mut files, mut walled) = (Vec::new(), Vec::new(), 0_usize);
    for entry in entries.flatten() {
        if wall.check_read_path(&entry.path()).is_some() {
            walled = walled.saturating_add(1);
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => rows.push(format!("{name}/")),
            _ => files.push(name),
        }
    }
    rows.sort();
    files.sort();
    rows.extend(files);
    if walled > 0 {
        let kept = rows.len();
        rows.push(format!(
            "[… {kept} of {} entries listed · this session's deny_read covers the rest, and no call reaches them this run]",
            kept.saturating_add(walled)
        ));
    }
    Ok(rows.join("\n"))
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
