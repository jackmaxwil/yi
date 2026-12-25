//! A replace over a file whose clashes are being settled, and a replace while a merge writes the
//! folder: the apps' own [`Finder`] against the host over real files.
use yi_runtime::draft::edits::{answer, answer_saving};
use yi_types::search::{Finder, Query};
use yi_types::settle::{BringAsk, SettleResult, Side, id_of, left, spots, text_of};

use crate::settle::{Desk, TestResult};
use crate::settle_writes::{HANG, bringing, until, writes};

/// `LIMIT` outside the clashes, on the line beside each, and in both of them.
const WAS: &str = "// 日本 LIMIT é\n\nconst A: u32 = LIMIT;\nbeside(LIMIT);\n\nmiddle();\n\nuse(LIMIT, 1);\nbeside(LIMIT);\nend();\n";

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

/// Dies with a replace writing files as git brings a merge into the same folder: git would then
/// leave the merge half made, or the replace would be written over.
#[test]
fn a_replace_waits_for_a_merge_that_writes_the_folder() -> TestResult {
    let repo = bringing(HANG)?;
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
    assert_eq!(
        said(&finder),
        "A merge is writing this folder just now, so nothing was changed. Try again in a moment."
    );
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
    let make = |whole: bool| {
        let (home, root) = (&desk.home, &desk.root);
        answer_saving(home, root, &asked.files, &asked.ask, whole, &mut |_| ())
    };
    let (result, saved) = make(true)?;
    let why = result.files.iter().filter_map(|file| file.why.as_deref());
    assert_eq!(
        why.collect::<Vec<_>>(),
        ["it has changes still to settle where this one goes; settle those first"]
    );
    assert!(saved.is_empty() && result.undo.is_empty(), "{result:?}");
    assert_eq!(std::fs::read_to_string(&other)?, WAS);
    assert_eq!(text_of(&desk.start()?.pieces), was);
    make(false)?;
    assert_eq!(
        std::fs::read_to_string(&other)?,
        WAS.replace("LIMIT", "UPLOAD_LIMIT")
    );
    Ok(())
}
