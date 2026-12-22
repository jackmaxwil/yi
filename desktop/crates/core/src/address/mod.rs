//! Things and addresses: every keyed element can say what it is and where it lives.

pub mod attach;
pub mod thing;
pub mod uri;

/// Where Yi keeps a thread's checkouts, `<home>/.yi/lanes/<lane>/<slot>/`: a path holding it is one.
pub const LANES: &str = "/.yi/lanes/";

/// `path` as a folder `cwd` names it: by its place inside `cwd`, else as given.
pub fn in_folder<'a>(path: &'a str, cwd: &str) -> &'a str {
    let inside = path
        .strip_prefix(cwd)
        .and_then(|rest| rest.strip_prefix('/'));
    inside.filter(|_| !cwd.is_empty()).unwrap_or(path)
}

pub use yi_types::path::absolute;

/// The absolute path shown for `raw` under `cwd`, with no filesystem call; the worker
/// already resolved the path it touched. Legacy rows fall back to this join.
pub fn resolve(raw: &str, cwd: &str) -> String {
    absolute(raw, cwd).into()
}

/// The first absolute path named in a line of text, as `file://`/links show it.
pub fn first_path(text: &str) -> Option<String> {
    text.split_whitespace()
        .filter_map(|word| {
            let trimmed = word.trim_matches(|c: char| {
                matches!(
                    c,
                    '(' | ')' | '[' | ']' | '{' | '}' | '"' | '\'' | ',' | ';' | ':' | '`'
                )
            });
            let bare = trimmed.trim_end_matches('.');
            if !trimmed.starts_with('/') || trimmed.matches('/').count() < 2 {
                return None;
            }
            if std::fs::symlink_metadata(trimmed).is_ok() {
                Some(trimmed.to_owned())
            } else if bare != trimmed && std::fs::symlink_metadata(bare).is_ok() {
                Some(bare.to_owned())
            } else {
                Some(bare.to_owned())
            }
        })
        .next()
}
