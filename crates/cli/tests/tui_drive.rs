use std::error::Error;
use std::path::Path;
use std::process::Command;

use crate::scratch::Scratch;
use crate::session_files::{frame_entries, frames_text, session_files, swap_command};
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

/// The headless drive every scene runs from its scratch home and session dir.
fn drive(dir: &Scratch, keys: &Path, frames: &Path) -> std::io::Result<Command> {
    let home = dir.home()?;
    let mut command = yi_command(&home);
    command
        .args([
            "tui",
            "--headless",
            "--model",
            "faux/faux-1",
            "--session-dir",
        ])
        .arg(dir.join("sessions"))
        .arg("--keys")
        .arg(keys)
        .arg("--frames")
        .arg(frames);
    Ok(command)
}

#[test]
fn headless_drive_renders_a_turn_and_dumps_frames() -> TestResult {
    let dir = Scratch::new("yi-tui-drive")?;
    let keys = dir.join("script.keys");
    std::fs::write(
        &keys,
        // No sleep between Enter and the second `wait-idle`: 0.43.2 made
        // `wait-idle` count submissions against `AgentStart`, so the gap the
        // sleep covered is closed by the barrier itself.
        "wait-idle 10000\ntype follow-up\nkey enter\nwait-idle 10000\nquit\n",
    )?;
    let frames = dir.join("frames");

    let output = drive(&dir, &keys, &frames)?.arg("ping").output()?;
    assert!(
        output.status.success(),
        "drive run must exit 0: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let all_frames = frames_text(&frames)?;
    for needle in ["┃   ping", "faux: ping", "┃   follow-up", "╭", "faux-1"] {
        assert!(
            all_frames.contains(needle),
            "frames must show the rendered UI ({needle} missing)"
        );
    }
    Ok(())
}

/// A rewind has to be visible: the undone exchange leaves the transcript, the
/// message it undid comes back to the composer unsent, and a row says the files stayed.
#[test]
fn rewinding_removes_the_exchange_and_restores_the_message() -> TestResult {
    let dir = Scratch::new("yi-tui-rewind")?;
    let keys = dir.join("script.keys");
    std::fs::write(
        &keys,
        // The two remaining barriers are rendered facts — the tree overlay is
        // open, the rewound text is back in the composer. As fixed sleeps they
        // rewound the wrong exchange whenever the runner was loaded.
        "wait-idle 10000\ntype second question\nkey enter\nwait-idle 10000\n\
         key esc\nkey esc\nwait-frame 10000 Session Tree\n\
         key up\nkey enter\nwait-frame 10000 \u{2502}second question\nquit\n",
    )?;
    let frames = dir.join("frames");

    let output = drive(&dir, &keys, &frames)?
        .arg("--cwd")
        .arg(&dir)
        .args(["--size", "160x30", "first question"])
        .output()?;
    assert!(
        output.status.success(),
        "drive run must exit 0: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let entries = frame_entries(&frames)?;
    let last = entries.last().ok_or("no frames dumped")?;
    let final_frame = std::fs::read_to_string(last.path())?;

    assert!(
        final_frame.contains("first question"),
        "the kept turn stays: {final_frame}"
    );
    let notice = final_frame
        .lines()
        .map(|row| row.trim_matches(|c: char| !c.is_alphanumeric()))
        .find(|row| row.starts_with("conversation rewound"));
    assert_eq!(
        notice,
        Some(
            "conversation rewound; files stay as the abandoned branch left them; /undo restores the last turn's edits"
        ),
        "the solo rewind says it never touched the files: {final_frame}"
    );
    assert!(
        !final_frame.contains("┃   second question"),
        "the rewound user turn leaves the transcript: {final_frame}"
    );
    assert!(
        final_frame.contains("│second question"),
        "the rewound message returns to the composer: {final_frame}"
    );
    Ok(())
}

/// Dies with an `@` picker over 101 files that searched only the first 100: typing the last
/// file's name matched nothing, and Enter on no match dropped the typed text from the composer.
#[test]
fn the_at_picker_over_101_files_reaches_the_last_by_typing_its_name() -> TestResult {
    let dir = Scratch::new("yi-tui-picker")?;
    let tree = dir.join("tree");
    std::fs::create_dir_all(&tree)?;
    for n in 0..101 {
        std::fs::write(tree.join(format!("f{n:03}.txt")), "x")?;
    }
    let keys = dir.join("script.keys");
    std::fs::write(
        &keys,
        "wait-idle 10000\ntype @\nwait-frame 10000 \u{2026} 91 more\n\
         type f100\nkey enter\nwait-frame 10000 !@f100\n\
         wait-frame 10000 \u{2502}f100.txt\nquit\n",
    )?;
    let frames = dir.join("frames");

    let output = drive(&dir, &keys, &frames)?
        .arg("--cwd")
        .arg(&tree)
        .arg("ping")
        .output()?;
    assert!(
        output.status.success(),
        "the composer never held the file typed into the picker: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn slash_new_swaps_the_session_and_clears_the_transcript() -> TestResult {
    let dir = Scratch::new("yi-tui-new")?;
    let keys = dir.join("script.keys");
    std::fs::write(
        &keys,
        // `!` waits for the text to leave: /new is done exactly when the first
        // turn is off the screen, which is also what the assertion checks.
        "wait-idle 10000\nkey /\ntype new\nkey enter\n\
         wait-frame 10000 !faux: ping\nquit\n",
    )?;
    let frames = dir.join("frames");
    let sessions = dir.join("sessions");

    let output = drive(&dir, &keys, &frames)?.arg("ping").output()?;
    assert!(
        output.status.success(),
        "drive run must exit 0: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let entries = frame_entries(&frames)?;
    let rendered: Vec<String> = entries
        .iter()
        .map(|entry| std::fs::read_to_string(entry.path()))
        .collect::<Result<_, _>>()?;
    assert!(
        rendered.iter().any(|frame| frame.contains("faux: ping")),
        "the first turn must reach the screen before /new"
    );
    let last = rendered
        .last()
        .ok_or("the drive dumps at least one frame")?;
    assert!(
        !last.contains("faux: ping") && !last.contains("┃   ping"),
        "/new leaves the transcript empty: {last}"
    );

    assert_eq!(
        session_files(&sessions)?.len(),
        2,
        "/new writes a second session file beside the first"
    );
    Ok(())
}

/// Plan, undo, permissions, compact and sessions all answer for this session.
#[test]
fn plan_and_undo_answer_for_the_session_the_turn_ran_in() -> TestResult {
    let dir = Scratch::new("yi-tui-surfaces")?;
    let work = dir.join("work");
    std::fs::create_dir_all(&work)?;
    let keys = dir.join("script.keys");
    std::fs::write(
        &keys,
        "wait-idle 10000\nkey /\ntype plan\nkey enter\nwait-frame 10000 /plan: no plan\n\
         key /\ntype undo\nkey enter\nwait-frame 10000 /undo: nothing to restore\n\
         key /\ntype permissions\nkey enter\nwait-frame 10000 permission mode:\nkey /\n\
         type permissions yolo\nkey enter\nwait-frame 10000 permission mode: yolo\nkey /\n\
         type compact\nkey enter\nwait-frame 10000 nothing to compact\nkey /\n\
         type sessions\nkey enter\nwait-frame 10000 ago\nquit\n",
    )?;
    let frames = dir.join("frames");

    let output = drive(&dir, &keys, &frames)?
        .arg("--cwd")
        .arg(&work)
        .arg("ping")
        .output()?;
    assert!(
        output.status.success(),
        "drive run must exit 0: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let entries = frame_entries(&frames)?;
    let last = entries.last().ok_or("no frames dumped")?;
    let final_frame = std::fs::read_to_string(last.path())?;
    let all_frames = frames_text(&frames)?;
    for needle in [
        "/plan: no plan is open",
        "/undo: nothing to restore",
        "permission mode: yolo",
        "nothing to compact",
    ] {
        assert!(
            all_frames.contains(needle),
            "{needle} must reach this session: {final_frame}"
        );
    }
    // The age label counts wall-clock seconds, so a loaded run reads "1s ago" or more: the
    // /sessions row is matched by this session's id, read from its file, not by its age.
    let ids: Vec<String> = session_files(&dir.join("sessions"))?
        .iter()
        .filter_map(|path| Some(path.file_stem()?.to_str()?.split_once('_')?.1.to_owned()))
        .collect();
    let [id] = ids.as_slice() else {
        return Err(format!("one session file expected: {ids:?}").into());
    };
    assert!(
        final_frame.lines().any(|line| line
            .split_once(id.as_str())
            .is_some_and(|(_, age)| age.contains(" ago"))),
        "/sessions must list {id} with its age: {final_frame}"
    );
    Ok(())
}

/// Ctrl+R searches submitted prompts; Enter accepts a match as a draft and
/// does not start another turn.
#[test]
fn reverse_search_enter_accepts_a_match_without_submitting() -> TestResult {
    let dir = Scratch::new("yi-tui-isearch")?;
    let keys = dir.join("script.keys");
    std::fs::write(
        &keys,
        "wait-idle 10000\ntype findme\nkey enter\nwait-idle 10000\n\
         type draft\nkey ctrl-r\nwait-frame 10000 reverse-i-search\n\
         type findme\nwait-frame 10000 reverse-i-search: findme\nkey enter\n\
         wait-frame 10000 !reverse-i-search\nquit\n",
    )?;
    let frames = dir.join("frames");

    let output = drive(&dir, &keys, &frames)?.arg("ping").output()?;
    assert!(
        output.status.success(),
        "drive run must exit 0: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let entries = frame_entries(&frames)?;
    let all_frames = frames_text(&frames)?;
    assert!(
        all_frames.contains("reverse-i-search: findme"),
        "frames must show the query on a hit: {all_frames}"
    );
    let last = entries.last().ok_or("no frames dumped")?;
    let final_frame = std::fs::read_to_string(last.path())?;
    assert!(
        !final_frame.contains("reverse-i-search"),
        "Enter must leave search: {final_frame}"
    );
    assert_eq!(
        final_frame.matches("┃   findme").count(),
        1,
        "Enter accepts the preview; it must not submit a third turn: {final_frame}"
    );
    assert!(
        final_frame.contains("│findme"),
        "the accepted match stays in the composer: {final_frame}"
    );
    Ok(())
}

/// `--deadline` seconds arrive straight off the command line, and
/// `Instant + Duration` panics rather than saturating: an unclamped value
/// aborted the process at 101 before the loop ran a single step.
#[test]
fn an_absurd_deadline_is_clamped_rather_than_panicking() -> TestResult {
    let dir = Scratch::new("yi-tui-deadline")?;
    let home = dir.home()?;
    let keys = dir.join("keys");
    std::fs::write(&keys, "quit\n")?;
    let output = yi_command(&home)
        .args([
            "tui",
            "--headless",
            "--model",
            "faux/faux-1",
            "--session-dir",
            &dir.join("sessions").display().to_string(),
            "--keys",
            &keys.display().to_string(),
            "--deadline",
            &u64::MAX.to_string(),
        ])
        .output()?;
    assert_ne!(
        output.status.code(),
        Some(101),
        "a panic, not a clamp: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

/// Dies with every headless frame 80 columns wide: the size was fixed, so no proof could show
/// how the status row lays out on a wide screen.
#[test]
fn a_headless_drive_renders_at_the_size_it_is_given() -> TestResult {
    let dir = Scratch::new("yi-tui-size")?;
    let home = dir.home()?;
    let keys = dir.join("keys");
    std::fs::write(&keys, "wait-frame 5000 faux-1\nquit\n")?;
    let frames = dir.join("frames");
    let output = drive(&dir, &keys, &frames)?
        .args(["--size", "254x30"])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let entries = frame_entries(&frames)?;
    let last = std::fs::read_to_string(entries.last().ok_or("no frames dumped")?.path())?;
    let widest = last
        .lines()
        .map(|line| line.trim_matches('"').chars().count())
        .max();
    assert_eq!(widest, Some(254), "{last}");
    assert_eq!(last.lines().count(), 30, "{last}");
    for refused in ["1x1", "1001x30", "254x501"] {
        let output = yi_command(&home)
            .args([
                "tui",
                "--headless",
                "--model",
                "faux/faux-1",
                "--size",
                refused,
            ])
            .output()?;
        assert_eq!(
            output.status.code(),
            Some(2),
            "{refused} is refused, not clamped"
        );
    }
    Ok(())
}

/// Dies with a solo start that says nothing about the helper roles left unset: the next-prompt
/// suggester shipped and never appeared because `models.suggester` was unset and no row said so.
#[test]
fn a_solo_start_names_each_model_role_left_unset() -> TestResult {
    let dir = Scratch::new("yi-tui-roles")?;
    let keys = dir.join("keys");
    std::fs::write(&keys, "wait-frame 5000 faux-1\nquit\n")?;
    let frames = dir.join("frames");
    let output = drive(&dir, &keys, &frames)?
        .args(["--size", "250x30"])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let entries = frame_entries(&frames)?;
    let last = std::fs::read_to_string(entries.last().ok_or("no frames dumped")?.path())?;
    let row = "· model roles not set: advisor (no review of the work), selector (cut bash output \
               is not narrowed), rewriter (drafts are sent as typed), suggester (no next-prompt \
               line) · set them in yi console under Settings > Models";
    assert!(
        last.lines()
            .any(|line| line.trim_matches('"').trim() == row),
        "{last}"
    );
    Ok(())
}

/// A scene names the moment it wants seen: each `snap` keeps the frame drawn at its own step, as
/// text and as a still cast, not whatever the script ended on.
#[test]
fn a_snap_keeps_the_frame_of_its_own_step() -> TestResult {
    let dir = Scratch::new("yi-tui-snap")?;
    let home = dir.home()?;
    let keys = dir.join("keys");
    std::fs::write(
        &keys,
        "wait-frame 5000 faux-1\ntype first\nsnap early\ntype  second\nsnap late\nquit\n",
    )?;
    let frames = dir.join("frames");
    let output = drive(&dir, &keys, &frames)?.output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let early = std::fs::read_to_string(frames.join("snap-early.txt"))?;
    let late = std::fs::read_to_string(frames.join("snap-late.txt"))?;
    assert!(
        early.contains("│first ") && !early.contains("second"),
        "{early}"
    );
    assert!(late.contains("│first second"), "{late}");
    let still = std::fs::read_to_string(frames.join("snap-early.cast"))?;
    assert!(still.starts_with("{\"version\":2"), "{still}");
    for (script, why) in [
        ("snap ../escape\nquit\n", "is not [a-z0-9_-]+"),
        ("snap a\nsnap a\nquit\n", "appears twice"),
    ] {
        std::fs::write(&keys, script)?;
        let refused = yi_command(&home)
            .args(["tui", "--headless", "--model", "faux/faux-1", "--keys"])
            .arg(&keys)
            .arg("--frames")
            .arg(&frames)
            .output()?;
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(
            !refused.status.success() && stderr.contains(why),
            "{script:?}: {stderr}"
        );
    }
    Ok(())
}

/// A frozen scene moves only when it ticks: a held turn shows no reply, each tick reveals more of
/// it, and real time passing between two snaps changes nothing on screen.
#[test]
fn a_frozen_scene_moves_only_when_it_ticks() -> TestResult {
    let dir = Scratch::new("yi-tui-frozen")?;
    let cassette = dir.join("cassette.jsonl");
    std::fs::write(
        &cassette,
        cassette_lines(&[], &"The rail is calmer now. ".repeat(12)),
    )?;
    let keys = dir.join("keys");
    std::fs::write(
        &keys,
        "wait-frame 5000 faux-1\nhold text_delta 2\ntype calm the rail\nkey enter\nwait 300\n\
         tick 2000\nsnap held\nrelease\nsnap-strip reveal 3 120\nwait 300\nsnap later\nquit\n",
    )?;
    let frames = dir.join("frames");
    let run = |script: &std::path::Path| -> std::io::Result<std::process::Output> {
        drive(&dir, script, &frames)?
            .args(["--faux"])
            .arg(&cassette)
            .output()
    };
    let output = run(&keys)?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let snap = |name: &str| std::fs::read_to_string(frames.join(format!("snap-{name}.txt")));
    // Faux streams 16 characters a delta, so a stream held before its second shows only the first.
    let held = snap("held")?;
    assert!(
        held.contains("The rail is calm") && !held.contains("calmer"),
        "{held}"
    );
    let shown = |text: &str| text.matches("calmer").count();
    let (first, last) = (snap("reveal-00")?, snap("reveal-02")?);
    assert!(shown(&last) > shown(&first), "{first}\n{last}");
    assert_eq!(snap("later")?, last, "real time moved a frozen frame");

    std::fs::write(&keys, "hold toolcall_start\nrelease\nquit\n")?;
    let unreached = run(&keys)?;
    let stderr = String::from_utf8_lossy(&unreached.stderr);
    assert!(
        !unreached.status.success() && stderr.contains("never reached its hold"),
        "{stderr}"
    );
    Ok(())
}

/// A cassette cut from a recorded session streams at the recorded cadence, and on a frozen clock
/// only the clock moves it: the same ticks show the same words on every run, whatever the wall
/// did between them.
#[test]
fn a_recorded_reply_streams_over_its_recorded_time_on_the_frozen_clock() -> TestResult {
    let dir = Scratch::new("yi-tui-paced")?;
    let cassette = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/proof/tui_see/paced.jsonl");
    let keys = dir.join("keys");
    std::fs::write(
        &keys,
        "wait-frame 5000 faux-1\ntype what tools do you have available?\nkey enter\n\
         wait-frame 5000 what tools do you have\nsnap start\ntick 2000\nsnap early\n\
         tick 3000\nsnap middle\ntick 20000\nwait-idle 10000\nsnap done\nquit\n",
    )?;
    let run = |frames: &std::path::Path| -> std::io::Result<std::process::Output> {
        drive(&dir, &keys, frames)?
            .args(["--faux"])
            .arg(&cassette)
            .output()
    };
    let (first, second) = (dir.join("first"), dir.join("second"));
    for frames in [&first, &second] {
        let output = run(frames)?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    // Incident: the status row shows the session id's last eight hexadecimal digits, so two runs
    // differed in that row alone; the old mask only recognized a timestamp-prefixed display.
    let snap = |frames: &std::path::Path, name: &str| {
        std::fs::read_to_string(frames.join(format!("snap-{name}.txt"))).map(|frame| {
            let masked = |word: &str| match word.len() == 8
                && word.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                true => "<id>".to_owned(),
                false => word.to_owned(),
            };
            frame.split(' ').map(masked).collect::<Vec<_>>().join(" ")
        })
    };
    // The reply took 7.7 s: 984 characters in 62 deltas, the first two the thought.
    let (start, early, middle) = (
        snap(&first, "start")?,
        snap(&first, "early")?,
        snap(&first, "middle")?,
    );
    assert!(!start.contains("Core tools"), "{start}");
    assert!(
        early.contains("Core tools") && !early.contains("ipython"),
        "{early}"
    );
    assert!(
        middle.contains("ipython") && !middle.contains("get_context"),
        "{middle}"
    );
    assert!(snap(&first, "done")?.contains("installed skills"));
    // `done` is left out: the turn's end reaches the screen in real time after the last delta,
    // so the clock it is stamped with (`25s` or `7s` in its footer) is the run's, not the stream's.
    for name in ["start", "early", "middle"] {
        assert_eq!(
            snap(&first, name)?,
            snap(&second, name)?,
            "{name} differed between two runs"
        );
    }
    Ok(())
}

/// Over `--control`, `wait-idle` answers once the typed turn has ended, a `tick` waits for an
/// armed hold, and a step only the keyboard plays is refused rather than dropped.
#[test]
fn an_interactive_run_plays_timing_steps_from_its_control_socket() -> TestResult {
    use std::io::{BufRead, Write};
    let dir = Scratch::new("yi-tui-control")?;
    let home = dir.home()?;
    let cassette = dir.join("cassette.jsonl");
    let held = "The rail is calmer now. ".repeat(6);
    std::fs::write(
        &cassette,
        cassette_lines(&[], "First reply.") + &cassette_lines(&[], &held),
    )?;
    let socket = dir.unix_socket("c.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket)?;
    let sessions = dir.join("sessions");
    let mut pty = crate::pty::pty_command(&home, &dir)
        .arg("--stdin")
        .args(["--", "tui", "--model", "faux/faux-1", "--faux"])
        .arg(&cassette)
        .arg("--session-dir")
        .arg(&sessions)
        .arg("--control")
        .arg(&socket)
        .stdin(std::process::Stdio::piped())
        .spawn()?;
    let mut keys = pty.stdin.take().ok_or("no stdin")?;
    keys.write_all(b"first\r")?;
    listener.set_nonblocking(true)?;
    let started = std::time::Instant::now();
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(_) if started.elapsed() < std::time::Duration::from_secs(10) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(error) => return Err(format!("the run never connected: {error}").into()),
        }
    };
    stream.set_nonblocking(false)?;
    let mut control = (std::io::BufReader::new(stream.try_clone()?), stream);
    type Channel = (
        std::io::BufReader<std::os::unix::net::UnixStream>,
        std::os::unix::net::UnixStream,
    );
    fn answer(control: &mut Channel, wait_ms: u64) -> std::io::Result<String> {
        let wait = std::time::Duration::from_millis(wait_ms);
        control.1.set_read_timeout(Some(wait))?;
        let mut line = String::new();
        control.0.read_line(&mut line)?;
        Ok(line.trim_end().to_owned())
    }
    fn ask(control: &mut Channel, step: &str) -> std::io::Result<String> {
        writeln!(control.1, "{step}")?;
        answer(control, 20_000)
    }
    let stored = || -> std::io::Result<String> {
        session_files(&sessions)?
            .iter()
            .map(std::fs::read_to_string)
            .collect()
    };
    assert_eq!(ask(&mut control, "wait-idle 8000")?, "ok");
    assert!(
        stored()?.contains("First reply."),
        "idle before the turn ended"
    );
    assert_eq!(ask(&mut control, "hold text_delta 2")?, "ok");
    writeln!(control.1, "tick 400")?;
    assert!(
        answer(&mut control, 300).is_err(),
        "a tick ran before its hold was reached"
    );
    keys.write_all(b"second\r")?;
    assert_eq!(answer(&mut control, 20_000)?, "ok");
    assert!(!stored()?.contains("The rail"), "the held reply was stored");
    assert_eq!(ask(&mut control, "release")?, "ok");
    assert_eq!(ask(&mut control, "tick 8000")?, "ok");
    assert_eq!(ask(&mut control, "wait-idle 8000")?, "ok");
    assert!(stored()?.contains(held.trim_end()), "{}", stored()?);
    let refused = ask(&mut control, "type x")?;
    assert!(refused.starts_with("error: "), "{refused}");
    pty.kill()?;
    pty.wait()?;
    Ok(())
}

/// One path for `--record` and `--snap` left the still truncating the
/// recording still open on it, and the run exited 0 having lost it.
#[test]
fn one_path_for_both_capture_sinks_is_refused() -> TestResult {
    let dir = Scratch::new("yi-tui-samepath")?;
    let home = dir.home()?;
    let keys = dir.join("keys");
    std::fs::write(&keys, "quit\n")?;
    let both = dir.join("both.cast");
    let output = yi_command(&home)
        .args([
            "tui",
            "--headless",
            "--model",
            "faux/faux-1",
            "--session-dir",
            &dir.join("sessions").display().to_string(),
            "--keys",
            &keys.display().to_string(),
            "--record",
            &both.display().to_string(),
            "--snap",
            &both.display().to_string(),
        ])
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("different files"), "{stderr}");
    Ok(())
}

/// Dies with the cassette dropped on the console road: `yi console --faux` reused a listening
/// daemon that never saw the cassette, so the scripted family met a real model. A headless
/// console is a client of the same daemon, and `yi serve` never hands the cassette to its
/// workers (#943).
#[test]
fn a_cassette_is_refused_where_it_cannot_reach_the_model() -> TestResult {
    let dir = Scratch::new("yi-faux-console")?;
    let cassette = dir.join("cassette.jsonl");
    std::fs::write(&cassette, "")?;
    let cassette = cassette.display().to_string();
    let socket = dir.join("daemon.sock").display().to_string();
    for road in [
        vec!["console", "--faux", &cassette],
        vec!["console", "--headless", "--faux", &cassette],
        vec!["serve", "--socket", &socket, "--faux", &cassette],
    ] {
        let mut child = yi_command(dir.home()?.as_path())
            .args(&road)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()?;
        // An accepted road starts a daemon that never exits; the refusal is immediate.
        let started = std::time::Instant::now();
        while child.try_wait()?.is_none() {
            if started.elapsed() > std::time::Duration::from_secs(5) {
                child.kill()?;
                child.wait()?;
                return Err(format!("{road:?} was accepted: still running after 5 s").into());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let output = child.wait_with_output()?;
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(output.status.code(), Some(2), "{road:?}: {stderr}");
        assert!(
            stderr.contains("--faux runs in-process only"),
            "{road:?}: {stderr}"
        );
    }
    Ok(())
}

/// Incident (#943): `--faux` with `--model openrouter/…` swapped nothing in, and the drive sent
/// a real request to OpenRouter; only the placeholder key's 401 kept it unbilled. Every egress
/// rides the proxy here, so any connection the listener sees left the process.
#[test]
fn a_cassette_run_with_a_routed_model_stays_offline() -> TestResult {
    let dir = Scratch::new("yi-faux-offline")?;
    // No `dir.home()`: its prewarm-off config would hide the kernel's venv install.
    let home = dir.join("home");
    std::fs::create_dir_all(&home)?;
    let (address, seen) = recorder()?;
    let cassette = dir.join("cassette.jsonl");
    std::fs::write(&cassette, cassette_lines(&[], "scripted and offline"))?;
    let keys = dir.join("script.keys");
    std::fs::write(&keys, "wait-idle 20000\nquit\n")?;
    let frames = dir.join("frames");
    let mut command = yi_command(&home);
    command.args([
        "tui",
        "--headless",
        "--model",
        "openrouter/anthropic/claude-opus-5",
        "--faux",
        &cassette.display().to_string(),
        "--session-dir",
        &dir.join("sessions").display().to_string(),
        "--keys",
        &keys.display().to_string(),
        "--frames",
        &frames.display().to_string(),
        "--deadline",
        "30",
        "ping",
    ]);
    let output = offline(&mut command, &address).output()?;
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "drive run must exit 0: {stderr}");
    // A refresh thread may still be dialing after the drive quits.
    std::thread::sleep(std::time::Duration::from_millis(500));
    let seen = seen.lock().map_err(|_| "proxy log")?.clone();
    assert!(seen.is_empty(), "--faux left the process: {seen:?}");
    let all_frames = frames_text(&frames)?;
    for needle in ["scripted and offline", "claude-opus-5"] {
        assert!(
            all_frames.contains(needle),
            "{needle} missing from the frames"
        );
    }
    Ok(())
}

/// Seen in the console: a blocked todo's row ran off the right edge mid-word. Through the real
/// draw path at 60 columns the panel wraps its title and its question whole: nothing is cut.
#[test]
fn a_todo_wider_than_the_screen_wraps_whole_above_the_composer() -> TestResult {
    let dir = Scratch::new("yi-tui-hud-fit")?;
    let label = "Put a check that cannot run here to the classifier via accepted_by_user";
    let cassette = dir.join("cassette.jsonl");
    std::fs::write(
        &cassette,
        cassette_lines(
            &[
                (
                    "todo",
                    serde_json::json!({"op": "set", "list": format!("## Tasks\n- [ ] {label}")}),
                ),
                (
                    "todo",
                    serde_json::json!({"op": "block", "label": label, "on": "user", "note": "the forge is not reachable from this sandbox"}),
                ),
            ],
            "Blocked on you.",
        ),
    )?;
    let keys = dir.join("script.keys");
    std::fs::write(&keys, "wait-idle 20000\nquit\n")?;
    let frames = dir.join("frames");
    let output = drive(&dir, &keys, &frames)?
        .args(["--here", "--faux"])
        .arg(&cassette)
        .arg("--cwd")
        .arg(&dir)
        .args(["--size", "60x30", "set up the check"])
        .output()?;
    assert!(
        output.status.success(),
        "drive run must exit 0: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let entries = frame_entries(&frames)?;
    let last = entries.last().ok_or("no frame")?;
    let screen = std::fs::read_to_string(last.path())?;
    let rows: Vec<&str> = screen.lines().map(|line| line.trim_matches('"')).collect();
    let top = (rows.iter().position(|row| row.starts_with(" Plan  ")))
        .ok_or_else(|| format!("no panel:\n{screen}"))?;
    let panel: Vec<&str> = (rows.iter().skip(top).copied())
        .take_while(|row| !row.trim_start().starts_with('╭'))
        .collect();
    for row in &panel {
        assert!(
            row.chars().count() <= 60,
            "a row runs past the edge: {row:?}"
        );
        assert!(!row.trim_end().ends_with('…'), "a row is cut: {row:?}");
    }
    let said = panel.join(" ");
    let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
    for whole in [
        "? Needs you",
        label,
        "the forge is not reachable from this sandbox",
    ] {
        assert!(said.contains(whole), "{whole:?} is not whole in {panel:#?}");
    }
    Ok(())
}

/// A loopback listener every connection lands on; it logs each one's first line.
fn recorder() -> std::io::Result<(String, std::sync::Arc<std::sync::Mutex<Vec<String>>>)> {
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = format!("http://{}", listener.local_addr()?);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = std::sync::Arc::clone(&seen);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(1)));
            let mut head = [0u8; 256];
            let read = stream.read(&mut head).unwrap_or(0);
            let line = String::from_utf8_lossy(head.get(..read).unwrap_or_default());
            if let Ok(mut log) = log.lock() {
                log.push(line.lines().next().unwrap_or_default().to_owned());
            }
        }
    });
    Ok((address, seen))
}

/// Every proxy variable at the recorder, and a placeholder key so a leak gets as far as a request.
fn offline<'a>(command: &'a mut Command, address: &str) -> &'a mut Command {
    command
        .env("OPENROUTER_API_KEY", "sk-or-placeholder")
        .env("HTTPS_PROXY", address)
        .env("HTTP_PROXY", address)
        .env("ALL_PROXY", address)
        .env_remove("https_proxy")
        .env_remove("http_proxy")
        .env_remove("all_proxy")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
}

/// The review of #960: a `--faux` run outside a drive claimed a lane, and the claim fetched
/// `origin` (over ssh, past any proxy); and a classifier sidecar was a second road out. The
/// origin and the sidecar are the recorder itself, so both would land on it.
#[test]
fn a_cassette_run_in_a_repo_with_an_origin_and_a_classifier_stays_offline() -> TestResult {
    let dir = Scratch::new("yi-faux-origin")?;
    let (address, seen) = recorder()?;
    let home = dir.join("home");
    std::fs::create_dir_all(home.join(".yi/skills/land"))?;
    std::fs::write(
        home.join(".yi/config.json"),
        serde_json::json!({
            "kernel": {"prewarm": false},
            "models": {"classifier": "english"},
            "classifier": {"url": address},
        })
        .to_string(),
    )?;
    std::fs::write(
        home.join(".yi/skills/land/SKILL.md"),
        "---\nname: land\ndescription: land a branch\ntrigger: land\n---\nLand it.\n",
    )?;
    let project = dir.join("project");
    std::fs::create_dir_all(&project)?;
    std::fs::write(project.join("README.md"), "trunk\n")?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "README.md"],
        &[
            "-c",
            "user.email=yi@example.com",
            "-c",
            "user.name=yi",
            "commit",
            "-q",
            "-m",
            "init",
        ],
        &["remote", "add", "origin", &format!("{address}/r.git")],
    ] {
        #[expect(
            clippy::disallowed_methods,
            reason = "the fixture repository is built with the real git the lane claim runs"
        )]
        let status = Command::new("git")
            .args(args)
            .current_dir(&project)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status()?;
        assert!(status.success(), "git {args:?}");
    }
    let cassette = dir.join("cassette.jsonl");
    std::fs::write(&cassette, cassette_lines(&[], "scripted and offline"))?;
    let cassette = cassette.display().to_string();
    let sessions = dir.join("sessions").display().to_string();
    for lanes in [&[][..], &["--lanes"]] {
        let mut command = yi_command(&home);
        command
            .arg("ask")
            .args(lanes)
            .args([
                "--model",
                "openrouter/anthropic/claude-opus-5",
                "--faux",
                &cassette,
                "--session-dir",
                &sessions,
                "land the branch",
            ])
            .current_dir(&project)
            .env("GIT_CONFIG_GLOBAL", "/dev/null");
        let output = offline(&mut command, &address).output()?;
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{lanes:?}: {stderr}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("scripted and offline"),
            "{lanes:?}: {stderr}"
        );
        // The lane's background fetch and the classifier's consult run beside the answer.
        std::thread::sleep(std::time::Duration::from_millis(500));
        let seen = seen.lock().map_err(|_| "recorder log")?.clone();
        assert!(
            seen.is_empty(),
            "{lanes:?}: --faux left the process: {seen:?}"
        );
        // Without `--lanes` the run works in place, as a drive does, and claims no lane.
        assert_eq!(
            home.join(".yi/lanes").exists(),
            !lanes.is_empty(),
            "{lanes:?}: lane claimed"
        );
    }
    Ok(())
}

/// A paced `type` step holds the outer loop for its whole duration, and the
/// wall clock is read there: without a check inside the step, a long paced
/// line ran to completion past the deadline meant to bound it. Counting the
/// characters that landed says so without depending on wall time, which here
/// is dominated by the one-time kernel setup.
#[test]
fn a_paced_type_step_still_honours_the_deadline() -> TestResult {
    let dir = Scratch::new("yi-tui-paced")?;
    let keys = dir.join("keys");
    let frames = dir.join("frames");
    // 40 characters at 100 ms is 4 s of typing against a 1 s deadline, so at
    // most a quarter of them may reach the screen.
    let typed = "x".repeat(40);
    std::fs::write(&keys, format!("type-ms 100\ntype {typed}\nquit\n"))?;
    let output = drive(&dir, &keys, &frames)?
        .args(["--deadline", "1"])
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let dumps = frame_entries(&frames)?;
    let last = std::fs::read_to_string(dumps.last().ok_or("no frames dumped")?.path())?;
    let landed = last.matches('x').count();

    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("timed out"), "{stderr}");
    assert!(
        landed < 30,
        "the step typed {landed} of 40 characters, so it ran past its deadline"
    );
    Ok(())
}

/// One assistant message per bash command, then a closing text reply, as `--faux` reads them.
pub(crate) fn cassette_lines(calls: &[(&str, serde_json::Value)], reply: &str) -> String {
    let message = |content: serde_json::Value, stop: &str| {
        serde_json::json!({
            "role": "assistant", "content": content,
            "api": "faux", "provider": "faux", "model": "faux-1",
            "usage": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0,
                      "cost": {"input": 0.0, "output": 0.0, "cacheRead": 0.0, "cacheWrite": 0.0, "total": 0.0}},
            "stopReason": stop, "timestamp": 0
        })
        .to_string()
    };
    let mut lines: Vec<String> = calls
        .iter()
        .enumerate()
        .map(|(index, (tool, arguments))| {
            message(
                serde_json::json!([{"type": "toolCall", "id": format!("call-{index}"), "name": tool, "arguments": arguments}]),
                "toolUse",
            )
        })
        .collect();
    lines.push(message(
        serde_json::json!([{"type": "text", "text": reply}]),
        "stop",
    ));
    lines.join("\n") + "\n"
}

#[cfg(target_os = "macos")]
fn bash(command: &str) -> (&'static str, serde_json::Value) {
    ("bash", serde_json::json!({ "command": command }))
}

#[cfg(target_os = "macos")]
/// A scratch dir under cargo's target tmp, removed on drop like [`Scratch`].
struct TargetScratch(std::path::PathBuf);

#[cfg(target_os = "macos")]
impl TargetScratch {
    /// A checkout under tmp puts cargo's target there too, inside a root the sandbox writes.
    fn outside_tmp(&self) -> bool {
        let resolved = self.0.canonicalize().unwrap_or_else(|_| self.0.clone());
        ["/private/tmp", "/private/var/folders", "/tmp"]
            .iter()
            .all(|root| !resolved.starts_with(root))
    }

    fn new(name: &str) -> std::io::Result<Self> {
        let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

#[cfg(target_os = "macos")]
impl Drop for TargetScratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(target_os = "macos")]
fn git_in(dir: &std::path::Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the fixture repository is built with the real git the session will run"
    )]
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()?;
    if !output.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&output.stderr)).into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The incident (D205): a lane's index lives in the trunk's git dir, outside the tree, so a
/// contained `git add` failed on `index.lock`. The real binary runs the commit contained here.
#[cfg(target_os = "macos")]
#[test]
fn a_lane_session_commits_contained() -> TestResult {
    let dir = Scratch::new("yi-tui-lane-commit")?;
    // Outside tmp: every tmp root is writable, which would hide the trunk's git dir.
    let trunk = TargetScratch::new("yi-tui-lane-commit")?;
    if !trunk.outside_tmp() {
        return Ok(());
    }
    let project = trunk.0.join("project");
    std::fs::create_dir_all(&project)?;
    git_in(&project, &["init", "-q", "-b", "main"])?;
    std::fs::write(project.join("README.md"), "trunk\n")?;
    git_in(&project, &["add", "README.md"])?;
    git_in(
        &project,
        &[
            "-c",
            "user.email=yi@example.com",
            "-c",
            "user.name=yi",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    )?;
    let command = "touch lane.txt && git add -A && git -c user.email=yi@example.com -c user.name=yi commit -q -m lane";
    let cassette = dir.join("cassette.jsonl");
    std::fs::write(&cassette, cassette_lines(&[bash(command)], "committed"))?;
    let keys = dir.join("script.keys");
    std::fs::write(
        &keys,
        "wait-frame 30000 Allow once\nkey enter\nwait-idle 30000\nquit\n",
    )?;
    let frames = dir.join("frames");

    let output = drive(&dir, &keys, &frames)?
        .args(["--confirm", "--lanes", "--faux"])
        .arg(&cassette)
        .arg("commit it")
        .current_dir(&project)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()?;
    assert!(
        output.status.success(),
        "drive run must exit 0: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let all_frames = frames_text(&frames)?;
    assert!(
        !all_frames.contains("Operation not permitted") && all_frames.contains("committed"),
        "the contained commit must run to the final reply: {all_frames}"
    );
    let subjects = git_in(&project, &["log", "--all", "--format=%s"])?;
    assert!(
        subjects.lines().any(|subject| subject == "lane"),
        "the lane's commit must reach the shared object store: {subjects}"
    );
    Ok(())
}

/// The incident's second half (D206): the retry reshaped the refused command, so an exact-text
/// memory contained it again and no question ever reached the user.
#[cfg(target_os = "macos")]
#[test]
fn a_reshaped_retry_of_a_refused_program_reaches_the_approval_view() -> TestResult {
    let dir = Scratch::new("yi-tui-refused-retry")?;
    let outside = TargetScratch::new("yi-tui-refused-retry")?;
    if !outside.outside_tmp() {
        return Ok(());
    }
    let first = format!("mkdir {}", outside.0.join("a").display());
    let second = format!("mkdir {} && ls", outside.0.join("b").display());
    let cassette = dir.join("cassette.jsonl");
    std::fs::write(
        &cassette,
        cassette_lines(&[bash(&first), bash(&second)], "gave up"),
    )?;
    let keys = dir.join("script.keys");
    std::fs::write(
        &keys,
        "wait-frame 30000 Allow once\nkey enter\nwait-frame 30000 Reject\nkey esc\nwait-idle 30000\nquit\n",
    )?;
    let frames = dir.join("frames");

    let output = drive(&dir, &keys, &frames)?
        .args(["--confirm", "--faux"])
        .arg(&cassette)
        .arg("make the dirs")
        .current_dir(&*dir)
        .output()?;
    let all_frames = frames_text(&frames)?;
    assert!(
        output.status.success(),
        "drive run must exit 0: {}\n{all_frames}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        all_frames.contains("requires permission"),
        "the reshaped retry must ask: {all_frames}"
    );
    assert!(
        !outside.0.join("a").exists() && !outside.0.join("b").exists(),
        "neither directory may exist: the first was contained, the second rejected"
    );
    Ok(())
}

/// Dies with "Always allow" forgotten, or covering more than the call it named: the same write
/// runs twice on one answer.
#[test]
fn an_always_allowed_call_repeats_without_a_second_prompt() -> TestResult {
    let dir = Scratch::new("yi-tui-grant")?;
    let write = |path: &str, text: &str| {
        (
            "write",
            serde_json::json!({ "path": path, "content": text }),
        )
    };
    let cassette = dir.join("cassette.jsonl");
    std::fs::write(
        &cassette,
        cassette_lines(
            &[
                write("notes/one.md", "first\n"),
                write("notes/one.md", "first\n"),
            ],
            "written twice",
        ),
    )?;
    let keys = dir.join("script.keys");
    // The second write may not ask: if it does, nothing answers it and the drive never idles.
    std::fs::write(
        &keys,
        "wait-frame 30000 Always allow\nkey a\nwait-idle 30000\nquit\n",
    )?;
    let frames = dir.join("frames");

    let output = drive(&dir, &keys, &frames)?
        .args(["--confirm", "--faux"])
        .arg(&cassette)
        .arg("write the notes")
        .current_dir(&*dir)
        .output()?;
    let all_frames = frames_text(&frames)?;
    assert!(
        output.status.success(),
        "the second write must not ask: {}\n{all_frames}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        all_frames.contains("Always allow this exact call"),
        "the prompt says what the grant covers:\n{all_frames}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("notes/one.md"))?,
        "first\n"
    );
    Ok(())
}

/// Quit while a kernel cell sleeps: the process has to leave before the cell would end.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn quitting_during_a_running_kernel_cell_exits_promptly() -> TestResult {
    let dir = Scratch::new("yi-tui-quit-cell")?;
    let home = dir.home()?;
    let calls = [
        ("ipython", serde_json::json!({ "code": "print('booted')" })),
        (
            "ipython",
            serde_json::json!({ "code": "import time\ntime.sleep(900)" }),
        ),
    ];
    let cassette = dir.join("cassette.jsonl");
    std::fs::write(&cassette, cassette_lines(&calls, "done"))?;
    let keys = dir.join("script.keys");
    std::fs::write(&keys, "wait-frame 600000 time.sleep(900)\nquit\n")?;
    let mut child = yi_command(&home)
        .args([
            "tui",
            "--headless",
            "--deadline",
            "600",
            "--model",
            "faux/faux-1",
        ])
        .args(["--faux", &cassette.display().to_string()])
        .args(["--session-dir", &dir.join("sessions").display().to_string()])
        .args(["--keys", &keys.display().to_string(), "go"])
        // One venv per target dir, reused by every run rather than rebuilt under each HOME.
        .env(
            "YI_KERNEL_VENV",
            std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("drive-kernel-venv"),
        )
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if std::time::Instant::now() >= deadline {
            child.kill()?;
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    assert!(
        status.is_some_and(|status| status.success()),
        "the drive was still running a 900 s cell 300 s in, after its quit: {status:?}"
    );
    Ok(())
}

/// A paste fed as keystrokes carries what no key produces; behind a slash command the popup took
/// the ESC into its query line and the drive refused the frame ("a control character reached a
/// cell"), so the run exited 1.
#[test]
fn a_pasted_control_character_is_dropped_behind_a_slash_command() -> TestResult {
    let dir = Scratch::new("yi-tui-paste-slash")?;
    let keys = dir.join("keys");
    std::fs::write(&keys, "type /tree\ntype x\u{1b}[31mredy\nquit\n")?;
    let frames = dir.join("frames");
    let output = drive(&dir, &keys, &frames)?.output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let entries = frame_entries(&frames)?;
    let last = std::fs::read_to_string(entries.last().ok_or("no frames dumped")?.path())?;
    let row = last
        .lines()
        .find(|row| row.contains("/tree"))
        .ok_or("no row holds the draft")?;
    assert_eq!(
        row.trim_matches(['"', ',', ' ', '\u{2502}']).trim_end(),
        "/treex[31mredy"
    );
    Ok(())
}

/// A long bash call backgrounds at the unattended default in the drive: the turn ends
/// while the command still runs, and its wait card says it became a job.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_long_bash_call_backgrounds_in_the_tui_drive_at_the_default() -> TestResult {
    let dir = Scratch::new("yi-tui-background")?;
    let calls = [("bash", serde_json::json!({ "command": "sleep 65" }))];
    let cassette = dir.join("cassette.jsonl");
    std::fs::write(&cassette, cassette_lines(&calls, "done"))?;
    let keys = dir.join("keys");
    std::fs::write(
        &keys,
        "wait-frame 5000 faux-1\ntype run a long command\nkey enter\nwait-frame 90000 became a job\nquit\n",
    )?;
    let frames = dir.join("frames");
    let output = drive(&dir, &keys, &frames)?
        .args(["--deadline", "300", "--yolo", "--faux"])
        .arg(&cassette)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let all_frames = frames_text(&frames)?;
    assert!(
        all_frames.contains("1m 0s  became a job"),
        "no frame says the call became a job at its minute: it ran in the turn instead"
    );
    Ok(())
}

/// Incident: a note after a watcher ended took the answer's place, and the draft Yi was to edit was
/// never written, since no tool writes in `~/.yi/sessions`; so this runs on the default store.
#[test]
fn a_job_after_the_answer_edits_the_answer_on_screen() -> TestResult {
    let dir = Scratch::new("yi-tui-answer-wake")?;
    let home = dir.home()?;
    let job = "until grep -rqs --include='*.jsonl' 'Answer [d]elivered' \"$HOME/.yi/sessions\"; do sleep 0.2; done; sleep 1; echo ended";
    let text =
        "The first run failed twice.\n\nThe second run was clean.\n\nThe scan is still running.";
    let calls = [
        ("bash", serde_json::json!({"command": job, "wait": 1})),
        (
            "answer",
            serde_json::json!({"summary": "Done: no error.", "text": text}),
        ),
        ("bash", serde_json::json!({"command": "echo late-card"})),
        (
            "answer",
            serde_json::json!({
                "summary": "Done: the scan ended.",
                "patch": "PUT 7.=7:\n+The scan found nothing more."
            }),
        ),
    ];
    let cassette = dir.join("cassette.jsonl");
    let call = r#"[{"type":"toolCall","id":"call-2""#;
    let beside = r#"[{"type":"text","text":"Reading it now."},{"type":"toolCall","id":"call-2""#;
    let lines = cassette_lines(&calls, "Nobody asked for this.");
    assert!(lines.contains(call), "{lines}");
    std::fs::write(&cassette, lines.replace(call, beside))?;
    let keys = dir.join("keys");
    std::fs::write(
        &keys,
        "wait-frame 20000 faux-1\ntype did it fail\nkey enter\n\
         wait-frame 60000 The scan is still running.\n\
         wait-frame 60000 The scan found nothing more.\nwait-idle 20000\nquit\n",
    )?;
    let frames = dir.join("frames");
    let mut command = yi_command(&home);
    command.args(["tui", "--headless", "--model", "faux/faux-1", "--yolo"]);
    command.args(["--size", "90x40", "--deadline", "200", "--faux"]);
    command.arg(&cassette).arg("--cwd").arg(&dir);
    command
        .arg("--keys")
        .arg(&keys)
        .arg("--frames")
        .arg(&frames);
    let output = command.output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let entries = frame_entries(&frames)?;
    let last = std::fs::read_to_string(entries.last().ok_or("no frames dumped")?.path())?;
    for (row, count) in [
        ("The first run failed twice.", 1),
        ("The second run was clean.", 1),
        ("The scan found nothing more.", 1),
        ("The scan is still running.", 0),
        ("the scan ended", 0),
        ("Reading it now.", 0),
        ("late-card", 0),
        ("Nobody asked for this.", 0),
    ] {
        assert_eq!(last.matches(row).count(), count, "{row:?} in: {last}");
    }
    Ok(())
}

/// A typo'd command and `/pr` (routed, but missing from the popup's table) each answer on the
/// spot. Both took a model turn before: the box held `/plna`, the first word named no command
/// the table knew, and the line went out as a prompt.
#[test]
fn a_typo_and_pr_answer_locally_without_a_model_turn() -> TestResult {
    let dir = Scratch::new("yi-tui-slash-local")?;
    let keys = dir.join("keys");
    std::fs::write(
        &keys,
        "type /plna\nkey enter\nwait-frame 10000 unknown command: /plna\n\
         type /pr\nkey enter\nwait-frame 10000 /pr: \nquit\n",
    )?;
    let frames = dir.join("frames");
    let output = drive(&dir, &keys, &frames)?
        .arg("--cwd")
        .arg(&dir)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let entries = frame_entries(&frames)?;
    let last = std::fs::read_to_string(entries.last().ok_or("no frames dumped")?.path())?;
    assert!(
        !last.contains("faux:"),
        "a model turn answered a slash line: {last}"
    );
    Ok(())
}

/// Dies with `/queue` on an idle session panicking "there is no reactor running": the verb runs
/// on a plain thread and spawned the turn there. `/mo` Enter runs `/model`, not the typo `/mo`.
#[test]
fn queue_starts_a_turn_and_enter_in_the_slash_list_runs_the_highlighted_command() -> TestResult {
    let dir = Scratch::new("yi-tui-queue")?;
    let keys = dir.join("keys");
    std::fs::write(
        &keys,
        "type /que\nkey tab\ntype say hi\nkey enter\nwait-frame 10000 /queue: started\n\
         wait-frame 10000 \u{2503}   say hi\nwait-idle 10000\n\
         type /mo\nkey enter\nquit\n",
    )?;
    let frames = dir.join("frames");
    let output = drive(&dir, &keys, &frames)?
        .arg("--cwd")
        .arg(&dir)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let all = frames_text(&frames)?;
    assert!(!all.contains("unknown command"), "{all}");
    assert!(!all.contains("no reactor"), "{all}");
    Ok(())
}

/// Dies with the `/` list hiding the draft or Tab dropping its highlight: the rows sit above the
/// box that holds `/p`, each with what it does, and Tab writes the highlighted name there.
#[test]
fn the_slash_list_sits_over_the_draft_and_tab_fills_the_highlight() -> TestResult {
    let dir = Scratch::new("yi-tui-assist")?;
    let keys = dir.join("keys");
    std::fs::write(
        &keys,
        "type /p\nwait-frame 10000 \u{2502}/p\nkey down\nkey tab\nwait-frame 10000 \u{2502}/plantree\nquit\n",
    )?;
    let frames = dir.join("frames");
    let output = drive(&dir, &keys, &frames)?
        .arg("--cwd")
        .arg(&dir)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let entries = frame_entries(&frames)?;
    let first = std::fs::read_to_string(entries.first().ok_or("no frames dumped")?.path())?;
    let rows: Vec<&str> = first
        .lines()
        .map(|row| row.trim_matches(['"', ',']).trim_end())
        .collect();
    let list = (rows
        .iter()
        .position(|row| *row == " › /plan         open a plan"))
    .ok_or(format!("{rows:#?}"))?;
    let draft = rows
        .iter()
        .position(|row| row.starts_with(" \u{2502}/p "))
        .ok_or(format!("{rows:#?}"))?;
    assert!(list < draft, "{rows:#?}");
    Ok(())
}

/// Dies with `ctrl-x ctrl-e` parsed into a sequence nothing resolves: the config said it was
/// bound, the key did nothing, and nothing said why.
#[test]
fn a_chord_in_the_keys_config_stops_the_drive_naming_it() -> TestResult {
    let dir = Scratch::new("yi-tui-chord")?;
    let home = dir.home()?;
    std::fs::create_dir_all(home.join(".yi"))?;
    std::fs::write(
        home.join(".yi/config.json"),
        r#"{"kernel":{"prewarm":false},"keys":{"ctrl-x ctrl-e":"external-editor"}}"#,
    )?;
    let keys = dir.join("keys");
    std::fs::write(&keys, "quit\n")?;
    let output = yi_command(&home)
        .args([
            "tui",
            "--headless",
            "--model",
            "faux/faux-1",
            "--session-dir",
            &dir.join("sessions").display().to_string(),
            "--keys",
            &keys.display().to_string(),
        ])
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("ctrl-x ctrl-e"), "{stderr}");
    Ok(())
}

#[test]
fn a_failed_wait_frame_never_runs_the_steps_after_it() -> TestResult {
    let dir = Scratch::new("yi-tui-failed-wait")?;
    let home = dir.home()?;
    let sessions = dir.join("sessions");
    let keys = dir.join("keys");
    std::fs::write(
        &keys,
        "wait-frame 25 never-on-screen\ntype hello\nkey enter\nwait-idle 10000\nquit\n",
    )?;
    let output = yi_command(&home)
        .args([
            "tui",
            "--headless",
            "--model",
            "faux/faux-1",
            "--session-dir",
            &sessions.display().to_string(),
            "--keys",
            &keys.display().to_string(),
        ])
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("timed out after 25 ms"), "{stderr}");
    assert!(stderr.contains("never-on-screen"), "{stderr}");
    let transcript = session_files(&sessions)?
        .into_iter()
        .map(std::fs::read_to_string)
        .collect::<Result<String, _>>()?;
    assert!(
        !transcript.contains("hello"),
        "the failed wait must stop before Enter submits a prompt"
    );
    Ok(())
}

/// Dies with a failed save the TUI never shows: a call swaps the session file for a directory
/// mid-run, and one whole row says the save failed, where, and that the session must be reopened.
#[test]
fn a_failed_save_is_shown_as_a_row() -> TestResult {
    let dir = Scratch::new("yi-tui-swapped")?;
    let sessions = dir.join("sessions");
    let swap = swap_command(&sessions);
    let cassette = dir.join("cassette.jsonl");
    let calls = [
        ("bash", serde_json::json!({ "command": &swap })),
        ("bash", serde_json::json!({ "command": swap })),
    ];
    std::fs::write(&cassette, cassette_lines(&calls, "unsaid"))?;
    let keys = dir.join("script.keys");
    // Only the macOS sandbox refuses the swap and asks to run it outside; elsewhere it just runs.
    let escalation = if cfg!(target_os = "macos") {
        "wait-frame 30000 Always allow this exact command, outside the sandbox\nkey enter\n"
    } else {
        ""
    };
    std::fs::write(
        &keys,
        format!(
            "wait-frame 30000 Allow once\nkey enter\n{escalation}wait-frame 30000 reopen it to continue\nquit\n"
        ),
    )?;
    let frames = dir.join("frames");
    let output = drive(&dir, &keys, &frames)?
        .args(["--confirm", "--size", "900x40", "--cwd"])
        .arg(&*dir)
        .arg("--faux")
        .arg(&cassette)
        .arg("swap it")
        .output()?;
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    let file = (session_files(&sessions)?.into_iter())
        .find(|file| file.is_dir())
        .ok_or("the file was not swapped")?;
    let entries = frame_entries(&frames)?;
    let last = std::fs::read_to_string(entries.last().ok_or("no frames dumped")?.path())?;
    let rows: Vec<&str> = (last.lines())
        .map(|row| row.trim_matches(|c: char| c != '.' && !c.is_alphanumeric()))
        .filter(|row| row.starts_with("Yi could not save") || row.starts_with("Yi refused"))
        .collect();
    let path = file.display();
    let expected = format!(
        "Yi could not save this session: Storage error: Failed to append session {path}: Is a directory (os error 21). The run stopped: this session could not save an entry at {path}; reopen it to continue from what was saved."
    );
    assert_eq!(rows, [expected.as_str()], "{last}");
    Ok(())
}

/// Dies with a colour regression no frame can see: a text dump cannot tell a coloured row apart.
#[test]
fn a_coloured_result_row_reaches_the_drive_frame() -> TestResult {
    let dir = Scratch::new("yi-tui-colour")?;
    let keys = dir.join("script.keys");
    std::fs::write(
        &keys,
        "wait-frame 5000 faux-1\ntype show me the palette\nkey enter\nwait-idle 30000\nsnap done\nquit\n",
    )?;
    let frames = dir.join("frames");
    let scene = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../scripts/proof/tui_see/tool-highlight.jsonl"
    );
    let output = drive(&dir, &keys, &frames)?
        .args(["--faux", scene])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let styles = std::fs::read_to_string(
        frames
            .with_file_name("styles")
            .join("snap-done.styles.jsonl"),
    )?;
    assert_eq!(
        std::fs::read_dir(frames.with_file_name("styles"))?.count(),
        2
    );
    let coloured = styles.lines().any(|row| {
        row.contains("\"fg\":\"Cyan\"")
            || row.contains("\"fg\":\"#")
            || row.contains("\"fg\":\"idx")
    });
    assert!(coloured, "no coloured cell reached the frame: {styles}");
    Ok(())
}

/// With no server the solo TUI's `/update` runs this program's own update and shows each line it
/// prints and how it failed, `/reload` says it runs through the server and names the command that
/// resumes this session, and why that command alone loses a session's own system text, and a
/// mistyped form gets the usage line.
#[test]
fn solo_update_shows_its_lines_and_reload_names_the_resume_command() -> TestResult {
    let lost = "; this session has its own system text (--system), which a load from disk drops (#2469); quit and resume it with --system instead";
    for (system, kept) in [(None, ""), (Some("be terse"), lost)] {
        let dir = Scratch::new("yi-tui-reload")?;
        let keys = dir.join("script.keys");
        std::fs::write(
            &keys,
            "wait-idle 10000\ntype /reload\nkey enter\nwait-frame 10000 /reload runs\n\
             type /reload everything\nkey enter\nwait-frame 10000 usage: /update\n\
             type /update\nkey enter\nwait-frame 30000 /update failed\nquit\n",
        )?;
        let frames = dir.join("frames");
        let mut drive = drive(&dir, &keys, &frames)?;
        drive.args(["--size", "600x40", "--cwd"]).arg(&dir);
        if let Some(system) = system {
            drive.args(["--system", system]);
        }
        let output = drive.arg("ping").output()?;
        assert!(
            output.status.success(),
            "drive run must exit 0: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = frames_text(&frames)?;
        let rows: Vec<&str> = (text.lines())
            .map(|line| line.trim_matches('"').trim().trim_start_matches("· "))
            .collect();
        let lead = "/reload runs through the server (yi console), and this TUI has none; quit and run `yi tui --session ";
        let tail = format!(
            " --session-dir {}` to load this session again from disk{kept}",
            dir.join("sessions").display()
        );
        let resume = rows
            .iter()
            .any(|row| row.starts_with(lead) && row.ends_with(&tail));
        assert!(resume, "no row names the resume command: {rows:?}");
        assert!(
            rows.contains(&yi_runtime::image::USAGE),
            "no usage row: {rows:?}"
        );
        let failed = rows.iter().any(|row| {
            row.starts_with("/update failed (exit status: 1): error: ")
                && row.ends_with("is not the installed binary")
        });
        assert!(failed, "the update's failure is not said: {rows:?}");
    }
    Ok(())
}
