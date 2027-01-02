//! A folder with tests in three languages: listed, running, and run with two that failed.
//! A stand-in for the server answers what the app really asks, so the state is the reducer's.

use yd_core::ids::ThreadId;
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::benches::stand_in::Host;
use yd_core::reduce::benches::{
    AcpTestsChanged, RunState, Test, TestFile, TestPlace, TestProblem, TestRun, TestRunner,
    TestState, TestsAct, TestsAsk, TestsOf,
};
use yd_ui::pane::{Scene, Stage};
use yd_ui::theme::scale::phone;
use yd_ui::win::Hub;

use crate::code_view::edit::scenes::{THREAD, listed};

pub const SCENES: &[Scene] = &[
    scene("tests/listed", |hub| _ = opened(hub, folder())),
    scene("tests/none", |hub| {
        _ = opened(hub, AcpTestsChanged::default())
    }),
    scene("tests/running", running),
    scene("tests/failed", |hub| _ = failed(hub)),
    scene("tests/broken", |hub| _ = broken(hub)),
    scene("tests/edited", |hub| _ = edited(hub)),
    scene("tests/cut-short", cut_short),
    scene("tests/failed-phone", |hub| {
        failed(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
    scene("tests/listed-phone", |hub| {
        opened(hub, folder());
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
];

const fn scene(name: &'static str, setup: fn(&mut Hub)) -> Scene {
    Scene {
        name,
        stage: Stage::Pane(PaneKind::Tests),
        setup,
    }
}

pub(super) const LIMIT: &str = "src/limit.rs";
pub(super) const CALC: &str = "tools/tests/test_été.py";

fn file(path: &str, tests: &[(&str, usize)]) -> TestFile {
    let test = |(name, line): &(&str, usize)| Test {
        name: (*name).to_owned(),
        line: *line,
        ..Test::default()
    };
    TestFile {
        path: path.to_owned(),
        tests: tests.iter().map(test).collect(),
        ..TestFile::default()
    }
}

pub(super) fn folder() -> AcpTestsChanged {
    let runner = |name: &str, dir: &str, missing: Option<&str>| TestRunner {
        name: name.to_owned(),
        dir: dir.to_owned(),
        missing: missing.map(str::to_owned),
    };
    AcpTestsChanged {
        runners: vec![
            runner("cargo nextest", "", None),
            runner("pytest", "tools", None),
            runner("vitest", "web", Some("pnpm install")),
        ],
        files: vec![
            file(
                LIMIT,
                &[
                    ("tests::allows_the_burst", 41),
                    ("tests::refuses_past_it", 52),
                    ("tests::refills", 66),
                ],
            ),
            file(
                CALC,
                &[("test_日本", 4), ("test_adds", 9), ("test_offline", 15)],
            ),
            file("web/src/calc.test.ts", &[("sums > adds", 3)]),
        ],
        ..AcpTestsChanged::default()
    }
}

/// Does `act` and answers what was asked.
pub(super) fn told(hub: &mut Hub, host: &mut Host, act: TestsAct) {
    let effects = step(&mut hub.model, Msg::Tests(ThreadId::new(THREAD), act));
    host.answer(&mut hub.model, effects);
}

pub(super) fn opened(hub: &mut Hub, list: AcpTestsChanged) -> Host {
    listed(hub);
    let mut host = Host::on(ThreadId::new(THREAD), list);
    told(hub, &mut host, TestsAct::Want);
    host
}

/// `state` for the tests named, of the run that is on.
pub(super) fn moved(path: &str, tests: Vec<Test>) -> AcpTestsChanged {
    AcpTestsChanged {
        files: vec![TestFile {
            path: path.to_owned(),
            tests,
            ..TestFile::default()
        }],
        ..AcpTestsChanged::default()
    }
}

pub(super) fn done(name: &str, line: usize, state: TestState, ms: u64) -> Test {
    Test {
        name: name.to_owned(),
        line,
        state,
        run: 1,
        ms: (ms > 0).then_some(ms),
        ..Test::default()
    }
}

pub(super) fn run(state: RunState, ms: u64) -> TestRun {
    TestRun {
        id: 1,
        what: "all tests".to_owned(),
        state,
        ms,
        command: "/home/ana/limit/tools/.venv/bin/python -m pytest --verbosity=1 --color=no --continue-on-collection-errors -o junit_family=xunit1"
            .to_owned(),
        ..TestRun::default()
    }
}

fn begun(hub: &mut Hub) -> Host {
    let mut host = opened(hub, folder());
    let run = TestsAct::Press(TestsAsk::Run(TestsOf::All));
    told(hub, &mut host, run);
    host
}

fn running(hub: &mut Hub) {
    let mut host = begun(hub);
    let tests = vec![
        done("tests::allows_the_burst", 41, TestState::Passed, 12),
        done("tests::refuses_past_it", 52, TestState::Running, 0),
        done("tests::refills", 66, TestState::Queued, 0),
    ];
    host.tell(&mut hub.model, moved(LIMIT, tests));
    let names = [("test_日本", 4), ("test_adds", 9), ("test_offline", 15)];
    let queued = names.map(|(name, line)| done(name, line, TestState::Queued, 0));
    host.tell(&mut hub.model, moved(CALC, queued.to_vec()));
}

/// What a run said of the Rust file: one of three failed.
fn results() -> Vec<Test> {
    let wrong = Test {
        message: Some(
            "assertion `left == right` failed: the third call\n  left: 200\n right: 429".to_owned(),
        ),
        output: Some("---- tests::refuses_past_it stdout ----\nbucket: 日本 3/2\n".to_owned()),
        at: Some(TestPlace {
            path: LIMIT.to_owned(),
            line: 58,
        }),
        ..done("tests::refuses_past_it", 52, TestState::Failed, 48)
    };
    vec![
        done("tests::allows_the_burst", 41, TestState::Passed, 12),
        wrong,
        done("tests::refills", 66, TestState::Passed, 1_204),
    ]
}

pub(super) fn failed(hub: &mut Hub) -> Host {
    let mut host = begun(hub);
    host.tell(&mut hub.model, moved(LIMIT, results()));
    let tests = vec![
        done("test_日本", 4, TestState::Passed, 3),
        done("test_adds", 9, TestState::Failed, 7),
        done("test_offline", 15, TestState::Skipped, 0),
    ];
    host.tell(&mut hub.model, moved(CALC, tests));
    host.tell(
        &mut hub.model,
        AcpTestsChanged {
            run: Some(run(RunState::Done, 4_310)),
            ..AcpTestsChanged::default()
        },
    );
    let path = LIMIT.to_owned();
    let name = "tests::refuses_past_it".to_owned();
    told(hub, &mut host, TestsAct::Go(path, name));
    host
}

/// As [`failed`], and then the Rust file was edited.
pub(super) fn edited(hub: &mut Hub) -> Host {
    let mut host = failed(hub);
    let mut tests = results();
    tests.iter_mut().for_each(|test| test.old = true);
    host.tell(&mut hub.model, moved(LIMIT, tests));
    host
}

/// The program ended in the middle of its second test.
fn cut_short(hub: &mut Hub) {
    let mut host = begun(hub);
    let tests = vec![
        done("test_日本", 4, TestState::Passed, 3),
        done("test_adds", 9, TestState::Failed, 0),
        done("test_offline", 15, TestState::Idle, 0),
    ];
    host.tell(&mut hub.model, moved(CALC, tests));
    let text = "2 tests gave no result: pytest ended with exit code 3";
    let run = TestRun {
        problems: vec![TestProblem {
            text: text.to_owned(),
            at: None,
        }],
        ..run(RunState::Done, 310)
    };
    host.tell(
        &mut hub.model,
        AcpTestsChanged {
            run: Some(run),
            ..AcpTestsChanged::default()
        },
    );
}

pub(super) fn broken(hub: &mut Hub) -> Host {
    let mut host = begun(hub);
    let problem = TestProblem {
        text: "error[E0425]: cannot find value `bucket` in this scope".to_owned(),
        at: Some(TestPlace {
            path: LIMIT.to_owned(),
            line: 44,
        }),
    };
    let run = TestRun {
        why: Some("The tests did not build".to_owned()),
        problems: vec![problem],
        unsaved: vec![LIMIT.to_owned()],
        log: "   Compiling limit v0.1.0\nerror: could not compile `limit` (lib test) due to 1 previous error\n".to_owned(),
        ..run(RunState::Done, 2_100)
    };
    host.tell(
        &mut hub.model,
        AcpTestsChanged {
            run: Some(run),
            ..AcpTestsChanged::default()
        },
    );
    host
}
