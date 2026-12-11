use yi_runtime::image::{UPDATE_LINE_MAX, UPDATE_LINES_MAX, update};

/// A long release note or a non-UTF-8 byte in `yi update`'s output: every line still comes,
/// one at the cap stays whole, one past it is cut, and past the line cap one row says so.
#[test]
fn relayed_update_lines_are_capped_with_a_row_naming_the_cap()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("yi-update-caps-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let script = dir.join("yi");
    let filler = UPDATE_LINES_MAX - 2;
    let body = format!(
        "#!/bin/sh\nprintf 'bad \\377 byte\\n'\nprintf '%0{at}d\\n' 0\nprintf '%0{over}d\\n' 0\nseq {filler}\nexit 3\n",
        at = UPDATE_LINE_MAX,
        over = UPDATE_LINE_MAX + 1,
    );
    std::fs::write(&script, body)?;
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    let mut rows = Vec::new();
    let ran = update(&script, false, std::time::Duration::from_secs(30), |row| {
        rows.push(row)
    });
    std::fs::remove_dir_all(&dir)?;
    assert_eq!(ran.status.map(|status| status.code()), Ok(Some(3)));
    assert_eq!(rows.len(), UPDATE_LINES_MAX + 1);
    assert_eq!(rows[0], "bad \u{FFFD} byte");
    assert_eq!(rows[1], "0".repeat(UPDATE_LINE_MAX));
    let cut = format!(
        "{} [… kept {UPDATE_LINE_MAX} of {} characters; UPDATE_LINE_MAX = {UPDATE_LINE_MAX}; run `yi update` in a shell for the whole line]",
        "0".repeat(UPDATE_LINE_MAX),
        UPDATE_LINE_MAX + 1
    );
    assert_eq!(rows[2], cut);
    let total = UPDATE_LINES_MAX + 1;
    let row = format!(
        "[… kept {UPDATE_LINES_MAX} of {total} lines; UPDATE_LINES_MAX = {UPDATE_LINES_MAX}; run `yi update` in a shell for every line]"
    );
    assert_eq!(rows.last(), Some(&row));
    assert_eq!(
        ran.last.last().map(String::as_str),
        Some(filler.to_string().as_str())
    );
    Ok(())
}

/// A stalled `yi update` with a child of its own, as `plugin sync` is: past its deadline the whole
/// process group dies, the line cap still speaks, and the deadline is how it failed.
#[test]
fn a_stalled_update_dies_whole_at_its_deadline_and_still_names_the_line_cap()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("yi-update-stall-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let (script, pid) = (dir.join("yi"), dir.join("sleep.pid"));
    let body = format!(
        "#!/bin/sh\nseq {}\nsleep 60 &\necho $! > '{}'\nwait\n",
        UPDATE_LINES_MAX + 1,
        pid.display()
    );
    std::fs::write(&script, body)?;
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    let mut rows = Vec::new();
    let ran = update(&script, false, std::time::Duration::from_secs(1), |row| {
        rows.push(row)
    });
    assert_eq!(
        ran.status.err().as_deref(),
        Some("killed after 1 s (UPDATE_MAX)")
    );
    let total = UPDATE_LINES_MAX + 1;
    let row = format!(
        "[… kept {UPDATE_LINES_MAX} of {total} lines; UPDATE_LINES_MAX = {UPDATE_LINES_MAX}; run `yi update` in a shell for every line]"
    );
    assert_eq!(rows.last(), Some(&row));
    let sleep = std::fs::read_to_string(&pid)?.trim().parse::<i32>()?;
    let sleep = rustix::process::Pid::from_raw(sleep).ok_or("no pid")?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let alive = || {
        let state = std::fs::read_to_string(format!("/proc/{}/stat", sleep.as_raw_nonzero()));
        rustix::process::test_kill_process(sleep).is_ok()
            && state.ok().is_none_or(|stat| {
                !stat
                    .rsplit(')')
                    .next()
                    .is_some_and(|rest| rest.trim_start().starts_with('Z'))
            })
    };
    while alive() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::fs::remove_dir_all(&dir)?;
    assert!(!alive(), "the update's own child outlived its deadline");
    Ok(())
}
