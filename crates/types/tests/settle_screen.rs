//! The clashes as both apps draw them: which is on screen, the result with its folds, what is said.
use std::error::Error;

use yi_types::settle::{BringFile, Hunk, SettleAsk, SettleResult, Side, Whole, merged};
use yi_types::settle_screen::{Clashes, Row, Screen, Whose, ago, clashing, flush};

type TestResult = Result<(), Box<dyn Error>>;

/// Twenty lines; the two sides differ on `clashes`, and only the other side changed `theirs`.
fn result(clashes: &[usize], theirs: &[usize]) -> SettleResult {
    let text = |mark: &str, on: &[&[usize]]| -> String {
        let line = |n: usize| match on.iter().any(|on| on.contains(&n)) {
            true => format!("{mark} 日{n}\n"),
            false => format!("é{n}\n"),
        };
        (0..20).map(line).collect()
    };
    let hunks = |on: &[&[usize]]| -> Vec<Hunk> {
        let mut on = on.concat();
        on.sort_unstable();
        on.into_iter()
            .map(|n| Hunk {
                old: n..n + 1,
                new: n..n + 1,
            })
            .collect()
    };
    let pieces = merged(
        &text("", &[]),
        (&text("mine", &[clashes]), &hunks(&[clashes])),
        (&text("yis", &[clashes, theirs]), &hunks(&[clashes, theirs])),
    );
    SettleResult {
        pieces,
        ..SettleResult::default()
    }
}

/// The result as text: `n line` with who changed it, `~n` for a fold, `?n` for an open clash.
fn drawn(screen: &Screen) -> Vec<String> {
    let row = |row: Row| match row {
        Row::Line { number, text, tint } => match tint {
            Some(tint) => format!("{number} {text} {tint:?}"),
            None => format!("{number} {text}"),
        },
        Row::Fold(lines) => format!("~{lines}"),
        Row::Open { number, at } => format!("{number} ?{at}"),
    };
    screen.rows().into_iter().map(row).collect()
}

/// Dies with an open clash drawn as if a side were taken, a fold that hides a changed line, or a
/// line number that is not the one the saved file has.
#[test]
fn the_result_shows_every_change_and_folds_the_rest() -> TestResult {
    let mut now = result(&[7, 18], &[1]);
    let mut screen = Screen::new(now.clone(), Whose::Yi);
    assert_eq!(
        drawn(&screen),
        [
            "1 é0",
            "2 yis 日1 Theirs",
            "3 é2",
            "4 é3",
            "5 é4",
            "6 é5",
            "7 é6",
            "8 ?0",
            "9 é8",
            "10 é9",
            "11 é10",
            "12 é11",
            "~2",
            "15 é14",
            "16 é15",
            "17 é16",
            "18 é17",
            "19 ?1",
            "20 é19",
        ]
    );
    let clash = now.pieces.iter_mut().find(|piece| piece.is_clash());
    clash.ok_or("no clash")?.settle(Some(Side::Both), None);
    screen.take(now);
    let rows = drawn(&screen);
    let rows: Vec<&str> = rows.iter().skip(7).take(3).map(String::as_str).collect();
    assert_eq!(rows, ["8 mine 日7 Yours", "9 yis 日7 Theirs", "10 é8"]);
    Ok(())
}

/// Dies with the changes nobody was asked about left unsaid, or cut without saying how many.
#[test]
fn what_was_taken_in_is_said_and_says_when_it_is_cut() {
    let said = |theirs: &[usize]| Screen::new(result(&[19], theirs), Whose::Yi).taken();
    assert_eq!(said(&[]), None);
    assert_eq!(
        said(&[5]).as_deref(),
        Some("Yi's change to line 6 did not clash, so it is already in.")
    );
    let four = "Yi's changes to line 1, line 3, line 5, line 7";
    let end = "did not clash, so they are already in.";
    assert_eq!(said(&[0, 2, 4, 6]), Some(format!("{four} {end}")));
    assert_eq!(
        said(&[0, 2, 4, 6, 8]),
        Some(format!("{four} and 1 more {end}"))
    );
}

/// Dies with the next clash not shown once one is settled, or the screen thrown to another clash
/// by an answer that settled none.
#[test]
fn settling_one_shows_the_next_that_is_open() -> TestResult {
    let mut now = result(&[1, 7, 13], &[]);
    let mut screen = Screen::new(now.clone(), Whose::File);
    screen.step(1);
    screen.take(now.clone());
    assert_eq!(
        (screen.at(), screen.standing()),
        (1, "0 of 3 settled".into())
    );
    let mut clashes = now.pieces.iter_mut().filter(|piece| piece.is_clash());
    clashes
        .nth(1)
        .ok_or("three")?
        .settle(Some(Side::Yours), None);
    screen.take(now.clone());
    assert_eq!(
        (screen.at(), screen.standing()),
        (2, "1 of 3 settled".into())
    );
    for piece in now.pieces.iter_mut().filter(|piece| piece.is_clash()) {
        piece.settle(Some(Side::Theirs), None);
    }
    screen.take(now);
    assert_eq!(
        (screen.left(), screen.standing()),
        (0, "all settled".into())
    );
    Ok(())
}

/// Dies with two quick presses answering two clashes by one list, an ask sent before the host
/// holds the words on screen, or a save made before the last answer is in.
#[test]
fn asks_go_one_at_a_time_and_only_over_words_the_host_holds() {
    let mut clashes = Clashes::new();
    assert_eq!(clashes.next(false), None);
    assert_eq!(clashes.next(true), Some(SettleAsk::Start { again: false }));
    let said = clashes.answered(Ok(result(&[1, 7], &[])), Whose::File);
    assert_eq!(said, Ok(None));
    assert!(clashes.pick(Some(Side::Yours)));
    assert!(!clashes.pick(Some(Side::Theirs)), "one waits already");
    clashes.save();
    assert!(!clashes.saves(), "an answer waits to go");
    assert!(clashes.next(true).is_some());
    assert!(!clashes.pick(Some(Side::Theirs)), "one is out");
    assert_eq!(clashes.next(true), None);
    assert!(!clashes.saves(), "an answer is out");
    assert_eq!(
        clashes.answered(Ok(result(&[1], &[])), Whose::File),
        Ok(None)
    );
    assert!(clashes.saves());
    assert!(!clashes.saves(), "one save");
    clashes.look();
    assert!(clashes.next(true).is_some());
    clashes.look();
    assert_eq!(clashes.next(true), None, "one is out");
    clashes.lost();
    assert!(clashes.next(true).is_some(), "its answer never came");
}

#[test]
fn a_time_is_said_as_a_person_says_it() {
    let at = |seconds: u64| ago(1_000, 1_000 + seconds * 1_000);
    assert_eq!(at(59), "just now");
    assert_eq!(
        (at(60), at(3_599)),
        ("1 min ago".into(), "59 min ago".into())
    );
    assert_eq!(
        (at(3_600), at(86_400)),
        ("1 h ago".into(), "1 d ago".into())
    );
}

/// Dies with the space every line of a side shares taking up the width of a phone, or a side whose
/// lines share none cut into.
#[test]
fn only_the_margin_every_line_shares_is_left_out() {
    assert_eq!(flush("    é {\n\n      1\n    }\n"), "é {\n\n  1\n}");
    assert_eq!(flush("\u{3000}é\n  1\n"), "\u{3000}é\n  1");
    assert_eq!(flush(""), "");
}

/// Dies with the files left counted as all of them.
#[test]
fn a_merge_says_all_its_files_and_those_left() {
    let files = |left: &[usize]| -> Vec<BringFile> {
        let file = |left: &usize| BringFile {
            path: "é.rs".into(),
            left: *left,
        };
        left.iter().map(file).collect()
    };
    assert_eq!(clashing("main", &files(&[2])), "main clashes in 1 file");
    assert_eq!(
        clashing("main", &files(&[2, 0])),
        "main clashes in 2 files, 1 to settle"
    );
}

/// Dies with a screen that comes up on a clash settled in another app, keys that run past the
/// last one, or a file that moved under the answers without a word of it.
#[test]
fn a_screen_comes_up_on_the_first_open_clash_and_stays_among_them() -> TestResult {
    let mut found = result(&[5, 15], &[]);
    let clash = found.pieces.iter_mut().find(|piece| piece.is_clash());
    clash.ok_or("no clash")?.settle(Some(Side::Yours), None);
    let mut screen = Screen::new(found.clone(), Whose::File);
    assert_eq!(screen.at(), 1);
    screen.step(1);
    assert_eq!(screen.at(), 1, "the last one");
    screen.step(-5);
    assert_eq!(screen.at(), 0);
    assert!(screen.notes().is_empty());
    (found.moved, found.unknown) = (true, true);
    screen.take(found);
    assert_eq!(
        screen.notes(),
        [
            "The text both began from is not known, so every difference is asked.",
            "The file's text changed again. Your answers were kept.",
        ]
    );
    Ok(())
}

/// Dies with one line folded into a row that takes the room it saves.
#[test]
fn two_lines_fold_and_one_does_not() {
    let folds = |second: usize| {
        let rows = drawn(&Screen::new(result(&[4, second], &[]), Whose::Yi));
        rows.into_iter()
            .filter(|row| row.starts_with('~'))
            .collect()
    };
    let (one, two): (Vec<String>, Vec<String>) = (folds(14), folds(15));
    assert!(one.is_empty(), "{one:?}");
    assert_eq!(two, ["~2"]);
}

/// Dies with a file deleted on one side taken as both texts, which no file can hold.
#[test]
fn a_file_settled_whole_takes_one_side() {
    let whole = SettleResult {
        whole: Some(Whole::default()),
        ..SettleResult::default()
    };
    let screen = Screen::new(whole, Whose::File);
    assert_eq!(screen.pick(Some(Side::Both)), None);
    assert_eq!(screen.pick(Some(Side::Own)), None);
    assert!(screen.pick(Some(Side::Yours)).is_some());
    assert_eq!(
        (screen.left(), screen.standing().as_str()),
        (1, "0 of 1 settled")
    );
}
