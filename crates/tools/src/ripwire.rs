//! Every `ripwire` spawn. Ripwire indexes the tree it is pointed at, so each runs at the repository's top.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::Duration;

use serde_json::Value;
use yi_types::tool_value::ContextSlice;

use crate::process::{CommandCapture, OUTPUT_CAP, command, run_captured};
use crate::tool::{CancelFlag, ToolContext};

const MAX_SYMBOLS: usize = 3;
const NEAR_ROWS: usize = 20;
const TEST_ROWS: usize = 15;
const DOC_ROWS: usize = 10;
const SLICE_SPAN: u64 = 40;

pub(crate) struct TaskMap {
    pub(crate) body: String,
    pub(crate) files: Vec<String>,
    pub(crate) docs: Vec<String>,
    pub(crate) slices: Vec<ContextSlice>,
}

pub(crate) struct Near {
    pub(crate) body: String,
    pub(crate) files: Vec<String>,
    pub(crate) slices: Vec<ContextSlice>,
}

pub fn installed() -> bool {
    match (
        crate::plugin::home(),
        crate::plugin::Plugin::named("ripwire"),
    ) {
        (Some(home), Some(ripwire)) => ripwire.found(&home).is_some(),
        _ => crate::syntax::on_path("ripwire").is_some(),
    }
}

pub(crate) fn root(cwd: &Path) -> PathBuf {
    crate::process::git_root(cwd).unwrap_or_else(|| cwd.to_path_buf())
}

/// Incident: a first get_context on a cold repository asked its three layers at once and each built
/// the same index; until one call on a repository has answered, the others wait for it.
static WARM: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
static COLD: Mutex<()> = Mutex::new(());

fn turn(root: &Path, cancelled: &CancelFlag) -> Result<Option<MutexGuard<'static, ()>>, String> {
    let warm = || (WARM.lock()).is_ok_and(|tops| tops.contains(root));
    while !warm() {
        match COLD.try_lock() {
            Ok(guard) if !warm() && !cancelled() => return Ok(Some(guard)),
            _ if cancelled() => return Err("cancelled".to_owned()),
            Ok(_) | Err(TryLockError::Poisoned(_)) => return Ok(None),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(25)),
        }
    }
    Ok(None)
}

pub(crate) fn json(root: &Path, args: &[&str], cancelled: &CancelFlag) -> Result<Value, String> {
    let mut args = args.to_vec();
    args.push("--json");
    let capture = run(root, &args, cancelled)?;
    serde_json::from_str(&capture.stdout).map_err(|_| {
        format!(
            "ripwire {} answered something other than JSON",
            args.join(" ")
        )
    })
}

pub(crate) fn xml(root: &Path, args: &[&str], cancelled: &CancelFlag) -> Result<String, String> {
    let mut args = args.to_vec();
    args.push("--legend=compact");
    let capture = run(root, &args, cancelled)?;
    Ok(uncommented(&capture.stdout))
}

/// Incident: ripwire's legend comment spells its own rows (`<c n= p=>`), which read as hits.
pub(crate) fn uncommented(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some((kept, tail)) = rest.split_once("<!--") {
        out.push_str(kept);
        rest = tail.split_once("-->").map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
}

pub(crate) fn tags<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("<{name} ");
    xml.match_indices(open.as_str())
        .filter_map(|(at, _)| {
            let rest = xml.get(at.saturating_add(open.len())..)?;
            rest.find('>').and_then(|end| rest.get(..end))
        })
        .collect()
}

pub(crate) fn attr(element: &str, key: &str) -> String {
    let needle = format!(" {key}=\"");
    let padded = format!(" {element}");
    padded
        .find(&needle)
        .and_then(|at| padded.get(at.saturating_add(needle.len())..))
        .and_then(|rest| rest.split_once('"'))
        .map_or_else(
            || "?".to_owned(),
            |(value, _)| {
                value
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&amp;", "&")
            },
        )
}

fn run(root: &Path, args: &[&str], cancelled: &CancelFlag) -> Result<CommandCapture, String> {
    let turn = turn(root, cancelled)?;
    let capture = spawn(root, args, cancelled, OUTPUT_CAP)
        .map_err(|error| format!("ripwire binary not runnable: {error}"))?;
    if !capture.cancelled
        && let Ok(mut tops) = WARM.lock()
    {
        tops.insert(root.to_path_buf());
    }
    drop(turn);
    if capture.exit_code != Some(0) {
        return Err(format!(
            "ripwire {} exited {:?}: {}",
            args.join(" "),
            capture.exit_code,
            capture.stderr.trim_end()
        ));
    }
    Ok(capture)
}

fn spawn(
    root: &Path,
    args: &[&str],
    cancelled: &CancelFlag,
    cap: usize,
) -> Result<CommandCapture, String> {
    let mut ripwire = command("ripwire");
    ripwire.arg(".").args(args).current_dir(root);
    run_captured(ripwire, None, cancelled, cap)
}

pub(crate) fn is_walled(root: &Path, rel: &str, context: &ToolContext) -> bool {
    !context.deny_read.is_empty() && crate::builtins::walled(&context.deny_read, &root.join(rel))
}

fn in_scope(rel: &str, paths: &[String]) -> bool {
    paths.is_empty()
        || paths.iter().any(|scope| {
            rel == scope
                || rel
                    .strip_prefix(scope.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
}

pub(crate) fn scope_for_ripwire(
    repo_root: &Path,
    cwd: &Path,
    paths: &[String],
) -> (PathBuf, Option<String>) {
    if let [single] = paths {
        let candidate = cwd.join(single);
        if candidate.is_dir() {
            return (candidate, Some(format!("{single}/")));
        }
    }
    (repo_root.to_path_buf(), None)
}

fn qualify(path: &str, prefix: Option<&str>) -> String {
    let clean = path.trim_start_matches("./");
    match prefix {
        Some(prefix) if !clean.starts_with(prefix) => format!("{prefix}{clean}"),
        _ => clean.to_owned(),
    }
}

fn line_slice(path: &str, line: &str, symbol: Option<String>, role: &str) -> ContextSlice {
    let url = match line.parse::<u64>() {
        Ok(start) if start > 0 => format!(
            "local://{path}#L{start}-{}",
            start.saturating_add(SLICE_SPAN.saturating_sub(1))
        ),
        _ => format!("local://{path}"),
    };
    ContextSlice {
        url,
        symbol,
        role: role.to_owned(),
    }
}

fn split_path_line(at: &str) -> (&str, &str) {
    match at.rsplit_once(':') {
        Some((path, line)) if line.chars().all(|c| c.is_ascii_digit()) && !line.is_empty() => {
            (path, line)
        }
        _ => (at, ""),
    }
}

/// Incident: a path-qualified name missed; ripwire takes `name` or `Type::name`.
fn bare(symbol: &str) -> String {
    let mut parts = symbol.rsplit("::");
    let name = parts.next().unwrap_or(symbol);
    match parts.next() {
        Some(owner) if owner.starts_with(char::is_uppercase) => format!("{owner}::{name}"),
        _ => name.to_owned(),
    }
}

fn field(row: &Value, key: &str) -> String {
    match row.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => "?".to_owned(),
    }
}

pub(crate) fn task_map(
    task: &str,
    scope_root: &Path,
    prefix: Option<&str>,
    paths: &[String],
    cwd: &Path,
    context: &ToolContext,
) -> Result<TaskMap, String> {
    let base = if prefix.is_some() { cwd } else { scope_root };
    let answer = json(scope_root, &[&format!("--for={task}")], &context.cancelled)?;
    let rows = answer.get("sigs").and_then(Value::as_array);
    let mut out = vec![format!(
        "ripwire confidence {} (margin {}%)",
        field(&answer, "confidence"),
        field(&answer, "margin_pct")
    )];
    let mut files = Vec::new();
    let mut slices = Vec::new();
    let mut walled_hidden = 0_usize;
    let mut scope_hidden = 0_usize;
    for row in rows.into_iter().flatten() {
        let raw_path = field(row, "p");
        let path = qualify(&raw_path, prefix);
        if is_walled(base, &path, context) {
            walled_hidden = walled_hidden.saturating_add(1);
            continue;
        }
        if prefix.is_none() && !in_scope(&path, paths) {
            scope_hidden = scope_hidden.saturating_add(1);
            continue;
        }
        let line = field(row, "l");
        let sig = field(row, "sig");
        let sym = row.get("n").and_then(Value::as_str).map(str::to_owned);
        out.push(format!("{path}:{line}  {sig}"));
        if !files.iter().any(|existing| existing == &path) {
            files.push(path.clone());
        }
        slices.push(line_slice(&path, &line, sym, "definition"));
    }
    let mut docs = Vec::new();
    if let Some(mentions) = answer.get("doc_mentions").and_then(Value::as_array) {
        for item in mentions {
            let doc = item
                .as_str()
                .or_else(|| item.get("p").and_then(Value::as_str))
                .or_else(|| item.get("path").and_then(Value::as_str));
            let Some(doc) = doc else { continue };
            let doc = qualify(doc, prefix);
            if is_walled(base, &doc, context) {
                walled_hidden = walled_hidden.saturating_add(1);
                continue;
            }
            if !docs.iter().any(|existing| existing == &doc) {
                docs.push(doc);
            }
        }
    }
    if scope_hidden > 0 {
        out.push(format!(
            "[task map: {scope_hidden} hit(s) outside requested paths omitted]"
        ));
    }
    if walled_hidden > 0 {
        out.push(format!("[… {walled_hidden} walled path(s) hidden]"));
    }
    if let Some(floor) = answer.get("relevance_floor").and_then(Value::as_str) {
        let floor = floor.trim().trim_start_matches('[').trim_end_matches(']');
        out.push(format!("[task map — {floor}]"));
    }
    if answer.get("capped").and_then(Value::as_bool) == Some(true) {
        let spent = answer
            .get("est_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(4_000);
        out.push(format!(
            "[task map: {} of {} signatures, cut at ripwire's byte budget — bash: ripwire . --for={} --json --token-budget={}]",
            field(&answer, "sigs_shown"),
            field(&answer, "sigs_total"),
            crate::process::quoted(task),
            spent.saturating_mul(2).div_ceil(1_000).saturating_mul(1_000),
        ));
    }
    Ok(TaskMap {
        body: out.join("\n"),
        files,
        docs,
        slices,
    })
}

pub(crate) fn neighborhood(
    symbols: &[String],
    dropped_symbols: usize,
    repo_root: &Path,
    context: &ToolContext,
) -> Result<Near, String> {
    let mut sections = Vec::new();
    let mut files = Vec::new();
    let mut slices = Vec::new();
    for raw in symbols {
        let one = neighborhood_one(raw, repo_root, context)?;
        sections.push(one.body);
        for file in one.files {
            if !files.iter().any(|existing| existing == &file) {
                files.push(file);
            }
        }
        slices.extend(one.slices);
    }
    if dropped_symbols > 0 {
        sections.push(format!(
            "[symbols: {} of {} shown, cap {MAX_SYMBOLS} — pass the rest in a follow-up call]",
            symbols.len(),
            symbols.len().saturating_add(dropped_symbols)
        ));
    }
    Ok(Near {
        body: sections.join("\n\n"),
        files,
        slices,
    })
}

fn neighborhood_one(symbol: &str, repo_root: &Path, context: &ToolContext) -> Result<Near, String> {
    let symbol = bare(symbol);
    let ask = |verb: &str| -> Result<(String, bool, Vec<String>, Vec<ContextSlice>), String> {
        let flag = format!("--{verb}={symbol}");
        let answer = json(repo_root, &[&flag], &context.cancelled)?;
        let rows: &[Value] = match answer.get(verb) {
            Some(Value::Array(rows)) => rows,
            _ => return Err(format!("the answer named no {verb} rows")),
        };
        let count = field(&answer, "count");
        let mut out = vec![format!(
            "{verb} of {symbol}: {count}, matched by name: a row can be a same-named function elsewhere, and calls ripwire could not resolve are missing"
        )];
        let mut kept_files = Vec::new();
        let mut kept_slices = Vec::new();
        let mut walled_hidden = 0_usize;
        let mut shown = 0_usize;
        for row in rows {
            let at = field(row, "p");
            let (path, line) = split_path_line(&at);
            if is_walled(repo_root, path, context) {
                walled_hidden = walled_hidden.saturating_add(1);
                continue;
            }
            if shown < NEAR_ROWS {
                let name = field(row, "n");
                out.push(format!("  {name} {at}"));
                shown = shown.saturating_add(1);
                if !kept_files.iter().any(|f| f == path) {
                    kept_files.push(path.to_owned());
                }
                kept_slices.push(line_slice(
                    path,
                    line,
                    Some(name),
                    verb.trim_end_matches('s'),
                ));
            }
        }
        if rows.len() > NEAR_ROWS {
            out.push(format!(
                "[{verb}: {NEAR_ROWS} of {count} rows, cap {NEAR_ROWS} — bash: ripwire . --{verb}={} --json --limit={count}]",
                crate::process::quoted(&symbol)
            ));
        }
        if walled_hidden > 0 {
            out.push(format!("[… {walled_hidden} walled path(s) hidden]"));
        }
        Ok((out.join("\n"), rows.is_empty(), kept_files, kept_slices))
    };
    let (callers, callees, uses) = std::thread::scope(|scope| {
        let callees = scope.spawn(|| ask("callees"));
        let uses = scope.spawn(|| uses_of(&symbol, repo_root, context));
        let callers = ask("callers");
        let panicked = |_| Err("the layer's thread panicked".to_owned());
        (
            callers,
            callees.join().unwrap_or_else(panicked),
            uses.join().unwrap_or_else(|_| {
                Some((
                    format!("uses of {symbol}: absent: the layer's thread panicked"),
                    false,
                    vec![],
                    vec![],
                ))
            }),
        )
    });
    let (
        (callers, no_callers, mut files, mut slices),
        (callees, no_callees, callee_files, callee_slices),
    ) = (callers?, callees?);
    for file in callee_files {
        if !files.iter().any(|existing| existing == &file) {
            files.push(file);
        }
    }
    slices.extend(callee_slices);
    let mut out = format!("{callers}\n{callees}");
    let has_uses = if let Some((uses_text, found, use_files, use_slices)) = uses {
        out.push('\n');
        out.push_str(&uses_text);
        for file in use_files {
            if !files.iter().any(|existing| existing == &file) {
                files.push(file);
            }
        }
        slices.extend(use_slices);
        found
    } else {
        false
    };
    if no_callers && no_callees && !has_uses {
        out.push_str(&format!(
            "\n[{symbol}: no call or use found; grep -rn {} to verify]",
            crate::process::quoted(&symbol)
        ));
    }
    Ok(Near {
        body: out,
        files,
        slices,
    })
}

/// The bool is whether a use was found: an absent answer proves none.
fn uses_of(
    symbol: &str,
    repo_root: &Path,
    context: &ToolContext,
) -> Option<(String, bool, Vec<String>, Vec<ContextSlice>)> {
    let flag = format!("--uses={symbol}");
    let text = match xml(repo_root, &[&flag], &context.cancelled) {
        Ok(text) => text,
        Err(why) => {
            return Some((
                format!("uses of {symbol}: absent: {why}"),
                false,
                vec![],
                vec![],
            ));
        }
    };
    let hits = tags(&text, "u");
    if hits.is_empty() {
        return None;
    }
    let mut out = vec![format!("uses of {symbol}: {}", hits.len())];
    let mut kept_files = Vec::new();
    let mut kept_slices = Vec::new();
    let mut walled_hidden = 0_usize;
    let mut shown = 0_usize;
    for hit in &hits {
        let at = attr(hit, "p");
        let role = attr(hit, "role");
        let (path, line) = split_path_line(&at);
        if is_walled(repo_root, path, context) {
            walled_hidden = walled_hidden.saturating_add(1);
            continue;
        }
        if shown < NEAR_ROWS {
            out.push(format!("  [{role}] {at}"));
            shown = shown.saturating_add(1);
            if !kept_files.iter().any(|f| f == path) {
                kept_files.push(path.to_owned());
            }
            kept_slices.push(line_slice(path, line, Some(symbol.to_owned()), "use"));
        }
    }
    if hits.len() > NEAR_ROWS {
        out.push(format!(
            "[uses: {NEAR_ROWS} of {} rows, cap {NEAR_ROWS} — bash: ripwire . --uses={} --limit={}]",
            hits.len(),
            crate::process::quoted(symbol),
            hits.len()
        ));
    }
    if walled_hidden > 0 {
        out.push(format!("[… {walled_hidden} walled path(s) hidden]"));
    }
    Some((out.join("\n"), true, kept_files, kept_slices))
}

pub(crate) fn affected_tests(
    targets: &[String],
    repo_root: &Path,
    context: &ToolContext,
) -> (Result<String, String>, Vec<String>, Vec<ContextSlice>) {
    if targets.is_empty() {
        return (
            Err("no target files to trace affected tests from".to_owned()),
            Vec::new(),
            Vec::new(),
        );
    }
    let flag = format!("--affected={}", targets.join(","));
    let text = match xml(repo_root, &[&flag], &context.cancelled) {
        Ok(text) => text,
        Err(reason) => return (Err(reason), Vec::new(), Vec::new()),
    };
    let hits = tags(&text, "test");
    let mut tests = Vec::new();
    let mut slices = Vec::new();
    let mut rows = Vec::new();
    let mut walled_hidden = 0_usize;
    for hit in &hits {
        let path = attr(hit, "p");
        if path == "?" || path.is_empty() {
            continue;
        }
        if is_walled(repo_root, &path, context) {
            walled_hidden = walled_hidden.saturating_add(1);
            continue;
        }
        if tests.iter().any(|existing| existing == &path) {
            continue;
        }
        let hops = attr(hit, "hops");
        tests.push(path.clone());
        if rows.len() < TEST_ROWS {
            rows.push(format!("{path}  (hops {hops})"));
            slices.push(ContextSlice {
                url: format!("local://{path}"),
                symbol: None,
                role: "test".to_owned(),
            });
        }
    }
    if rows.is_empty() && walled_hidden == 0 {
        return (
            Err("no test files reached the target files".to_owned()),
            Vec::new(),
            Vec::new(),
        );
    }
    if tests.len() > TEST_ROWS {
        rows.push(format!(
            "[affected tests: {TEST_ROWS} of {} files, cap {TEST_ROWS} — bash: ripwire . --affected={}]",
            tests.len(),
            crate::process::quoted(&targets.join(","))
        ));
    }
    if walled_hidden > 0 {
        rows.push(format!("[… {walled_hidden} walled path(s) hidden]"));
    }
    (Ok(rows.join("\n")), tests, slices)
}

pub(crate) fn relevant_docs(
    task_docs: &[String],
    task: Option<&str>,
    repo_root: &Path,
    explicit: bool,
    context: &ToolContext,
) -> (
    Option<Result<String, String>>,
    Vec<String>,
    Vec<ContextSlice>,
) {
    let mut docs = task_docs.to_vec();
    let mut walled_hidden = 0_usize;
    let mut notices = Vec::new();
    let recall = (explicit.then_some(task).flatten()).map(|task| {
        let answer = run(
            repo_root,
            &[&format!("--recall={task}")],
            &context.cancelled,
        );
        (task, answer)
    });
    if let Some((_, Err(why))) = &recall {
        notices.push(format!("[recall absent: {why}]"));
    }
    if let Some((task, Ok(capture))) = &recall {
        let head = capture.stdout.lines().next().unwrap_or_default();
        let count = |key: &str| {
            head.split_whitespace()
                .find_map(|word| word.strip_prefix(key)?.parse::<usize>().ok())
        };
        if let (Some(shown), Some(total)) = (count("shown="), count("total="))
            && shown < total
        {
            notices.push(format!(
                "[recall: {shown} of {total} doc files, cut at ripwire's token budget — bash: ripwire . --recall={} --max-tokens=16000]",
                crate::process::quoted(task)
            ));
        }
        for line in capture.stdout.lines() {
            let Some(rest) = line.strip_prefix("━━ ") else {
                continue;
            };
            let path = rest
                .split_once("  (")
                .or_else(|| rest.split_once(" ━━"))
                .map_or(rest, |(head, _)| head)
                .trim();
            if path.is_empty() {
                continue;
            }
            if is_walled(repo_root, path, context) {
                walled_hidden = walled_hidden.saturating_add(1);
                continue;
            }
            if !docs.iter().any(|existing| existing == path) {
                docs.push(path.to_owned());
            }
        }
    }
    if docs.is_empty() && walled_hidden == 0 && notices.is_empty() {
        return (
            explicit.then(|| Err("no matching docs found".to_owned())),
            Vec::new(),
            Vec::new(),
        );
    }
    let mut rows: Vec<String> = docs.iter().take(DOC_ROWS).cloned().collect();
    let slices: Vec<ContextSlice> = rows
        .iter()
        .map(|doc| ContextSlice {
            url: format!("local://{doc}"),
            symbol: None,
            role: "doc".to_owned(),
        })
        .collect();
    if docs.len() > DOC_ROWS {
        rows.push(format!(
            "[relevant docs: {DOC_ROWS} of {} paths, cap {DOC_ROWS} — yi.tools.get_context(...)[\"docs\"] holds all]",
            docs.len()
        ));
    }
    if walled_hidden > 0 {
        rows.push(format!("[… {walled_hidden} walled path(s) hidden]"));
    }
    rows.extend(notices);
    (Some(Ok(rows.join("\n"))), docs, slices)
}

pub(crate) fn symbol_bodies(
    task: Option<&str>,
    symbols: &[String],
    scope_root: &Path,
    prefix: Option<&str>,
    repo_root: &Path,
    cwd: &Path,
    context: &ToolContext,
) -> Result<String, String> {
    let base = if prefix.is_some() { cwd } else { scope_root };
    if let Some(task) = task {
        let answer = json(
            scope_root,
            &[&format!("--pack-task={task}")],
            &context.cancelled,
        )?;
        let mut rows = Vec::new();
        let mut walled_hidden = 0_usize;
        let items = answer.get("bodies").and_then(Value::as_array);
        for item in items.into_iter().flatten() {
            let path = item
                .get("p")
                .or_else(|| item.get("path"))
                .and_then(Value::as_str)
                .map(|p| qualify(p, prefix))
                .unwrap_or_default();
            if !path.is_empty() && is_walled(base, &path, context) {
                walled_hidden = walled_hidden.saturating_add(1);
                continue;
            }
            let body = item
                .get("body")
                .or_else(|| item.get("code"))
                .or_else(|| item.get("text"))
                .and_then(Value::as_str);
            if let Some(body) = body {
                let line = field(item, "l");
                rows.push(format!("{path}:{line}\n{body}"));
            }
        }
        if walled_hidden > 0 {
            rows.push(format!("[… {walled_hidden} walled path(s) hidden]"));
        }
        let kept = answer.get("bodies_kept").and_then(Value::as_u64);
        if let (Some(kept), Some(total)) =
            (kept, answer.get("bodies_total").and_then(Value::as_u64))
            && kept < total
        {
            // Invariant: first, because the layer clamp cuts from the end.
            rows.insert(0, format!(
                "[symbol bodies: {kept} of {total}, cut at ripwire's byte budget — bash: ripwire . --pack-task={} --json --token-budget=12000]",
                crate::process::quoted(task)
            ));
        }
        if !rows.is_empty() {
            return Ok(rows.join("\n\n"));
        }
        return Err("ripwire --pack-task returned no inline bodies".to_owned());
    }
    if !symbols.is_empty() && !context.deny_read.is_empty() {
        return Err("symbol bodies are withheld while deny_read walls paths: ripwire --expand cannot be filtered by file; read the definitions from the symbol neighborhood slices".to_owned());
    }
    if !symbols.is_empty() {
        let joined: Vec<String> = symbols.iter().map(|s| bare(s)).collect();
        let text = xml(
            repo_root,
            &[&format!("--expand={}", joined.join(","))],
            &context.cancelled,
        )?;
        return Ok(text.trim().to_owned());
    }
    Err("pass task or symbol(s) with include=[\"bodies\"]".to_owned())
}
