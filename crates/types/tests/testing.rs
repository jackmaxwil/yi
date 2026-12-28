//! The one client side of a folder's tests, fed the frames a host sends, and the tests read off
//! a file's own text.
use yi_types::testing::{
    AcpTestsChanged, Bench, Found, Row, RunState, Test, TestFile, TestPlace, TestRun, TestRunner,
    TestState, TestsAsk, TestsOf, outline, refusal, took,
};

const ONE: &str = "src/été.rs";

fn test(name: &str, line: usize, state: TestState) -> Test {
    Test {
        name: name.to_owned(),
        line,
        run: u64::from(!state.is_idle()),
        state,
        ..Test::default()
    }
}

type Stood<'a> = (&'a str, usize, TestState);

fn files(files: &[(&str, &[Stood<'_>])]) -> Vec<TestFile> {
    let tests = |rows: &[(&str, usize, TestState)]| {
        let rows = rows.iter();
        rows.map(|(name, line, state)| test(name, *line, state.clone()))
            .collect()
    };
    let file = |(path, rows): &(&str, &[(&str, usize, TestState)])| TestFile {
        path: (*path).to_owned(),
        tests: tests(rows),
        ..TestFile::default()
    };
    files.iter().map(file).collect()
}

fn listed(rev: u64) -> AcpTestsChanged {
    use TestState::Idle;
    AcpTestsChanged {
        rev,
        full: true,
        files: files(&[
            (ONE, &[("tests::adds", 4, Idle), ("tests::takes", 9, Idle)]),
            ("tests/whole.rs", &[("from_outside", 2, Idle)]),
        ]),
        ..AcpTestsChanged::default()
    }
}

fn opened() -> Bench {
    let mut bench = Bench::default();
    bench.want();
    if let Some((ask, _)) = bench.ask("s") {
        bench.answered(ask, Ok(listed(3)));
    }
    bench
}

fn moved(rev: u64, state: TestState) -> AcpTestsChanged {
    AcpTestsChanged {
        rev,
        files: files(&[(ONE, &[("tests::takes", 9, state)])]),
        run: Some(TestRun {
            id: 1,
            what: "all tests".to_owned(),
            ..TestRun::default()
        }),
        ..AcpTestsChanged::default()
    }
}

/// Dies with a notice missed on the way leaving an app with a result it never shows, or a list
/// asked for with nothing missed.
#[test]
fn a_missed_notice_brings_the_whole_list_again() {
    let mut bench = opened();
    bench.changed(moved(4, TestState::Running));
    assert_eq!(bench.ask("s"), None);
    bench.changed(moved(6, TestState::Failed));
    let (ask, params) = bench.ask("s").unwrap();
    assert_eq!(params.ask, TestsAsk::Open);
    // The host moved on while it was asked, so its answer is old already.
    bench.changed(moved(8, TestState::Failed));
    bench.answered(ask, Ok(listed(7)));
    assert_eq!(
        bench.ask("s").map(|(_, params)| params.ask),
        Some(TestsAsk::Open)
    );
}

/// Dies with a press sent twice, one kept back while a run goes, or a Stop refused then.
#[test]
fn a_press_goes_out_once_and_only_a_stop_during_a_run() {
    let mut bench = opened();
    assert!(bench.press(TestsAsk::Run(TestsOf::All)));
    assert!(!bench.press(TestsAsk::Run(TestsOf::All)), "pressed twice");
    assert!(bench.ask("s").is_some());
    assert_eq!(bench.ask("s"), None);
    bench.changed(moved(4, TestState::Running));
    assert!(!bench.press(TestsAsk::List));
    assert_eq!(bench.said(), Some("Tests are running. Stop them first."));
    assert!(bench.press(TestsAsk::Stop { run: 1 }));
    let stop = bench.ask("s").map(|(_, params)| params.ask);
    assert_eq!(stop, Some(TestsAsk::Stop { run: 1 }));
}

/// Dies with the debugger brought forward for a press it refused, for another app's, or never;
/// or with a build before it whose last line does not show.
#[test]
fn only_a_test_the_debugger_took_counts_as_debugged() {
    let mut bench = opened();
    bench.go(ONE, "tests::takes");
    let row = bench.picked().map(|(_, row)| row).unwrap();
    let debug = bench.debug(row).unwrap();
    let (path, name) = (ONE.to_owned(), "tests::takes".to_owned());
    assert_eq!(debug, TestsAsk::Debug { path, name });
    let mut press = |answer: Result<AcpTestsChanged, String>| {
        assert!(bench.press(debug.clone()));
        let (ask, _) = bench.ask("s").unwrap();
        bench.answered(ask, answer);
        bench.debugs()
    };
    assert_eq!(press(Err("no debugger".to_owned())), 0);
    assert_eq!(press(Ok(AcpTestsChanged::default())), 1);
    assert!(bench.press(TestsAsk::Run(TestsOf::All)));
    let (ask, _) = bench.ask("s").unwrap();
    bench.answered(ask, Ok(AcpTestsChanged::default()));
    assert_eq!(bench.debugs(), 1, "a run is no debugged test");
    let building = |rev, log: &str| {
        let mut news = moved(rev, TestState::Idle);
        let run = news.run.as_mut().unwrap();
        (run.state, run.log) = (RunState::Listing, log.to_owned());
        news
    };
    bench.changed(building(4, ""));
    assert_eq!(bench.headline(), "Starting…");
    bench.changed(building(5, "\n   Compiling été v0.1.0\n\n"));
    assert_eq!(bench.headline(), "Compiling été v0.1.0");
    assert_eq!(bench.debugs(), 1);
}

/// Dies with a run begun by itself after the connection came back, or an answer to an ask of the
/// connection before taken for the new one's.
#[test]
fn a_lost_connection_asks_for_the_list_and_never_for_the_run() {
    let mut bench = opened();
    bench.press(TestsAsk::Run(TestsOf::All));
    let (old, _) = bench.ask("s").unwrap();
    bench.lost();
    bench.answered(old, Err("gone".to_owned()));
    assert_eq!(bench.said(), None);
    let mut asked = Vec::new();
    while let Some((_, params)) = bench.ask("s") {
        asked.push(params.ask);
    }
    assert_eq!(asked, [TestsAsk::Open]);
}

/// Dies with the picked test left behind by a row that comes over it, so a key runs another one.
#[test]
fn the_picked_test_stays_picked_as_rows_come_and_go() {
    let mut bench = opened();
    bench.go(ONE, "tests::takes");
    let name = |bench: &Bench| {
        let (_, row) = bench.picked()?;
        bench.test(row).map(|(_, test)| test.name.clone())
    };
    let mut new = moved(4, TestState::Failed);
    new.files
        .extend(files(&[("a.rs", &[("first", 1, TestState::Passed)])]));
    bench.changed(new);
    assert_eq!(name(&bench).as_deref(), Some("tests::takes"));
    bench.show_failed_only(true);
    assert_eq!(name(&bench).as_deref(), Some("tests::takes"));
    assert_eq!(bench.rows().len(), 2, "{:?}", bench.rows());
    bench.turn(ONE);
    let (_, row) = bench.picked().unwrap();
    assert_eq!(bench.file(row).map(|file| file.path.as_str()), Some(ONE));
}

/// Dies with a test and its cases both counted, or a case drawn away from its test.
#[test]
fn a_test_with_cases_is_counted_by_them_and_they_sit_under_it() {
    let mut bench = opened();
    let case = |n: usize, state| Test {
        of: Some("tests::adds".to_owned()),
        ..test(&format!("tests::adds::{n}"), 4, state)
    };
    let mut new = moved(4, TestState::Passed);
    new.files[0].tests.extend([
        test("tests::adds", 4, TestState::Failed),
        case(1, TestState::Passed),
        case(2, TestState::Failed),
    ]);
    bench.changed(new);
    assert_eq!(bench.counts().words(), "1 failed · 2 passed");
    let names: Vec<&str> = (bench.files()[0].tests.iter())
        .map(|test| test.name.as_str())
        .collect();
    let wanted = [
        "tests::adds",
        "tests::adds::1",
        "tests::adds::2",
        "tests::takes",
    ];
    assert_eq!(names, wanted);
}

/// Dies with the message losing where the test is, why it failed or the end of what it printed.
#[test]
fn a_failed_test_reads_whole_in_the_chat() {
    let mut bench = opened();
    let mut new = moved(4, TestState::Failed);
    let failed = &mut new.files[0].tests[0];
    failed.message = Some("left: 3, right: 4".to_owned());
    failed.output = Some("printed: 日本語\n".to_owned());
    failed.at = Some(TestPlace {
        path: "src/other.rs".to_owned(),
        line: 21,
    });
    bench.changed(new);
    bench.go(ONE, "tests::takes");
    let (_, row) = bench.picked().unwrap();
    assert_eq!(
        bench.for_chat(row).unwrap(),
        "src/été.rs#L9 test tests::takes failed\nfailed at src/other.rs#L21\n\
         ```\nleft: 3, right: 4\n```\n```\nprinted: 日本語\n```\n"
    );
    assert_eq!(bench.place(row).map(|at| at.line), Some(21));
    let mut again = moved(5, TestState::Failed);
    again.files[0].tests[0].message = Some("left: 3".to_owned());
    again.files[0].tests[0].output = Some("at 21:\nleft: 3".to_owned());
    bench.changed(again);
    assert_eq!(
        bench.for_chat(row).unwrap(),
        "src/été.rs#L9 test tests::takes failed\n```\nat 21:\nleft: 3\n```\n"
    );
    let file = bench.rows()[0];
    assert!(matches!(file, Row::File(0)));
    assert_eq!(bench.for_chat(file), None, "a file has nothing to say");
}

/// Dies with an older host said as a crash, or its own reason dropped.
#[test]
fn a_refusal_is_said_in_plain_words() {
    let old = serde_json::json!({"code": -32601, "message": "Method not found"});
    assert_eq!(
        refusal(&old),
        "This Yi is too old to run tests. Update Yi there, then try again."
    );
    let other = serde_json::json!({"code": -32603, "message": "no such run"});
    assert_eq!(refusal(&other), "no such run");
    let times = [0, 42, 400, 9_950, 12_300, 200_000].map(took);
    assert_eq!(
        times,
        ["0 ms", "42 ms", "0.4 s", "9.9 s", "12 s", "3 m 20 s"]
    );
}

/// Dies with a list that was refused said to be looked for still, or with one missing runner told
/// of twice.
#[test]
fn a_refusal_ends_the_look_and_is_said_once() {
    let mut bench = Bench::default();
    bench.want();
    assert_eq!(bench.headline(), "Looking for tests…");
    let ask = bench.ask("s").map(|(ask, _)| ask).unwrap_or_default();
    bench.answered(ask, Err("no commit".to_owned()));
    assert_eq!(bench.headline(), "No tests listed");
    // It is asked for again as the tests come on screen again, and that is a look.
    bench.want();
    assert_eq!(bench.headline(), "Looking for tests…");
    let _sent = bench.ask("s");
    assert_eq!(bench.headline(), "Looking for tests…");

    let mut bench = Bench::default();
    bench.want();
    let runner = |name: &str, dir: &str| TestRunner {
        name: name.to_owned(),
        dir: dir.to_owned(),
        missing: Some("pip install pytest".to_owned()),
    };
    let mut list = listed(1);
    list.runners = vec![runner("pytest", ""), runner("vitest", "web")];
    let ask = bench.ask("s").map(|(ask, _)| ask).unwrap_or_default();
    bench.answered(ask, Ok(list));
    let both = [
        "pytest is not installed. To install it: pip install pytest",
        "vitest is not installed for web. To install it: pip install pytest",
    ];
    assert_eq!(bench.wanting().collect::<Vec<_>>(), both);
    bench.refuse(both[0]);
    assert_eq!(bench.wanting().collect::<Vec<_>>(), both[1..]);
}

/// Dies with a test read under another name than its runner gives it: its sign then runs nothing.
#[test]
fn the_tests_of_a_file_are_read_as_their_runners_name_them() {
    let read = |path: &str, text: &str| -> Vec<(String, usize)> {
        let found = outline(path, text).into_iter();
        found.map(|test| (test.name, test.line)).collect()
    };
    let named = |rows: &[(&str, usize)]| -> Vec<(String, usize)> {
        let rows = rows.iter();
        rows.map(|(name, line)| ((*name).to_owned(), *line))
            .collect()
    };
    let rust = "//! #[test]\nfn helper() {}\nmod tests {\n    mod été {\n        #[tokio::test]\n        \
                #[should_panic]\n        async fn waits() {}\n    }\n\n    #[test] fn short() {}\n    \
                fn not_one() {}\n}\n#[test]\nfn whole() {}\n";
    assert_eq!(
        read("src/a.rs", rust),
        named(&[
            ("tests::été::waits", 7),
            ("tests::short", 10),
            ("whole", 14)
        ])
    );
    let python = "def test_a():\n    def test_inner():\n        pass\n\nclass TestB:\n    x = 1\n\n    \
                  async def test_c(self):\n        pass\n\ndef helper():\n    pass\n\ndef test_日本():\n    pass\n";
    assert_eq!(
        read("t/test_a.py", python),
        named(&[("test_a", 1), ("TestB::test_c", 8), ("test_日本", 14)])
    );
    assert_eq!(read("t/helpers.py", python), []);
    let go = "func TestAdd(t *testing.T) {}\nfunc TestMain(m *testing.M) {}\nfunc Testing() {}\nfunc (s S) TestNo() {}\n";
    assert_eq!(read("a_test.go", go), named(&[("TestAdd", 1)]));
    let script = "describe('outer', () => {\n  it(\"it's\", () => {})\n  describe.each([1])('n %i', () => {\n    \
                  test.skip(`deep`, () => {})\n  })\n  it(name, () => {})\n})\ntest('last', () => { it('x') })\n";
    assert_eq!(
        read("a.test.ts", script),
        named(&[("outer > it's", 2), ("outer > n %i > deep", 4), ("last", 8)])
    );
}

/// Dies with a sign put on words in a comment or a string, whose press runs nothing, or with the
/// tests after them unseen: a quote, a lifetime or a comment being typed must not hide the rest.
#[test]
fn text_that_is_no_test_has_no_sign_and_hides_none() {
    let read = |path: &str, text: &str| -> Vec<(String, usize)> {
        let found = outline(path, text).into_iter();
        found.map(|test| (test.name, test.line)).collect()
    };
    for (path, text, wanted) in [
        (
            "src/a.rs",
            "/* outer /* inner */\n#[test]\nfn in_comment() {}\n*/\nconst KEPT: &str = r#\"\n#[test]\n\
             fn in_raw() {}\n\"\n\"#;\nconst SAID: &str = \"a \\\" b\n#[test]\nfn in_text() {}\n\";\n\
             fn split<'a>(quote: char, r: &'a str) -> bool { quote == '\"' || quote == '\\'' || quote == 'é' }\n\
             #[test]\nfn after() {}\n",
            &[("after", 16)][..],
        ),
        (
            "src/b.rs",
            "#[cfg(test)] mod t { use super::*;\n    #[test]\n    fn a() {}\n}\nmod u { #[test] fn b() {} }\n\
             #[test]\nfn c() {}\n/* typed now\n#[test]\nfn d() {}\n",
            &[("t::a", 3), ("u::b", 5), ("c", 7), ("d", 10)],
        ),
        (
            "test_a.py",
            "\"\"\"Notes\ndef test_in_notes():\n\"\"\"\nKEPT = \'\'\'\ndef test_in_text(): it's\n\'\'\'\n\
             class FakeClient:\n    def test_connection(self): ...\nclass Sums(unittest.TestCase):\n    \
             def test_adds(self): ...\ndef test_last(): ...  # it's\n",
            &[("Sums::test_adds", 10), ("test_last", 11)],
        ),
        (
            "a_test.go",
            "package a\n/*\nfunc TestNo(t *testing.T) {}\n*/\nvar kept = `\nfunc TestText(t *testing.T) {}\n\\`\n\
             var quote = '`'\nfunc TestAdd(t *testing.T) {}\n",
            &[("TestAdd", 9)],
        ),
        (
            "a.test.js",
            "/*\nit('no', f)\n*/\nconst kept = `\nit('text', f)\n`\nconst quotes = text.split(/[`'\"]/)\n\
             const half = all / 2, more = `a`\n// don't\nit(\"adds\", f)\n",
            &[("adds", 10)],
        ),
    ] {
        let wanted = wanted
            .iter()
            .map(|(name, line)| ((*name).to_owned(), *line));
        assert_eq!(read(path, text), wanted.collect::<Vec<_>>(), "{path}");
    }
}

/// Dies with a result green over words its test was never run on: edited on the disk, or typed
/// and not saved.
#[test]
fn a_result_from_before_an_edit_says_so() {
    let mut bench = opened();
    bench.changed(moved(4, TestState::Passed));
    let marked = |bench: &Bench, unsaved: bool| {
        let name = "tests::takes".to_owned();
        let mut marks = bench.marks(ONE, vec![Found { name, line: 9 }], unsaved);
        marks.pop().map(|mark| (mark.state, mark.old))
    };
    assert_eq!(marked(&bench, false), Some((TestState::Passed, false)));
    assert_eq!(marked(&bench, true), Some((TestState::Passed, true)));
    let mut edited = moved(5, TestState::Passed);
    (edited.files[0].tests[0].old, edited.files[0].tests[0].ms) = (true, Some(400));
    bench.changed(edited);
    assert_eq!(marked(&bench, false), Some((TestState::Passed, true)));
    bench.go(ONE, "tests::takes");
    let (_, row) = bench.picked().unwrap();
    let (file, test) = bench.test(row).unwrap();
    assert!(file.old());
    assert_eq!(test.aside(), "edited since");
    assert_eq!(
        bench.for_chat(row).unwrap(),
        "src/été.rs#L9 test tests::takes passed, edited since\n"
    );
    bench.changed(moved(6, TestState::Running));
    assert_eq!(marked(&bench, true), Some((TestState::Running, false)));
    // A run since was of it and has no result: it counts as none, and says of when it is.
    let mut missed = moved(7, TestState::Passed);
    (
        missed.files[0].tests[0].old,
        missed.files[0].tests[0].missed,
    ) = (true, true);
    bench.changed(missed);
    let (file, test) = bench.test(row).unwrap();
    assert_eq!((file.old(), file.counts().words().as_str()), (true, ""));
    assert_eq!(test.aside(), "from an earlier run");
    assert_eq!(
        bench.for_chat(row).unwrap(),
        "src/été.rs#L9 test tests::takes passed, from an earlier run\n"
    );
}

/// Dies with a press whose run came to nothing leaving the sign it was pressed on as it was, or
/// with that said of a test the run was not of, or of a run that was stopped.
#[test]
fn a_run_that_comes_to_nothing_is_told_at_the_tests_it_was_of() {
    const BUILD: &str = "The tests did not build";
    let marked = |bench: &Bench| {
        let found = |name: &str, line| Found {
            name: format!("tests::{name}"),
            line,
        };
        let marks = bench.marks(ONE, vec![found("adds", 4), found("takes", 9)], false);
        marks.into_iter().map(|mark| mark.state).collect::<Vec<_>>()
    };
    use TestState::{Failed, Idle, Passed, Queued};
    for was in [Idle, Passed] {
        for (state, why, wanted) in [
            (RunState::Done, Some(BUILD), Failed),
            (RunState::Done, Some("No test ran"), was.clone()),
            (RunState::Stopped, None, was.clone()),
        ] {
            let mut bench = opened();
            let mut held = moved(4, was.clone());
            held.run = None;
            bench.changed(held);
            assert!(bench.press(TestsAsk::Run(TestsOf::One {
                path: ONE.to_owned(),
                name: "tests::takes".to_owned(),
            })));
            assert_eq!(marked(&bench), [Idle, Queued], "nothing shows the press");
            let (ask, _) = bench.ask("s").unwrap();
            assert_eq!(marked(&bench), [Idle, Queued], "nor that it was sent");
            bench.answered(ask, Ok(AcpTestsChanged::default()));
            // As the host leaves it: a result stands as it did, of an earlier run now.
            let mut ended = moved(5, was.clone());
            let test = &mut ended.files[0].tests[0];
            match was.finished() {
                true => (test.old, test.missed) = (true, true),
                false => test.run = 2,
            }
            ended.run = Some(TestRun {
                id: 2,
                what: "tests::takes".to_owned(),
                state,
                why: why.map(str::to_owned),
                ..TestRun::default()
            });
            bench.changed(ended.clone());
            assert_eq!(marked(&bench), [Idle, wanted], "{was:?}, {why:?}");
            assert_eq!(bench.unmade(ONE), why.map(str::to_owned), "{was:?}");
            assert_eq!(bench.unmade("tests/whole.rs"), None);
            // The next runs are of others, and come to nothing too.
            for (rev, what) in [(6, "tests/whole.rs"), (7, "failed tests")] {
                let mut other = ended.clone();
                (other.rev, other.files) = (rev, Vec::new());
                other.run.iter_mut().for_each(|run| {
                    (run.id, run.what) = (rev, what.to_owned());
                });
                bench.changed(other);
                assert_eq!(marked(&bench), [Idle, was.clone()], "not of {what}");
            }
        }
    }
}

/// Dies with a run shown as running for good, its Stop doing nothing: the host that had it died,
/// and the one that answers knows no such run.
#[test]
fn a_stop_answered_while_the_run_shows_brings_the_list() {
    let mut bench = opened();
    bench.changed(moved(4, TestState::Running));
    assert!(bench.press(TestsAsk::Stop { run: 1 }));
    let (ask, _) = bench.ask("s").unwrap();
    bench.answered(ask, Ok(AcpTestsChanged::default()));
    let (ask, params) = bench.ask("s").unwrap();
    assert_eq!(params.ask, TestsAsk::Open);
    bench.answered(ask, Ok(listed(9)));
    assert!(!bench.going());
}

/// Dies with a press that builds or imports the project under a button that does not say so.
#[test]
fn the_list_button_says_what_it_starts() {
    let asks = |names: &[(&str, bool)]| {
        let runner = |(name, there): &(&str, bool)| TestRunner {
            name: (*name).to_owned(),
            missing: (!there).then(|| "install it".to_owned()),
            ..TestRunner::default()
        };
        let mut bench = Bench::default();
        bench.want();
        let (ask, _) = bench.ask("s").unwrap();
        let runners = names.iter().map(runner).collect();
        bench.answered(
            ask,
            Ok(AcpTestsChanged {
                runners,
                ..listed(3)
            }),
        );
        bench.asks()
    };
    assert_eq!(
        asks(&[("cargo nextest", true), ("pytest", false)]),
        "Build and list"
    );
    assert_eq!(asks(&[("pytest", true)]), "Import and list");
    let both = [("go test", true), ("vitest", true)];
    assert_eq!(asks(&both), "Build, import and list");
    assert_eq!(asks(&[("jest", true)]), "List");
}
