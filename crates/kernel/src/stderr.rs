const STDERR_TAIL_CAP: usize = 16_384;
const STDERR_SHOWN_CHARS: usize = 4_096;
/// Python's faulthandler opens every fatal-signal dump with this line.
const FATAL_DUMP_START: &str = "Fatal Python error";

/// A crash dump is shown from its first line, the frame that died; other stderr by its tail.
pub(crate) fn shown(stderr: &str) -> String {
    let total = stderr.chars().count();
    let Some(dump) = stderr
        .rfind(FATAL_DUMP_START)
        .and_then(|start| stderr.get(start..))
    else {
        let kept: String = stderr
            .chars()
            .skip(total.saturating_sub(STDERR_SHOWN_CHARS))
            .collect();
        return match total {
            0 => "(empty)".to_owned(),
            1..=STDERR_SHOWN_CHARS => kept,
            _ => format!(
                "[… kept the last {STDERR_SHOWN_CHARS} of {total} characters of kernel stderr \
                 (shown cap {STDERR_SHOWN_CHARS}); no call returns the rest]\n{kept}"
            ),
        };
    };
    let dump_chars = dump.chars().count();
    let mut out = match total.saturating_sub(dump_chars) {
        0 => String::new(),
        earlier => format!(
            "[… {earlier} earlier characters of kernel stderr not shown; the crash dump starts here]\n"
        ),
    };
    out.extend(dump.chars().take(STDERR_SHOWN_CHARS));
    if dump_chars > STDERR_SHOWN_CHARS {
        out.push_str(&format!(
            "\n[… kept the first {STDERR_SHOWN_CHARS} of {dump_chars} characters of the crash dump \
             (shown cap {STDERR_SHOWN_CHARS}); no call returns the rest]"
        ));
    }
    out
}

pub(crate) fn trim_tail(text: &mut String) {
    if text.len() > STDERR_TAIL_CAP {
        let boundary = text
            .char_indices()
            .map(|(index, _)| index)
            .find(|index| *index >= text.len() - STDERR_TAIL_CAP)
            .unwrap_or(0);
        text.drain(..boundary);
    }
}

#[cfg(test)]
mod tests {
    use super::{FATAL_DUMP_START, STDERR_SHOWN_CHARS, shown};

    /// Recorded from a real kernel killed by SIGSEGV in a cell; the venv prefix is scrubbed.
    const RECORDED_DUMP: &str = include_str!("../tests/fixtures/sigsegv_stderr.txt");

    #[test]
    fn a_crash_dump_is_shown_from_its_first_line_to_the_exit() -> Result<(), String> {
        let shown = shown(RECORDED_DUMP);
        let mut lines = shown.lines();
        let skipped = lines.next().ok_or("empty")?;
        assert!(skipped.starts_with("[… 283 earlier characters"), "{shown}");
        assert_eq!(lines.next(), Some("Fatal Python error: Segmentation fault"));
        let cell = "  File \"/tmp/ohk/ipykernel_18286/524546120.py\", line 2 in <module>";
        assert!(shown.lines().any(|line| line == cell), "{shown}");
        assert!(shown.ends_with("[kernel] unexpected exit signal: 11 (SIGSEGV)\n"));
        Ok(())
    }

    #[test]
    fn a_dump_past_the_cap_keeps_its_head_and_says_so() {
        let at_cap = format!("{FATAL_DUMP_START}{}", "é".repeat(STDERR_SHOWN_CHARS - 18));
        assert_eq!(shown(&at_cap), at_cap);
        let shown = shown(&format!("{at_cap}ü"));
        assert!(shown.starts_with(&at_cap), "{shown}");
        assert!(shown.ends_with(
            "[… kept the first 4096 of 4097 characters of the crash dump (shown cap 4096); \
             no call returns the rest]"
        ));
    }

    #[test]
    fn stderr_without_a_dump_keeps_its_tail_and_says_so() {
        assert_eq!(shown(""), "(empty)");
        let at_cap = "é".repeat(STDERR_SHOWN_CHARS);
        assert_eq!(shown(&at_cap), at_cap);
        assert_eq!(
            shown(&format!("ü{at_cap}")),
            format!(
                "[… kept the last 4096 of 4097 characters of kernel stderr (shown cap 4096); \
                 no call returns the rest]\n{at_cap}"
            )
        );
    }
}
