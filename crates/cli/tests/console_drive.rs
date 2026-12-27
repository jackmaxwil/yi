//! True E2E for `yi console`: the real binary in headless drive mode against
//! a real `yi serve` daemon on the faux model. First run creates a session
//! and prompts it; second run reattaches from nothing and replays.

use std::error::Error;
use std::path::Path;
use std::process::Stdio;

use crate::session_files::frames_text;
use crate::yi_bin::yi_command;

use crate::scratch::Scratch;

use crate::daemon::spawn_daemon;

type TestResult = Result<(), Box<dyn Error>>;

pub(crate) fn run_console(
    dir: &Path,
    socket: &Path,
    root: &Path,
    script: &str,
    extra: &[&str],
) -> TestResult {
    let keys = dir.join("script.keys");
    std::fs::write(&keys, script)?;
    let status = yi_command(&dir.join("home"))
        .args([
            "console",
            "--headless",
            "--socket",
            &socket.display().to_string(),
            "--cwd",
            &root.display().to_string(),
            "--keys",
            &keys.display().to_string(),
        ])
        .args(extra)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()?;
    if !status.success() {
        return Err(format!("console exited {status}").into());
    }
    Ok(())
}

#[test]
fn console_creates_prompts_detaches_and_replays() -> TestResult {
    let dir = Scratch::new("yi-console-e2e")?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;

    let outcome = (|| -> TestResult {
        // Run 1: attach, create a session, prompt it, watch faux stream.
        run_console(
            &dir,
            &socket,
            &root,
            "wait-frame 8000 no sessions for this root\n\
             key alt-n\n\
             wait-frame 8000 ask below, or start with\n\
             type hello daemon\n\
             key enter\n\
             wait-frame 15000 faux:\n\
             wait-idle 15000\n\
             quit\n",
            &[],
        )?;
        // Run 2: a fresh console reattaches and replays the stored branch.
        // The wait is for the rail's first slot, which exists only once the
        // session list has landed: `no sessions yet` is a Full-sidebar string
        // the default rail never draws, so a wait on its absence passed at the
        // first frame and `enter` resumed nothing (the 23 s CI failure).
        run_console(
            &dir,
            &socket,
            &root,
            "wait-frame 8000 !connecting…\n\
             wait-frame 8000 1 HE\n\
             key enter\n\
             wait-frame 15000 faux:\n\
             wait-frame 8000 hello daemon\n\
             quit\n",
            &[],
        )?;
        Ok(())
    })();

    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// The reply rows a frame dump shows, as the chat pane draws them after its `•`.
fn reply_rows(frames: &Path) -> Result<Vec<String>, Box<dyn Error>> {
    Ok(frames_text(frames)?
        .lines()
        .filter_map(|line| line.split_once("│ • "))
        .map(|(_, row)| row.trim_end_matches('"').trim().to_owned())
        .collect())
}

/// Dies with `yi console` painting each network burst whole again: `tui.pace` dropped on its way
/// through `ConsoleOptions` to a chat, which no other test sees as the faux reply is one short row.
#[test]
fn a_recorded_console_reveals_a_reply_over_frames_and_a_headless_one_paints_it_whole() -> TestResult
{
    // Incident: a loaded console took the reply and its end in one drain, and drain mode showed
    // "faux:" whole in one 50 ms step; two paused `type` steps replay the batch, then a slow frame.
    let script = "wait-frame 8000 no sessions for this root\n\
                  key alt-n\n\
                  wait-frame 8000 ask below, or start with\n\
                  type hello daemon\n\
                  key enter\n\
                  type-ms 1500\n\
                  type x\n\
                  type y\n\
                  wait-frame 15000 faux:\n\
                  wait-idle 15000\n\
                  quit\n";
    let mut rows = Vec::new();
    // Invariant: a daemon per run, so the rail starts empty and the start screen can only be this run's.
    for (name, record) in [("plain", false), ("recorded", true)] {
        let dir = Scratch::new_at(Path::new("/tmp"), &format!("yi-console-pace-{name}"))?;
        // At 10% pace each character outlasts a 50 ms step even in drain mode, so a frame shows part.
        let config = dir.home()?.join(".yi/config.json");
        let mut value: serde_json::Value = std::fs::read_to_string(&config)?.parse()?;
        value["tui"] = serde_json::json!({"pace": 10});
        std::fs::write(&config, value.to_string())?;
        let root = dir.join("repo");
        std::fs::create_dir_all(&root)?;
        let (mut daemon, socket) = spawn_daemon(&dir)?;
        let (frames, cast) = (dir.join("frames"), dir.join("run.cast"));
        let mut extra = vec!["--frames".to_owned(), frames.display().to_string()];
        if record {
            extra.extend(["--record".to_owned(), cast.display().to_string()]);
        }
        let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
        let outcome = run_console(&dir, &socket, &root, script, &extra);
        let _ = daemon.kill();
        let _ = daemon.wait();
        outcome?;
        rows.push(reply_rows(&frames)?);
    }
    let partial = |rows: &[String]| {
        rows.iter()
            .any(|row| !row.is_empty() && row != "faux:" && "faux:".starts_with(row.as_str()))
    };
    let [plain, recorded] = rows.as_slice() else {
        return Err("two runs".into());
    };
    assert!(plain.iter().any(|row| row == "faux:"), "{plain:?}");
    assert!(
        !partial(plain),
        "a headless run paints the reply whole: {plain:?}"
    );
    assert!(
        partial(recorded),
        "a recorded run keeps the configured pace, so a frame shows the reply half-revealed: {recorded:?}"
    );
    Ok(())
}

/// Dies with 80-column frames: the console's headless screen ignored `--size`, so no console
/// proof could show a wide pane.
#[test]
fn a_headless_console_renders_at_the_size_it_is_given() -> TestResult {
    let dir = Scratch::new("yi-console-size")?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let frames = dir.join("frames");
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let outcome = run_console(
        &dir,
        &socket,
        &root,
        "wait-frame 8000 !connecting…\nquit\n",
        &[
            "--size",
            "254x40",
            "--frames",
            &frames.display().to_string(),
        ],
    );
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome?;
    let all = frames_text(&frames)?;
    let widest = all
        .lines()
        .map(|line| line.trim_matches('"').chars().count())
        .max();
    assert_eq!(widest, Some(254), "{all}");
    Ok(())
}

/// A console start under `console.titleIntro` is covered whole by the title, the hint row
/// included, and one key gives the screen back at once instead of at its 3 s end.
#[test]
fn a_console_start_is_covered_by_the_title_and_any_key_gives_the_screen_back() -> TestResult {
    let dir = Scratch::new("yi-console-title")?;
    let home = dir.home()?;
    std::fs::write(
        home.join(".yi/config.json"),
        r#"{"kernel":{"prewarm":false},"console":{"titleIntro":true,"titleWeights":{"kali":1}}}"#,
    )?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let frames = dir.join("frames");
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let outcome = run_console(
        &dir,
        &socket,
        &root,
        "wait 300\ntick 2100\nsnap covered\nkey x\nwait-frame 8000 no sessions for this root\nsnap skipped\nquit\n",
        &["--frames", &frames.display().to_string()],
    );
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome?;
    let covered = std::fs::read_to_string(frames.join("snap-covered.txt"))?;
    assert!(
        !covered.contains("no sessions for this root"),
        "the hint row shows through:\n{covered}"
    );
    assert!(
        covered.matches('@').count() > 50,
        "no title drawn:\n{covered}"
    );
    let skipped = std::fs::read_to_string(frames.join("snap-skipped.txt"))?;
    assert!(
        skipped.contains("no sessions for this root"),
        "the screen did not come back:\n{skipped}"
    );
    Ok(())
}

/// #1713: the state a press lands on is the config's, so the console opened next starts hidden.
#[test]
fn a_hidden_sidebar_is_still_hidden_in_the_console_opened_next() -> TestResult {
    let dir = Scratch::new("yi-console-hidden")?;
    let home = dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let outcome = (|| -> TestResult {
        // The default start is the rail; two presses walk it to hidden. 120 columns keep the
        // hint row's sidebar key, which the 80-column default drops whole.
        run_console(
            &dir,
            &socket,
            &root,
            "wait-frame 8000 !connecting…\nkey alt-b\nkey alt-b\nwait-frame 8000 ⌥b sidebar\nquit\n",
            &["--size", "120x34"],
        )?;
        let config = home.join(".yi/config.json");
        // Invariant: the daemon writes the press, and the console that sent it may already be gone.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        let saved = loop {
            let saved: serde_json::Value = std::fs::read_to_string(&config)
                .ok()
                .and_then(|text| text.parse().ok())
                .unwrap_or_default();
            if saved["console"]["sidebar"] == "hidden" || std::time::Instant::now() > deadline {
                break saved;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(
            saved["console"]["sidebar"], "hidden",
            "the press was not saved: {saved}"
        );
        let frames = dir.join("frames");
        run_console(
            &dir,
            &socket,
            &root,
            "wait-frame 8000 ⌥b sidebar\nquit\n",
            &[
                "--size",
                "120x34",
                "--frames",
                &frames.display().to_string(),
            ],
        )?;
        let drawn = frames_text(&frames)?;
        assert!(
            drawn.contains("⌥b sidebar"),
            "the next console started without the way back:\n{drawn}"
        );
        let railed = drawn.lines().find(|line| {
            line.trim_start_matches('"')
                .chars()
                .nth(7)
                .is_some_and(|cell| cell == '│' || cell == '┃')
        });
        assert!(
            railed.is_none(),
            "the next console drew the rail's edge: {railed:?}"
        );
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome
}

/// One script, two hosts: the console pane and solo render the same prompt, reply and
/// popup, because they run the same chat.
#[test]
fn the_console_pane_and_solo_render_the_same_chat() -> TestResult {
    let dir = Scratch::new("yi-parity-e2e")?;
    let home = dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let body = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../scripts/proof/parity.drive"
    ))?;
    let needles = ["┃   hello parity", "faux:", "plantree", "faux-1"];

    // Solo: the script as it stands.
    let solo_keys = dir.join("solo.keys");
    std::fs::write(&solo_keys, &body)?;
    let solo_frames = dir.join("solo-frames");
    let status = yi_command(&home)
        .args([
            "tui",
            "--headless",
            "--model",
            "faux/faux-1",
            "--session-dir",
            &dir.join("solo-sessions").display().to_string(),
            "--keys",
            &solo_keys.display().to_string(),
            "--frames",
            &solo_frames.display().to_string(),
        ])
        .current_dir(&root)
        .status()?;
    if !status.success() {
        return Err(format!("solo exited {status}").into());
    }
    let solo = frames_text(&solo_frames)?;

    // The console: the same script once a session is open in the pane.
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let console_frames = dir.join("console-frames");
    let outcome = (|| -> TestResult {
        let keys = dir.join("console.keys");
        std::fs::write(
            &keys,
            format!("wait-frame 8000 !connecting…\nkey alt-n\n{body}"),
        )?;
        let status = yi_command(&home)
            .args([
                "console",
                "--headless",
                "--socket",
                &socket.display().to_string(),
                "--cwd",
                &root.display().to_string(),
                "--keys",
                &keys.display().to_string(),
                "--frames",
                &console_frames.display().to_string(),
            ])
            .status()?;
        if !status.success() {
            return Err(format!("console exited {status}").into());
        }
        Ok(())
    })();
    let _ = daemon.kill();
    let _ = daemon.wait();
    outcome?;
    let console = frames_text(&console_frames)?;

    for needle in needles {
        assert!(solo.contains(needle), "solo frames lack {needle:?}");
        assert!(console.contains(needle), "console frames lack {needle:?}");
    }
    Ok(())
}

/// A paced console scene outlives the 60 s an assertion run needs; `--deadline` is its wall.
#[test]
fn a_console_drive_honours_its_deadline() -> TestResult {
    let dir = Scratch::new("yi-console-deadline")?;
    let keys = dir.join("script.keys");
    std::fs::write(&keys, "wait 3000\nquit\n")?;
    let output = yi_command(dir.home()?.as_path())
        .args(["console", "--headless", "--deadline", "1", "--keys"])
        .arg(&keys)
        .arg("--socket")
        .arg(dir.join("no-daemon.sock"))
        .stdin(Stdio::null())
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && stderr.contains("drive script timed out (1 s wall)"),
        "a 3 s script must stop at the 1 s deadline: {stderr}"
    );
    Ok(())
}

/// Runs `script` in a daemonless console whose terminal panes start `/bin/sh` in `repo`, and
/// returns the scratch dir, its frames under `frames/`.
fn terminal_run(name: &str, script: &str) -> Result<Scratch, Box<dyn Error>> {
    let dir = Scratch::new(name)?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let keys = dir.join("script.keys");
    std::fs::write(&keys, script)?;
    let output = yi_command(dir.home()?.as_path())
        .args(["console", "--headless", "--size", "100x24", "--keys"])
        .arg(&keys)
        .arg("--frames")
        .arg(dir.join("frames"))
        .arg("--cwd")
        .arg(&root)
        .arg("--socket")
        .arg(dir.join("no-daemon.sock"))
        .env_clear()
        .env("HOME", dir.home()?)
        .env("PATH", "/usr/bin:/bin")
        .env("SHELL", "/bin/sh")
        .env("PS1", "$ ")
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("console exited {}: {stderr}", output.status).into());
    }
    Ok(dir)
}

#[test]
fn terminal_run_keeps_the_scratch_home_after_its_clean_environment() -> TestResult {
    terminal_run("yi-term-home", "quit\n")?;
    Ok(())
}

/// Every pane cell of a snap frame, one per bordered segment of each row, untrimmed.
fn snap_cells(dir: &Scratch, snap: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let frame = std::fs::read_to_string(dir.join("frames").join(format!("snap-{snap}.txt")))?;
    Ok(frame
        .lines()
        .flat_map(|line| line.trim_matches('"').split('│'))
        .map(str::to_owned)
        .collect())
}

/// Dies with the terminal button opening nothing a shell runs in: no pane, keys that never
/// reach the PTY, output that never comes back, a wheel that cannot reach older rows, or an
/// exit unnoticed.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_terminal_pane_runs_a_command_and_says_how_its_shell_ended() -> TestResult {
    let dir = terminal_run(
        "yi-term-printf",
        "cmd-y\n\
         wait-frame 8000 >_ sh\n\
         type printf 'yi-term-%s\\n' ok\n\
         key enter\n\
         wait-frame 8000 yi-term-ok\n\
         snap printed\n\
         paste printf 'pasted-%s\\n' mark\n\
         key enter\n\
         wait-frame 8000 pasted-mark\n\
         type seq 1 $((20*2))\n\
         key enter\n\
         wait-frame 8000 40\n\
         snap bottom\n\
         mouse scrollup 75 10\n\
         wait-frame 8000 · ↑3\n\
         snap scrolled\n\
         type exit 3\n\
         key enter\n\
         wait-frame 8000 [exited 3]\n\
         quit\n",
    )?;
    let cells = snap_cells(&dir, "printed")?;
    assert!(
        cells.iter().any(|cell| cell.trim() == "yi-term-ok"),
        "the command's output row"
    );
    // The pane's height decides which `seq` rows have scrolled off, so compare the oldest on screen,
    // and the wheel must have moved exactly the ↑3 rows the title reports.
    let oldest = |snap: &str| -> Result<usize, Box<dyn Error>> {
        snap_cells(&dir, snap)?
            .iter()
            .filter_map(|cell| cell.trim().parse().ok())
            .min()
            .ok_or_else(|| format!("no `seq` row in the {snap} frame").into())
    };
    assert_eq!(
        oldest("bottom")?.saturating_sub(oldest("scrolled")?),
        3,
        "the wheel scrolls back the ↑3 rows the title reports"
    );
    Ok(())
}

/// Dies with a shell that still believes its first size: a split narrows the pane, and `stty`
/// inside it must report the columns the pane now draws.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_terminal_pane_tells_its_shell_each_new_size() -> TestResult {
    let dir = terminal_run(
        "yi-term-resize",
        "cmd-y\n\
         wait-frame 8000 >_ sh\n\
         type stty size; echo mark-$((1+1))\n\
         key enter\n\
         wait-frame 8000 mark-2\n\
         snap wide\n\
         key ctrl-b\n\
         key v\n\
         key alt-left\n\
         type stty size; echo mark-$((2+1))\n\
         key enter\n\
         wait-frame 8000 mark-3\n\
         snap narrow\n\
         quit\n",
    )?;
    let mut seen = Vec::new();
    for (snap, mark) in [("wide", "mark-2"), ("narrow", "mark-3")] {
        let cells = snap_cells(&dir, snap)?;
        // A terminal's grid fills its box: the row between the pane's borders is the grid.
        let drawn = cells
            .iter()
            .find(|cell| cell.trim() == mark)
            .map(|cell| cell.chars().count())
            .ok_or_else(|| format!("{mark} not on its own row: {cells:#?}"))?;
        let reported = cells
            .iter()
            .rev()
            .find_map(|cell| {
                let (rows, cols) = cell.trim().split_once(' ')?;
                Some((rows.parse::<usize>().ok()?, cols.parse::<usize>().ok()?))
            })
            .ok_or_else(|| format!("no `stty size` row: {cells:#?}"))?;
        assert_eq!(reported.1, drawn, "{snap}: stty columns vs the drawn pane");
        seen.push(reported);
    }
    assert!(
        seen[1].1 < seen[0].1,
        "the split narrowed the shell: {seen:?}"
    );
    Ok(())
}

/// Dies with a shell left running behind a closed pane, holding its directory and jobs.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn closing_a_terminal_pane_ends_its_shell() -> TestResult {
    // Incident: 170 typed keys outran the writer's 64-entry queue and dropped some, garbling the
    // command in 4 runs of 12 and the CI lane; one paste is one entry.
    let dir = terminal_run(
        "yi-term-close",
        "cmd-y\n\
         wait-frame 8000 >_ sh\n\
         type echo $$ > pid; echo mark-$((1+1))\n\
         key enter\n\
         wait-frame 8000 mark-2\n\
         key ctrl-b\n\
         key x\n\
         cmd-y\n\
         wait-frame 8000 >_ sh\n\
         wait-frame 8000 $ \n\
         paste for i in 1 2 3 4 5 6 7 8 9 10; do kill -0 $(cat pid) 2>/dev/null || break; sleep 0.3; done; kill -0 $(cat pid) 2>/dev/null && echo alive-$((40+2)) || echo gone-$((40+2))\n\
         key enter\n\
         wait-frame 8000 -42\n\
         snap checked\n\
         quit\n",
    )?;
    let cells = snap_cells(&dir, "checked")?;
    assert!(
        cells.iter().any(|cell| cell.trim() == "gone-42"),
        "{cells:#?}"
    );
    Ok(())
}

/// A script reads the console's frame cost from `YI_TRACE`: frames with their work counts, a key
/// to the frame that showed it and a click to the frame after it, under the shared span names.
#[test]
fn a_traced_console_leaves_frame_key_and_click_spans() -> TestResult {
    let dir = Scratch::new("yi-console-trace")?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let trace = dir.join("trace");
    let keys = dir.join("script.keys");
    std::fs::write(
        &keys,
        "wait-frame 8000 no sessions for this root\n\
         key alt-n\n\
         wait-frame 8000 ask below, or start with\n\
         mouse down 40 6\n\
         type hi\n\
         wait-frame 8000 hi\n\
         quit\n",
    )?;
    let (mut daemon, socket) = spawn_daemon(&dir)?;
    let status = yi_command(&dir.join("home"))
        .args(["console", "--headless", "--socket"])
        .arg(&socket)
        .arg("--cwd")
        .arg(&root)
        .arg("--keys")
        .arg(&keys)
        .env("YI_TRACE", &trace)
        .stdin(Stdio::null())
        .status();
    let _ = daemon.kill();
    let _ = daemon.wait();
    assert!(status?.success(), "the console drive exits 0");
    let mut events = Vec::new();
    for file in std::fs::read_dir(&trace)? {
        let text = std::fs::read_to_string(file?.path())?;
        for line in text.lines() {
            events.push(serde_json::from_str::<serde_json::Value>(line)?);
        }
    }
    let named = |name: &str| events.iter().filter(|e| e["name"] == name).count();
    let frames: Vec<_> = events
        .iter()
        .filter(|e| e["name"] == "client.frame")
        .collect();
    assert!(
        frames
            .iter()
            .any(|f| f["args"]["laid_out"].as_u64() > Some(0)),
        "frames carry the rows they painted: {frames:?}"
    );
    assert!(named("client.key_to_screen") > 0, "{events:?}");
    assert!(named("client.click_to_open") > 0, "{events:?}");
    Ok(())
}

/// Dies with a worktree the palette lists opened in a lane of its own instead of on its branch, or
/// with a folder that holds no project not to be reached: git made the one, the disk the other.
#[test]
fn a_console_starts_a_chat_in_a_worktree_and_in_a_folder_the_server_lists() -> TestResult {
    let dir = Scratch::new("yi-elsewhere")?;
    let home = dir.home()?;
    let lanes = r#"{"lanes": {"enabled": true}, "kernel": {"prewarm": false}}"#;
    std::fs::write(home.join(".yi/config.json"), lanes)?;
    let root = dir.join("repo");
    crate::repo::init_repo(&root)?;
    let tide = dir.join("tide").display().to_string();
    let loose = dir.join("loose").display().to_string();
    let held = dir.join("held").display().to_string();
    let free = home.join(".yi/lanes/6b85/free").display().to_string();
    for tree in [
        ["-b", "tide-work", &tide].as_slice(),
        &["--detach", &loose],
        &["-b", "yi/another-chat", &held],
        &["--detach", &free],
    ] {
        let added = yi_tools::keyless_command("git")
            .args(["-C", &root.display().to_string()])
            .args(["worktree", "add", "-q"])
            .args(tree)
            .status()?;
        assert!(added.success(), "{tree:?}");
    }
    std::fs::create_dir_all(dir.join("nötes/deep"))?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let frames = dir.join("frames");
    let script = format!(
        "wait-frame 8000 no sessions for this root\n\
         key alt-shift-n\n\
         wait-frame 8000 tide-work, in tide\n\
         wait-frame 8000 worktrees, as they stand\n\
         wait-frame 8000 , in repo, the project folder itself\n\
         snap places\n\
         type tide-w\n\
         key enter\n\
         wait-frame 15000 ask below, or start with\n\
         type hello tide\n\
         key enter\n\
         wait-frame 15000 faux:\n\
         wait-idle 15000\n\
         snap in-tide\n\
         key alt-shift-n\n\
         wait-frame 8000 , in repo\n\
         wait-frame 8000 detached at \n\
         paste {}/n\n\
         wait-frame 8000 nötes/\n\
         key enter\n\
         wait-frame 8000 deep/\n\
         key enter\n\
         wait-frame 15000 ask below, or start with\n\
         snap in-notes\n\
         quit\n",
        dir.display()
    );
    let size = [
        "--size",
        "160x40",
        "--frames",
        &frames.display().to_string(),
    ];
    run_console(&dir, &socket, &root, &script, &size)?;
    for (snap, place) in [
        ("snap-in-tide.txt", "› dir …/tide  › branch ⎇ tide-work"),
        ("snap-in-notes.txt", "› dir …/nötes ─"),
    ] {
        let drawn = std::fs::read_to_string(frames.join(snap))?;
        assert!(drawn.contains(place), "{place}\n{drawn}");
    }
    let places = std::fs::read_to_string(frames.join("snap-places.txt"))?;
    for lane in ["another-chat", "in free"] {
        assert!(!places.contains(lane), "{lane}\n{places}");
    }
    Ok(())
}

/// Dies with the lists beside a chat empty of what a real worker sent: the turn's steps from the
/// entries it stored, and its own log through `_yi/read`, which the console asks for here first.
#[test]
fn a_console_lists_a_turns_steps_and_reads_the_workers_log_from_the_daemon() -> TestResult {
    let dir = Scratch::new("yi-lists")?;
    let home = dir.home()?;
    std::fs::write(
        home.join(".yi/config.json"),
        r#"{"kernel": {"prewarm": false}}"#,
    )?;
    let log = "started\nwarning: the lane naïve-tide has no branch\n";
    std::fs::write(home.join(".yi/daemon.worker.log"), log)?;
    let root = dir.join("repo");
    crate::repo::init_repo(&root)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let script = "wait-frame 8000 no sessions for this root\n\
         key alt-n\n\
         wait-frame 15000 ask below, or start with\n\
         type hello lists\n\
         key enter\n\
         wait-frame 15000 faux:\n\
         wait-idle 15000\n\
         key alt-shift-f\n\
         wait-frame 8000 No findings yet\n\
         key s\n\
         wait-frame 8000 Turn 1 · hello lists\n\
         key enter\n\
         wait-frame 8000 steps: 1\n\
         key s\n\
         wait-frame 8000 log worker · daemon.worker.log\n\
         wait-frame 8000 worker WARN  warning: the lane naïve-tide has no branch\n\
         quit\n";
    let size = ["--size", "180x40"];
    run_console(&dir, &socket, &root, script, &size)
}
