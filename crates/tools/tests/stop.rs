#![cfg(unix)]
//! A cancelled command is asked to stop before it is killed, so one that cleans up can.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use yi_tools::{CancelFlag, CommandCapture, OUTPUT_CAP, command, run_captured};

use crate::scratch::Scratch;

type Fallible = Result<(), Box<dyn std::error::Error>>;

/// What a stop is given before the kill; a kill sooner than this was not a wait.
const GRACE: Duration = Duration::from_secs(2);

/// A lock holder shaped as git is: it removes its lock when asked to stop, never when killed.
/// `ready` fires the cancel only once the lock exists, so the trap is already set.
fn cancelled_holder(name: &str, script: &str) -> Result<(Scratch, CommandCapture), String> {
    let dir = Scratch::new(&format!("yi-stop-{name}")).map_err(|error| error.to_string())?;
    let mut shell = command("/bin/sh");
    shell.arg("-c").arg(script).current_dir(&dir);
    let ready = dir.join("index.lock");
    let cancelled: CancelFlag = Arc::new(move || ready.exists());
    let capture = run_captured(shell, None, &cancelled, OUTPUT_CAP)?;
    Ok((dir, capture))
}

/// Dies when a cancel kills outright or within half a second of asking: the lock a killed
/// `git commit` left stopped three sessions for the user to delete it by hand.
#[test]
fn a_cancelled_command_cleans_up_before_it_dies() -> Fallible {
    let holder = "trap 'sleep 0.5; rm -f index.lock; exit 0' TERM; : > index.lock; sleep 30 & wait";
    let (dir, capture) = cancelled_holder("group", holder)?;
    assert!(capture.cancelled);
    assert_eq!(capture.kill_error, None);
    let lock = dir.join("index.lock");
    assert!(
        !lock.exists(),
        "the stopped command left {}",
        lock.display()
    );
    Ok(())
}

/// The incident itself: real git, cancelled while its pre-commit hook runs. `-a` is what
/// holds `index.lock` across the hook; the hook's own file says when that moment has come.
#[test]
fn a_commit_cancelled_under_its_hook_leaves_no_index_lock() -> Fallible {
    let dir = Scratch::new("yi-stop-commit")?;
    let (lock, hooked) = (dir.join(".git/index.lock"), dir.join("hooked"));
    let mut shell = command("/bin/sh");
    shell.current_dir(&dir).arg("-c").arg(
        "git init -q . && git config user.email t@t && git config user.name t \
         && echo a > f && git add f && git commit -qm base \
         && printf '#!/bin/sh\n: > hooked\nsleep 30\n' > .git/hooks/pre-commit \
         && chmod +x .git/hooks/pre-commit && echo b > f && exec git commit -qam next",
    );
    shell.env("GIT_CONFIG_GLOBAL", "/dev/null");
    shell.env("GIT_CONFIG_NOSYSTEM", "1");
    let held = Arc::new(AtomicBool::new(false));
    let (seen, was_held) = (lock.clone(), Arc::clone(&held));
    let cancelled: CancelFlag = Arc::new(move || {
        let ready = hooked.exists();
        was_held.fetch_or(ready && seen.exists(), Ordering::SeqCst);
        ready
    });
    let capture = run_captured(shell, None, &cancelled, OUTPUT_CAP)?;
    assert!(capture.cancelled, "{}", capture.stderr);
    assert!(
        held.load(Ordering::SeqCst),
        "git held no lock under its hook"
    );
    assert!(
        !lock.exists(),
        "the cancelled commit left {}",
        lock.display()
    );
    Ok(())
}

/// `timeout 900 git commit` is this shape: GNU timeout leaves the group, so a stop sent to
/// the group alone never reaches the lock holder under it.
#[test]
fn a_holder_that_left_the_group_is_asked_to_stop_too() -> Fallible {
    let holder = "python3 -c 'import os, signal, subprocess, time\n\
        def stop(*_): os.remove(\"index.lock\"); raise SystemExit\n\
        if os.fork() == 0:\n    os.setpgrp(); signal.signal(signal.SIGTERM, stop)\n    \
        open(\"index.lock\", \"w\").close(); time.sleep(30)\ntime.sleep(30)'";
    let (dir, capture) = cancelled_holder("regrouped", holder)?;
    assert!(capture.cancelled, "{}", capture.stderr);
    let lock = dir.join("index.lock");
    assert!(
        !lock.exists(),
        "the stopped command left {}",
        lock.display()
    );
    Ok(())
}

/// Dies when no kill follows the stop, or when the kill does not wait out the grace.
#[test]
fn a_command_that_ignores_the_stop_is_killed_after_the_grace() -> Fallible {
    let started = Instant::now();
    let (dir, capture) = cancelled_holder("deaf", "trap '' TERM; : > index.lock; sleep 30")?;
    let elapsed = started.elapsed();
    assert!(capture.cancelled);
    assert!(
        dir.join("index.lock").exists(),
        "a deaf command removed its lock"
    );
    assert!(
        elapsed >= GRACE,
        "killed after {elapsed:?}, inside the grace"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "outlived the kill for {elapsed:?}"
    );
    Ok(())
}

/// Dies when a stopped command is waited for as long as a program that is none of its own holds
/// its pipes (a server it left, or on macOS one that another thread started at the same instant),
/// or when that program then dies of the pipe it writes to.
#[test]
fn a_stop_neither_waits_for_nor_ends_a_stranger_on_its_pipes() -> Fallible {
    let dir = Scratch::new("yi-stop-stranger")?;
    let mut shell = command("/bin/sh");
    // Five seconds of it, whatever becomes of this test.
    let server = "for n in $(seq 25); do echo tick; echo $n >> ticks; sleep 0.2; done";
    shell.current_dir(&dir).env("SERVER", server).arg("-c").arg(
        "python3 -c 'import os, signal\n\
         signal.signal(signal.SIGPIPE, signal.SIG_DFL)\n\
         if os.fork() == 0:\n    os.setpgrp()\n    \
         if os.fork() == 0: os.execvp(\"sh\", [\"sh\", \"-c\", os.environ[\"SERVER\"]])\n    os._exit(0)\n\
         os.wait()'; echo said; : > ready; sleep 5",
    );
    let ready = dir.join("ready");
    let cancelled: CancelFlag = Arc::new(move || ready.exists());
    let started = Instant::now();
    // More than a pipe holds, so the one that writes it is held up too.
    let capture = run_captured(shell, Some(vec![b' '; 200_000]), &cancelled, OUTPUT_CAP)?;
    let stopped = started.elapsed();
    assert!(capture.cancelled);
    assert!(capture.stdout.contains("said\n"), "{}", capture.stdout);
    let ticks =
        || std::fs::read_to_string(dir.join("ticks")).map_or(0, |text| text.lines().count());
    let (then, asked) = (ticks(), Instant::now());
    while ticks() < then + 2 {
        assert!(
            asked.elapsed() < Duration::from_secs(2),
            "stopped after {stopped:?}, and the stranger wrote {then} of 25 and no more"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// How many of the programs that wrote their number to `late` still run, and how many wrote it.
fn left(dir: &Scratch) -> (usize, usize) {
    let look = || {
        let late = std::fs::read_to_string(dir.join("late")).unwrap_or_default();
        let pids = late.lines().filter_map(|pid| pid.parse().ok());
        let programs = pids.filter_map(yi_tools::Program::of);
        let count = programs.filter(yi_tools::Program::runs).count();
        (count, late.lines().count())
    };
    // The system may take a moment to be done with one that was killed.
    let begun = Instant::now();
    while look().0 > 0 && begun.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(20));
    }
    look()
}

/// Dies when the job a stop's handler starts is taken for a stranger's once the shell that began it
/// is over: the stop came back in 40 ms with nothing said, and the job ran on.
#[test]
fn a_job_that_the_handler_of_a_stop_starts_is_ended_too() -> Fallible {
    for (name, deaf) in [("job", ""), ("deaf-job", "trap \"\" TERM; ")] {
        let holder = format!(
            "trap 'sh -c \"$JOB\" >/dev/null 2>&1 & exit' TERM
            JOB='{deaf}echo $$ >> late; exec sleep 5'; export JOB; : > index.lock; sleep 5 & wait"
        );
        let (dir, capture) = cancelled_holder(name, &holder)?;
        assert!(capture.cancelled, "{}", capture.stderr);
        assert_eq!(capture.kill_error, None, "{name}");
        let (count, all) = left(&dir);
        assert_eq!((count, all), (0, 1), "{name}: {count} of {all} still run");
    }
    Ok(())
}

/// Dies when what a leader that is over left in its group is ended before its time, as a hook that
/// still puts files back, or not at all once the time is over.
#[test]
fn a_group_without_its_leader_has_its_time_and_no_more() -> Fallible {
    use std::os::unix::process::CommandExt as _;
    for (name, grace, done) in [("in-time", 5000, true), ("too-long", 200, false)] {
        let dir = Scratch::new(&format!("yi-stop-{name}"))?;
        let time = if done { 3 } else { 5 };
        let job = format!("trap \"\" INT TERM; echo $$ >> late; sleep {time}; : > done");
        let mut leader = command("/bin/sh")
            .args([
                "-c",
                "sh -c \"$JOB\" & for n in $(seq 40); do [ -s late ] && exit; sleep 0.1; done",
            ])
            .env("JOB", job)
            .current_dir(&dir)
            .process_group(0)
            .spawn()?;
        leader.wait()?;
        let ended = yi_tools::end_group(leader.id(), Duration::from_millis(grace));
        assert_eq!(ended, Ok(()), "{name}");
        let (count, all) = left(&dir);
        assert_eq!((count, all), (0, 1), "{name}: {count} of {all} still run");
        assert_eq!(dir.join("done").exists(), done, "{name}");
    }
    Ok(())
}

/// Dies with a program left that a runner deaf to the stop began during it: in the command's group,
/// or, as under `timeout`, in one of its own that outlives the shell that obeyed.
#[test]
fn what_a_deaf_runner_starts_during_the_stop_is_ended_too() -> Fallible {
    // Incident: a loop with no end of its own outlived its test and filled the process table.
    let runner = "trap '' TERM; : > index.lock; n=0; end=$(($(date +%s) + 4))
        while [ $n -lt 60 ] && [ $(date +%s) -lt $end ]; do n=$((n + 1))
        bash -c 'set -m; sleep 5 & echo $! >> late; wait' >/dev/null 2>&1 & sleep 0.05; done";
    let regrouped = format!(
        "cat > runner.sh <<'E'\n{runner}\nE\nbash -c 'set -m; sh runner.sh & wait' >/dev/null 2>&1"
    );
    // This one is over before the kill, and what it began has no parent to be found by then.
    let over = regrouped
        .replace("-lt 60", "-lt 15")
        .replace("done\nE", "done; sleep 0.8\nE");
    for (name, script) in [("deaf", runner), ("regrouped", &regrouped), ("over", &over)] {
        let (dir, capture) = cancelled_holder(name, script)?;
        assert!(capture.cancelled, "{}", capture.stderr);
        assert_eq!(capture.kill_error, None, "{name}");
        let (count, all) = left(&dir);
        assert!(all > 0, "{name}: nothing was started");
        assert_eq!(count, 0, "{name}: {count} of {all} still run");
    }
    Ok(())
}
