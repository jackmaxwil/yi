use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use yi_types::tool_value::{ContextLayer, ContextSlice, ContextValue};

use crate::hashline::blocks::{INDENT_LEVEL, indent_width};
use crate::process::{OUTPUT_CAP, host_command, run_captured};
use crate::tool::{Tool, ToolContext, ToolKind, ToolOutput, text_output};

#[cfg(test)]
const LAYER_CAP: usize = 4_000;
const DEFAULT_BUDGET: usize = 12_000;
const MIN_BUDGET: usize = 2_000;
const MAX_BUDGET: usize = 64_000;
const MAX_SYMBOLS: usize = 3;
const SLICE_ROWS: usize = 20;
const AFFECTED_FILES: usize = 8;
/// The skeleton footer's longest form, held back from the layer so the footer always fits.
const FOOTER_ROOM: usize = 200;
const SKELETON_FILES: usize = 40;
const SKELETON_LINES: usize = 12;
const SKELETON_SCAN: usize = 2_000;
const HEAT_ROWS: usize = 15;
const HEAT_COMMITS: usize = 200;
const ISSUE_ROWS: usize = 10;
const ISSUES_PATH: &str = ".yi/mining/issues.jsonl";

pub(crate) const SKELETON_EXTS: [&str; 6] = ["rs", "py", "ts", "tsx", "js", "go"];

const DECL_HEADS: [&str; 15] = [
    "pub ",
    "fn ",
    "async ",
    "struct ",
    "enum ",
    "trait ",
    "impl ",
    "type ",
    "const ",
    "static ",
    "mod ",
    "macro_rules!",
    "class ",
    "def ",
    "export ",
];

pub const GATES: [(&str, &str); 6] = [
    ("justfile", "just check"),
    ("Justfile", "just check"),
    ("Makefile", "make"),
    ("Cargo.toml", "cargo test"),
    ("package.json", "npm test"),
    ("pyproject.toml", "pytest"),
];

pub const GUIDE: &str = "Scoped context packet for the working directory or a child partition: task map, symbol neighborhood (callers, callees, uses), task-ranked file skeletons, affected tests, relevant docs, optional inline bodies, gate commands, and partition slices (`local://path#Lstart-end`). Pass `paths` to scope to a crate or folder, `symbols` for multiple symbols, `include` (`bodies`, `tests`, `docs`, `heat`, `issues`) for extra layers, and `budget` for the byte cap. Call `yi.tools.get_context(...)` from the kernel to read `slices`, `tests`, and `docs` directly for child `partition=[...]`.";

/// Invariant: an absent layer is named, never dropped — Err carries the reason.
type LayerBody = Result<String, String>;

/// A packet layer: `None` when the call did not ask for it, so it is neither counted nor read.
struct Layer {
    name: &'static str,
    body: Option<LayerBody>,
    unasked: &'static str,
}

impl Layer {
    fn asked(&self) -> bool {
        self.body.is_some()
    }

    fn shown(&self) -> bool {
        matches!(self.body, Some(Ok(_)))
    }

    fn render(&self, cap: usize) -> String {
        match &self.body {
            Some(Ok(text)) => clamp_to(self.name, text.clone(), cap),
            Some(Err(reason)) => format!("absent: {reason}"),
            None => format!("not asked: {}", self.unasked),
        }
    }
}

struct Query {
    task: Option<String>,
    symbols: Vec<String>,
    dropped_symbols: usize,
    paths: Vec<String>,
    walled_paths: usize,
    include: BTreeSet<String>,
    layer_cap: usize,
    budget: usize,
}

impl Query {
    fn parse(input: &Map<String, Value>, root: &Path, context: &ToolContext) -> Self {
        let task = input
            .get("task")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut symbols = Vec::new();
        if let Some(sym) = input
            .get("symbol")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            symbols.push(sym.to_owned());
        }
        if let Some(list) = input.get("symbols").and_then(Value::as_array) {
            for item in list.iter().filter_map(Value::as_str) {
                let sym = item.trim();
                if !sym.is_empty() && !symbols.iter().any(|existing| existing == sym) {
                    symbols.push(sym.to_owned());
                }
            }
        }
        let dropped_symbols = symbols.len().saturating_sub(MAX_SYMBOLS);
        symbols.truncate(MAX_SYMBOLS);
        let mut paths = Vec::new();
        let mut walled_paths = 0_usize;
        if let Some(list) = input.get("paths").and_then(Value::as_array) {
            for item in list.iter().filter_map(Value::as_str) {
                let rel = normalize_rel(item);
                if rel.is_empty() {
                    continue;
                }
                if crate::ripwire::is_walled(root, &rel, context) {
                    walled_paths = walled_paths.saturating_add(1);
                } else if !paths.iter().any(|existing| existing == &rel) {
                    paths.push(rel);
                }
            }
        }
        let include = input
            .get("include")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let budget = input
            .get("budget")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .map_or(DEFAULT_BUDGET, |n| n.clamp(MIN_BUDGET, MAX_BUDGET));
        let layer_cap = budget / 3;
        Self {
            task,
            symbols,
            dropped_symbols,
            paths,
            walled_paths,
            include,
            layer_cap,
            budget,
        }
    }

    fn focused(&self) -> bool {
        self.task.is_some() || !self.symbols.is_empty() || !self.paths.is_empty()
    }

    fn wants(&self, name: &str) -> bool {
        self.include.contains(name)
    }
}

struct PacketData {
    layers: Vec<Layer>,
    slices: Vec<ContextSlice>,
    tests: Vec<String>,
    docs: Vec<String>,
}

pub struct GetContextTool;

const SCHEMA: &str = r#"{"type":"object","properties":{"task":{"type":"string","description":"Optional task in plain words for the task-map layer and skeleton ranking"},"symbol":{"type":"string","description":"Optional function or type name for the symbol-neighborhood layer"},"symbols":{"type":"array","items":{"type":"string"},"description":"Optional list of function or type names for callers, callees, and uses"},"paths":{"type":"array","items":{"type":"string"},"description":"Optional directories or files to scope the packet to"},"include":{"type":"array","items":{"type":"string"},"description":"Optional extra layers: bodies, tests, docs, heat, issues"},"budget":{"type":"integer","description":"Optional packet byte budget (default 12000, range 2000..64000)"}}}"#;

pub fn schema() -> Value {
    serde_json::from_str(SCHEMA).unwrap_or_default()
}

impl Tool for GetContextTool {
    fn name(&self) -> &str {
        "get_context"
    }

    fn description(&self) -> &str {
        "Scoped context packet for the working directory or a child partition; supports task, symbols, paths, include (bodies/tests/docs/heat/issues), and budget. Guide: read(\"yi://tools/get_context\")."
    }

    fn schema(&self) -> Value {
        schema()
    }

    fn table_schema(&self) -> Value {
        crate::shape_only(&self.schema())
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn execute(&self, input: Map<String, Value>, context: &ToolContext) -> ToolOutput {
        let query = Query::parse(&input, &context.cwd, context);
        let (text, data) = packet(&query, context);
        let mut output = text_output(text);
        output.value = context.program.then(|| {
            let layer = |layer: Layer| {
                let (body, absent) = match layer.body {
                    Some(Ok(text)) => (Some(text), None),
                    Some(Err(why)) => (None, Some(why)),
                    None => (None, Some(format!("not asked: {}", layer.unasked))),
                };
                ContextLayer {
                    name: layer.name.to_owned(),
                    body,
                    absent,
                }
            };
            let value = ContextValue {
                layers: data.layers.into_iter().map(layer).collect(),
                slices: data.slices,
                tests: data.tests,
                docs: data.docs,
            };
            serde_json::to_value(value).unwrap_or(Value::Null)
        });
        output
    }
}

fn packet(query: &Query, context: &ToolContext) -> (String, PacketData) {
    let root = context.cwd.as_path();
    let repo_root = crate::ripwire::root(root);
    let (scope_root, scope_prefix) =
        crate::ripwire::scope_for_ripwire(&repo_root, root, &query.paths);
    let need_heat = !query.focused() || query.wants("heat") || query.task.is_none();
    // The ripwire calls wait on another process, so they run beside git heat.
    let (map, near, heat) = std::thread::scope(|scope| {
        let map = scope.spawn(|| {
            let _span = yi_types::trace::span("context.ripwire");
            query.task.as_deref().map(|task| {
                crate::ripwire::task_map(
                    task,
                    &scope_root,
                    scope_prefix.as_deref(),
                    &query.paths,
                    root,
                    context,
                )
            })
        });
        let near = scope.spawn(|| {
            let _span = yi_types::trace::span("context.ripwire");
            (!query.symbols.is_empty()).then(|| {
                crate::ripwire::neighborhood(
                    &query.symbols,
                    query.dropped_symbols,
                    &repo_root,
                    context,
                )
            })
        });
        let heat = need_heat.then(|| {
            let _span = yi_types::trace::span("context.heat");
            change_heat(context)
        });
        (joined(map), joined(near), heat)
    });
    let (map_body, task_files, task_docs, mut slices) = match map {
        Some(Ok(found)) => (Some(Ok(found.body)), found.files, found.docs, found.slices),
        Some(Err(why)) => (Some(Err(why)), Vec::new(), Vec::new(), Vec::new()),
        None => (None, Vec::new(), Vec::new(), Vec::new()),
    };
    let (near_body, near_files, near_slices) = match near {
        Some(Ok(found)) => (Some(Ok(found.body)), found.files, found.slices),
        Some(Err(why)) => (Some(Err(why)), Vec::new(), Vec::new()),
        None => (None, Vec::new(), Vec::new()),
    };
    slices.extend(near_slices);
    let skeleton = {
        let _span = yi_types::trace::span("context.skeletons");
        skeletons(
            root,
            &query.paths,
            query.walled_paths,
            &task_files,
            &query.symbols,
            heat.as_ref().and_then(|h| h.as_ref().ok()),
            query.layer_cap,
            context,
        )
    };
    let (tests_layer, tests, test_slices) = if query.wants("tests") {
        let mut targets = collect_targets(&task_files, &near_files, &query.paths, root);
        let found = targets.len();
        targets.truncate(AFFECTED_FILES);
        let (mut layer, tests, slices) =
            crate::ripwire::affected_tests(&targets, &repo_root, context);
        if found > AFFECTED_FILES {
            let notice = format!(
                "\n[affected tests: traced from {AFFECTED_FILES} of {found} target files, cap {AFFECTED_FILES} — pass paths=[...] naming the files to trace]"
            );
            match &mut layer {
                Ok(body) | Err(body) => body.push_str(&notice),
            }
        }
        (Some(layer), tests, slices)
    } else {
        (None, Vec::new(), Vec::new())
    };
    slices.extend(test_slices);
    let (docs_layer, docs, doc_slices) = crate::ripwire::relevant_docs(
        &task_docs,
        query.task.as_deref(),
        &repo_root,
        query.wants("docs"),
        context,
    );
    slices.extend(doc_slices);
    let bodies_layer = query.wants("bodies").then(|| {
        crate::ripwire::symbol_bodies(
            query.task.as_deref(),
            &query.symbols,
            &scope_root,
            scope_prefix.as_deref(),
            &repo_root,
            root,
            context,
        )
    });
    dedup_slices(&mut slices);
    let heat_body = if !query.focused() || query.wants("heat") {
        heat.map(git_heat)
    } else {
        None
    };
    let issues_body =
        (root.join(ISSUES_PATH).exists() || query.wants("issues")).then(|| issues(root, context));
    let layers = assemble_layers(
        map_body,
        near_body,
        skeleton,
        heat_body,
        gates(root),
        issues_body,
        tests_layer,
        docs_layer,
        bodies_layer,
        &slices,
    );
    let out = render_packet(&layers, query.layer_cap, query.budget);
    (
        out,
        PacketData {
            layers,
            slices,
            tests,
            docs,
        },
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "packet assembly joins the fixed core layers with optional signal layers"
)]
fn assemble_layers(
    map_body: Option<LayerBody>,
    near_body: Option<LayerBody>,
    skeleton: LayerBody,
    heat_body: Option<LayerBody>,
    gates_body: LayerBody,
    issues_body: Option<LayerBody>,
    tests_layer: Option<LayerBody>,
    docs_layer: Option<LayerBody>,
    bodies_layer: Option<LayerBody>,
    slices: &[ContextSlice],
) -> Vec<Layer> {
    let mut layers = vec![
        Layer {
            name: "task map",
            body: map_body,
            unasked: "pass task=<the change in plain words>",
        },
        Layer {
            name: "symbol neighborhood",
            body: near_body,
            unasked: "pass symbol=<a function or type name>",
        },
        Layer {
            name: "file skeletons",
            body: Some(skeleton),
            unasked: "",
        },
        Layer {
            name: "git change heat",
            body: heat_body,
            unasked: "pass include=[\"heat\"] for repo-wide git churn",
        },
        Layer {
            name: "gate commands",
            body: Some(gates_body),
            unasked: "",
        },
        Layer {
            name: "prior issues",
            body: issues_body,
            unasked: "no .yi/mining/issues.jsonl in the working directory",
        },
    ];
    for (name, body) in [
        ("affected tests", tests_layer),
        ("relevant docs", docs_layer),
        ("symbol bodies", bodies_layer),
    ] {
        if let Some(body) = body {
            layers.push(Layer {
                name,
                body: Some(body),
                unasked: "",
            });
        }
    }
    if !slices.is_empty() {
        layers.push(Layer {
            name: "partition slices",
            body: Some(Ok(render_slices(slices))),
            unasked: "",
        });
    }
    layers
}

fn render_packet(layers: &[Layer], cap: usize, budget: usize) -> String {
    let present = layers.iter().filter(|layer| layer.shown()).count();
    let total = layers.iter().filter(|layer| layer.asked()).count();
    let mut out = String::from("# orientation packet\n");
    if present == total {
        out.push_str("COMPLETE\n");
    } else {
        out.push_str(&format!("PARTIAL - {present} of {total} layers\n"));
    }
    for layer in layers {
        out.push_str(&format!("\n## {}\n", layer.name));
        out.push_str(&layer.render(cap));
        out.push('\n');
    }
    if out.len() <= budget {
        return out;
    }
    let kept = whole_rows(&out, budget);
    format!(
        "{kept}\n[packet: {} of {} bytes, budget {budget}; pass budget up to {MAX_BUDGET} or fewer include layers for the rest]",
        kept.len(),
        out.len()
    )
}

fn joined<T>(
    layer: std::thread::ScopedJoinHandle<'_, Option<Result<T, String>>>,
) -> Option<Result<T, String>> {
    layer
        .join()
        .unwrap_or_else(|_| Some(Err("the layer's thread panicked".to_owned())))
}

#[cfg(test)]
fn clamp(name: &str, body: String) -> String {
    clamp_to(name, body, LAYER_CAP)
}

fn clamp_to(name: &str, body: String, cap: usize) -> String {
    if body.len() <= cap {
        return body;
    }
    let kept = whole_rows(&body, cap);
    format!(
        "{kept}\n[{name}: {} of {} bytes, layer cap {cap} (a third of budget) — pass budget up to {MAX_BUDGET}, or read the layer whole from yi.tools.get_context(...)]",
        kept.len(),
        body.len()
    )
}

pub(crate) fn whole_rows(body: &str, cap: usize) -> &str {
    let end = body.floor_char_boundary(cap);
    let kept = body.get(..end).unwrap_or_default();
    // A cut mid-row reads as a row; the last whole one is where the layer ends.
    kept.rfind('\n')
        .and_then(|row_end| kept.get(..row_end))
        .unwrap_or(kept)
}

fn normalize_rel(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches("./").trim_end_matches('/');
    trimmed.to_owned()
}

fn collect_targets(
    task_files: &[String],
    near_files: &[String],
    paths: &[String],
    cwd: &Path,
) -> Vec<String> {
    let mut targets: Vec<String> = Vec::new();
    let files = paths.iter().filter(|path| cwd.join(path).is_file());
    for file in task_files.iter().chain(near_files).chain(files) {
        if !targets.contains(file) {
            targets.push(file.clone());
        }
    }
    targets
}

fn parse_range_url(url: &str) -> Option<(String, u64, u64)> {
    let url: yi_types::url::Url = url.parse().ok()?;
    let range = url.fragment()?;
    (url.scheme() == &yi_types::url::Scheme::Local).then(|| {
        (
            url.path().to_owned(),
            u64::from(range.start().get()),
            u64::from(range.end().get()),
        )
    })
}
type SliceWindow = (u64, u64, Option<String>, String);

fn dedup_slices(slices: &mut Vec<ContextSlice>) {
    let mut file_order: Vec<String> = Vec::new();
    let mut ranged: BTreeMap<String, Vec<SliceWindow>> = BTreeMap::new();
    let mut plain: Vec<ContextSlice> = Vec::new();
    let mut seen_plain = BTreeSet::new();
    for slice in slices.drain(..) {
        if let Some((key, start, end)) = parse_range_url(&slice.url) {
            if !ranged.contains_key(&key) {
                file_order.push(key.clone());
            }
            ranged
                .entry(key)
                .or_default()
                .push((start, end, slice.symbol, slice.role));
        } else if seen_plain.insert(slice.url.clone()) {
            plain.push(slice);
        }
    }
    for path in file_order {
        let Some(mut windows) = ranged.remove(&path) else {
            continue;
        };
        windows.sort_by_key(|(start, end, _, _)| (*start, *end));
        let mut merged: Vec<SliceWindow> = Vec::new();
        for (start, end, symbol, role) in windows {
            if let Some(last) = merged.last_mut()
                && start <= last.1.saturating_add(1)
            {
                last.1 = last.1.max(end);
                if last.2.is_none() {
                    last.2 = symbol;
                }
            } else {
                merged.push((start, end, symbol, role));
            }
        }
        for (start, end, symbol, role) in merged {
            slices.push(ContextSlice {
                url: format!("local://{path}#L{start}-{end}"),
                symbol,
                role,
            });
        }
    }
    slices.extend(plain);
}
fn render_slices(slices: &[ContextSlice]) -> String {
    let mut rows: Vec<String> = slices
        .iter()
        .take(SLICE_ROWS)
        .map(|slice| match &slice.symbol {
            Some(sym) => format!("{}  ({} {})", slice.url, slice.role, sym),
            None => format!("{}  ({})", slice.url, slice.role),
        })
        .collect();
    if slices.len() > SLICE_ROWS {
        rows.push(format!(
            "[partition slices: {SLICE_ROWS} of {} URLs, cap {SLICE_ROWS} — yi.tools.get_context(...)[\"slices\"] holds all]",
            slices.len()
        ));
    }
    rows.join("\n")
}

pub(crate) fn is_skeleton_source(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| SKELETON_EXTS.contains(&ext))
}

#[expect(
    clippy::too_many_arguments,
    reason = "skeleton ranking joins scope, task hits, symbols, heat, and budget"
)]
fn skeletons(
    root: &Path,
    paths: &[String],
    walled_paths: usize,
    task_files: &[String],
    symbols: &[String],
    heat: Option<&Heat>,
    layer_cap: usize,
    context: &ToolContext,
) -> LayerBody {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut unscanned = false;
    let mut wall_notices = Vec::new();
    if paths.is_empty() {
        let walled = crate::builtins::walk_files(root, &context.deny_read, &mut |path| {
            let interesting = is_skeleton_source(path);
            unscanned = interesting && files.len() == SKELETON_SCAN;
            if interesting && !unscanned {
                files.push(path.to_path_buf());
            }
            !unscanned
        });
        wall_notices.extend(walled.notices());
    } else {
        for rel in paths {
            let target = root.join(rel);
            if target.is_file() {
                if !files.contains(&target) {
                    files.push(target);
                }
            } else if target.is_dir() {
                let walled =
                    crate::builtins::walk_files(&target, &context.deny_read, &mut |path| {
                        let interesting = is_skeleton_source(path);
                        unscanned = interesting && files.len() == SKELETON_SCAN;
                        if interesting && !unscanned && !files.contains(&path.to_path_buf()) {
                            files.push(path.to_path_buf());
                        }
                        !unscanned
                    });
                wall_notices.extend(walled.notices());
            } else {
                wall_notices.push(format!("[paths: {rel} not found, skipped]\n"));
            }
        }
    }
    if walled_paths > 0 {
        wall_notices.push(format!("[… {walled_paths} walled path(s) hidden]\n"));
    }
    if files.is_empty() {
        let rows = ["no source files under the working directory".to_owned()];
        return Err(rows
            .into_iter()
            .chain(wall_notices)
            .collect::<Vec<_>>()
            .join("\n"));
    }
    let gate = context.read_gate();
    // Incident: name order spent the whole layer on the alphabetically first
    // crate, so a task's or symbol's own file was never shown.
    let mut ranked: Vec<(usize, u8, usize, String)> = files
        .iter()
        .map(|path| {
            let name = path
                .strip_prefix(root)
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned();
            let task_rank = task_files
                .iter()
                .position(|hit| hit == &name)
                .map_or(0, |index| task_files.len().saturating_sub(index));
            // ponytail: heat keys are repo-root relative, so from a subdirectory
            // cwd nothing matches; the order line then reports 0 with heat.
            let hot = heat.and_then(|heat| heat.counts.get(&name)).copied();
            (
                task_rank,
                symbol_rank(path, symbols, &gate, context),
                hot.unwrap_or(0),
                name,
            )
        })
        .collect();
    ranked.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then(right.1.cmp(&left.1))
            .then(right.2.cmp(&left.2))
            .then_with(|| left.3.cmp(&right.3))
    });
    let total = ranked.len();
    let mut out = order_line(&ranked, symbols);
    let mut shown = 0_usize;
    let mut cap = format!("the {SKELETON_FILES}-file cap");
    for (_, _, _, name) in ranked.iter().take(SKELETON_FILES) {
        let mut block = format!("{name}\n");
        let text = (gate.open(&root.join(name), &context.deny_read))
            .and_then(std::io::read_to_string)
            .unwrap_or_default();
        for line in skeleton(&text, SKELETON_LINES).0 {
            block.push_str(&format!("  {line}\n"));
        }
        // Whole files only: the layer clamp cuts from the end, and this footer is what it cut.
        if out.len().saturating_add(block.len()) > layer_cap.saturating_sub(FOOTER_ROOM) {
            cap = format!("the {layer_cap}-byte layer budget");
            break;
        }
        out.push_str(&block);
        shown = shown.saturating_add(1);
    }
    if shown < total {
        let scan = format!("scan stopped at SKELETON_SCAN {SKELETON_SCAN}; ");
        let (more, scan) = if unscanned {
            ("+", scan)
        } else {
            ("", String::new())
        };
        out.push_str(&format!(
            "[skeletons truncated: {shown} of {total}{more} files at {cap}; {scan}\
             read a directory for its skeletons, or pass paths/symbol to scope]\n"
        ));
    }
    for notice in wall_notices {
        out.push_str(&notice);
    }
    Ok(out.trim_end().to_owned())
}

/// 2 defines a requested symbol, 1 only mentions it, 0 neither or no symbol given.
fn symbol_rank(
    path: &Path,
    symbols: &[String],
    gate: &yi_permission::ReadGate,
    context: &ToolContext,
) -> u8 {
    if symbols.is_empty() {
        return 0;
    }
    let opened = gate.open(path, &context.deny_read);
    let Ok(text) = opened.and_then(std::io::read_to_string) else {
        return 0;
    };
    let mut best = 0_u8;
    for symbol in symbols {
        if text
            .lines()
            .any(|line| is_decl(line) && line.contains(symbol.as_str()))
        {
            return 2;
        }
        if text.contains(symbol.as_str()) {
            best = best.max(1);
        }
    }
    best
}

/// Invariant: printed first, because the layer clamp cuts from the end.
fn order_line(ranked: &[(usize, u8, usize, String)], symbols: &[String]) -> String {
    let count = |keep: fn(&(usize, u8, usize, String)) -> bool| {
        ranked.iter().filter(|row| keep(row)).count()
    };
    let task_hits = count(|row| row.0 > 0);
    let hot = count(|row| row.2 > 0);
    let mut parts = Vec::new();
    if task_hits > 0 {
        parts.push(format!("{task_hits} from task map"));
    }
    match symbols {
        [symbol] => {
            parts.push(format!(
                "{} defining `{symbol}`, {} mentioning it",
                count(|row| row.1 == 2),
                count(|row| row.1 == 1),
            ));
        }
        many if !many.is_empty() => {
            parts.push(format!(
                "{} defining symbols, {} mentioning them",
                count(|row| row.1 == 2),
                count(|row| row.1 == 1),
            ));
        }
        _ => {}
    }
    parts.push(format!("{hot} with change heat"));
    parts.push("then name".to_owned());
    format!("[order: {}]\n", parts.join(", "))
}

/// Visibility, export and storage words that may open a declaration before its keyword.
const DECL_PREFIXES: &str =
    "pub crate super export default async unsafe extern static inline public private protected";
/// Words that introduce a named declaration; `const fn` and `static mut` chain two.
const DECL_KEYWORDS: &str = "fn struct enum union trait type const mut mod class def function \
    func interface typedef";
/// Words that open a statement, never a C `type name(` declaration.
const STATEMENT_HEADS: &str = "let var return await yield throw new if while for assert";

fn in_word_list(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|entry| entry == word)
}

fn identifiers(text: &str) -> Vec<&str> {
    text.split(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .filter(|word| !word.is_empty())
        .collect()
}

/// The word after a declaration's keyword (a Go method's, past its receiver), past visibility
/// and storage words, or in C the word before the `(` of an unindented `type name(`.
pub(crate) fn defined_name(line: &str) -> Option<String> {
    let indented = line.starts_with(char::is_whitespace);
    let trimmed = line.trim_start();
    (trimmed.starts_with(|first: char| first.is_ascii_alphabetic())).then_some(())?;
    let method = (trimmed.strip_prefix("func (")).and_then(|rest| rest.split_once(')'));
    let trimmed = method.map_or_else(|| trimmed.to_owned(), |(_, name)| format!("func{name}"));
    let prefixed = |word: &&str| in_word_list(DECL_PREFIXES, word);
    let all = identifiers(&trimmed);
    let mut rest = all.iter().copied().skip_while(prefixed).peekable();
    let head = *rest.peek()?;
    if in_word_list(DECL_KEYWORDS, head) {
        return rest
            .find(|word| !in_word_list(DECL_KEYWORDS, word))
            .map(str::to_owned);
    }
    let (text, _) = trimmed.split_once('(')?;
    let before: Vec<&str> = identifiers(text).into_iter().skip_while(prefixed).collect();
    let typed = !indented
        && before.len() >= 2
        && !text.contains(['.', '='])
        && !in_word_list(STATEMENT_HEADS, head);
    typed
        .then(|| before.last().map(|word| (*word).to_owned()))
        .flatten()
}

pub(crate) fn decl_head(line: &str) -> String {
    line.trim_end().trim_end_matches('{').trim_end().to_owned()
}

/// A definition line at any indentation: a method inside an impl or a class counts.
pub(crate) fn is_decl(line: &str) -> bool {
    let trimmed = line.trim_start();
    DECL_HEADS.iter().any(|head| trimmed.starts_with(head))
}

fn is_private_const(head: &str) -> bool {
    let trimmed = head.trim_start();
    trimmed.starts_with("const ") || trimmed.starts_with("static ")
}

pub(crate) fn skeleton(text: &str, cap: usize) -> (Vec<String>, usize) {
    let mut heads: Vec<String> = text
        .lines()
        .filter(|line| indent_width(line) <= INDENT_LEVEL && is_decl(line))
        .map(decl_head)
        .collect();
    let total = heads.len();
    if total > cap {
        let (mut primary, secondary): (Vec<String>, Vec<String>) =
            heads.into_iter().partition(|h| !is_private_const(h));
        primary.extend(secondary);
        primary.truncate(cap);
        primary.push(format!(
            "[{cap} of {total} heads, cap {cap} per file — grep def=true for all]"
        ));
        heads = primary;
    }
    (heads, total)
}

struct Heat {
    counts: BTreeMap<String, usize>,
    truncated: bool,
}

fn change_heat(context: &ToolContext) -> Result<Heat, String> {
    let mut spawn = host_command("git", &context.cwd).map_err(|error| error.to_string())?;
    spawn
        .arg("-C")
        .arg(&context.cwd)
        .arg("log")
        .arg("--no-merges")
        .arg(format!("-{HEAT_COMMITS}"))
        .arg("--format=")
        .arg("--name-only");
    let capture = run_captured(spawn, None, &context.cancelled, OUTPUT_CAP)
        .map_err(|error| format!("git not runnable: {error}"))?;
    if capture.exit_code != Some(0) {
        return Err(format!(
            "git log exited {:?}: {}",
            capture.exit_code,
            capture.stderr.lines().next().unwrap_or_default()
        ));
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for line in capture.stdout.lines().filter(|line| !line.is_empty()) {
        let count = counts.entry(line.to_owned()).or_default();
        *count = count.saturating_add(1);
    }
    if counts.is_empty() {
        return Err("git log named no changed files".to_owned());
    }
    Ok(Heat {
        counts,
        truncated: capture.truncated,
    })
}

fn git_heat(heat: Result<Heat, String>) -> LayerBody {
    let heat = heat?;
    let total = heat.counts.len();
    // A tie on count would otherwise order by hash-map chance; the packet is
    // compared byte for byte across runs.
    let mut rows: Vec<(usize, &str)> = heat.counts.iter().map(|(p, c)| (*c, p.as_str())).collect();
    rows.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(right.1)));
    let mut out = String::new();
    for (count, path) in rows.iter().take(HEAT_ROWS) {
        out.push_str(&format!("{count:>4}  {path}\n"));
    }
    if total > HEAT_ROWS {
        out.push_str(&format!("[heat truncated: {HEAT_ROWS} of {total} paths]\n"));
    }
    if heat.truncated {
        out.push_str("[git log output was capped before counting]\n");
    }
    Ok(out.trim_end().to_owned())
}

fn gates(root: &Path) -> LayerBody {
    let mut found: Vec<&(&str, &str)> = GATES
        .iter()
        .filter(|(file, _)| root.join(file).exists())
        .collect();
    found.dedup_by_key(|(_, gate)| *gate);
    let lines: Vec<String> = found
        .iter()
        .map(|(file, gate)| format!("{gate}  ({file})"))
        .collect();
    if lines.is_empty() {
        return Err("no gate manifest in the working directory".to_owned());
    }
    Ok(lines.join("\n"))
}

fn issues(root: &Path, context: &ToolContext) -> LayerBody {
    let path = root.join(ISSUES_PATH);
    if crate::builtins::walled(&context.deny_read, &path) {
        return Err(format!("{ISSUES_PATH} is denied to this agent"));
    }
    let text = (context.read(&path))
        .and_then(|bytes| String::from_utf8(bytes).map_err(std::io::Error::other))
        .map_err(|error| format!("{ISSUES_PATH} unreadable: {error}"))?;
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let total = lines.len();
    let tail = lines.split_at(total.saturating_sub(ISSUE_ROWS)).1;
    let mut out = String::new();
    let mut unparsed = 0usize;
    for line in tail {
        match issue_row(line) {
            Some(row) => out.push_str(&format!("{row}\n")),
            None => unparsed = unparsed.saturating_add(1),
        }
    }
    if out.is_empty() {
        return Err(format!("{ISSUES_PATH} has no fingerprinted rows"));
    }
    if total > tail.len() {
        out.push_str(&format!(
            "[issues truncated: last {} of {total} rows]\n",
            tail.len()
        ));
    }
    if unparsed > 0 {
        out.push_str(&format!("[{unparsed} rows unparsed]\n"));
    }
    Ok(out.trim_end().to_owned())
}

fn issue_row(line: &str) -> Option<String> {
    let value: Value = serde_json::from_str(line).ok()?;
    let fingerprint = value.get("fingerprint")?.as_str()?;
    let text = ["title", "text", "summary"]
        .iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str))
        .unwrap_or("(no text)");
    Some(format!("{fingerprint}  {text}"))
}
#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::skeleton;

    fn real(path: &str) -> Result<String, Box<dyn Error>> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        Ok(std::fs::read_to_string(root.join(path))?)
    }

    #[test]
    fn a_clamped_layer_ends_on_a_whole_row() {
        let clamped = super::clamp("heat", "abcdef\n".repeat(1_000));
        let (kept, marker) = clamped.rsplit_once('\n').unwrap_or_default();
        assert!(
            marker.starts_with("[heat: 3996 of 7000 bytes, layer cap 4000"),
            "{marker}"
        );
        assert!(kept.lines().all(|row| row == "abcdef"), "{kept}");
    }

    #[test]
    fn impl_methods_and_class_defs_reach_the_skeleton() -> Result<(), Box<dyn Error>> {
        let rust = real("src/hashline/tool.rs")?;
        let (heads, _) = skeleton(&rust, usize::MAX);
        assert!(
            heads.iter().any(|head| head.starts_with("impl Tool for")),
            "the impl itself: {heads:?}"
        );
        assert!(
            heads
                .iter()
                .any(|head| head.trim_start().starts_with("fn execute(")),
            "a method one level in: {heads:?}"
        );
        let python = real("../../python/yi_runtime/src/rlm/__init__.py")?;
        let (heads, _) = skeleton(&python, usize::MAX);
        assert!(
            heads
                .iter()
                .any(|head| head.starts_with("class Reply(dict)")),
            "{heads:?}"
        );
        assert!(
            heads
                .iter()
                .any(|head| head.trim_start().starts_with("def _misuse(self, how: str)")),
            "a class method one level in: {heads:?}"
        );
        Ok(())
    }

    #[test]
    fn a_nested_definition_and_a_second_indent_level_stay_out() {
        let text = "impl Outer {\n    fn kept() {\n        fn hidden() {}\n    }\n}\n";
        let (heads, total) = skeleton(text, usize::MAX);
        assert_eq!(total, 2, "{heads:?}");
        assert!(heads.iter().any(|head| head.trim_start() == "fn kept()"));
        assert!(!heads.iter().any(|head| head.contains("hidden")));
        // A tab is one level (four columns), eight spaces are two.
        let (heads, _) = skeleton("\tdef tabbed(self):\n        def deep(self):\n", 8);
        assert_eq!(heads, vec!["\tdef tabbed(self):".to_owned()]);
    }

    #[test]
    fn the_head_cap_row_still_names_kept_over_total() {
        let text: String = (0..5).map(|n| format!("    fn m{n}() {{}}\n")).collect();
        let (heads, total) = skeleton(&text, 3);
        assert_eq!(total, 5);
        assert_eq!(heads.len(), 4);
        assert_eq!(
            heads.last().map(String::as_str),
            Some("[3 of 5 heads, cap 3 per file — grep def=true for all]")
        );
    }
}
