//! Breakpoints in a file that is changed by something other than typing: a replace over a folder,
//! a file deleted and put back, its clashes settled, and main brought in.
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use yi_runtime::debug::{Debug, Place, TOOLS};
use yi_runtime::draft::{answer, edits};
use yi_types::debug::{Breakpoint, DebugAsk};
use yi_types::draft::{DraftAsk, hash};
use yi_types::search::{Finder, Query};
use yi_types::settle::{BringAsk, SettleAsk, Side};
use yi_types::steps::{Step, carry};

use crate::settle::{Desk, FILE, Repo, TestResult, brings, clashes, type_into};

const WAS: &str =
    "// é\nconst LIMIT: u32 = 1;\nconst B: u32 = 2;\n\nfn go() {\n    use(LIMIT);\n}\n";
const GONE: &str = "its line is not found in this file as it is now";

fn debugger(home: &Path, project: &Path, root: &Path) -> Debug {
    let place = Place {
        home: home.to_path_buf(),
        project: project.to_path_buf(),
        root: root.to_path_buf(),
    };
    Debug::new(place, TOOLS, Arc::new(|_| {}))
}

fn mark(debug: &Debug, line: u64) -> TestResult {
    debug.ask(DebugAsk::Break(Breakpoint {
        path: FILE.to_owned(),
        line,
        ..Breakpoint::default()
    }))?;
    Ok(())
}

/// A breakpoint by the words of its line, and why it is not set.
type Stand<'a> = (&'a str, Option<&'a str>);

/// Waits until the breakpoints stand at `want` in `text`: a changed file is seen on the next look.
fn stands(debug: &Debug, text: &str, want: &[Stand<'_>]) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let held = debug.ask(DebugAsk::Look)?.state.ok_or("no state")?;
        let held: Vec<_> = (held.breakpoints.iter())
            .map(|mark| {
                let at = usize::try_from(mark.line).unwrap_or(0).saturating_sub(1);
                (
                    text.lines().nth(at).unwrap_or("no such line"),
                    mark.unbound.as_deref(),
                )
            })
            .collect();
        if held == want {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("wanted {want:?}, held {held:?}").into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What the open file shows: the draft's words, else the saved ones.
fn shown(home: &Path, root: &Path) -> Result<String, String> {
    let held = answer(home, root, FILE, DraftAsk::Open)?;
    Ok(held.text.unwrap_or_default())
}

/// Dies with a breakpoint left on the saved file's line after a replace in unsaved words, or taken
/// for gone because the replace changed the very line it is on; and after the undo.
#[test]
fn a_breakpoint_keeps_its_line_through_a_replace_and_its_undo() -> TestResult {
    let desk = Desk::clash(WAS, WAS, WAS)?;
    let debug = debugger(&desk.home, &desk.root, &desk.root);
    mark(&debug, 6)?;
    mark(&debug, 7)?;
    desk.type_text(&format!("// 日本\n\n{WAS}"))?;
    let mut finder = Finder::new("app".to_owned());
    finder.want(Query {
        query: "LIMIT".to_owned(),
        replace: Some("UPLOAD_LIMIT".to_owned()),
        ..Query::default()
    });
    while let Some((ask, params)) = finder.ask("s") {
        let page =
            yi_runtime::find::search(&desk.home, &desk.root, &params.query, params.after, &|| {
                false
            });
        finder.answered(ask, page);
    }
    let on = |words| [(words, None), ("}", None)];
    let asked = finder.replace("s").ok_or("nothing to replace")?;
    finder.changed(edits::answer(
        &desk.home,
        &desk.root,
        &asked.files,
        &asked.ask,
    ));
    let text = shown(&desk.home, &desk.root)?;
    stands(&debug, &text, &on("    use(UPLOAD_LIMIT);"))?;
    let asked = finder.undo("s").ok_or("nothing to undo")?;
    finder.changed(edits::answer(
        &desk.home,
        &desk.root,
        &asked.files,
        &asked.ask,
    ));
    let text = shown(&desk.home, &desk.root)?;
    stands(&debug, &text, &on("    use(LIMIT);"))
}

/// Dies with a breakpoint left on its old number, its line called gone, once words are typed into a
/// file that has both kinds of line end.
#[test]
fn a_breakpoint_follows_typing_in_a_file_of_mixed_line_ends() -> TestResult {
    let mixed = WAS.replacen('\n', "\r\n", 5);
    let desk = Desk::clash(&mixed, &mixed, &mixed)?;
    let debug = debugger(&desk.home, &desk.root, &desk.root);
    mark(&debug, 3)?;
    mark(&debug, 6)?;
    let typed = format!("// 日本\r\n\n{mixed}");
    desk.type_text(&typed)?;
    let on = [("const B: u32 = 2;", None), ("    use(LIMIT);", None)];
    stands(&debug, &typed, &on)?;
    desk.save()?;
    assert_eq!(desk.file()?, typed);
    stands(&debug, &typed, &on)
}

/// Dies with a breakpoint off its line as an undo goes past lines another app put above it.
#[test]
fn a_breakpoint_keeps_its_line_through_an_undo_past_anothers_words() -> TestResult {
    let desk = Desk::clash(WAS, WAS, WAS)?;
    let debug = debugger(&desk.home, &desk.root, &desk.root);
    mark(&debug, 3)?;
    mark(&debug, 6)?;
    let mine = "// 日本\n\n";
    let typed = WAS.replacen("fn go()", &format!("{mine}fn go()"), 1);
    desk.type_text(&typed)?;
    let theirs = format!("// theirs\n{typed}");
    desk.type_text(&theirs)?;
    let mut steps = vec![Step::one(typed.find(mine).ok_or("not typed")?, mine, "")];
    assert_eq!(carry(&mut steps, &typed, &theirs), 0);
    let undone = steps.first().and_then(|step| step.apply(&theirs));
    let undone = undone.ok_or("the step was lost")?;
    assert_eq!(undone, format!("// theirs\n{WAS}"));
    desk.type_text(&undone)?;
    let on = [("const B: u32 = 2;", None), ("    use(LIMIT);", None)];
    stands(&debug, &undone, &on)
}

/// Dies with a breakpoint thrown out with its file, or on its old number when an older version of
/// the file is put back in a draft; one that version does not have says so.
#[test]
fn a_breakpoint_outlives_its_file_and_is_found_in_the_version_put_back() -> TestResult {
    let desk = Desk::clash(WAS, WAS, WAS)?;
    let debug = debugger(&desk.home, &desk.root, &desk.root);
    mark(&debug, 3)?;
    mark(&debug, 6)?;
    std::fs::remove_file(desk.root.join(FILE))?;
    let state = debug.ask(DebugAsk::Look)?.state.ok_or("no state")?;
    let lines: Vec<u64> = state.breakpoints.iter().map(|mark| mark.line).collect();
    assert_eq!(lines, [3, 6]);
    let old = "// é\nconst LIMIT: u32 = 1;\nfn go() {\n    use(LIMIT);\n}\n";
    let edit = DraftAsk::Edit {
        at: 0,
        cut: 0,
        put: old.to_owned(),
        over: hash(b""),
        hash: hash(old.as_bytes()),
        was: Some(String::new()),
        base: None,
    };
    answer(&desk.home, &desk.root, FILE, edit)?;
    let there = [("fn go() {", Some(GONE)), ("    use(LIMIT);", None)];
    stands(&debug, old, &there)?;
    desk.save()?;
    stands(&debug, &desk.file()?, &there)?;
    desk.put(WAS)?;
    let on = [("const B: u32 = 2;", None), ("    use(LIMIT);", None)];
    stands(&debug, WAS, &on)
}

/// Dies with a breakpoint on the wrong line as each answer adds lines above it, or silent when the
/// side taken does not have its line.
#[test]
fn a_breakpoint_moves_with_each_answer_to_a_clash() -> TestResult {
    let mine = WAS.replace("= 1;", "= 3;");
    let theirs = WAS
        .replace("= 1;", "= 4;\nconst C: u32 = 5;\nconst D: u32 = 6;")
        .replace("use(LIMIT);", "use(LIMIT + 1);");
    let desk = Desk::clash(WAS, &mine, &theirs)?;
    let begun = desk.start()?;
    let debug = debugger(&desk.home, &desk.root, &desk.root);
    let open = shown(&desk.home, &desk.root)?;
    let line = |words: &str| -> Result<u64, Box<dyn std::error::Error>> {
        let at = open.lines().position(|line| line.contains(words));
        Ok(u64::try_from(at.ok_or("no such line")?)? + 1)
    };
    mark(&debug, line("use(")?)?;
    mark(&debug, line("LIMIT: u32")?)?;
    let id = clashes(&begun).into_iter().next().ok_or("no clash")?;
    for side in [Side::Both, Side::Theirs, Side::Yours, Side::Theirs] {
        desk.pick(&id, side.clone())?;
        let text = shown(&desk.home, &desk.root)?;
        let limit = text.lines().find(|line| line.starts_with("const LIMIT"));
        let on = [
            ("    use(LIMIT + 1);", None),
            (limit.ok_or("no such line")?, None),
        ];
        stands(&debug, &text, &on)?;
    }
    assert!(!desk.save()?.dirty);
    let text = desk.file()?;
    let on = [
        ("    use(LIMIT + 1);", None),
        ("const LIMIT: u32 = 4;", None),
    ];
    stands(&debug, &text, &on)
}

/// Dies with a breakpoint moved, or its line called gone, by a pick that was refused because words
/// had been typed into the clash after the app that made it last looked.
#[test]
fn a_breakpoint_stays_when_a_late_pick_is_refused() -> TestResult {
    let (mine, theirs) = (WAS.replace("= 1;", "= 3;"), WAS.replace("= 1;", "= 4;"));
    let desk = Desk::clash(WAS, &mine, &theirs)?;
    let id = clashes(&desk.start()?)
        .into_iter()
        .next()
        .ok_or("no clash")?;
    desk.pick(&id, Side::Both)?;
    let saw = Some(hash(b"const LIMIT: u32 = 3;\nconst LIMIT: u32 = 4;\n"));
    let typed = WAS.replace("= 1;", "= 3;\nconst PRECIOUS: &str = \"日本\";");
    desk.type_text(&typed)?;
    let debug = debugger(&desk.home, &desk.root, &desk.root);
    mark(&debug, 3)?;
    mark(&debug, 7)?;
    let late = desk.settle(SettleAsk::Pick {
        id,
        side: Side::Theirs,
        text: None,
        saw,
    })?;
    assert!(late.stale, "{late:?}");
    let text = shown(&desk.home, &desk.root)?;
    assert_eq!(text, typed);
    let on = [
        ("const PRECIOUS: &str = \"日本\";", None),
        ("    use(LIMIT);", None),
    ];
    // One started now reads the file afresh; the first may not have looked since.
    stands(&debugger(&desk.home, &desk.root, &desk.root), &text, &on)?;
    stands(&debug, &text, &on)
}

/// Dies with a breakpoint counted in the chat's file while the merge being settled is what shows,
/// or lost when the merge is written or thrown out.
#[test]
fn a_breakpoint_follows_main_being_brought_in() -> TestResult {
    for end in [BringAsk::Finish, BringAsk::Abandon] {
        let repo = Repo::new()?;
        if !brings(&repo)? {
            return Ok(());
        }
        let file = repo.lane.join(FILE);
        let was = std::fs::read_to_string(&file)?;
        type_into(&repo.home, &repo.lane, FILE, &was)?;
        let debug = debugger(&repo.home, &repo.project, &repo.lane);
        let at = was.lines().position(|line| line.contains("fn last()"));
        mark(&debug, u64::try_from(at.ok_or("no such line")?)? + 1)?;
        let on = [("fn last() {}", None)];
        stands(&debug, &was, &on)?;
        repo.bring(BringAsk::Start)?;
        repo.all(FILE, &Side::Both)?;
        let open = shown(&repo.home, &repo.lane)?;
        assert_ne!(open, was, "the merge is what shows");
        stands(&debug, &open, &on)?;
        repo.bring(end.clone())?;
        let text = std::fs::read_to_string(&file)?;
        assert_eq!(text == was, end == BringAsk::Abandon);
        stands(&debug, &text, &on)?;
    }
    Ok(())
}
