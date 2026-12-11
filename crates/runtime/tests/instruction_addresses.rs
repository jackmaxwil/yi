//! Incident: an AGENTS.md told every brainstorm to invoke a skill by its address, the address was
//! never served, and the first move of three sessions was a failed read of it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn markdown(dir: &Path, into: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            markdown(&path, into);
        } else if path.extension().is_some_and(|ext| ext == "md") {
            into.push(path);
        }
    }
}

fn shipped_skills(root: &Path) -> BTreeSet<String> {
    let mut files = Vec::new();
    for base in [
        root.join("skills"),
        root.join(".ruler/skills"),
        root.join("python/skills"),
    ] {
        markdown(&base, &mut files);
    }
    files
        .into_iter()
        .filter(|path| path.file_name().is_some_and(|name| name == "SKILL.md"))
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .filter_map(|body| {
            body.lines()
                .find_map(|line| line.strip_prefix("name:"))
                .map(|name| name.trim().trim_matches('"').to_owned())
        })
        .collect()
}

fn instruction_files(root: &Path) -> Vec<PathBuf> {
    let mut files = vec![root.join("AGENTS.md")];
    markdown(&root.join(".ruler"), &mut files);
    markdown(&root.join("skills"), &mut files);
    files.into_iter().filter(|path| path.exists()).collect()
}

fn addresses(body: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = body;
    while let Some((_, after)) = rest.split_once("yi://skills/") {
        let name: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if !name.is_empty() {
            found.push(name);
        }
        rest = after;
    }
    found
}

#[test]
fn instruction_addresses_resolve_to_a_served_skill() -> TestResult {
    let root = root();
    let shipped = shipped_skills(&root);
    assert!(
        shipped.contains("web_search"),
        "the skill walk found {} names: {shipped:?}",
        shipped.len()
    );
    let mut dangling = Vec::new();
    for file in instruction_files(&root) {
        let Ok(body) = std::fs::read_to_string(&file) else {
            continue;
        };
        for name in addresses(&body) {
            if !shipped.contains(&name) {
                dangling.push(format!("{} names yi://skills/{name}", file.display()));
            }
        }
    }
    assert!(
        dangling.is_empty(),
        "an instruction file names a skill address nothing serves:\n{}",
        dangling.join("\n")
    );
    Ok(())
}
