use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use yi_permission::PathGlob;

use crate::ext::{git_root, project::committed};
use crate::rules::{RuleDoc, RuleEngine, RuleGap, RuleMode, RuleScope};

const INSTRUCTION_FILES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];
const CHECK_WORDS: [&str; 9] = [
    "just", "make", "npm", "pnpm", "yarn", "bun", "cargo", "pytest", "go",
];
const GATES: [(&str, &str); 6] = [
    ("justfile", "just check"),
    ("Justfile", "just check"),
    ("Makefile", "make"),
    ("Cargo.toml", "cargo test"),
    ("package.json", "npm test"),
    ("pyproject.toml", "pytest"),
];

#[derive(Default)]
struct State {
    edited: bool,
    asked: bool,
    gate: Option<String>,
    gate_ok: bool,
    armed: BTreeSet<PathBuf>,
}

fn states() -> &'static Mutex<std::collections::HashMap<PathBuf, State>> {
    static STATES: OnceLock<Mutex<std::collections::HashMap<PathBuf, State>>> = OnceLock::new();
    STATES.get_or_init(Mutex::default)
}

fn with_state<T>(cwd: &Path, f: impl FnOnce(&mut State) -> T) -> T {
    let mut map = states().lock().unwrap_or_else(PoisonError::into_inner);
    f(map.entry(cwd.to_path_buf()).or_default())
}

pub fn ancestor_dirs(cwd: &Path) -> Vec<PathBuf> {
    let root = git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    let mut dirs = vec![root.clone()];
    let Ok(rel) = cwd.strip_prefix(&root) else {
        if cwd != root {
            dirs.push(cwd.to_path_buf());
        }
        return dirs;
    };
    let mut cur = root;
    for part in rel.components() {
        cur.push(part);
        dirs.push(cur.clone());
    }
    dirs
}

pub fn instruction_files(cwd: &Path) -> Vec<PathBuf> {
    files_in(&ancestor_dirs(cwd))
}

pub fn descendant_files(cwd: &Path, target: &Path) -> Vec<PathBuf> {
    let dir = if target.is_dir() {
        target.to_path_buf()
    } else {
        target
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| cwd.to_path_buf())
    };
    let mut dirs = Vec::new();
    let mut cur = dir;
    loop {
        if cur.starts_with(cwd) && cur != cwd {
            dirs.push(cur.clone());
        }
        if cur == cwd || !cur.starts_with(cwd) {
            break;
        }
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent.to_path_buf();
    }
    dirs.reverse();
    files_in(&dirs)
}

fn files_in(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for dir in dirs {
        for name in INSTRUCTION_FILES {
            let path = dir.join(name);
            if path.is_file() {
                found.push(path);
            }
        }
    }
    found
}

pub fn granted(path: &Path) -> bool {
    let root = path
        .parent()
        .and_then(git_root)
        .or_else(|| path.parent().map(Path::to_path_buf));
    let Some(root) = root else {
        return false;
    };
    let source = path
        .strip_prefix(&root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned();
    committed(&root, path, &source)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clear {
    ForbidPath {
        path: String,
        line: String,
    },
    ForbidCommand {
        command: String,
        line: String,
    },
    ImportBan {
        from: String,
        to: String,
        line: String,
    },
    RequiredCheck {
        command: String,
    },
}

pub fn extract_line(line: &str, repo: &Path) -> Option<Clear> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(command) = required_check(trimmed) {
        return Some(Clear::RequiredCheck { command });
    }
    if let Some(path) = forbid_path(trimmed) {
        return Some(Clear::ForbidPath {
            path,
            line: trimmed.to_owned(),
        });
    }
    if let Some(command) = forbid_command(trimmed) {
        return Some(Clear::ForbidCommand {
            command,
            line: trimmed.to_owned(),
        });
    }
    if let Some((from, to)) = import_ban(trimmed, repo) {
        return Some(Clear::ImportBan {
            from,
            to,
            line: trimmed.to_owned(),
        });
    }
    None
}

fn required_check(line: &str) -> Option<String> {
    if let Some(rest) = line.strip_prefix("run `")
        && let Some(command) = rest.strip_suffix('`')
        && !command.is_empty()
    {
        return Some(command.to_owned());
    }
    let command = backtick(line)?;
    let word = command.split_whitespace().next()?;
    CHECK_WORDS.contains(&word).then_some(command)
}

fn forbid_path(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    if !has_forbid(&lower) {
        return None;
    }
    if !(lower.contains("edit")
        || lower.contains("modify")
        || lower.contains("change")
        || lower.contains("touch")
        || lower.contains("write"))
    {
        return None;
    }
    token_path(line)
}

fn forbid_command(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    if !has_forbid(&lower) {
        return None;
    }
    if !(lower.contains("run") || lower.contains("use")) {
        return None;
    }
    backtick(line)
}

fn import_ban(line: &str, repo: &Path) -> Option<(String, String)> {
    let lower = line.to_ascii_lowercase();
    let (left, right) = lower.split_once(" must not import ")?;
    let from = left.split_whitespace().last()?.trim_matches('`').to_owned();
    let to = right
        .split_whitespace()
        .next()?
        .trim_matches(|c: char| c == '`' || c == '.' || c == ',')
        .to_owned();
    if from.is_empty() || to.is_empty() {
        return None;
    }
    (repo.join(&from).is_dir() && repo.join(&to).is_dir()).then_some((from, to))
}

fn has_forbid(lower: &str) -> bool {
    lower.contains("do not") || lower.contains("don't") || lower.contains("never")
}

fn backtick(line: &str) -> Option<String> {
    let start = line.find('`')?;
    let rest = line.get(start.saturating_add(1)..)?;
    let end = rest.find('`')?;
    let command = rest.get(..end)?.trim();
    (!command.is_empty()).then(|| command.to_owned())
}

fn token_path(line: &str) -> Option<String> {
    if let Some(path) = backtick(line) {
        return Some(path);
    }
    line.split_whitespace()
        .map(|word| word.trim_matches(|c: char| matches!(c, '`' | ',' | '.' | ';' | ':')))
        .find(|word| word.contains('/') || word.contains('.') || word.contains('*'))
        .map(str::to_owned)
}

pub fn discover_gate(cwd: &Path) -> Option<String> {
    let root = git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    let mut named = None;
    for path in instruction_files(cwd) {
        if !granted(&path) {
            continue;
        }
        let Ok(body) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in body.lines() {
            if let Some(Clear::RequiredCheck { command }) = extract_line(line, &root) {
                named = Some(command);
            }
        }
    }
    if named.is_some() {
        return named;
    }
    GATES
        .iter()
        .find_map(|(file, command)| root.join(file).is_file().then(|| (*command).to_owned()))
}

pub fn compile(cwd: &Path, engine: &RuleEngine) {
    let root = git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    for path in instruction_files(cwd) {
        arm_file(cwd, &root, &path, engine);
    }
    if let Some(gate) = discover_gate(cwd) {
        with_state(cwd, |state| {
            if state.gate.is_none() {
                state.gate = Some(gate);
            }
        });
    }
}

pub fn arm_target(cwd: &Path, target: &Path, engine: &RuleEngine) {
    let root = git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    for path in descendant_files(cwd, target) {
        arm_file(cwd, &root, &path, engine);
    }
}

fn arm_file(cwd: &Path, root: &Path, path: &Path, engine: &RuleEngine) {
    let already = with_state(cwd, |state| !state.armed.insert(path.to_path_buf()));
    if already || !granted(path) {
        return;
    }
    let Ok(body) = std::fs::read_to_string(path) else {
        return;
    };
    for (index, line) in body.lines().enumerate() {
        let Some(clear) = extract_line(line, root) else {
            continue;
        };
        for rule in rules_for(path, index, &clear) {
            engine.insert(rule);
        }
    }
}

fn rules_for(path: &Path, index: usize, clear: &Clear) -> Vec<RuleDoc> {
    match clear {
        Clear::RequiredCheck { .. } => Vec::new(),
        Clear::ForbidPath { path: target, line } => ["edit", "write"]
            .into_iter()
            .map(|tool| gate_rule(path, index, tool, target, line, Some(target)))
            .collect(),
        Clear::ForbidCommand { command, line } => {
            vec![gate_rule(path, index, "bash", command, line, None)]
        }
        Clear::ImportBan { from, to, line } => ["edit", "write"]
            .into_iter()
            .map(|tool| {
                let mut rule = gate_rule(path, index, tool, to, line, None);
                if let Ok(glob) = PathGlob::new(&format!("{from}/**")) {
                    rule.paths = vec![glob];
                }
                rule
            })
            .collect(),
    }
}

fn gate_rule(
    source: &Path,
    index: usize,
    tool: &str,
    needle: &str,
    line: &str,
    glob: Option<&str>,
) -> RuleDoc {
    let paths = glob
        .and_then(|pattern| PathGlob::new(pattern).ok())
        .into_iter()
        .collect();
    RuleDoc {
        name: format!(
            "harness:{}:{}:{tool}",
            source.display(),
            index.saturating_add(1)
        ),
        body: format!("{line}\nsource: {}", source.display()),
        path: source.to_path_buf(),
        needles: vec![needle.to_owned()],
        scope: RuleScope::Tool(tool.to_owned()),
        gap: RuleGap::AfterTurns(0),
        mode: RuleMode::Gate,
        paths,
        after: 1,
    }
}

pub fn reminder(cwd: &Path, target: Option<&Path>) -> String {
    let files = match target {
        Some(path) => {
            let mut all = instruction_files(cwd);
            all.extend(descendant_files(cwd, path));
            all
        }
        None => instruction_files(cwd),
    };
    let Some(path) = files.last() else {
        return "No instruction file applies. Follow the existing code, then portable core practice.".to_owned();
    };
    let Ok(body) = std::fs::read_to_string(path) else {
        return format!("Could not read {}.", path.display());
    };
    let root = git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    let mut lines: Vec<&str> = body
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let total = lines.len();
    const KEEP: usize = 12;
    if lines.len() > KEEP {
        lines.truncate(KEEP);
    }
    let mut text = format!("Harness {}:\n{}", path.display(), lines.join("\n"));
    if total > KEEP {
        text.push_str(&format!(
            "\n[kept {KEEP} of {total}; cap reminder {KEEP}; read {}]",
            path.display()
        ));
    }
    let judgment = body
        .lines()
        .filter(|line| !line.trim().is_empty() && extract_line(line, &root).is_none())
        .count();
    if judgment > 0 {
        text.push_str(&format!("\n{judgment} judgment lines stay with the model."));
    }
    text
}

pub fn denial(
    cwd: &Path,
    tool: &str,
    args: &serde_json::Map<String, serde_json::Value>,
    asked: bool,
) -> Option<String> {
    if asked {
        with_state(cwd, |state| state.asked = true);
    }
    if tool == "ask_user" {
        with_state(cwd, |state| state.asked = true);
        return None;
    }
    if tool != "edit" && tool != "write" {
        return None;
    }
    let path = call_path(tool, args)?;
    let name = Path::new(&path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if name != "AGENTS.md" && name != "CLAUDE.md" {
        return conflict_denial(cwd, &path, args);
    }
    let asked = with_state(cwd, |state| state.asked);
    if asked {
        return None;
    }
    Some(
        "Ask the user before writing AGENTS.md or CLAUDE.md. Options: follow the code and edit the rule; make the new work follow the rule and leave the rule and old code; follow the rule and refactor existing code. A harness is written only after the user accepts."
            .to_owned(),
    )
}

fn conflict_denial(
    cwd: &Path,
    path: &str,
    args: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    let asked = with_state(cwd, |state| state.asked);
    if asked {
        return None;
    }
    let root = git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    let files = instruction_files(cwd);
    if files.is_empty() {
        return None;
    }
    let text = args
        .get("content")
        .or_else(|| args.get("patch"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    for file in files {
        if !granted(&file) {
            continue;
        }
        let Ok(body) = std::fs::read_to_string(&file) else {
            continue;
        };
        for line in body.lines() {
            let Some(Clear::ForbidPath { path: banned, .. }) = extract_line(line, &root) else {
                continue;
            };
            if path.contains(&banned) || text.contains(&banned) {
                return None;
            }
        }
        if body.to_ascii_lowercase().contains("print") && text.contains("logging")
            || body.to_ascii_lowercase().contains("logging") && text.contains("print")
        {
            return Some(format!(
                "Rule and code disagree for {path} ({}). Ask the user: follow the code and edit the rule; make the new work follow the rule and leave the rule and old code; follow the rule and refactor existing code.",
                file.display()
            ));
        }
    }
    None
}

fn call_path(tool: &str, args: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    if let Some(path) = args.get("path").and_then(serde_json::Value::as_str) {
        return Some(path.to_owned());
    }
    if tool == "edit"
        && let Some(patch) = args.get("patch").and_then(serde_json::Value::as_str)
        && let Some(rest) = patch.strip_prefix('[')
        && let Some((path, _)) = rest.split_once('#')
    {
        return Some(path.to_owned());
    }
    None
}

pub fn note_ask(cwd: &Path) {
    with_state(cwd, |state| state.asked = true);
}

pub fn note_edit(cwd: &Path) {
    with_state(cwd, |state| {
        state.edited = true;
        state.gate_ok = false;
    });
}

pub fn note_gate(cwd: &Path, command: &str, ok: bool) {
    with_state(cwd, |state| {
        if state.gate.as_deref() == Some(command)
            || command.contains(state.gate.as_deref().unwrap_or("\0"))
        {
            state.gate_ok = ok;
        }
    });
}

pub fn bind_gate(cwd: &Path, command: String) {
    with_state(cwd, |state| state.gate = Some(command));
}

pub fn stop_refusal(cwd: &Path) -> Option<String> {
    with_state(cwd, |state| {
        if !state.edited {
            return None;
        }
        let gate = state.gate.clone()?;
        if state.gate_ok {
            return None;
        }
        Some(format!(
            "Done refused: `{gate}` has not exited 0 since the last edit. Run it and fix a red exit."
        ))
    })
}

pub fn wrap_stop(
    cwd: PathBuf,
    inner: Arc<crate::session::InterceptStopFn>,
) -> Arc<crate::session::InterceptStopFn> {
    Arc::new(move |snapshot| {
        if let Some(message) = inner(snapshot) {
            return Some(message);
        }
        stop_refusal(&cwd).map(|text| {
            yi_types::message::AgentMessage::host_note("harness", text, yi_session::now_ms())
        })
    })
}

pub fn silent(cwd: &Path) -> bool {
    instruction_files(cwd).is_empty()
}
