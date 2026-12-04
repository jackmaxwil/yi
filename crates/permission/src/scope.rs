use std::path::Path;

use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};
use yi_types::permission::RuleKind;

use crate::catastrophic::{CatastrophicContext, absolute, lexical_normalize, resolve_links};
use crate::decide::ToolCall;
use crate::rules::{Grant, SessionRules, identity, tagged};

const SCOPE: &str = "write-scope";
fn compile(pattern: &str) -> Result<Glob, String> {
    if pattern.is_empty() || pattern.starts_with('/') {
        return Err(format!(
            "{pattern:?} is not relative to the working directory"
        ));
    }
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map_err(|error| format!("invalid scope {pattern:?}: {error}"))
}

/// The brief of a run: every later write inside the working tree must fall under one scope
/// (a glob, relative to the tree) or be refused. A scope is kept as a command rule.
pub fn write_scope(pattern: &str) -> Result<Grant, String> {
    compile(pattern)?;
    Ok(Grant {
        kind: RuleKind::Command,
        canonical: identity(&[SCOPE, pattern]),
        label: format!("writes only under {pattern}"),
    })
}

/// The glob a [`write_scope`] rule keeps, `None` for any other rule.
pub fn scope_glob(rule: &yi_types::permission::SessionPermissionRule) -> Option<&str> {
    tagged(rule, SCOPE)
}

/// Why this call may not run: it writes a path inside the working tree that no scope names.
/// A path is named when it, or a directory above it, matches. Outside the tree is the sandbox's.
pub(crate) fn outside(
    rules: &SessionRules,
    call: &ToolCall<'_>,
    context: &CatastrophicContext,
) -> Option<String> {
    let patterns: Vec<&str> = (rules.state().rules.iter())
        .filter_map(|rule| tagged(rule, SCOPE))
        .collect();
    if patterns.is_empty() || (call.reads_only && !call.irreversible) {
        return None;
    }
    let mut builder = GlobSetBuilder::new();
    for glob in patterns.iter().filter_map(|pattern| compile(pattern).ok()) {
        builder.add(glob);
    }
    // A scope that cannot compile names nothing, so an empty set refuses every write.
    let set = builder.build().unwrap_or_else(|_| GlobSet::empty());
    let root = resolve_links(&lexical_normalize(context.working_dir.as_deref()?));
    // Invariant: the scope names files of the repository, so it holds in every copy of it.
    let copies = match crate::copies::same_place(&root) {
        Ok(copies) => copies,
        Err(why) => {
            return Some(format!(
                "This run's write scope ({}) holds in every working copy of the repository, and git's list of them could not be read ({why}), so no write is judged against a partial list. This is denied in every mode; say in your answer that the repository's worktree list is unreadable.",
                patterns.join(", ")
            ));
        }
    };
    let roots = [vec![root.clone()], copies].concat();
    let redirected: Vec<_> = (call.command.into_iter())
        .flat_map(crate::safety::redirect_targets)
        .collect();
    let unreadable = (redirected.iter())
        .find(|target| !target.directory_known)
        .map(|target| target.path.clone());
    let redirected = redirected
        .into_iter()
        .filter(|target| target.directory_known)
        .map(|target| absolute(Path::new(&target.path), context));
    // A `grep` that applies a rewrite and names no path walks from the working directory.
    let walks = call.tool_name == "grep" && call.targets.is_empty();
    let written = (call.targets.iter())
        .map(|target| absolute(target, context))
        .chain(walks.then(|| root.clone()))
        .chain(redirected);
    for path in written {
        let real = resolve_links(&path);
        // A worktree nested inside the checkout is judged from its own top, the longest match.
        let under = roots.iter().filter_map(|root| real.strip_prefix(root).ok());
        let Some(relative) = under.min_by_key(|relative| relative.components().count()) else {
            continue;
        };
        let named = (relative.ancestors()).any(|dir| {
            !dir.as_os_str().is_empty() && (set.is_match(dir) || set.is_match(dir.join("")))
        });
        if !named {
            let shown = relative.to_string_lossy();
            return Some(format!(
                "{} is outside this run's write scope ({}). This is denied in every mode; leave it \
                 unchanged and say in your answer what the fix needs there.",
                if shown.is_empty() {
                    "the working directory"
                } else {
                    shown.as_ref()
                },
                patterns.join(", ")
            ));
        }
    }
    if let Some(unreadable) = unreadable {
        return Some(format!(
            "{unreadable} is redirected after a command that changes directory, so its path \
             cannot be read statically and cannot be shown to be inside this run's write scope \
             ({}). This is denied in every mode; give the redirect an absolute path, or take the \
             `cd` out of the command.",
            patterns.join(", ")
        ));
    }
    None
}
