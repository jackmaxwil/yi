/// Main's `next:` lines in today's words: a tick and a start ride the call that does the work.
pub fn hinted(text: &str) -> String {
    let line = |line: &str| -> String {
        let done = line
            .strip_prefix("next: done ")
            .and_then(|rest| rest.split_once(" evidence=`<command>` <output line> · "));
        let start = line
            .strip_prefix("next: start ")
            .and_then(|rest| rest.split_once(" · "));
        match (done, start) {
            (Some((name, rest)), _) => {
                format!("next: the call that finishes it carries todo `{name} done` · {rest}")
            }
            (None, Some((name, rest))) => {
                format!("next: its first call carries todo `{name}` · {rest}")
            }
            (None, None) => line.to_owned(),
        }
    };
    text.split('\n').map(line).collect::<Vec<_>>().join("\n")
}
