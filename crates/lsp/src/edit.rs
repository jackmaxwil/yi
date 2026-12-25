use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::protocol::{byte_of, path_of, position};

#[derive(Debug, thiserror::Error)]
pub enum EditError {
    #[error("the fix names a file outside the working folder")]
    Outside,
    #[error("the fix changes git's own files, which this app does not do")]
    Git,
    #[error("the fix creates, renames or deletes a file, which this app does not apply")]
    FileOp,
    #[error("the fix does not have the protocol's shape")]
    Shape,
    #[error("two changes of the fix overlap")]
    Overlap,
    #[error("the file changed since the fix was offered")]
    Stale,
    #[error("a file of the fix could not be read or written: {0}")]
    Io(#[from] io::Error),
}

pub fn files<'a>(
    root: &Path,
    edit: &'a Value,
) -> Result<Vec<(PathBuf, Vec<&'a Value>)>, EditError> {
    if edit.get("changeAnnotations").is_some() {
        return Err(EditError::Shape);
    }
    let mut out: Vec<(PathBuf, Vec<&Value>)> = Vec::new();
    let mut add = |uri: &Value, edits: &'a Value| -> Result<(), EditError> {
        let path = path_of(uri.as_str().ok_or(EditError::Shape)?).ok_or(EditError::Shape)?;
        let named = path.clone();
        let path = path.canonicalize()?;
        let within = path.strip_prefix(root).map_err(|_| EditError::Outside)?;
        // A Mac's disk does not tell `.GIT` from `.git`, and what stands there names programs to run.
        let git = |path: &Path| path.iter().any(|part| part.eq_ignore_ascii_case(".git"));
        // A `.git` that is a link to another name is one too; the project itself may lie in one.
        if git(within) || git(&named) && below(root, &named).is_some_and(git) {
            return Err(EditError::Git);
        }
        let edits = edits.as_array().ok_or(EditError::Shape)?;
        match out.iter_mut().find(|(at, _)| *at == path) {
            Some((_, list)) => list.extend(edits),
            None => out.push((path, edits.iter().collect())),
        }
        Ok(())
    };
    if let Some(changes) = edit.get("documentChanges").and_then(Value::as_array) {
        for change in changes {
            if change.get("kind").is_some() {
                return Err(EditError::FileOp);
            }
            let uri = change
                .pointer("/textDocument/uri")
                .ok_or(EditError::Shape)?;
            add(uri, change.get("edits").ok_or(EditError::Shape)?)?;
        }
    } else if let Some(changes) = edit.get("changes").and_then(Value::as_object) {
        for (uri, edits) in changes {
            add(&Value::String(uri.clone()), edits)?;
        }
    }
    Ok(out)
}

/// What `named` adds to the folder `root` is, by whichever of its names it begins.
fn below<'a>(root: &Path, named: &'a Path) -> Option<&'a Path> {
    let is_root = |at: &&Path| at.canonicalize().is_ok_and(|at| at == root);
    let top = named.ancestors().filter(is_root).last()?;
    named.strip_prefix(top).ok()
}

/// The bytes of `text` each edit replaces and what it puts there, in order, none over another.
pub fn spans<'a>(
    text: &str,
    edits: &[&'a Value],
) -> Result<Vec<(Range<usize>, &'a str)>, EditError> {
    let mut spans = Vec::with_capacity(edits.len());
    for edit in edits {
        let range = edit.get("range").ok_or(EditError::Shape)?;
        let start = offset(text, range.get("start")).ok_or(EditError::Shape)?;
        let end = offset(text, range.get("end")).ok_or(EditError::Shape)?;
        let new = edit
            .get("newText")
            .and_then(Value::as_str)
            .ok_or(EditError::Shape)?;
        spans.push((start..end, new));
    }
    spans.sort_by_key(|(at, _)| (at.start, at.end));
    let mut past = 0;
    for (at, _) in &spans {
        if at.start < past || at.end < at.start {
            return Err(EditError::Overlap);
        }
        past = at.end;
    }
    Ok(spans)
}

pub fn applied(text: &str, edits: &[&Value]) -> Result<String, EditError> {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (span, new) in spans(text, edits)? {
        out.push_str(text.get(at..span.start).ok_or(EditError::Shape)?);
        out.push_str(new);
        at = span.end;
    }
    out.push_str(text.get(at..).ok_or(EditError::Shape)?);
    Ok(out)
}

fn offset(text: &str, at: Option<&Value>) -> Option<usize> {
    let (line, unit) = position(at?)?;
    let mut start = 0usize;
    for (n, piece) in text.split_inclusive('\n').enumerate() {
        if u64::try_from(n).ok()? == line {
            let body = piece.strip_suffix('\n').unwrap_or(piece);
            let body = body.strip_suffix('\r').unwrap_or(body);
            return start.checked_add(byte_of(body, unit));
        }
        start = start.checked_add(piece.len())?;
    }
    Some(text.len())
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use serde_json::json;

    use super::*;

    /// Dies with a server's rename or fix written into git's settings, which name programs that git
    /// runs: those of a repository inside the project, spelled another way or by a link.
    #[test]
    fn no_fix_reaches_what_git_reads() -> Result<(), Box<dyn Error>> {
        let root = std::env::temp_dir().join(format!("yi-lsp-git-{}", std::process::id()));
        std::fs::create_dir_all(root.join("sub/.GIT"))?;
        std::fs::create_dir_all(root.join("é.git"))?;
        std::fs::create_dir_all(root.join("lib/kept"))?;
        for name in [
            "sub/.GIT/config",
            "é.git/config",
            ".gitignore",
            "lib/kept/config",
        ] {
            std::fs::write(root.join(name), "")?;
        }
        std::os::unix::fs::symlink("sub/.GIT/config", root.join("link"))?;
        std::os::unix::fs::symlink("kept", root.join("lib/.git"))?;
        let root = root.canonicalize()?;
        let said = |name: &str| {
            let uri = crate::protocol::uri_of(&root.join(name));
            let edit = json!({"changes": {uri: []}});
            files(&root, &edit).map(|found| found.len())
        };
        for name in ["sub/.GIT/config", "link", "lib/.git/config"] {
            assert!(matches!(said(name), Err(EditError::Git)), "{name}");
        }
        for name in ["é.git/config", ".gitignore", "lib/kept/config"] {
            assert_eq!(said(name)?, 1, "{name}");
        }
        // A project that lies in such a folder itself, by its own name and by a link to it.
        let inner = root.join("sub/.GIT");
        std::os::unix::fs::symlink(&inner, root.join("project"))?;
        for named in [inner.join("config"), root.join("project/config")] {
            let edit = json!({"changes": {crate::protocol::uri_of(&named): []}});
            assert_eq!(files(&inner, &edit)?.len(), 1, "{named:?}");
        }
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn edits_on_a_line_with_an_astral_character_land_on_their_characters()
    -> Result<(), Box<dyn Error>> {
        let text = "a\n🦀x = 1;\r\nend";
        let first = json!({"range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 3}}, "newText": "_y"});
        let second = json!({"range": {"start": {"line": 3, "character": 0}, "end": {"line": 3, "character": 0}}, "newText": "!"});
        assert_eq!(applied(text, &[&second, &first])?, "a\n🦀_y = 1;\r\nend!");
        let overlap = json!({"range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 3}}, "newText": ""});
        assert!(matches!(
            applied(text, &[&first, &overlap]),
            Err(EditError::Overlap)
        ));
        Ok(())
    }
}
