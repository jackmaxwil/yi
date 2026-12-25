//! A replace over a file whose clashes are being settled, and a replace while a merge writes the
//! folder: the apps' own [`Finder`] against the host over real files.
use yi_runtime::draft::edits::{answer, answer_saving};
use yi_types::draft::hash;
use yi_types::edits::EditsKind;
use yi_types::search::{Finder, Query};
use yi_types::settle::{
    BringAsk, SettleAsk, SettleResult, Side, WHOLE, id_of, left, spots, text_of,
};

use crate::settle::{Desk, TestResult};
use crate::settle_writes::{HANG, bringing, merge, until, writes};

/// `LIMIT` outside the clashes, on the line beside each, and in both of them.
const WAS: &str = "// 日本 LIMIT é\n\nconst A: u32 = LIMIT;\nbeside(LIMIT);\n\nmiddle();\n\nuse(LIMIT, 1);\nbeside(LIMIT);\nend();\n";

const MERGING: &str =
    "A merge is writing this folder just now, so nothing was changed. Try again in a moment.";

fn searched(home: &std::path::Path, root: &std::path::Path) -> Result<Finder, String> {
    let mut finder = Finder::new("app".to_owned());
    finder.want(Query {
        query: "LIMIT".to_owned(),
        case: true,
        replace: Some("UPLOAD_LIMIT".to_owned()),
        ..Query::default()
    });
    read(&mut finder, home, root);
    Ok(finder)
}

fn read(finder: &mut Finder, home: &std::path::Path, root: &std::path::Path) {
    while let Some((ask, params)) = finder.ask("s") {
        let page = yi_runtime::find::search(home, root, &params.query, params.after, &|| false);
        finder.answered(ask, page);
    }
}

fn said(finder: &Finder) -> &str {
    finder.said().map_or("", |said| said.text.as_str())
}

/// Each clash as its answer, its text and what it was asked about.
fn clashes(held: &SettleResult) -> Vec<(Option<Side>, String, String)> {
    let spots = spots(&held.pieces).into_iter();
    let spots = spots.filter(|spot| spot.piece.is_clash());
    let shown = |piece: &yi_types::settle::Piece| (piece.answer.clone(), piece.now.clone());
    spots
        .map(|spot| {
            let (answer, now) = shown(spot.piece);
            (answer, now, spot.sides.theirs.clone())
        })
        .collect()
}

/// Dies with two clashes made one by a replace on both sides of them, an open one answered by it,
/// an answer lost, a match left out and not said, or an undo that puts back other bytes.
#[test]
fn a_replace_changes_what_is_settled_and_leaves_what_is_not() -> TestResult {
    let mine = WAS
        .replace("= LIMIT", "= LIMIT + 1")
        .replace("(LIMIT, 1)", "(LIMIT, 2)");
    let theirs = WAS
        .replace("= LIMIT", "= LIMIT + 3")
        .replace("(LIMIT, 1)", "(LIMIT, 4)");
    let desk = Desk::clash(WAS, &mine, &theirs)?;
    let begun = desk.start()?;
    let ids: Vec<String> = spots(&begun.pieces)
        .iter()
        .filter_map(|spot| id_of(&begun.pieces, spot.piece))
        .collect();
    assert_eq!(ids.len(), 2);
    let held = desk.pick(&ids[0], Side::Theirs)?;
    let was = text_of(&held.pieces);

    let mut finder = searched(&desk.home, &desk.root)?;
    let asked = finder.replace("s").ok_or("nothing to replace")?;
    finder.changed(answer(&desk.home, &desk.root, &asked.files, &asked.ask));
    assert_eq!(
        said(&finder),
        "Replaced 4 in 1 file: src/rate_limit.rs: [… 4 of 5 made here: the rest are in changes still to settle; settle those, then search again]"
    );
    let now = desk.start()?;
    let put = |text: &str| text.replace("LIMIT", "UPLOAD_LIMIT");
    let open = "use(LIMIT, 2);\n";
    assert_eq!(text_of(&now.pieces), put(&was).replace(&put(open), open));
    assert_eq!(
        clashes(&now),
        [
            (
                Some(Side::Own),
                "const A: u32 = UPLOAD_LIMIT + 3;\n".to_owned(),
                "const A: u32 = LIMIT + 3;\n".to_owned()
            ),
            (None, open.to_owned(), "use(LIMIT, 4);\n".to_owned()),
        ]
    );
    assert_eq!(desk.file()?, theirs, "the file waits for a save");

    let asked = finder.undo("s").ok_or("nothing to undo")?;
    finder.changed(answer(&desk.home, &desk.root, &asked.files, &asked.ask));
    assert_eq!(said(&finder), "Put back 4 in 1 file");
    let back = desk.start()?;
    assert_eq!((text_of(&back.pieces), left(&back.pieces)), (was, 1));
    let open = back.pieces.iter().find(|piece| piece.is_open());
    assert_eq!(
        id_of(&back.pieces, open.ok_or("settled")?).as_ref(),
        Some(&ids[1])
    );
    desk.pick(&ids[1], Side::Yours)?;
    assert!(!desk.save()?.dirty);
    let saved = theirs.replace("(LIMIT, 4)", "(LIMIT, 2)");
    assert_eq!(desk.file()?, saved);
    Ok(())
}

/// Dies with a match that is all in open clashes answered, or an undo of words cut out beside one
/// put into it.
#[test]
fn a_replace_only_in_what_is_open_changes_nothing_and_says_so() -> TestResult {
    let desk = Desk::clash("a LIMIT\nb\n", "a LIMIT mine\nb\n", "a LIMIT theirs\nb\n")?;
    let begun = desk.start()?;
    let mut finder = searched(&desk.home, &desk.root)?;
    let asked = finder.replace("s").ok_or("nothing to replace")?;
    finder.changed(answer(&desk.home, &desk.root, &asked.files, &asked.ask));
    assert!(
        said(&finder).starts_with("Nothing was replaced: "),
        "{}",
        said(&finder)
    );
    assert!(
        said(&finder).contains("[… 0 of 1 made here"),
        "{}",
        said(&finder)
    );
    assert!(!finder.can_undo());
    assert_eq!(desk.start()?.pieces, begun.pieces);
    Ok(())
}

/// Dies with words a replace put into an answer taken away by an app that had not seen them.
#[test]
fn a_press_made_before_a_replace_does_not_take_its_words() -> TestResult {
    let desk = Desk::clash("LIMIT\n", "LIMIT mine\n", "LIMIT theirs\n")?;
    let id = clash_id(&desk.start()?)?;
    let both = desk.pick(&id, Side::Both)?;
    let saw = hash(both.pieces[0].now.as_bytes());
    let mut finder = searched(&desk.home, &desk.root)?;
    let asked = finder.replace("s").ok_or("nothing to replace")?;
    finder.changed(answer(&desk.home, &desk.root, &asked.files, &asked.ask));
    let put = "UPLOAD_LIMIT mine\nUPLOAD_LIMIT theirs\n";
    for saw in [Some(saw), None] {
        let late = desk.settle(SettleAsk::Pick {
            id: id.clone(),
            side: Side::Both,
            text: None,
            saw,
        })?;
        assert!(late.stale, "{late:?}");
        assert_eq!(text_of(&late.pieces), put, "what is there now is shown");
    }
    let mine = "UPLOAD_LIMIT mine\nPRECIOUS 日本\n";
    desk.type_text(mine)?;
    let late = desk.settle(SettleAsk::Pick {
        id: id.clone(),
        side: Side::Theirs,
        text: None,
        saw: Some(hash(put.as_bytes())),
    })?;
    assert!(late.stale && text_of(&late.pieces) == mine, "{late:?}");
    let seen = desk.settle(SettleAsk::Pick {
        id,
        side: Side::Theirs,
        text: None,
        saw: Some(hash(mine.as_bytes())),
    })?;
    assert!(!seen.stale && text_of(&seen.pieces) == "LIMIT theirs\n");
    Ok(())
}

fn clash_id(held: &SettleResult) -> Result<String, Box<dyn std::error::Error>> {
    let clash = held.pieces.iter().find(|piece| piece.is_clash());
    Ok(id_of(&held.pieces, clash.ok_or("no clash")?).ok_or("no id")?)
}

/// Dies with text typed into a file that is gone thrown away by a press made before it was seen.
#[test]
fn a_draft_whose_file_is_gone_is_not_dropped_over_words_not_seen() -> TestResult {
    let desk = Desk::clash("was\n", "mine\n", "theirs\n")?;
    std::fs::remove_file(desk.root.join("src/rate_limit.rs"))?;
    let seen = desk.start()?;
    desk.type_text("mine PRECIOUS\n")?;
    let drop = |saw: String| {
        desk.settle(SettleAsk::Pick {
            id: WHOLE.to_owned(),
            side: Side::Theirs,
            text: None,
            saw: Some(saw),
        })
    };
    let late = drop(seen.hash)?;
    let whole = late.whole.ok_or("not whole")?;
    assert!(late.stale && whole.answer.is_none(), "{whole:?}");
    assert_eq!(whole.yours.text.as_deref(), Some("mine PRECIOUS\n"));
    assert!(!drop(late.hash)?.stale, "with them seen");
    Ok(())
}

/// Dies with one of many replaces made at once in a folder refused, or for a merge that is not there.
#[test]
fn replaces_at_once_in_one_folder_are_all_made() -> TestResult {
    let desk = Desk::clash("a\n", "b\n", "c\n")?;
    for n in 10..40 {
        std::fs::write(desk.root.join(format!("{n}.txt")), "LIMIT\n")?;
    }
    let asked = searched(&desk.home, &desk.root)?.replace("s");
    let asked = asked.ok_or("nothing to replace")?;
    assert_eq!(asked.files.len(), 30);
    let refused = std::thread::scope(|scope| {
        let presses = asked.files.chunks(15).map(|files| {
            scope.spawn(|| {
                let one = |file| {
                    answer(
                        &desk.home,
                        &desk.root,
                        std::slice::from_ref(file),
                        &asked.ask,
                    )
                };
                files.iter().filter_map(|file| one(file).err()).collect()
            })
        });
        let presses: Vec<_> = presses.collect();
        let refused = presses.into_iter().map(|press| press.join());
        refused.collect::<Result<Vec<Vec<String>>, _>>()
    });
    let refused = refused.map_err(|_| "a thread died")?.concat();
    assert!(refused.is_empty(), "{} of 30: {refused:?}", refused.len());
    for n in 10..40 {
        let text = std::fs::read_to_string(desk.root.join(format!("{n}.txt")))?;
        assert_eq!(text, "UPLOAD_LIMIT\n");
    }
    Ok(())
}

/// The lock on the folder `at`, as another process has it; its file keeps what is in it.
fn held(
    home: &std::path::Path,
    at: &std::path::Path,
) -> Result<std::fs::File, Box<dyn std::error::Error>> {
    let name = hash(at.canonicalize()?.as_os_str().as_encoded_bytes());
    let file = home.join(".yi/merges").join(name).with_extension("lock");
    Ok(yi_session::try_lock_file(&file)?.map_err(|_| "held already")?)
}

/// Dies with a folder that stays taken said to be held by something else than what holds it, by a
/// press that could have waited turned away, or by one that never gives up.
#[test]
fn who_holds_a_folder_is_said_as_it_is() -> TestResult {
    let Some(repo) = bringing("cat")? else {
        return Ok(());
    };
    std::fs::write(repo.lane.join("notes.txt"), "LIMIT\n")?;
    std::fs::write(repo.project.join("notes.txt"), "LIMIT\n")?;
    let at = [&repo.lane, &repo.project].map(|at| at.canonicalize());
    let [lane_at, project_at] = at;
    let (lane_at, project_at) = (lane_at?, project_at?);
    let replace = |root: &std::path::Path| -> Result<String, Box<dyn std::error::Error>> {
        let mut finder = searched(&repo.home, root)?;
        let asked = finder.replace("s").ok_or("nothing to replace")?;
        finder.changed(answer(&repo.home, root, &asked.files, &asked.ask));
        Ok(said(&finder).to_owned())
    };
    // The merge begun in the chat's copy has let go of it, and its lock file still says what it was.
    let lane = held(&repo.home, &repo.lane)?;
    assert_eq!(replace(&repo.lane)?, MERGING);
    drop(lane);
    assert_eq!(replace(&repo.lane)?, "Replaced 1 in 1 file");
    assert_eq!(replace(&repo.project)?, "Replaced 1 in 1 file");
    let (lane, project) = (
        held(&repo.home, &repo.lane)?,
        held(&repo.home, &repo.project)?,
    );
    let later = "Nothing was changed; try again once it is done.";
    let runs = format!("A replace is running in {}.", lane_at.display());
    let finish = repo.bring(BringAsk::Finish).err();
    assert_eq!(finish, Some(format!("{runs} {later}")));
    let merged = merge(&repo, "merge");
    let runs = format!("A replace is running in {}.", project_at.display());
    let why = format!("{runs} Nothing was merged; try again once it is done.");
    assert_eq!(merged.refused, Some(why));
    assert!(!merged.running, "no merge to stop");
    lane.set_len(0)?;
    let finish = repo.bring(BringAsk::Finish).err();
    let runs = format!("Another Yi is at work in {}.", lane_at.display());
    assert_eq!(finish, Some(format!("{runs} {later}")));
    drop(project);
    std::thread::scope(|scope| -> TestResult {
        let finish = scope.spawn(|| repo.bring(BringAsk::Finish));
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(lane);
        assert!(!finish.join().map_err(|_| "a thread died")??.active);
        Ok(())
    })
}

/// Dies with a replace writing files as git brings a merge into the same folder: git would then
/// leave the merge half made, or the replace would be written over.
#[test]
fn a_replace_waits_for_a_merge_that_writes_the_folder() -> TestResult {
    let Some(repo) = bringing(HANG)? else {
        return Ok(());
    };
    std::fs::write(repo.lane.join("notes.txt"), "LIMIT\n")?;
    let mut finder = searched(&repo.home, &repo.lane)?;
    let asked = finder.replace("s").ok_or("nothing to replace")?;
    let tried = std::thread::scope(|scope| -> Result<_, Box<dyn std::error::Error>> {
        let finish = scope.spawn(|| repo.bring(BringAsk::Finish));
        let ran = until(|| writes(&repo));
        let tried = answer(&repo.home, &repo.lane, &asked.files, &asked.ask);
        let stopped = repo.bring(BringAsk::Stop);
        finish.join().map_err(|_| "a thread died")??;
        ran?;
        assert!(stopped?.active);
        Ok(tried)
    })?;
    finder.changed(tried);
    assert_eq!(said(&finder), MERGING);
    assert_eq!(
        std::fs::read_to_string(repo.lane.join("notes.txt"))?,
        "LIMIT\n"
    );
    read(&mut finder, &repo.home, &repo.lane);
    let again = finder.replace("s").ok_or("nothing to replace again")?;
    finder.changed(answer(&repo.home, &repo.lane, &again.files, &again.ask));
    assert_eq!(said(&finder), "Replaced 1 in 1 file");
    Ok(())
}

/// Dies with a merge refused for "a replace" while a rename, a fix or a format writes the folder.
#[test]
fn a_folder_a_rename_holds_is_said_to_be_held_by_it() -> TestResult {
    let Some(repo) = bringing("cat")? else {
        return Ok(());
    };
    let at = repo.lane.canonicalize()?;
    let kinds = [
        (Some(EditsKind::Rename), "rename"),
        (Some(EditsKind::Fix), "fix"),
        (Some(EditsKind::Format), "format"),
        (Some(EditsKind::Undo), "change"),
        (None, "replace"),
    ];
    for (what, word) in kinds {
        std::fs::write(repo.lane.join("notes.txt"), "LIMIT\n")?;
        let asked = searched(&repo.home, &repo.lane)?.replace("s");
        let asked = asked.ok_or("nothing to replace")?;
        let (home, lane) = (&repo.home, &repo.lane);
        answer_saving(
            home,
            lane,
            &asked.files,
            &asked.ask,
            what.as_ref(),
            &mut |_| (),
        )?;
        let _held = held(&repo.home, &repo.lane)?;
        let runs = format!("A {word} is running in {}.", at.display());
        let later = "Nothing was changed; try again once it is done.";
        let finish = repo.bring(BringAsk::Finish).err();
        assert_eq!(finish, Some(format!("{runs} {later}")));
    }
    Ok(())
}

/// Dies with half a rename: a file where one of its lines is in an open clash stops it in every
/// file, in words a person can act on, and what a replace leaves out is still left out there.
#[test]
fn a_rename_that_meets_an_open_clash_changes_no_file() -> TestResult {
    let desk = Desk::clash(
        WAS,
        &WAS.replace("= LIMIT", "= LIMIT + 1"),
        &WAS.replace("= LIMIT", "= LIMIT + 3"),
    )?;
    let was = text_of(&desk.start()?.pieces);
    let other = desk.root.join("src/other.rs");
    std::fs::write(&other, WAS)?;
    let mut finder = searched(&desk.home, &desk.root)?;
    let asked = finder.replace("s").ok_or("nothing to replace")?;
    assert_eq!(asked.files.len(), 2);
    let make = |what: Option<&EditsKind>| {
        let (home, root) = (&desk.home, &desk.root);
        answer_saving(home, root, &asked.files, &asked.ask, what, &mut |_| ())
    };
    let (result, saved) = make(Some(&EditsKind::Rename))?;
    let why = result.files.iter().filter_map(|file| file.why.as_deref());
    assert_eq!(
        why.collect::<Vec<_>>(),
        ["it has changes still to settle where this one goes; settle those first"]
    );
    assert!(saved.is_empty() && result.undo.is_empty(), "{result:?}");
    assert_eq!(std::fs::read_to_string(&other)?, WAS);
    assert_eq!(text_of(&desk.start()?.pieces), was);
    make(None)?;
    assert_eq!(
        std::fs::read_to_string(&other)?,
        WAS.replace("LIMIT", "UPLOAD_LIMIT")
    );
    Ok(())
}
