use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use yi_lsp::model::Spot;
use yi_lsp::protocol;
use yi_tools::{
    GrepTool, SemanticNeighborhood, SemanticProvider, Tool, ToolContext, defined_name, walled,
};
use yi_types::tool_value::ContextSlice;

use crate::lsp_service::{LspService, Operation, Query};

const ROWS: usize = 20;

pub struct LspSemanticProvider {
    service: LspService,
}

impl LspSemanticProvider {
    pub fn new(service: LspService) -> Self {
        Self { service }
    }
}

struct Located {
    path: String,
    line: usize,
    col: usize,
}

struct Locations {
    rows: Vec<Located>,
    total: usize,
    hidden: usize,
}

impl SemanticProvider for LspSemanticProvider {
    fn neighborhood(
        &self,
        symbols: &[String],
        dropped_symbols: usize,
        repo_root: &Path,
        context: &ToolContext,
    ) -> Result<SemanticNeighborhood, String> {
        let mut sections = Vec::new();
        let mut files = Vec::new();
        let mut slices = Vec::new();
        let ask = |operation, spot: &Spot| {
            let query = Query {
                deny: context.deny_read.clone(),
                halt: Some(context.cancelled.clone()),
                ..Query::new(operation, spot, repo_root)
            };
            let answered = self.service.for_model(&query);
            answered
                .map(|(value, _)| value)
                .map_err(|why| why.to_string())
        };
        for symbol in symbols {
            if (context.cancelled)() {
                return Err("cancelled".into());
            }
            let (candidates, notices) = anchors(repo_root, symbol, context)?;
            if candidates.is_empty() {
                return Err(format!(
                    "no declaration anchor for {symbol}: {}",
                    notices.join(" ")
                ));
            }
            sections.extend(notices);
            if candidates.len() > 1 {
                let mut body = format!(
                    "candidates for {symbol}; the name is ambiguous, so none was selected:"
                );
                for spot in candidates.iter().take(ROWS) {
                    body.push_str(&format!("\n  {}", spot.id()));
                    remember(&mut files, spot.path.clone());
                    slices.push(slice_of(spot, "candidate"));
                }
                if candidates.len() > ROWS {
                    body.push_str(&format!("\n[… kept {ROWS} of {} candidates; cap {ROWS}; narrow the symbol or paths]", candidates.len()));
                }
                sections.push(body);
                continue;
            }
            let spot = candidates.first().cloned().ok_or("no declaration anchor")?;
            let definition = ask(Operation::Definition, &spot)?;
            let references = ask(Operation::References, &spot)?;
            let definition = locations(&definition, repo_root, context);
            let references = locations(&references, repo_root, context);
            if definition.total == 0 && references.total == 0 {
                return Err(format!(
                    "LSP returned no definition or references for {symbol}"
                ));
            }
            let mut body = format!("definition of {symbol}:");
            render(&mut body, &definition, &spot, "definition");
            body.push_str(&format!("\nreferences of {symbol}:"));
            render(&mut body, &references, &spot, "references");
            body.push_str("\n[coverage: LSP references do not name outgoing callees]");
            for row in definition.rows.iter().chain(&references.rows) {
                remember(&mut files, row.path.clone());
                slices.push(ContextSlice {
                    url: format!(
                        "local://{}#L{}-{}",
                        row.path,
                        row.line,
                        row.line.saturating_add(39)
                    ),
                    symbol: Some(symbol.clone()),
                    role: "reference".into(),
                });
            }
            remember(&mut files, spot.path.clone());
            slices.push(slice_of(&spot, "definition"));
            sections.push(body);
        }
        if dropped_symbols > 0 {
            sections.push(format!(
                "[symbols: {} of {} shown, cap 3 — pass the rest in a follow-up call]",
                symbols.len(),
                symbols.len().saturating_add(dropped_symbols)
            ));
        }
        Ok(SemanticNeighborhood {
            body: sections.join("\n\n"),
            files,
            slices,
        })
    }
}

fn anchors(
    root: &Path,
    symbol: &str,
    context: &ToolContext,
) -> Result<(Vec<Spot>, Vec<String>), String> {
    let name = symbol.rsplit("::").next().unwrap_or(symbol);
    let input = Map::from_iter([
        ("pattern".into(), json!(name)),
        ("literal".into(), json!(true)),
        ("path".into(), json!(root)),
    ]);
    let mut search = ToolContext::new(root.to_path_buf());
    search.cancelled = context.cancelled.clone();
    search.deny_read = context.deny_read.clone();
    search.program = true;
    let output = GrepTool::default().execute(input, &search);
    if output.is_error {
        let why = output
            .result
            .content
            .iter()
            .filter_map(|content| match content {
                yi_types::message::Content::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>();
        return Err(format!("symbol search failed: {why}"));
    }
    let value = output
        .value
        .ok_or("symbol search returned no structured matches")?;
    let cut = value.get("cut").and_then(Value::as_str).unwrap_or_default();
    if ["kept matches", "match collection stopped", "walk stopped"]
        .iter()
        .any(|needle| cut.contains(needle))
    {
        return Err(format!(
            "too many matches for {symbol}: {cut}; narrow the symbol or paths"
        ));
    }
    let notices = (!cut.is_empty())
        .then(|| format!("[symbol search: {cut}]"))
        .into_iter()
        .collect();
    let mut spots = Vec::new();
    for row in value
        .get("matches")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if defined_name(row.get("text").and_then(Value::as_str).unwrap_or_default()).as_deref()
            != Some(name)
        {
            continue;
        }
        let Some(text) = row.get("text").and_then(Value::as_str) else {
            continue;
        };
        let part = |of: Option<char>| of.is_some_and(|of| of.is_alphanumeric() || of == '_');
        // The first alone: `fn parse(parser: Parser)` has the name in its other words too.
        let declared = text.match_indices(name).find(|(at, found)| {
            let (before, after) = (text.get(..*at), text.get(at.saturating_add(found.len())..));
            !part(before.and_then(|before| before.chars().next_back()))
                && !part(after.and_then(|after| after.chars().next()))
        });
        let Some((byte, _)) = declared else {
            continue;
        };
        let col = text
            .get(..byte)
            .map_or(1, |prefix| prefix.chars().count().saturating_add(1));
        let path = row.get("path").and_then(Value::as_str).unwrap_or_default();
        let line = row
            .get("line")
            .and_then(Value::as_u64)
            .and_then(|line| usize::try_from(line).ok())
            .ok_or("a symbol match has no valid line")?;
        spots.push(Spot {
            path: path.to_owned(),
            line,
            col,
        });
    }
    Ok((spots, notices))
}

fn locations(value: &Value, root: &Path, context: &ToolContext) -> Locations {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let values = value.as_array().cloned().unwrap_or_else(|| {
        if value.is_null() {
            Vec::new()
        } else {
            vec![value.clone()]
        }
    });
    let total = values.len();
    let mut result = Locations {
        rows: Vec::new(),
        total,
        hidden: 0,
    };
    let mut texts = BTreeMap::<PathBuf, Option<String>>::new();
    for value in values {
        let Some(uri) = value
            .get("targetUri")
            .or_else(|| value.get("uri"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(abs) = protocol::path_of(uri) else {
            continue;
        };
        let canonical = abs.canonicalize().unwrap_or(abs);
        if !canonical.starts_with(&root) || walled(&context.deny_read, &canonical) {
            result.hidden = result.hidden.saturating_add(1);
            continue;
        }
        let Ok(path) = canonical
            .strip_prefix(&root)
            .map(|path| path.to_string_lossy().into_owned())
        else {
            result.hidden = result.hidden.saturating_add(1);
            continue;
        };
        let range = value
            .get("targetSelectionRange")
            .or_else(|| value.get("range"))
            .and_then(|range| range.get("start"));
        let Some((line, character)) = range.and_then(protocol::position) else {
            continue;
        };
        let line = usize::try_from(line).unwrap_or(usize::MAX);
        if result.rows.len() < ROWS {
            let text = texts.entry(canonical.clone()).or_insert_with(|| {
                let opened = yi_lsp::server::regular(&canonical);
                crate::draft::file_text(&canonical, opened).ok()
            });
            let words = text
                .as_deref()
                .and_then(|text| text.lines().nth(line))
                .unwrap_or_default();
            result.rows.push(Located {
                path,
                line: line.saturating_add(1),
                col: protocol::char_of(words, character).saturating_add(1),
            });
        }
    }
    result
}

fn render(body: &mut String, locations: &Locations, spot: &Spot, operation: &str) {
    for row in &locations.rows {
        body.push_str(&format!("\n  {}:{}:{}", row.path, row.line, row.col));
    }
    if locations.total > locations.rows.len() {
        body.push_str(&format!(
            "\n[{operation}: {} of {} rows, cap {ROWS} — call lsp(operation=\"{operation}\", path={:?}, line={}, col={})]",
            locations.rows.len(),
            locations.total,
            spot.path,
            spot.line,
            spot.col
        ));
    }
    if locations.hidden > 0 {
        body.push_str(&format!(
            "\n[… {} location(s) outside the authorized read scope hidden]",
            locations.hidden
        ));
    }
    if locations.total == 0 {
        body.push_str(" none");
    }
}

fn remember(files: &mut Vec<String>, path: String) {
    if !files.contains(&path) {
        files.push(path);
    }
}

fn slice_of(spot: &Spot, role: &str) -> ContextSlice {
    ContextSlice {
        url: format!(
            "local://{}#L{}-{}",
            spot.path,
            spot.line,
            spot.line.saturating_add(39)
        ),
        symbol: None,
        role: role.to_owned(),
    }
}
