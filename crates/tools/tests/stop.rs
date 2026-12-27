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
/// its pipes: a daemon it left, or on macOS one that another thread started at the same instant.
#[test]
fn a_stop_ends_though_a_stranger_holds_the_pipes() -> Fallible {
    let dir = Scratch::new("yi-stop-stranger")?;
    let mut shell = command("/bin/sh");
    shell.current_dir(&dir).arg("-c").arg(
        "python3 -c 'import os\n\
         if os.fork() == 0:\n    os.setpgrp()\n    \
         if os.fork() == 0: os.execvp(\"sleep\", [\"sleep\", \"25\"])\n    os._exit(0)\n\
         os.wait()'; echo said; : > ready; sleep 25",
    );
    let ready = dir.join("ready");
    let cancelled: CancelFlag = Arc::new(move || ready.exists());
    let started = Instant::now();
    // More than a pipe holds, so the one that writes it is held up too.
    let capture = run_captured(shell, Some(vec![b' '; 200_000]), &cancelled, OUTPUT_CAP)?;
    let elapsed = started.elapsed();
    assert!(capture.cancelled);
    assert_eq!(capture.stdout, "said\n");
    assert!(
        elapsed < Duration::from_secs(15),
        "still waited on the pipes after {elapsed:?}"
    );
    Ok(())
}

/// Dies with a program left that began after the tree was looked at, out of the group: a runner
/// that is deaf to the stop starts its next tests all the same.
#[test]
fn what_a_deaf_runner_starts_during_the_stop_is_ended_too() -> Fallible {
    let runner = "trap '' TERM; : > index.lock; while :; do
        bash -c 'set -m; sleep 25 & echo $! >> late; wait' >/dev/null 2>&1 & sleep 0.05; done";
    let (dir, capture) = cancelled_holder("late", runner)?;
    assert!(capture.cancelled, "{}", capture.stderr);
    let late = std::fs::read_to_string(dir.join("late"))?;
    let left = || {
        let runs = |pid: &&str| {
            let mut ask = command("/bin/sh");
            ask.args(["-c", "kill -0 $0 2>/dev/null", pid]);
            ask.status().is_ok_and(|status| status.success())
        };
        late.lines().filter(runs).count()
    };
    assert!(!late.is_empty(), "nothing was started during the stop");
    let asked = Instant::now();
    while left() > 0 {
        // The system may take a moment to be done with one that was killed.
        assert!(
            asked.elapsed() < Duration::from_secs(10),
            "{} of {} still run",
            left(),
            late.lines().count()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}
