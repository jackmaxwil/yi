//! What a person running a folder's tests would notice if it broke, on Rune's in-process runtime.

use std::cell::RefCell;
use std::error::Error;
use std::rc::Rc;

use rune::{Cx, El, Env, Runtime, col};
use yd_core::address::attach::{MAX_ATTACHED, blocks};
use yd_core::address::thing::{Thing, lines};
use yd_core::address::uri::Address;
use yd_core::command::run::shown_path;
use yd_core::grid::step::GridMsg;
use yd_core::ids::{Millis, ThreadId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::{Effect, Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::benches::stand_in::Host;
use yd_core::reduce::benches::{
    AcpTestsChanged, RunState, Test, TestFile, TestPlace, TestProblem, TestRun, TestState,
    TestsAct, TestsAsk, TestsOf,
};
use yd_core::reduce::langs::{Ask, LangAct, LangMsg};
use yd_core::reduce::threads::Thread;
use yd_core::wire::event::{Down, WireEvent};
use yd_ui::grid_view::view::{alone, open_here};
use yd_ui::pane::{PaneDef, SCENE_PANE, Stage};
use yd_ui::shown;
use yd_ui::theme::scale::{phone, wide, zoom};
use yd_ui::win::{Hub, Win};

use super::DEF;
use super::rows::test_key;
use super::scenes::{CALC, LIMIT, broken, done, edited, failed, folder, moved, opened, run, told};
use crate::code_view;
use crate::code_view::edit::scenes::signed;
use crate::test_support::tap;

type Check = Result<(), Box<dyn Error>>;

static DEFS: &[&PaneDef] = &[&DEF, &code_view::DEF];

fn root(win: &Win, cx: &mut Cx<Win>) -> El {
    match win.hub.try_borrow() {
        Ok(hub) => match hub.stage {
            Stage::Pane(kind) => alone(win, &hub, cx, kind),
            _ => col(),
        },
        Err(_) => col(),
    }
}

struct Desk {
    rt: Runtime<Win>,
    host: Host,
    asks: Rc<RefCell<Vec<Effect>>>,
}

impl Desk {
    fn open(setup: impl FnOnce(&mut Hub) -> Host) -> Result<Desk, Box<dyn Error>> {
        Self::sized(PaneKind::Tests, (700.0, 620.0), setup)
    }

    fn sized(
        kind: PaneKind,
        size: (f32, f32),
        setup: impl FnOnce(&mut Hub) -> Host,
    ) -> Result<Desk, Box<dyn Error>> {
        let hub = Hub::new(DEFS, Vec::new());
        let asks = Rc::<RefCell<Vec<Effect>>>::default();
        let host = {
            let mut hub = hub.try_borrow_mut()?;
            hub.stage = Stage::Pane(kind);
            let mut host = setup(&mut hub);
            host.asked.clear();
            let sink = asks.clone();
            hub.set_sink(move |effect| sink.borrow_mut().push(effect));
            host
        };
        let win = Win::new(hub, WindowId(0));
        let mut desk = Desk {
            rt: Runtime::new(win, root, size, Env::new(true, 1.0)),
            host,
            asks,
        };
        desk.settle()?;
        Ok(desk)
    }

    fn settle(&mut self) -> Check {
        for _ in 0..12 {
            // A frame of the server's wakes the window, as the app's poll does.
            self.rt.update(|_, _| {});
            self.rt.frame(0.016);
            let asked = std::mem::take(&mut *self.asks.borrow_mut());
            let hub = self.rt.state.hub.clone();
            self.host.answer(&mut hub.try_borrow_mut()?.model, asked);
        }
        Ok(())
    }

    fn told(&mut self, tell: impl FnOnce(&mut Host, &mut Hub)) -> Check {
        let hub = self.rt.state.hub.clone();
        tell(&mut self.host, &mut *hub.try_borrow_mut()?);
        self.settle()
    }

    fn tap(&mut self, key: &str) -> Check {
        tap(&mut self.rt, key, |rt| _ = rt.frame(0.016))?;
        self.settle()
    }

    fn says(&self, words: &str) -> bool {
        let all = self.rt.elements();
        let mut live = all.iter().filter(|e| !e.exiting);
        live.any(|e| e.text.as_deref().is_some_and(|text| text.contains(words)))
    }

    fn rect(&self, key: &str) -> Option<[f32; 4]> {
        let all = self.rt.elements();
        let mut live = all.iter().filter(|e| !e.exiting);
        Some(live.find(|e| e.key.as_deref() == Some(key))?.rect)
    }
}

fn one(path: &str, name: &str) -> TestsAsk {
    let (path, name) = (path.to_owned(), name.to_owned());
    TestsAsk::Run(TestsOf::One { path, name })
}

fn at(path: &str, name: &str) -> String {
    test_key("tests-0", path, name)
}

/// Dies with a run begun before a press, one that is not of what was pressed, or Stop not offered
/// while it goes.
#[test]
fn nothing_runs_until_a_press_and_each_press_runs_what_it_names() -> Check {
    let mut desk = Desk::open(|hub| opened(hub, folder()))?;
    assert!(desk.says(CALC));
    assert!(desk.says("Build, import and list"), "a build is not named");
    assert!(desk.says("vitest is not installed for web. To install it: pnpm install"));
    assert_eq!(desk.host.asked, [], "asked on its own");
    assert!(desk.rect("tests-0.run-failed").is_none(), "none failed yet");
    let sign = format!("{}.run", at(CALC, "test_日本"));
    desk.tap(&sign)?;
    assert_eq!(desk.host.asked, [one(CALC, "test_日本")]);
    assert!(
        desk.rect("tests-0.run-all").is_none(),
        "a second run is offered"
    );
    desk.tap(&sign)?;
    assert_eq!(desk.host.asked.len(), 1, "run twice");
    desk.tap("tests-0.stop")?;
    // The run still showed as going when the Stop was answered, so the list is asked for after it.
    let stop = TestsAsk::Stop { run: 1 };
    assert_eq!(desk.host.asked.get(1..), Some(&[stop, TestsAsk::Open][..]));
    Ok(())
}

/// Dies with a failure whose words, place or count do not show, or Run failed sent as all.
#[test]
fn a_failure_shows_what_it_said_and_opens_its_line() -> Check {
    let mut desk = Desk::open(failed)?;
    assert!(desk.says("2 failed · 3 passed · 1 skipped"));
    assert!(desk.says("failed: the third call"));
    assert!(desk.says("bucket: 日本 3/2"));
    desk.tap("tests-0.headline")?;
    assert!(desk.rect(&at(LIMIT, "tests::refills")).is_none());
    assert!(desk.rect(&at(CALC, "test_adds")).is_some());
    desk.tap("tests-0.headline")?;
    assert!(desk.rect(&at(LIMIT, "tests::refills")).is_some());
    desk.tap("tests-0.place")?;
    let shown = {
        let hub = desk.rt.state.hub.try_borrow()?;
        shown_path(&hub.model, SCENE_PANE).map(str::to_owned)
    };
    assert!(shown.is_some_and(|path| path.ends_with(LIMIT)));
    desk.tap("tests-0.run-failed")?;
    assert_eq!(desk.host.asked, [TestsAsk::Run(TestsOf::Failed)]);
    Ok(())
}

/// Dies with a run whose program no person can learn, or the program drawn for everyone.
#[test]
fn the_command_of_a_run_is_told_on_hover() -> Check {
    let desk = Desk::open(failed)?;
    let command = "tools/.venv/bin/python -m pytest";
    assert!(!desk.says(command));
    let all = desk.rt.elements();
    let head = (all.iter()).find(|e| e.key.as_deref() == Some("tests-0.headline"));
    let help = head.and_then(|head| head.help.as_deref());
    assert!(help.is_some_and(|help| help.contains(command)), "{help:?}");
    // A finger has no hover: there the run's output is headed by it.
    let hand = Desk::open(|hub| {
        let host = broken(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
        host
    })?;
    assert!(hand.says(command));
    Ok(())
}

/// Dies with the failed tests picked out and no way back to them all, as after Yi started again
/// and forgot the run, or with a press that hides from a reader how the run went.
#[test]
fn the_failed_alone_can_always_be_left() -> Check {
    let mut desk = Desk::open(|hub| {
        let mut host = opened(hub, folder());
        told(hub, &mut host, TestsAct::OnlyFailed(true));
        host
    })?;
    assert!(desk.rect(&at(LIMIT, "tests::refills")).is_none());
    desk.tap("tests-0.headline")?;
    assert!(desk.rect(&at(LIMIT, "tests::refills")).is_some());
    let desk = Desk::open(failed)?;
    let all = desk.rt.elements();
    let head = (all.iter()).find(|e| e.key.as_deref() == Some("tests-0.headline"));
    let label = head.and_then(|head| head.label.as_deref());
    assert!(
        label.is_some_and(|label| label.starts_with("2 failed · 3 passed")),
        "{label:?}"
    );
    Ok(())
}

/// Dies with a result of an earlier text that reads, or sounds, as one of the text on the disk.
#[test]
fn a_result_from_before_an_edit_reads_as_one() -> Check {
    let desk = Desk::open(edited)?;
    let label = |path: &str, name: &str| {
        let key = at(path, name);
        let all = desk.rt.elements();
        let sign = (all.iter()).find(|e| !e.exiting && e.key.as_ref() == Some(&key));
        sign.and_then(|sign| sign.label.clone()).unwrap_or_default()
    };
    let refills = label(LIMIT, "tests::refills");
    assert!(refills.ends_with("passed, edited since"), "{refills}");
    let adds = label(CALC, "test_adds");
    assert!(adds.ends_with("failed"), "{adds}");
    assert!(!desk.says("1.2 s"), "its time is of the earlier text");
    Ok(())
}

/// Dies with Debug test running the test beside others or not at all, the debugger left for the
/// person to find, or one that comes to the front with no press here.
#[test]
fn a_debugged_test_brings_the_debugger_to_the_front_once() -> Check {
    let mut desk = Desk::open(|hub| {
        let (window, saved) = (WindowId(0), "chat");
        step(&mut hub.model, Msg::Grid(GridMsg::Show { window, saved }));
        failed(hub)
    })?;
    let shown = |desk: &Desk| -> Result<usize, Box<dyn Error>> {
        let hub = desk.rt.state.hub.try_borrow()?;
        let panes = hub.model.grid.panes.iter();
        Ok(panes.filter(|pane| pane.kind == PaneKind::Debugger).count())
    };
    desk.tap("tests-0.debug")?;
    let (path, name) = (LIMIT.to_owned(), "tests::refuses_past_it".to_owned());
    assert_eq!(desk.host.asked, [TestsAsk::Debug { path, name }]);
    assert_eq!(shown(&desk)?, 1);
    let state = |desk: &Desk| -> Result<Option<super::State>, Box<dyn Error>> {
        let hub = desk.rt.state.hub.try_borrow()?;
        Ok(hub.panes.get::<super::State>(Some(SCENE_PANE)).cloned())
    };
    assert_eq!(state(&desk)?.ok_or("no state")?.debugs, None);
    Ok(())
}

/// Dies with Debug test offered for a test no debugger takes, or in the middle of a run.
#[test]
fn debugging_is_offered_only_where_a_debugger_takes_it() -> Check {
    let mut desk = Desk::open(|hub| {
        let mut host = failed(hub);
        let go = TestFile {
            path: "go/calc_test.go".to_owned(),
            tests: vec![Test {
                name: "TestAdd".to_owned(),
                line: 3,
                ..Test::default()
            }],
            ..TestFile::default()
        };
        let files = vec![go];
        let news = AcpTestsChanged {
            files,
            ..AcpTestsChanged::default()
        };
        host.tell(&mut hub.model, news);
        host
    })?;
    assert!(desk.rect("tests-0.debug").is_some());
    desk.told(|host, hub| host.runs(&mut hub.model, RunState::Running))?;
    assert!(desk.rect("tests-0.debug").is_none(), "during a run");
    desk.told(|host, hub| host.runs(&mut hub.model, RunState::Done))?;
    desk.tap(&at("go/calc_test.go", "TestAdd"))?;
    assert!(desk.rect("tests-0.again").is_some());
    assert!(desk.rect("tests-0.debug").is_none(), "for a Go test");
    Ok(())
}

/// Dies with a test put on the message without its reason, twice, or sent with no press of Send.
#[test]
fn a_failed_test_waits_in_the_chat_box_with_what_it_said() -> Check {
    let mut desk = Desk::open(failed)?;
    desk.tap("tests-0.add")?;
    desk.tap("tests-0.add")?;
    let hub = desk.rt.state.hub.clone();
    {
        let hub = hub.try_borrow()?;
        let [thing] = hub.model.attached.things.as_slice() else {
            return Err(format!("{:?}", hub.model.attached.things).into());
        };
        assert_eq!(thing.address.id(), "src/limit.rs");
        let whose = "L58 src/limit.rs tests::refuses_past_it";
        assert_eq!(thing.address.part_text(), Some(whose));
        // Whose it is stays with the app: it opens at the line, and the model gets a link to it.
        assert_eq!(lines(whose), Some((58, 58)));
        assert_eq!(yd_ui::menu::context::heading(thing), "limit.rs line 58");
        let sent = blocks(&hub.model.attached.things);
        assert_eq!(
            sent.first().map(|link| &link["uri"]),
            Some(&"src/limit.rs#L58".into())
        );
        let said = thing.excerpt.as_deref().unwrap_or_default();
        for part in [
            "src/limit.rs#L52 test tests::refuses_past_it failed",
            "429",
            "日本 3/2",
        ] {
            assert!(said.contains(part), "{part} in {said}");
        }
    }
    assert!(desk.host.asked.is_empty());
    // Two that fail on one line of a helper are two, and so are two problems at no line.
    let place = |line| TestPlace {
        path: LIMIT.to_owned(),
        line,
    };
    let mut other = done("tests::refills", 66, TestState::Failed, 3);
    other.at = Some(place(58));
    let problem = |text: &str| TestProblem {
        text: text.to_owned(),
        at: None,
    };
    desk.told(|host, hub| {
        host.tell(&mut hub.model, moved(LIMIT, vec![other]));
        let run = TestRun {
            problems: vec![problem("no module a"), problem("no module b")],
            ..run(RunState::Done, 310)
        };
        let run = AcpTestsChanged {
            run: Some(run),
            ..AcpTestsChanged::default()
        };
        host.tell(&mut hub.model, run);
        told(
            hub,
            host,
            TestsAct::Go(LIMIT.to_owned(), "tests::refills".to_owned()),
        );
    })?;
    desk.tap("tests-0.add")?;
    assert!(desk.says("Attached") && !desk.says("again"));
    for at in [0, 1] {
        desk.told(|host, hub| told(hub, host, TestsAct::Pick(at)))?;
        desk.tap("tests-0.add")?;
    }
    let labels = |things: &[Thing]| -> Vec<String> {
        things.iter().map(|thing| thing.label.clone()).collect()
    };
    let names = [
        "test tests::refuses_past_it",
        "test tests::refills",
        "test problem",
        "test problem",
    ];
    assert_eq!(labels(&hub.try_borrow()?.model.attached.things), names);
    // One more than a message holds is refused in words.
    {
        let mut hub = hub.try_borrow_mut()?;
        let first = hub.model.attached.things.first().cloned().ok_or("none")?;
        hub.model.attached.things = (0..MAX_ATTACHED)
            .map(|n| {
                let mut thing = first.clone();
                thing.address = thing.address.clone().part(format!("L{}", 900 + n));
                thing
            })
            .collect();
    }
    desk.settle()?;
    desk.tap("tests-0.add")?;
    assert!(desk.says("Not attached: a message holds 12 things"));
    Ok(())
}

/// Dies with Run offered while no server is there to carry it out, or the results gone with it.
#[test]
fn with_no_server_the_results_stay_and_nothing_offers_to_run() -> Check {
    let mut desk = Desk::open(failed)?;
    let gone = Msg::Wire(WireEvent::Down {
        at: Millis(20_000),
        why: Down::NoServer,
    });
    desk.told(|_, hub| _ = step(&mut hub.model, gone))?;
    assert!(desk.says("Yi is not running"));
    assert!(desk.says("bucket: 日本 3/2"));
    assert!(desk.rect("tests-0.run-all").is_none());
    assert!(desk.rect("tests-0.again").is_none());
    desk.tap(&format!("{}.run", at(CALC, "test_adds")))?;
    assert!(desk.host.asked.is_empty());
    Ok(())
}

/// Dies with a sign a finger misses on a phone.
#[test]
fn a_phones_presses_each_fit_a_finger() -> Check {
    let desk = Desk::sized(PaneKind::Tests, (393.0, 700.0), |hub| {
        let host = failed(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
        host
    })?;
    let k = zoom(&desk.rt.state.hub.try_borrow()?.model.tokens.clone());
    let sign = format!("{}.run", at(LIMIT, "tests::refuses_past_it"));
    for key in [
        "tests-0.run-all",
        "tests-0.run-failed",
        "tests-0.add",
        "tests-0.debug",
        sign.as_str(),
    ] {
        let [_, _, w, h] = desk.rect(key).ok_or(key)?;
        assert!(w * k >= 43.9 && h * k >= 43.9, "{key} is {w}x{h}");
    }
    Ok(())
}

/// Dies with a press out of sight past the edge of a pane a grid made narrow.
#[test]
fn a_narrow_pane_keeps_every_press_inside_it() -> Check {
    let desk = Desk::sized(PaneKind::Tests, (200.0, 620.0), failed)?;
    for name in [
        "run-all",
        "run-failed",
        "list",
        "place",
        "again",
        "debug",
        "add",
    ] {
        let [x, _, w, _] = desk.rect(&format!("tests-0.{name}")).ok_or(name)?;
        assert!(x >= 0.0 && x + w <= 200.0, "{name} is {w} wide at {x}");
    }
    Ok(())
}

/// Dies with a file's tests carrying no sign where the file is read, a press of one that runs
/// another test, or a sign that keeps the state of the run before.
#[test]
fn a_sign_beside_a_test_in_its_file_runs_that_one() -> Check {
    let mut desk = Desk::sized(PaneKind::Code, (700.0, 620.0), |hub| {
        let (_, bench) = signed(hub);
        if let Some(editor) = hub
            .panes
            .get_mut::<code_view::edit::Editor>(Some(SCENE_PANE))
        {
            *editor = code_view::edit::Editor::default();
        }
        bench
    })?;
    let path = desk.host.list.files.first().ok_or("no file")?.path.clone();
    let signs: Vec<String> = desk
        .rt
        .elements()
        .iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.key.clone())
        .filter(|key| key.ends_with(".test") || key.contains("marker"))
        .collect();
    assert_eq!(signs.len(), 3, "{signs:?}");
    desk.tap(&signs[1])?;
    assert_eq!(desk.host.asked, [one(&path, "tests::refuses_past_it")]);
    let passed = Test {
        name: "tests::refuses_past_it".to_owned(),
        line: 17,
        state: TestState::Passed,
        run: 2,
        ..Test::default()
    };
    let reads = |desk: &Desk| {
        let all = desk.rt.elements();
        let sign = (all.iter()).find(|e| !e.exiting && e.key.as_ref() == Some(&signs[1]));
        sign.and_then(|sign| sign.label.clone())
    };
    assert_ne!(reads(&desk).as_deref(), Some("Run this test, passed"));
    desk.told(|host, hub| host.tell(&mut hub.model, moved(&path, vec![passed])))?;
    assert_eq!(reads(&desk).as_deref(), Some("Run this test, passed"));
    // The host ran nothing for the first press: a second is refused here, and said here.
    let going = "Tests are running. Stop them first.";
    assert!(!desk.says(going));
    desk.told(|host, hub| {
        let run = TestRun {
            id: 3,
            ..TestRun::default()
        };
        let began = AcpTestsChanged {
            run: Some(run),
            ..moved(&path, Vec::new())
        };
        host.tell(&mut hub.model, began);
    })?;
    desk.tap(&signs[1])?;
    assert!(desk.says(going));
    let why = Down::NoServer;
    let gone = Msg::Wire(WireEvent::Down {
        at: Millis(20_000),
        why,
    });
    desk.told(|_, hub| _ = step(&mut hub.model, gone))?;
    desk.tap(&signs[1])?;
    assert!(desk.says("Not connected, so nothing was run."));
    // What the language help says stands in the file's own line, so neither hides the other.
    desk.told(|_, hub| {
        let file = code_view::edit::id_of(hub, SCENE_PANE);
        let ask = LangAct::Ask(Ask::Problems, 0);
        let asked = file.map(|file| Msg::Lang(LangMsg::Act(file, ask)));
        _ = asked.map(|asked| step(&mut hub.model, asked));
    })?;
    for said in [
        "Not connected, so nothing was run.",
        "Not connected, so nothing was asked.",
    ] {
        assert!(desk.says(said), "{said}");
    }
    let [run, help] = ["code-0.unrun", "code-0.help.note"].map(|key| desk.rect(key));
    let (run, help) = (run.ok_or("no bar")?, help.ok_or("no note")?);
    assert!(help[1] + help[3] <= run[1], "{help:?} over {run:?}");
    // It is of the file it was pressed in: another one in the same pane says nothing of it.
    let other = Address::new(Kind::File, "src/été.rs")?;
    desk.rt.update(|win, tx| open_here(win, tx, other));
    desk.settle()?;
    let shown = shown_path(&desk.rt.state.hub.try_borrow()?.model, SCENE_PANE).map(str::to_owned);
    assert_eq!(shown.as_deref(), Some("src/été.rs"));
    assert!(!desk.says("Not connected, so nothing was run."));
    Ok(())
}

/// Dies with a sign beside a line that stands still when it is pressed, or that goes back to what
/// it was when the tests did not build: read or typed into, on each device.
#[test]
fn a_press_whose_tests_do_not_build_is_told_beside_the_line_alone() -> Check {
    type Fit = fn(&mut Hub);
    let devices: [((f32, f32), Fit); 3] = [
        ((700.0, 620.0), |_| ()),
        ((393.0, 700.0), |hub| {
            hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
        }),
        ((1000.0, 700.0), |hub| {
            hub.model.tokens = wide(hub.model.tokens.clone(), 1.0);
        }),
    ];
    // One that has never run, and one that failed in the run before.
    for ((size, fit), name, line) in devices
        .into_iter()
        .flat_map(|device| [(device, "refills", 22), (device, "refuses_past_it", 17)])
    {
        let mut desk = Desk::sized(PaneKind::Code, size, |hub| {
            let (_, bench) = signed(hub);
            fit(hub);
            if let Some(editor) = hub
                .panes
                .get_mut::<code_view::edit::Editor>(Some(SCENE_PANE))
            {
                *editor = code_view::edit::Editor::default();
            }
            bench
        })?;
        let at = format!("{size:?}, {name}");
        let path = desk.host.list.files.first().ok_or("no file")?.path.clone();
        let (key, name) = (format!("L{line}.test"), format!("tests::{name}"));
        let all = desk.rt.elements();
        let keys = all.iter().filter(|e| !e.exiting);
        let mut keys = keys.filter_map(|e| e.key.clone());
        let key = keys.find(|k| k.ends_with(&key)).ok_or("no sign")?;
        let reads = |desk: &Desk| {
            let all = desk.rt.elements();
            let sign = (all.iter()).find(|e| !e.exiting && e.key.as_ref() == Some(&key));
            sign.and_then(|sign| sign.label.clone()).unwrap_or_default()
        };
        // Before the host has said a word.
        tap(&mut desk.rt, &key, |rt| _ = rt.frame(0.016))?;
        desk.rt.frame(0.016);
        assert_eq!(reads(&desk), "Run this test, queued", "{at}");
        desk.settle()?;
        let held = desk.host.list.files.first().ok_or("no file")?.tests.iter();
        let was = held.clone().find(|test| test.name == name);
        let was = was.ok_or("no such test")?.clone();
        let run = |state, why: Option<&str>| TestRun {
            id: 2,
            what: name.clone(),
            state,
            why: why.map(str::to_owned),
            ..TestRun::default()
        };
        let goes = Test {
            state: TestState::Queued,
            run: 2,
            ..was.clone()
        };
        // As the host leaves it: a result stands as it did, of an earlier run now.
        let ended = match was.state.finished() {
            true => Test {
                old: true,
                missed: true,
                ..was
            },
            false => Test { run: 2, ..was },
        };
        for (test, run, sign) in [
            (goes, run(RunState::Running, None), "queued"),
            (
                ended,
                run(RunState::Done, Some("The tests did not build")),
                "failed",
            ),
        ] {
            let news = AcpTestsChanged {
                run: Some(run),
                ..moved(&path, vec![test])
            };
            desk.told(|host, hub| host.tell(&mut hub.model, news))?;
            assert_eq!(reads(&desk), format!("Run this test, {sign}"), "{at}");
            assert!(!desk.says("The tests did not build"), "{at}");
        }
    }
    Ok(())
}

/// Dies with what a press in one chat said shown in the next one the window shows, or a test asked
/// for there bringing the debugger up over the next.
#[test]
fn a_press_in_one_chat_shows_nothing_in_the_next() -> Check {
    let mut desk = Desk::open(|hub| {
        let (window, saved) = (WindowId(0), "chat");
        step(&mut hub.model, Msg::Grid(GridMsg::Show { window, saved }));
        failed(hub)
    })?;
    let other = ThreadId::new("другой");
    desk.told(|_, hub| {
        let threads = &mut hub.model.wire.threads;
        threads.insert(other.clone(), Thread::new(other.clone()));
        let (path, name) = (LIMIT.to_owned(), "tests::refills".to_owned());
        let debug = TestsAct::Press(TestsAsk::Debug { path, name });
        let mut host = Host::on(other.clone(), folder());
        for act in [TestsAct::Want, debug] {
            let asked = step(&mut hub.model, Msg::Tests(other.clone(), act));
            host.answer(&mut hub.model, asked);
        }
        let listed = AcpTestsChanged {
            full: true,
            ..folder()
        };
        host.tell(&mut hub.model, listed);
        let picked = TestsAct::Go(LIMIT.to_owned(), "tests::refills".to_owned());
        step(&mut hub.model, Msg::Tests(other.clone(), picked));
    })?;
    for act in ["tests-0.debug", "tests-0.add"] {
        tap(&mut desk.rt, act, |rt| _ = rt.frame(0.016))?;
    }
    assert!(desk.says("Attached"));
    let waiting = std::mem::take(&mut *desk.asks.borrow_mut());
    desk.told(|_, hub| shown::pick(hub, WindowId(0), other))?;
    assert!(desk.rect("tests-0.told").is_some(), "no test is picked");
    assert!(!desk.says("Attached"), "the other chat's words");
    let hub = desk.rt.state.hub.try_borrow()?;
    let mut kinds = hub.model.grid.panes.iter().map(|pane| pane.kind);
    assert!(kinds.all(|kind| kind != PaneKind::Debugger), "opened here");
    assert!(!waiting.is_empty(), "nothing was asked");
    Ok(())
}
