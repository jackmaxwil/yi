//! What every app does with the debugger's answers and notices, whatever order they come in.
use std::error::Error;

use yi_types::debug::{
    AcpDebugChanged, Breakpoint, DebugAsk, DebugLaunch, DebugLine, DebugRole, DebugState,
    DebugView, MAX_LINES, PAGE, follow, more, started, toggled,
};

type TestResult = Result<(), Box<dyn Error>>;

fn state(began: u64, rev: u64) -> AcpDebugChanged {
    AcpDebugChanged {
        state: Some(Box::new(DebugState {
            began,
            rev,
            ..DebugState::default()
        })),
        ..AcpDebugChanged::default()
    }
}

fn line(n: u64, text: &str) -> DebugLine {
    DebugLine {
        n,
        role: DebugRole::Output,
        text: text.to_owned(),
    }
}

fn wrote(lines: Vec<DebugLine>) -> AcpDebugChanged {
    AcpDebugChanged {
        lines,
        ..AcpDebugChanged::default()
    }
}

/// Dies with an older answer drawn over a newer notice it crossed, or a session loaded again
/// ignored because its count began anew.
#[test]
fn an_app_keeps_the_newer_of_two_that_crossed_and_starts_over_with_a_new_debugger() {
    let mut view = DebugView::default();
    view.take(state(10, 7));
    view.take(AcpDebugChanged {
        lines: vec![line(1, "é")],
        ..state(10, 5)
    });
    assert_eq!(
        (view.state.rev, view.lines().len()),
        (7, 1),
        "its lines are still news"
    );
    view.take(state(20, 1));
    assert_eq!(
        (view.state.began, view.state.rev, view.lines().len()),
        (20, 1, 0)
    );
    view.take(state(10, 9));
    assert_eq!(view.state.began, 20);
}

/// Dies with a line told in two pieces shown twice, or the oldest lines dropped in silence.
#[test]
fn a_line_that_grew_is_one_line_and_the_oldest_go_loudly() {
    let mut view = DebugView::default();
    view.take(wrote(vec![line(1, "left")]));
    view.take(wrote(vec![line(1, "left 3")]));
    assert_eq!(
        view.lines()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>(),
        ["left 3"]
    );
    let last = u64::try_from(MAX_LINES).unwrap_or(u64::MAX);
    view.take(wrote((2..=last).map(|n| line(n, "x")).collect()));
    assert_eq!((view.lines().len(), view.cut()), (MAX_LINES, None));
    view.take(wrote(vec![line(last + 1, "x")]));
    let cut = "[… newest 500 of 501 lines (MAX_LINES 500); older ones are not kept]";
    assert_eq!(view.cut().as_deref(), Some(cut));
    assert_eq!(more(PAGE, Some(100), "frames", "press m"), None);
    let row = "[… 100 of 101 frames (100 at a time); press m]";
    assert_eq!(
        more(PAGE, Some(101), "frames", "press m").as_deref(),
        Some(row)
    );
}

#[test]
fn a_line_a_person_types_is_the_launch_it_reads_as() -> TestResult {
    let typed = "cd 'my tool' && NAME=日本 python -m app --note 'it'\\''s' ''";
    let launch = DebugLaunch::typed(typed)?;
    assert_eq!(
        (launch.cwd.as_deref(), launch.program.as_str()),
        (Some("my tool"), "python")
    );
    assert_eq!(launch.env["NAME"], "日本");
    assert_eq!(launch.args, ["-m", "app", "--note", "it's", ""]);
    assert_eq!(launch.line(), typed);
    let whole = "cd /a && --flag=x y";
    assert_eq!(
        DebugLaunch::typed(whole)?.program,
        "--flag=x",
        "not an assignment"
    );
    for (typed, why) in [
        ("", "name a program or a file to debug"),
        ("cd here", "after a folder comes && and the program"),
        ("run 'it", "a quote is not closed"),
    ] {
        assert_eq!(DebugLaunch::typed(typed).err().as_deref(), Some(why));
    }
    Ok(())
}

#[test]
fn a_breakpoints_line_follows_its_text() {
    let was = "a\né\nb\nb\nc";
    for (now, from, to) in [
        ("new\na\né\nb\nb\nc", 2, 3),
        ("é\nb\nb\nc", 2, 1),
        ("a\né\nb\nb\nc\nd", 5, 5),
        ("a\né changed\nb\nb\nc", 2, 2),
        ("a\nc", 3, 2),
        ("", 4, 1),
        (was, 9, 9),
    ] {
        assert_eq!(follow(was, now, from), to, "{now:?} from {from}");
    }
}

#[test]
fn a_typed_attach_names_a_running_program_and_any_other_line_is_a_launch() {
    assert_eq!(started("attach 48213"), Ok(DebugAsk::Attach { pid: 48213 }));
    let refused = "attach takes the number of a running program".to_owned();
    assert_eq!(started("attach api"), Err(refused));
    let launch = DebugLaunch::typed("attach 1 2");
    assert_eq!(started("attach 1 2"), launch.map(DebugAsk::Launch));
}

#[test]
fn a_press_on_the_gutter_sets_a_breakpoint_or_takes_it_off() {
    let mark = Breakpoint {
        path: "/é.py".to_owned(),
        line: 3,
        ..Breakpoint::default()
    };
    assert_eq!(toggled(None, "/é.py", 3), DebugAsk::Break(mark.clone()));
    let held = Breakpoint { off: true, ..mark };
    let off = DebugAsk::Unbreak {
        path: "/é.py".to_owned(),
        line: 3,
    };
    assert_eq!(toggled(Some(&held), "/é.py", 3), off);
}
