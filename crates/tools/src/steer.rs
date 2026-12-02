use crate::builtins::verb_category;
use yi_permission::{Class, Parsed};

const GREP_ROW: &str = "[grep answers this: pattern=<regex> path=<dir> count for per-file hit counts; its hits \
carry the anchors an edit uses, and a `grep -v test` pipe counts lines holding the word, not test \
modules]";

const READ_ROW: &str = "[read answers this: path=<file> offset=<line> limit=<n>; its rows carry the hashline \
anchors an edit uses, which a shell print of the file leaves out]";

/// Incident: a dogfood session read a whole repository through `sed -n`, `head` and `grep -rn`, and
/// counted `grep -v test` lines as production, because a line filter drops lines holding a word.
pub(crate) fn shell_read_hint(command: &str) -> Option<String> {
    let mut rows = Vec::new();
    let mut index = 0usize;
    for line in command.lines().filter(|line| !line.trim().is_empty()) {
        let Parsed::Segments(segments) = yi_permission::parse(line) else {
            return None;
        };
        for argv in &segments {
            let (assigned, verb) = crate::reduce::program(argv.iter().map(String::as_str))?;
            if yi_permission::classify(argv.get(assigned..)?) != Class::Safe {
                return None;
            }
            let rest: Vec<&str> = argv
                .get(assigned.saturating_add(1)..)?
                .iter()
                .map(String::as_str)
                .collect();
            match shell_read(verb, &rest) {
                Some(row) => rows.push(row),
                None if index > 0 && matches!(verb, "wc" | "sort" | "uniq" | "cut") => {}
                None => return None,
            }
            index = index.saturating_add(1);
        }
    }
    let row = if rows.contains(&GREP_ROW) {
        GREP_ROW
    } else {
        rows.first()?
    };
    Some(row.to_owned())
}

/// The shortest sleep worth a note: below it a wait saves nothing a person would notice.
const WORTH_WAITING_SECS: u64 = 5;

/// What `sleep` is told to wait, in whole seconds: `30`, `30s`, `2m`, `1h`. A fraction or a
/// second word after it is no span this reads.
fn sleep_secs(span: &str) -> Option<u64> {
    let scale = match span.chars().last()? {
        'm' => 60,
        'h' => 3_600,
        _ => 1,
    };
    let digits = span.strip_suffix(['s', 'm', 'h']).unwrap_or(span);
    digits.parse::<u64>().ok()?.checked_mul(scale)
}

/// Incident: 51 commands in 25 sessions opened with a bare `sleep` and 18 were poll loops,
/// each holding a shell for a wait the `wait` tool makes with none.
pub(crate) fn wait_hint(command: &str, context: &crate::ToolContext, cut: bool) -> Option<String> {
    // A cell cannot call `wait`, and a command cut short did not sleep what it names.
    if !context.waits || context.program || cut {
        return None;
    }
    // Incident: read through the permission splitter, which drops a loop's header whenever the
    // command holds `$` or a redirect, `while kill -0 $PID; do sleep 5; done` "only slept 5 s".
    let words: Vec<&str> = command
        .split(|c: char| c.is_whitespace() || c == ';')
        .filter(|word| !word.is_empty())
        .collect();
    if matches!(words.first(), Some(&("while" | "until" | "for"))) {
        let paced = |pair: &[&str]| matches!(pair, ["sleep", span] if sleep_secs(span).is_some());
        return words.windows(2).any(paced).then(|| {
            "[a loop with `sleep` in it: if it waits for something, wait on=\"exec://<command>?every=<n>s\" until=<condition> runs the probe with no shell held and returns when it is met]"
                .to_owned()
        });
    }
    let slept = |step: &str| match *step.split_whitespace().collect::<Vec<_>>() {
        ["sleep", span] => sleep_secs(span),
        _ => None,
    };
    let mut steps = command
        .split(['\n', ';'])
        .flat_map(|step| step.split("&&"))
        .filter(|step| !step.trim().is_empty())
        .peekable();
    let mut secs = 0_u64;
    while let Some(more) = steps.peek().and_then(|step| slept(step)) {
        secs = secs.checked_add(more)?;
        steps.next();
    }
    if secs < WORTH_WAITING_SECS {
        return None;
    }
    let wait = format!("wait on=\"clock://in {secs}s\" waits that long with no shell held");
    Some(match steps.next() {
        None => format!("[this only slept {secs} s: {wait}]"),
        Some(_) => {
            format!("[this slept {secs} s before its work: {wait}, and the rest runs after it]")
        }
    })
}

/// Invariant: a view the hashline bridge tagged already carries its edit anchor in the header
/// above, so the row claiming a shell print leaves anchors out would contradict it.
pub(crate) fn without_read_row(text: &str) -> String {
    text.split_inclusive('\n')
        .filter(|row| row.trim_end_matches('\n') != READ_ROW)
        .collect()
}

fn shell_read(verb: &str, rest: &[&str]) -> Option<&'static str> {
    let quiet = rest.iter().any(|word| {
        matches!(*word, "--quiet" | "--silent")
            || (word.starts_with('-') && !word.starts_with("--") && word.contains('n'))
    });
    match verb_category(verb, rest) {
        "search" => Some(GREP_ROW),
        "read" => match verb {
            "wc" | "file" | "stat" => None,
            "sed" if !quiet => None,
            _ => Some(READ_ROW),
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::wait_hint;

    /// Dies with a note that is false about the command above it: a poll loop told it "only
    /// slept", or a sleep counted wrong. The commands are shapes read out of real sessions.
    #[test]
    fn the_wait_note_reads_the_command_as_the_shell_runs_it() {
        let mut context = crate::ToolContext::new(std::env::temp_dir());
        context.waits = true;
        let wait_hint = |command: &str| wait_hint(command, &context, false);
        let only = |secs: u64| format!("[this only slept {secs} s: ");
        let first = |secs: u64| format!("[this slept {secs} s before its work: ");
        let looped = "[a loop with `sleep` in it: ".to_owned();
        for (command, opens) in [
            ("sleep 5", only(5)),
            ("sleep 2m", only(120)),
            ("sleep 5 && sleep 5", only(10)),
            ("sleep 30\ntail -5 build.log", first(30)),
            ("sleep 120; tail -5 build.log 2>&1", first(120)),
            ("sleep 60 && cat \"$LOG\"", first(60)),
            ("while kill -0 $PID; do sleep 5; done", looped.clone()),
            (
                "until curl -sf localhost:3000 >/dev/null; do sleep 2; done",
                looped.clone(),
            ),
            (
                "while read l; do sleep 10; curl \"$l\"; done < urls",
                looped.clone(),
            ),
            (
                "for i in 1 2 3; do test -f done && break; sleep 5; done",
                looped,
            ),
        ] {
            let note = wait_hint(command);
            assert!(
                note.as_deref().is_some_and(|note| note.starts_with(&opens)),
                "{command}: {note:?}"
            );
        }
        for quiet in [
            "sleep 4; echo x",
            "echo sleep 30",
            "sleep 5 10",
            "sleep 5ms",
            "sleep 0.5",
            "sleep infinity",
            "sleep $N",
            "sleep 30 & make",
            "timeout 60 sleep 30",
            "for f in a b; do echo sleep; done",
            "for f in *; do curl \"$f\"; sleep 0.2; done",
        ] {
            assert_eq!(wait_hint(quiet), None, "{quiet}");
        }
        assert_eq!(
            wait_hint("sleep 4; sleep 1").map(|note| note.contains("5 s")),
            Some(true)
        );
    }
}
