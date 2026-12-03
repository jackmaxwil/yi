use super::{FATAL_DUMP_START, STDERR_KEPT_BYTES, STDERR_SHOWN_CHARS, Stderr};

/// Recorded from a real kernel killed by SIGSEGV in a cell; the venv prefix is scrubbed.
const RECORDED_DUMP: &str = include_str!("../fixtures/sigsegv_stderr.txt");

const CAPS: &str = "shown cap 4096 characters, stored cap 16384 bytes";

fn shown(parts: &[&str]) -> String {
    let mut stderr = Stderr::default();
    parts.iter().for_each(|part| stderr.push(part));
    stderr.shown()
}

#[test]
fn a_crash_dump_is_shown_from_its_first_line_to_the_exit() -> Result<(), String> {
    let shown = shown(&[RECORDED_DUMP]);
    let mut lines = shown.lines();
    let skipped = lines.next().ok_or("empty")?;
    let total = RECORDED_DUMP.chars().count();
    assert!(
        skipped.starts_with(&format!("[… 283 of {total} characters")),
        "{shown}"
    );
    assert_eq!(lines.next(), Some("Fatal Python error: Segmentation fault"));
    let cell = "  File \"/tmp/ohk/ipykernel_18286/524546120.py\", line 2 in <module>";
    assert!(shown.lines().any(|line| line == cell), "{shown}");
    assert!(shown.ends_with("[kernel] unexpected exit signal: 11 (SIGSEGV)\n"));
    Ok(())
}

#[test]
fn stderr_dropped_before_a_dump_counts_in_its_total() {
    let earlier = "é".repeat(STDERR_KEPT_BYTES / 2);
    let shown = shown(&[&earlier, RECORDED_DUMP]);
    let total = earlier.chars().count() + RECORDED_DUMP.chars().count();
    let before = total - (RECORDED_DUMP.chars().count() - 283);
    assert!(
        shown.starts_with(&format!(
            "[… {before} of {total} characters of kernel stderr before the crash dump"
        )),
        "{shown}"
    );
}

#[test]
fn a_dump_past_the_cap_keeps_its_head_and_says_so() {
    let at_cap = format!("{FATAL_DUMP_START}{}", "é".repeat(STDERR_SHOWN_CHARS - 18));
    assert_eq!(shown(&[&at_cap]), at_cap);
    let shown = shown(&[&at_cap, "ü"]);
    assert!(shown.starts_with(&at_cap), "{shown}");
    assert!(shown.ends_with(&format!(
        "[… kept the first 4096 of 4097 characters of the crash dump ({CAPS}); \
         no call returns the rest]"
    )));
}

#[test]
fn stderr_without_a_dump_keeps_its_tail_and_says_so() {
    assert_eq!(shown(&[]), "(empty)");
    let at_cap = "é".repeat(STDERR_SHOWN_CHARS);
    assert_eq!(shown(&[&at_cap]), at_cap);
    assert_eq!(
        shown(&["ü", &at_cap]),
        format!(
            "[… kept the last 4096 of 4097 characters of kernel stderr ({CAPS}); \
             no call returns the rest]\n{at_cap}"
        )
    );
}

#[test]
fn the_stored_cut_counts_what_it_dropped() {
    let at_cap = "é".repeat(STDERR_KEPT_BYTES / 2);
    let mut stderr = Stderr::default();
    stderr.push(&at_cap);
    assert_eq!(
        (stderr.kept.len(), stderr.dropped_chars),
        (STDERR_KEPT_BYTES, 0)
    );
    stderr.push("ü");
    assert_eq!(
        (stderr.kept.len(), stderr.dropped_chars),
        (STDERR_KEPT_BYTES, 1)
    );
    assert!(stderr.shown().starts_with(&format!(
        "[… kept the last 4096 of {} characters of kernel stderr ({CAPS})",
        at_cap.chars().count() + 1
    )));
}
