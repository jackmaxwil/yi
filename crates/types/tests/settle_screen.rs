//! The clashes as both apps draw them: which is on screen, the result with its folds, what is said.
use std::error::Error;

use yi_types::settle::{
    BringFile, Hunk, SettleAsk, SettleResult, Side, Whole, compared, merged, settle,
};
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

/// Answers the `nth` clash of `now`.
fn answer(now: &mut SettleResult, nth: usize, side: Side) -> TestResult {
    let clashes = now.pieces.iter().enumerate();
    let mut clashes = clashes.filter(|(_, piece)| piece.is_clash());
    let (at, _) = clashes.nth(nth).ok_or("no such clash")?;
    settle(&mut now.pieces, at, side, None);
    Ok(())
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
    answer(&mut now, 0, Side::Both)?;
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
    answer(&mut now, 1, Side::Yours)?;
    screen.take(now.clone());
    assert_eq!(
        (screen.at(), screen.standing()),
        (2, "1 of 3 settled".into())
    );
    for nth in 0..3 {
        answer(&mut now, nth, Side::Theirs)?;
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
    assert!(clashes.pick(Side::Yours));
    assert!(!clashes.pick(Side::Theirs), "one waits already");
    clashes.save();
    assert!(!clashes.saves(), "an answer waits to go");
    assert!(clashes.next(true).is_some());
    assert!(!clashes.pick(Side::Theirs), "one is out");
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
    answer(&mut found, 0, Side::Yours)?;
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
    let mut clashes = Clashes::new();
    clashes.next(true);
    assert_eq!(clashes.answered(Ok(whole), Whose::File), Ok(None));
    assert!(!clashes.pick(Side::Both) && !clashes.pick(Side::Own) && !clashes.neither());
    let screen = clashes.screen.clone().unwrap_or_default();
    assert_eq!(
        (screen.left(), screen.standing().as_str()),
        (1, "0 of 1 settled")
    );
    assert_eq!(screen.question(), None);
    assert!(clashes.pick(Side::Yours));
}

/// Two or more clashes of the same texts, over a file that ends `end`.
fn same(clashes: usize, end: &str) -> SettleResult {
    let text = |of: &str| -> String { (0..clashes).map(|n| format!("{of}\n{n}{end}\n")).collect() };
    let hunks: Vec<Hunk> = (0..clashes)
        .map(|n| Hunk {
            old: n * 2..n * 2 + 1,
            new: n * 2..n * 2 + 1,
        })
        .collect();
    let (yours, theirs) = (text("mine"), text("yis"));
    SettleResult {
        pieces: merged(&text("was"), (&yours, &hunks), (&theirs, &hunks)),
        ..SettleResult::default()
    }
}

/// Dies with the screen gone to another clash because its texts are the same, or kept on one that
/// nobody can say is the one that was shown.
#[test]
fn the_second_of_two_same_clashes_stays_on_screen() -> TestResult {
    let mut screen = Screen::new(same(2, ""), Whose::Yi);
    screen.step(1);
    screen.take(same(2, "日"));
    assert_eq!(screen.at(), 1);

    let settled = |clashes: usize| -> Result<SettleResult, Box<dyn Error>> {
        let mut now = same(clashes, "");
        answer(&mut now, 1, Side::Yours)?;
        Ok(now)
    };
    let mut screen = Screen::new(settled(3)?, Whose::Yi);
    screen.go(1);
    screen.take(settled(2)?);
    assert_eq!(screen.at(), 0, "the one left to settle");
    Ok(())
}

/// Dies with "Your answers were kept" gone at the next look, before anybody can read it, or left
/// up for good.
#[test]
fn the_note_that_a_file_moved_stays_until_the_next_answer() {
    let mut clashes = Clashes::new();
    let told = |clashes: &mut Clashes, moved: bool| {
        clashes.look();
        clashes.next(true);
        let mut now = result(&[1, 7], &[]);
        now.moved = moved;
        _ = clashes.answered(Ok(now), Whose::File);
        let screen = clashes.screen.as_ref();
        screen.is_some_and(|screen| !screen.notes().is_empty())
    };
    assert!(!told(&mut clashes, false) && told(&mut clashes, true));
    assert!(told(&mut clashes, false), "a look took it away");
    assert!(clashes.pick(Side::Yours));
    assert!(!told(&mut clashes, false));
}

/// Dies with a quoted text that ends its own fence, or one cut by its lines or its characters
/// with nothing saying so and how to get the rest.
#[test]
fn what_is_asked_of_yi_quotes_each_side_whole_or_says_it_did_not() -> TestResult {
    let asked = |mine: &str, theirs: &str, merging: Option<&str>| {
        let end = |text: &str| 0..text.lines().count();
        let hunk = Hunk {
            old: end(mine),
            new: end(theirs),
        };
        let result = SettleResult {
            path: "src/é.rs".to_owned(),
            merging: merging.map(str::to_owned),
            pieces: compared(mine, theirs, &[hunk]),
            ..SettleResult::default()
        };
        Screen::new(result, Whose::Yi).question().ok_or("no clash")
    };
    let caps = "(QUOTED_LINES = 200, QUOTED_CHARS = 8000)";
    let long = asked(&"`````\n".repeat(201), "one\n", None)?;
    assert!(long.contains("Yi's:\n``````\none\n``````\n"), "{long}");
    let row =
        format!("[… first 200 of 201 lines, 1200 of 1206 characters {caps} · ask me for the rest]");
    assert!(long.contains(&row), "{long}");
    assert!(!asked(&"`````\n".repeat(200), "one\n", None)?.contains("[…"));

    let (fits, wide) = ("日".repeat(8_000), "日".repeat(8_001));
    assert!(!asked("one\n", &fits, None)?.contains("[…"));
    let said = |merging| asked("one\n", &wide, merging);
    let row = |rest| format!("[… first 1 of 1 lines, 8000 of 8001 characters {caps} · {rest}]");
    assert!(said(None)?.contains(&row("read src/é.rs for the rest")));
    let shown = "`git show 'main:src/é.rs'` or ask me for the rest";
    assert!(said(Some("main"))?.contains(&row(shown)));
    Ok(())
}

/// Dies with a screen that counts every clash again for each: 20,000 held the app for a minute.
#[test]
fn a_screen_of_twenty_thousand_clashes_is_taken_in_at_once() {
    let from = std::time::Instant::now();
    let mut screen = Screen::new(same(20_000, ""), Whose::Yi);
    screen.go(19_999);
    screen.take(same(20_000, "日"));
    assert_eq!((screen.at(), screen.left()), (19_999, 20_000));
    assert!(from.elapsed().as_secs() < 10, "{:?}", from.elapsed());
}
