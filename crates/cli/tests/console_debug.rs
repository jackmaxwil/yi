//! The console's debugger pane and a file's breakpoints through the built binary: a person types
//! and clicks, and the program is the recording of a real `debugpy` run on the server.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::console_drive::run_console;
use crate::daemon::spawn_daemon;
use crate::debug_wire::{project, recorded};
use crate::reaped::Reaped;
use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

/// The rows of a snapped frame, as they stood on the screen.
fn rows(frames: &Path, name: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let text = std::fs::read_to_string(frames.join(format!("snap-{name}.txt")))?;
    Ok(text.lines().map(str::to_owned).collect())
}

fn shows(rows: &[String], needle: &str) -> bool {
    rows.iter().any(|row| row.contains(needle))
}

/// Runs `script` in a console over a server on a project whose debugger is the recording, with its
/// file open beside the chat, and gives back where the snapped frames are.
fn drive(dir: &Scratch, script: &str) -> Result<PathBuf, Box<dyn Error>> {
    dir.home()?;
    let root = project(dir, &recorded())?;
    let (daemon, socket) = spawn_daemon(dir)?;
    let _daemon = Reaped(daemon);
    let script = format!(
        "wait-frame 8000 no sessions for this root\n\
         key alt-n\n\
         wait-frame 8000 ask below, or start with\n\
         key alt-/\n\
         type e {}\n\
         key enter\n\
         wait-frame 8000 left = left - now\n\
         {script}\n\
         quit\n",
        root.join("take.py").display()
    );
    let frames = dir.join("frames");
    let shown = frames.display().to_string();
    let extra = ["--size", "200x50", "--frames", &shown];
    run_console(dir, &socket, &root, &script, &extra)?;
    Ok(frames)
}

/// Dies with a debugger that only the desktop app can use: the file's breakpoint, the run line,
/// the stop, a value opened past its first hundred, the step and the stop are all keys here.
#[test]
fn a_program_is_stopped_read_and_stepped_from_the_console() -> TestResult {
    let dir = Scratch::new("yi-console-debug")?;
    let page = "key pagedown\n".repeat(5);
    let to_big = "key down\n".repeat(8);
    let script = format!(
        "key down\nkey down\nkey down\nkey down\nkey down\n\
         key f9\n\
         wait-frame 8000  6●\n\
         key alt-d\n\
         wait-frame 8000 nothing runs yet\n\
         key alt-z\n\
         key w\ntype now\nkey enter\n\
         wait-frame 8000 watch\n\
         key g\n\
         wait-frame 8000 run ›\n\
         type  --é\n\
         key enter\n\
         wait-frame 20000 now  0\n\
         snap paused\n\
         key down\nkey down\nkey down\nkey enter\n\
         wait-frame 8000 ▸ 'big'\n\
         key down\nkey down\nkey down\nkey down\nkey down\nkey enter\n\
         wait-frame 8000 000\n\
         {page}key down\n\
         snap cut\n\
         key enter\n\
         wait-frame 8000 !100 of\n\
         key down\nkey down\nkey enter\n\
         wait-frame 8000 enter closes it\n\
         key home\n{to_big}key enter\n\
         wait-frame 8000 enter opens it\n\
         key f10\n\
         wait-frame 8000 take.py:7\n\
         key alt-z\n\
         snap stepped\n\
         key x\n\
         wait-frame 8000 !call stack\n\
         snap stopped"
    );
    let frames = drive(&dir, &script)?;
    let paused = rows(&frames, "paused")?;
    for row in [
        "take.py  paused · breakpoint · debugpy",
        "▸ take  take.py:6",
        "▸ bucket  {'tokens': 3, 'é': '日本'",
        "● take.py:6  hit 1",
    ] {
        assert!(shows(&paused, row), "{row}: {paused:#?}");
    }
    let cut = rows(&frames, "cut")?;
    let notice = "[… 100 of 104 values (100 at a time)";
    assert!(shows(&cut, notice), "{cut:#?}");
    let stepped = rows(&frames, "stepped")?;
    assert!(shows(&stepped, "7▸     return left"), "{stepped:#?}");
    assert!(shows(&stepped, "left  3  int"), "{stepped:#?}");
    let stopped = rows(&frames, "stopped")?;
    assert!(shows(&stopped, "take.py  stopped"), "{stopped:#?}");
    assert!(shows(&stopped, "6●"), "its breakpoint stays: {stopped:#?}");
    Ok(())
}

/// Dies with a breakpoint that a press cannot set, or whose condition, message or switch only
/// another app can change.
#[test]
fn a_press_beside_a_line_sets_its_breakpoint_and_the_pane_edits_it() -> TestResult {
    let dir = Scratch::new("yi-console-marks")?;
    let script = "mouse down 105 8\nmouse up 105 8\n\
         wait-frame 8000  5●\n\
         key alt-d\n\
         wait-frame 8000 breakpoints\n\
         key i\ntype now == 2\nkey enter\n\
         wait-frame 8000 when now == 2\n\
         snap when\n\
         key alt-z\n\
         key l\ntype é {now}\nkey enter\n\
         wait-frame 8000 prints é {now}\n\
         key space\n\
         wait-frame 8000 {now}  off\n\
         snap off\n\
         key d\n\
         wait-frame 8000 !breakpoints\n\
         key alt-z\n\
         snap gone";
    let frames = drive(&dir, script)?;
    assert!(shows(&rows(&frames, "when")?, "5◐"));
    let off = rows(&frames, "off")?;
    let row = "○ take.py:5  when now == 2  prints é {now}  off";
    assert!(shows(&off, row), "{off:#?}");
    let gone = rows(&frames, "gone")?;
    assert!(shows(&gone, " 5     left = "), "{gone:#?}");
    Ok(())
}

/// Dies with a sign beside a file's lines hiding another: a breakpoint and the bar of a line not
/// saved stand together, under who wrote it and under a change made meanwhile.
#[test]
fn the_signs_beside_a_file_hide_none_of_each_other() -> TestResult {
    let dir = Scratch::new("yi-console-signs")?;
    let (file, typed) = (dir.join("repo/take.py"), dir.join("frames/snap-typed.txt"));
    let script = "mouse down 105 8\nmouse up 105 8\n\
         wait-frame 8000  5●\n\
         key down\nkey down\nkey down\nkey down\n\
         key end\ntype  # é\n\
         wait-frame 8000  5●▎\n\
         key up\nkey alt-l\n\
         wait-frame 8000 │ line 4 \n\
         snap typed\n\
         wait-frame 20000 changed on disk while you were typing\n\
         snap signs";
    let frames = std::thread::scope(|scope| {
        scope.spawn(|| {
            let deadline = Instant::now() + Duration::from_secs(60);
            while !typed.is_file() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            let was = std::fs::read_to_string(&file)?;
            std::fs::write(&file, was.replace("now", "then"))
        });
        drive(&dir, script)
    })?;
    for (snap, also) in [
        ("typed", "│ line 4 "),
        ("signs", "changed on disk while you were typing"),
    ] {
        let signs = rows(&frames, snap)?;
        for sign in ["5●▎", also] {
            assert!(shows(&signs, sign), "{sign}: {signs:#?}");
        }
    }
    Ok(())
}
