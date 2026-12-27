//! The home folder under `NoClip`, the one mode with neither a sandbox nor a person to stop a delete.

use std::path::{Path, PathBuf};

use super::{
    CatastrophicContext, PROTECTED_HOME_SUBPATHS, SEPARATORS, cd_target, destructive_program,
    folded, glob_reaches, identities, lexical_normalize,
};

/// Whether shell text deletes or moves the home folder, one above it, or one in it kept whole.
// ponytail: common spellings in the text only, so a mistake stops and a determined command passes.
pub fn command_destroys_home(command: &str, context: &CatastrophicContext) -> Option<String> {
    destroys_home(command, command.contains("rmtree("), context)
}

/// [`command_destroys_home`] for a Python cell, where ` / ` joins a path or divides.
pub fn cell_destroys_home(code: &str, context: &CatastrophicContext) -> Option<String> {
    destroys_home(code, true, context)
}

fn destroys_home(command: &str, python: bool, context: &CatastrophicContext) -> Option<String> {
    let home = lexical_normalize(context.home_dir.as_deref()?);
    let user = home.file_name()?.to_string_lossy().into_owned();
    let text = named(command, python, &user);
    let delete = text
        .split(SEPARATORS)
        .any(|part| words(part).iter().any(|word| deletes(word)));
    let ids = identities(std::slice::from_ref(&home));
    let kept = PROTECTED_HOME_SUBPATHS.iter().map(|sub| home.join(sub));
    let guarded: Vec<PathBuf> = (home.ancestors().map(Path::to_path_buf))
        .chain(kept)
        .collect();
    let destroys = |path: &Path| {
        let long = path.components().count();
        (guarded.iter()).any(|kept| kept.components().count() == long && glob_reaches(path, kept))
            || super::denied_file(&ids, std::fs::metadata(folded(path)).ok().as_ref())
    };
    let start = context.working_dir.clone().unwrap_or_else(|| home.clone());
    let mut dir = start.clone();
    let mut set: Vec<(String, String)> = Vec::new();
    let (mut handed, mut call) = (false, String::new());
    for segment in text.split_inclusive(|c| SEPARATORS.contains(&c) || "<>".contains(c)) {
        let words: Vec<String> = (words(segment).iter())
            .map(|word| spelled(word, &set, &home.to_string_lossy()))
            .collect();
        let own = handed || words.iter().any(|word| deletes(word));
        let moved = moved(&words, &call);
        if (words.last()).is_some_and(|word| ["cd", "pushd"].contains(&word.as_str())) {
            dir.clone_from(&home);
        }
        let mut after_cd = false;
        for word in &words {
            if cd_target(word, &mut after_cd) {
                dir = lexical_normalize(&dir.join(word));
                continue;
            }
            // A cell names many paths beside its delete; in shell text only a bare slash is spared.
            let beside = delete && !python && !word.trim_matches(['/', '*']).is_empty();
            if word.starts_with('-') || !(own || beside || moved.contains(word)) {
                continue;
            }
            let paths = [&start, &dir].map(|from| lexical_normalize(&from.join(word)));
            if let Some(path) = (paths.iter()).find(|path| emptied(path).any(destroys)) {
                return Some(path.to_string_lossy().into_owned());
            }
        }
        if let (true, Some((name, _)), [.., value]) = (python, segment.split_once('='), &words[..])
        {
            set.insert(0, (name.trim().to_owned(), value.clone()));
        }
        call = words.last().cloned().unwrap_or(call);
        handed = segment.ends_with('(') && own || segment.ends_with('\n') && handed;
    }
    None
}

/// `command` unquoted, its common spellings of home, the user and the current folder resolved.
fn named(command: &str, python: bool, user: &str) -> String {
    let mut text = command.replace("\\\n", " ");
    if python {
        // `rm -rf / --flag` in a string still names the root.
        text = text.replace(" / -", " // -").replace(" / ", "/");
    }
    text = text.replace(['"', '\'', '\\'], "");
    for (variable, value) in [
        ("HOME", "~"),
        ("USER", user),
        ("LOGNAME", user),
        ("PWD", "."),
    ] {
        text = between(&text, &format!("${{{variable}"), '}', |rest| {
            (!rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')).then(|| value.to_owned())
        });
        text = text.replace(&format!("${variable}"), value);
    }
    for (spelled, plain) in [
        ("$(whoami)", user),
        ("$(id -un)", user),
        ("$(pwd)", "."),
        ("pathlib.", ""),
        ("Path.home()", "~"),
        ("os.homedir()", "~"),
        ("os.environ[HOME]", "~"),
        ("os.environ.get(HOME)", "~"),
        ("os.getenv(HOME)", "~"),
    ] {
        text = text.replace(spelled, plain);
    }
    for call in ["Path(", "str(", "os.path.expanduser(", "os.path.join("] {
        text = between(&text, call, ')', |inner| {
            (!inner.contains('(')).then(|| inner.replace(", ", "/"))
        });
    }
    text
}

/// `text` with each `opens … closes` put as `plain` says, or left as it is.
fn between(
    text: &str,
    opens: &str,
    closes: char,
    plain: impl Fn(&str) -> Option<String>,
) -> String {
    let mut parts = text.split(opens);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        match (part.split_once(closes)).and_then(|(inner, rest)| Some((plain(inner)?, rest))) {
            Some((value, rest)) => out.extend([&value, rest]),
            None => out.extend([opens, part]),
        }
    }
    out
}

/// A segment's words, `{a,b}` as both, less a redirect's digit and a list's brackets.
fn words(segment: &str) -> Vec<String> {
    let body = match segment.strip_suffix(['<', '>']) {
        Some(body) => body.trim_end_matches(|c: char| c.is_ascii_digit()),
        None => segment.trim_end_matches(SEPARATORS),
    };
    (body.split(|c: char| c.is_whitespace() || c == '='))
        .flat_map(|token| {
            let group = (token.split_once('{'))
                .and_then(|(head, rest)| Some((head, rest.split_once('}')?)))
                .filter(|(_, (group, _))| group.contains(','));
            let each = |(head, (group, tail)): (&str, (&str, &str))| {
                let each = group.split(',').map(|one| format!("{head}{one}{tail},"));
                each.collect::<String>()
            };
            let spelled = group.map_or_else(|| token.to_owned(), each);
            (spelled.split(',').map(str::to_owned)).collect::<Vec<_>>()
        })
        .map(|word| match word.split_once('[') {
            Some((_, rest)) if rest.contains(']') => word,
            _ => word.trim_matches(['[', ']']).to_owned(),
        })
        .filter(|word| !word.is_empty())
        .collect()
}

/// A word that deletes: the program wherever it stands (`xargs rm`, `-exec rm`, `sh -c rm`),
/// find's own flag, or a call that removes a tree.
fn deletes(word: &str) -> bool {
    let calls = "rmtree removedirs remove_dir_all rmSync rmdirSync rm_rf rimraf";
    destructive_program(word.trim_matches(['!', '{', '}']))
        || word == "-delete"
        || calls.split(' ').any(|call| word.ends_with(call))
}

/// What a move takes away: all `mv` names but its destination, or a library call's first argument.
fn moved(words: &[String], called: &str) -> Vec<String> {
    let plain = |word: &&String| !word.starts_with('-');
    let mut named = words.iter().filter(plain).cloned();
    if ["shutil.move", "os.rename", "os.renames"].contains(&called) {
        return named.next().into_iter().collect();
    }
    if !(words.iter()).any(|word| word.rsplit('/').next() == Some("mv")) {
        return Vec::new();
    }
    let into =
        (words.iter()).position(|word| ["-t", "--target-directory"].contains(&word.as_str()));
    let into = into.and_then(|at| words.get(at.saturating_add(1)));
    let to = into.or(words.iter().rfind(plain));
    named.filter(|word| Some(word) != to).collect()
}

/// `word` with `~` or `~user` as home, or its first name as the value the cell last gave it.
fn spelled(word: &str, set: &[(String, String)], home: &str) -> String {
    let (head, rest) = word.split_at(word.find('/').unwrap_or(word.len()));
    let value = set
        .iter()
        .find(|(name, _)| name == head.trim_matches(['{', '}']));
    match (head.strip_prefix('~'), value) {
        (Some(user), _) if user.is_empty() || home.ends_with(&format!("/{user}")) => {
            format!("{home}{rest}")
        }
        (_, Some((_, value))) => format!("{value}{rest}"),
        _ => word.to_owned(),
    }
}

/// `path` and, while its last name is a glob over everything, the folder that glob empties.
fn emptied(path: &Path) -> impl Iterator<Item = &Path> {
    std::iter::successors(Some(path), |path| {
        let name = path.file_name()?.to_string_lossy();
        let all = name.contains('*') && !name.contains(char::is_alphanumeric);
        path.parent().filter(|_| all)
    })
}
