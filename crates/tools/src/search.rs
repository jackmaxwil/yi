//! The walk, the matcher and the opening of files a content search runs on: the model's `grep` and
//! the apps' `_yi/search` ask the same files by the same rules and differ in what they show.

use std::path::{Path, PathBuf};

pub use crate::builtins::{WALK_CAP, Walked};

#[derive(Debug, Clone, Copy, Default)]
pub struct How {
    pub literal: bool,
    pub ignore_case: bool,
    /// Only where no word character touches either end of the match.
    pub word: bool,
    pub multiline: bool,
}

/// One matcher for all of `patterns`, or why one does not parse.
pub fn matcher(patterns: &[String], how: How) -> Result<regex::Regex, String> {
    let alternatives: Vec<String> = patterns
        .iter()
        .map(|pattern| {
            let source = match how.literal {
                true => regex::escape(pattern),
                false => format!("(?:{pattern})"),
            };
            // A typed mark at an edge bounds nothing: `(limit` is a whole word in `foo(limit)`.
            let bounds = |edge: Option<char>| {
                how.word && (!how.literal || edge.is_some_and(|c| c.is_alphanumeric() || c == '_'))
            };
            let from = if bounds(pattern.chars().next()) {
                r"\b{start-half}"
            } else {
                ""
            };
            let to = if bounds(pattern.chars().next_back()) {
                r"\b{end-half}"
            } else {
                ""
            };
            [from, &source, to].concat()
        })
        .collect();
    regex::RegexBuilder::new(&alternatives.join("|"))
        .case_insensitive(how.ignore_case)
        .multi_line(how.multiline)
        .dot_matches_new_line(how.multiline)
        .build()
        .map_err(|error| {
            let error = error.to_string();
            let unlinked = if error.contains("Unicode property") {
                "\n[… this build links Unicode categories and scripts; Age and the grapheme, word and sentence break properties are not linked]"
            } else {
                ""
            };
            format!("invalid regex pattern: {error}{unlinked}")
        })
}

/// Visits the files under `root` in name order, as [`crate::list_files`] does: ignore files are
/// kept, links are not followed, and `visit` ends the walk by answering false.
pub fn walk(root: &Path, deny: &[PathBuf], visit: &mut dyn FnMut(&Path) -> bool) -> Walked {
    crate::builtins::walk_files(root, deny, visit)
}

pub enum Opened {
    Bytes(Vec<u8>),
    /// No call opens it: a key store, a device, the workspace's `.git`, or no permission.
    Refused,
    Gone,
}

pub fn open(gate: &yi_permission::ReadGate, path: &Path, deny: &[PathBuf]) -> Opened {
    match gate.open(path, deny).and_then(crate::tool::read_all) {
        Ok(bytes) => Opened::Bytes(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => Opened::Refused,
        Err(_) => Opened::Gone,
    }
}

/// The 0-based lines of `text` with a match on them; `def` keeps those that declare something.
#[must_use]
pub(crate) fn hits_in(
    matcher: &regex::Regex,
    text: &str,
    multiline: bool,
    def: bool,
) -> Vec<usize> {
    let mut hits: Vec<usize> = if multiline {
        let newlines: Vec<usize> = text.match_indices('\n').map(|(at, _)| at).collect();
        matcher
            .find_iter(text)
            .map(|found| newlines.partition_point(|at| *at < found.start()))
            .collect()
    } else {
        text.split('\n')
            .enumerate()
            .filter(|(_, line)| matcher.is_match(line))
            .map(|(index, _)| index)
            .collect()
    };
    hits.dedup();
    if def {
        let lines: Vec<&str> = text.split('\n').collect();
        hits.retain(|index| {
            lines
                .get(*index)
                .is_some_and(|line| crate::orient::is_decl(line))
        });
    }
    hits
}
