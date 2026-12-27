//! What a batch of tool calls did, said in a line: `Read a.rs, b.rs`, `Ran cargo test`; and what
//! a whole run of them came to: `read 4 files, changed 1, ran 2 commands`.

use yd_core::path::base_name;
use yd_core::reduce::turns::{ToolCall, ToolState};

use crate::chat::messages::line;
use crate::chat::tools;

/// Names said before the rest are counted, and characters of each.
const NAMES: usize = 3;
const NAME: usize = 80;
/// Kinds of work a run's one line names; the steps past them are counted.
const PARTS: usize = 3;

/// Commands that lead to the one a script is for.
const LEADS: [&str; 7] = ["cd", "set", "export", "source", "sleep", "echo", "printf"];

/// The kinds of work, in the order a run's line says them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Read,
    Changed,
    Ran,
    Cell,
    Searched,
    Showed,
    Waited,
    Checked,
    Todos,
    Plan,
    Spec,
    Used,
}

impl Kind {
    fn of(call: &ToolCall) -> Kind {
        match call.name.as_str() {
            "read" => Kind::Read,
            "edit" | "write" => Kind::Changed,
            // A bash call with no command asks after one that still runs.
            "bash" if call.args.get("command").is_none() => Kind::Checked,
            "bash" => match ran(call) {
                Ran::Read(_) => Kind::Read,
                Ran::Searched(_) => Kind::Searched,
                Ran::Other(_) => Kind::Ran,
            },
            "ipython" => Kind::Cell,
            "grep" | "find" | "glob" | "search" | "web_search" => Kind::Searched,
            "show" => Kind::Showed,
            "wait" => Kind::Waited,
            "todo" => Kind::Todos,
            "plan" => Kind::Plan,
            "spec" => Kind::Spec,
            _ => Kind::Used,
        }
    }

    /// The verb done and under way, and what it was done to where no name is known.
    fn verb(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Kind::Read => ("Read", "Reading", "a file"),
            Kind::Changed => ("Changed", "Changing", "a file"),
            Kind::Ran => ("Ran", "Running", "a command"),
            Kind::Cell => ("Ran", "Running", "a cell"),
            Kind::Searched => ("Searched", "Searching", "the files"),
            Kind::Showed => ("Showed", "Showing", "a file"),
            Kind::Waited => ("Waited", "Waiting", ""),
            Kind::Checked => ("Checked on", "Checking on", "a command"),
            Kind::Todos => ("Updated", "Updating", "the to-dos"),
            Kind::Plan => ("Updated", "Updating", "the plan"),
            Kind::Spec => ("Checked", "Checking", "the spec"),
            Kind::Used => ("Used", "Using", "a tool"),
        }
    }

    /// `ran 2 commands`; none for the kinds a run's line only counts.
    fn count(self, n: usize, first: bool) -> Option<String> {
        let many = |verb: &str, one: &str| match n {
            1 => format!("{verb} 1 {one}"),
            n => format!("{verb} {n} {one}s"),
        };
        match self {
            Kind::Read => Some(many("read", "file")),
            Kind::Changed if first => Some(many("changed", "file")),
            Kind::Changed => Some(format!("changed {n}")),
            Kind::Ran => Some(many("ran", "command")),
            Kind::Cell => Some(many("ran", "cell")),
            Kind::Searched => Some(many("searched", "time")),
            _ => None,
        }
    }
}

/// `batch` in a line, as under way while it is `live`.
pub fn said(batch: &[&ToolCall], live: bool) -> String {
    let mut kinds: Vec<Kind> = Vec::new();
    for call in batch {
        let kind = Kind::of(call);
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    // The to-dos are ticked beside most work, and say something only where they are all of it.
    if kinds.len() > 1 {
        kinds.retain(|kind| *kind != Kind::Todos);
    }
    let mut out = String::new();
    for kind in kinds {
        let calls = batch.iter().filter(|call| Kind::of(call) == kind);
        let calls: Vec<&ToolCall> = calls.copied().collect();
        let phrase = phrase(kind, &calls, live);
        if out.is_empty() {
            out = phrase;
        } else {
            let mut letters = phrase.chars();
            let first = letters.next().map(|c| c.to_ascii_lowercase());
            out.push_str(", ");
            out.extend(first.into_iter().chain(letters));
        }
    }
    if live {
        out.push('…');
    }
    out
}

fn phrase(kind: Kind, calls: &[&ToolCall], live: bool) -> String {
    let (done, doing, thing) = kind.verb();
    let mut names: Vec<String> = Vec::new();
    for name in calls.iter().flat_map(|call| names_of(kind, call)) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let shown = match kind {
        Kind::Ran | Kind::Cell | Kind::Searched => 1,
        _ => NAMES,
    };
    let rest = names.len().saturating_sub(shown);
    names.truncate(shown);
    let mut out = if live { doing } else { done }.to_owned();
    let what = match names.is_empty() {
        true => thing.to_owned(),
        false => names.join(", "),
    };
    if !what.is_empty() {
        out.push(' ');
        out.push_str(&what);
    }
    if rest > 0 {
        out.push_str(&format!(" and {rest} more"));
    }
    let sum = |name: &str| {
        let each = calls
            .iter()
            .filter_map(|call| call.details.get(name)?.as_u64());
        each.fold(0u64, u64::saturating_add)
    };
    let (added, removed) = (sum("added"), sum("removed"));
    if kind == Kind::Changed && added > 0 {
        out.push_str(&format!(" +{added}"));
    }
    if kind == Kind::Changed && removed > 0 {
        out.push_str(&format!(" −{removed}"));
    }
    out
}

/// What a call was done to, by the short name a reader knows it by.
fn names_of(kind: Kind, call: &ToolCall) -> Vec<String> {
    let arg = |name: &str| call.args.get(name).and_then(|v| v.as_str());
    let named = |words: &str| match line(words, NAME) {
        said if said.is_empty() => Vec::new(),
        said => vec![said],
    };
    match kind {
        Kind::Read | Kind::Changed => files(call).iter().map(|path| short(path)).collect(),
        Kind::Ran => match ran(call) {
            Ran::Other(command) => named(command),
            Ran::Read(_) | Ran::Searched(_) => Vec::new(),
        },
        Kind::Cell => tools::target(call)
            .map(|code| named(code.trim_start_matches('!')))
            .unwrap_or_default(),
        Kind::Searched => arg("pattern")
            .or_else(|| arg("query"))
            .or_else(|| match ran(call) {
                Ran::Searched(words) => words,
                Ran::Read(_) | Ran::Other(_) => None,
            })
            .map(|words| vec![format!("“{}”", line(first_of(words), NAME))])
            .unwrap_or_default(),
        Kind::Used => named(&call.name.replace('_', " ")),
        Kind::Showed => arg("address").map(|at| vec![short(at)]).unwrap_or_default(),
        Kind::Waited | Kind::Checked | Kind::Todos | Kind::Plan | Kind::Spec => Vec::new(),
    }
}

/// The files a call names: its path, or the head of each part of a patch, `[src/main.rs#1D52]`.
fn files(call: &ToolCall) -> Vec<&str> {
    let arg = |name: &str| call.args.get(name).and_then(|v| v.as_str());
    let path = arg("path")
        .or_else(|| arg("file_path"))
        .or_else(|| match ran(call) {
            Ran::Read(path) => Some(path),
            Ran::Searched(_) | Ran::Other(_) => None,
        });
    let patch = arg("patch").filter(|_| path.is_none()).unwrap_or_default();
    let heads = patch.lines().enumerate().filter_map(|(at, l)| {
        let head = l.strip_prefix('[')?.strip_suffix(']')?;
        match head.split_once('#') {
            Some((path, _)) => Some(path),
            None => (at == 0).then_some(head),
        }
    });
    path.into_iter().chain(heads).collect()
}

/// What a bash call's command did: four in ten of those in real sessions print a file or search.
enum Ran<'a> {
    Read(&'a str),
    Searched(Option<&'a str>),
    Other(&'a str),
}

fn ran(call: &ToolCall) -> Ran<'_> {
    let script = call.args.get("command").and_then(|v| v.as_str());
    let command = command(script.unwrap_or_default());
    let words = words(command);
    let (name, rest) = words.split_first().unwrap_or((&"", &[]));
    // An option's own number is no file and no pattern: `head -n 5 a.rs`.
    let plain = |word: &&&str| !word.starts_with('-') && word.parse::<u64>().is_err();
    let prints = match *name {
        "sed" => rest.first() == Some(&"-n"),
        name => ["cat", "head", "tail", "nl"].contains(&name),
    };
    let least = if *name == "sed" { 2 } else { 1 };
    if prints && rest.iter().filter(plain).count() >= least {
        let path = rest.iter().rfind(plain);
        return path.map_or(Ran::Other(command), |path| Ran::Read(path));
    }
    match *name {
        "grep" | "rg" => Ran::Searched(rest.iter().find(plain).copied()),
        _ => Ran::Other(command),
    }
}

/// The first word of `command`, up to a space no quotes hold, and the rest.
fn word(command: &str) -> (&str, &str) {
    let mut quote = None;
    let end = command.find(|c: char| {
        match quote {
            Some(open) if c == open => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            _ => {}
        }
        quote.is_none() && c.is_whitespace()
    });
    let (word, rest) = command
        .split_at_checked(end.unwrap_or(command.len()))
        .unwrap_or((command, ""));
    (word, rest.trim_start())
}

/// Every word of `command`, out of its quotes.
fn words(command: &str) -> Vec<&str> {
    let (mut words, mut rest) = (Vec::new(), command);
    while !rest.is_empty() {
        let (next, after) = word(rest);
        words.push(next.trim_matches(['"', '\'']));
        rest = after;
    }
    words
}

/// The first of a pattern's alternatives, `a` of `a\|b`: a phone's line holds no more.
fn first_of(pattern: &str) -> &str {
    let mut parts = pattern.split('|').map(|part| part.trim_end_matches('\\'));
    let first = parts.find(|part| !part.is_empty());
    first.unwrap_or(pattern)
}

fn short(path: &str) -> String {
    line(base_name(path), NAME)
}

/// The command a script comes to, past the folder it changes to and up to its plumbing. Incident:
/// most of 6,006 commands began with `cd` and a whole path, and a phone's line held no more.
fn command(script: &str) -> &str {
    let mut rest = script.trim();
    loop {
        let word = rest.split_whitespace().next().unwrap_or_default();
        let note = word.starts_with('#');
        let (first, after) = match note {
            true => rest.split_once('\n').unwrap_or((rest, "")),
            false => cut(rest),
        };
        let first = bare(first.trim());
        // Invariant: all that [`cut`] stops at is passed, or a script led by a redirect never ends.
        let after = after.trim_start_matches(['&', ';', '|', '<', '>', ' ', '\n']);
        let lead = note || first.is_empty() || LEADS.contains(&word);
        if lead && !after.is_empty() {
            rest = after;
            continue;
        }
        return match word {
            "for" | "while" | "if" | "until" => "a script",
            _ if first == "python3" || first.starts_with("python3 -c") => "a Python script",
            _ => first,
        };
    }
}

/// `command` past the variables it is given and its time limit.
fn bare(command: &str) -> &str {
    let mut rest = command;
    loop {
        let (first, after) = word(rest);
        let name = first.split_once('=').map_or("", |(name, _)| name);
        let sets = !name.is_empty() && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric());
        rest = match first {
            "timeout" => word(after).1,
            // Its value is a command's own output, whose spaces are no end of it.
            _ if sets && !(first.contains("$(") && !after.is_empty()) => after,
            _ => return rest.strip_suffix(" -").unwrap_or(rest),
        };
    }
}

/// `script` at the end of its first command: a pipe, a separator, a redirect or a new line that
/// no quotes hold.
fn cut(script: &str) -> (&str, &str) {
    let mut quote = None;
    let mut escaped = false;
    for (at, c) in script.char_indices() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match (quote, c) {
            (_, '\\') if quote != Some('\'') => escaped = true,
            (Some(open), c) if c == open => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '|' | ';' | '\n' | '<' | '>' | '&') => {
                let (first, after) = script.split_at_checked(at).unwrap_or((script, ""));
                // `2>&1`: the number is the redirect's.
                let first = first
                    .strip_suffix(" 2")
                    .filter(|_| c == '>')
                    .unwrap_or(first);
                return (first, after);
            }
            (None, _) => {}
        }
    }
    (script, "")
}

/// What `calls` came to, the first [`PARTS`] kinds named and the steps past them counted; none
/// where no kind of it is one a line names.
pub fn sum(calls: &[&ToolCall]) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut named = 0usize;
    for kind in [
        Kind::Read,
        Kind::Changed,
        Kind::Ran,
        Kind::Cell,
        Kind::Searched,
    ] {
        let of: Vec<&&ToolCall> = calls.iter().filter(|call| Kind::of(call) == kind).collect();
        if of.is_empty() || parts.len() >= PARTS {
            continue;
        }
        let n = match kind {
            Kind::Read | Kind::Changed => {
                let mut paths: Vec<&str> = of.iter().flat_map(|call| files(call)).collect();
                paths.sort_unstable();
                paths.dedup();
                paths.len().max(1)
            }
            _ => of.len(),
        };
        let first = !parts.iter().any(|part| part.starts_with("read"));
        parts.extend(kind.count(n, first));
        named = named.saturating_add(of.len());
    }
    let todos = calls
        .iter()
        .filter(|call| Kind::of(call) == Kind::Todos)
        .count();
    match calls.len().saturating_sub(named).saturating_sub(todos) {
        _ if parts.is_empty() => return None,
        0 => {}
        1 => parts.push("1 more step".to_owned()),
        n => parts.push(format!("{n} more steps")),
    }
    Some(parts.join(", "))
}

/// Whether a call of `batch` has yet to end.
pub fn unfinished(batch: &[&ToolCall]) -> bool {
    let ended = |call: &&ToolCall| {
        matches!(
            call.state,
            ToolState::Done | ToolState::Failed | ToolState::Lost
        )
    };
    !batch.iter().all(ended)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, arg: &str, value: &str) -> ToolCall {
        ToolCall {
            name: name.to_owned(),
            args: format!("{{{arg:?}:{value:?}}}").parse().unwrap_or_default(),
            state: ToolState::Done,
            ..ToolCall::default()
        }
    }

    /// Dies with a line that names the folder a command went to, or its plumbing, and not the
    /// command: the shapes are those of real sessions.
    #[test]
    fn a_command_is_said_past_its_folder_and_up_to_its_plumbing() {
        for (script, said) in [
            (
                "cd ~/atlas-api && cargo test -p api 2>&1 | tail -5",
                "Ran cargo test -p api",
            ),
            (
                "set -e\ncd /a/b; git status --short",
                "Ran git status --short",
            ),
            ("# look first\nls -la src", "Ran ls -la src"),
            ("python3 - <<'EOF'\nprint(1)\nEOF", "Ran a Python script"),
            (
                "echo '== a; b'; RUSTC_WRAPPER= timeout 90 just check",
                "Ran just check",
            ),
            ("D=\"$HOME/a b\"\nls -t", "Ran ls -t"),
            ("> out.txt; ls", "Ran out.txt"),
            (">", "Ran a command"),
            ("for f in a b; do cat $f; done", "Ran a script"),
            ("git log --grep 'a|b; c' é", "Ran git log --grep 'a|b; c' é"),
            ("cd /a/b && sed -n '1,9p' src/é.rs", "Read é.rs"),
            ("sed -n 5p", "Ran sed -n 5p"),
            ("sed -i s/a/b/ x.rs", "Ran sed -i s/a/b/ x.rs"),
            ("head -n 5 src/a.rs | wc -l", "Read a.rs"),
            (
                "grep -rn --include='*.rs' \"valid case\\|other\" .",
                "Searched “valid case”",
            ),
            ("rg", "Searched the files"),
            ("cd /a/b", "Ran cd /a/b"),
            ("", "Ran a command"),
        ] {
            let call = call("bash", "command", script);
            assert_eq!(super::said(&[&call], false), said, "{script:?}");
        }
    }

    /// Dies with a patch's hash or folder in the line, a file said twice, or names past the third.
    #[test]
    fn files_are_said_once_by_name_and_past_three_are_counted() {
        let read = |path: &str| call("read", "path", path);
        let calls = ["a/one.rs", "b/two.rs", "a/one.rs", "three.rs", "four.rs"].map(read);
        let calls: Vec<&ToolCall> = calls.iter().collect();
        assert_eq!(
            said(&calls, false),
            "Read one.rs, two.rs, three.rs and 1 more"
        );
        assert_eq!(sum(&calls).as_deref(), Some("read 4 files"));
        let patch = "[src/main.rs#1D52]\n+let a = [1];\n[src/lib.rs#00AF]\n+x";
        let edit = call("edit", "patch", patch);
        assert_eq!(said(&[&edit], true), "Changing main.rs, lib.rs…");
        let todo = call("todo", "op", "done");
        assert_eq!(said(&[&todo, &edit], false), "Changed main.rs, lib.rs");
        assert_eq!(said(&[&todo], false), "Updated the to-dos");
        assert_eq!(sum(&[&todo]), None, "nothing a line would name");
    }
}
