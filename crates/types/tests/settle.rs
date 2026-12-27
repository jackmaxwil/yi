//! What typing into a merged text does to its pieces, and which answer is whose.
use std::error::Error;

use yi_types::draft::{Splice, hash};
use yi_types::settle::{Hunk, merged};
use yi_types::settle::{
    Piece, Side, WHOLE, carry, compared, edited, id_of, left, pick, place, settle, text_of, typed,
};

type TestResult = Result<(), Box<dyn Error>>;

/// `a`, a clash over `b`, `c`, their own `d`, `e`: every kind of piece beside another.
fn pieces() -> Vec<Piece> {
    let hunk = |at: usize| Hunk {
        old: at..at + 1,
        new: at..at + 1,
    };
    merged(
        "a\nb\nc\nd\né\n",
        ("a\nmine\nc\nd\né\n", &[hunk(1)]),
        ("a\ntheirs\nc\n日\né\n", &[hunk(1), hunk(3)]),
    )
}

/// Dies with a byte typed anywhere in the result lost or put twice, or a question answered or
/// dropped by typing beside it.
#[test]
fn typing_anywhere_keeps_every_byte_and_every_open_question() -> TestResult {
    let text = text_of(&pieces());
    assert_eq!(text, "a\nmine\nc\n日\né\n");
    let marks: Vec<usize> = text
        .char_indices()
        .map(|(at, _)| at)
        .chain([text.len()])
        .collect();
    for (n, &from) in marks.iter().enumerate() {
        for &to in marks.get(n..).ok_or("no marks")? {
            for put in ["", "x", "语\n"] {
                let (head, tail) = (text.get(..from), text.get(to..));
                let now = [head.ok_or("cut")?, put, tail.ok_or("cut")?].concat();
                let mut after = pieces();
                typed(&mut after, &now);
                assert_eq!(text_of(&after), now, "{from}..{to} {put:?}");
                assert_eq!(left(&after), 1, "{from}..{to} {put:?}: {after:?}");
            }
        }
    }
    Ok(())
}

/// Dies with an edit a program makes answering an open clash, one beside it refused, or a refused
/// one half made.
#[test]
fn a_programs_edit_is_made_anywhere_but_in_an_open_clash() -> TestResult {
    let (text, whole) = (text_of(&pieces()), pieces());
    let open = whole
        .iter()
        .find(|piece| piece.is_open())
        .ok_or("none open")?;
    let clash = 2..2 + open.now.len();
    let marks = text.char_indices().map(|(at, _)| at).chain([text.len()]);
    let marks: Vec<usize> = marks.collect();
    for (n, &at) in marks.iter().enumerate() {
        for &to in marks.get(n..).ok_or("no marks")? {
            for put in ["", "语"] {
                let mut after = pieces();
                let splice = Splice {
                    at,
                    cut: to - at,
                    put: put.to_owned(),
                };
                let beside = to <= clash.start || at >= clash.end;
                assert_eq!(edited(&mut after, splice), beside, "{at}..{to} {put:?}");
                if !beside {
                    assert_eq!(after, whole, "{at}..{to} {put:?}");
                    continue;
                }
                let (head, tail) = (text.get(..at), text.get(to..));
                let now = [head.ok_or("cut")?, put, tail.ok_or("cut")?].concat();
                assert_eq!(text_of(&after), now, "{at}..{to} {put:?}");
                assert!(after.contains(open), "{at}..{to} {put:?}: {after:?}");
            }
        }
    }
    Ok(())
}

/// Dies with words typed at the end of a settled clash of the person's own going to the next
/// piece, or typing in one settled with a side still called that side's.
#[test]
fn typing_in_a_settled_clash_makes_it_the_persons_own() -> TestResult {
    let mut pieces = pieces();
    settle(&mut pieces, 1, Side::Theirs, None);
    typed(&mut pieces, "a\ntheirs!\nc\n日\né\n");
    typed(&mut pieces, "a\ntheirs!\nmore\nc\n日\né\n");
    let clash = pieces.iter().find(|piece| piece.is_clash());
    let clash = clash.ok_or("no clash")?;
    assert_eq!(
        (clash.now.as_str(), &clash.answer),
        ("theirs!\nmore\n", &Some(Side::Own))
    );
    Ok(())
}

/// Dies with words typed into an answer taken away by a press made before they were seen, from an
/// app that names what it saw or an older one, or with an answer that stands never changed again.
#[test]
fn an_answer_is_never_put_over_words_it_was_not_given_for() -> TestResult {
    let mut pieces = pieces();
    let clash = |pieces: &[Piece]| pieces.iter().find(|piece| piece.is_clash()).cloned();
    let open = clash(&pieces).ok_or("no clash")?;
    let id = id_of(&pieces, &pieces[1]).ok_or("no id")?;
    let saw = |piece: &Piece| hash(piece.now.as_bytes());
    let first = saw(&open);
    assert!(pick(&mut pieces, &id, Side::Both, None, Some(&first)));
    let both = saw(&pieces[1]);
    // The same answer again, and another over one that stands, by an app that does not say.
    assert!(pick(&mut pieces, &id, Side::Theirs, None, None));
    assert!(pick(&mut pieces, &id, Side::Both, None, None));
    typed(&mut pieces, "a\nmine\ntheirs PRECIOUS 日本\nc\n日\né\n");
    let held = pieces.clone();
    for side in [Side::Both, Side::Yours, Side::Theirs] {
        for saw in [Some(&*both), None] {
            assert!(!pick(&mut pieces, &id, side.clone(), None, saw), "{saw:?}");
            assert_eq!(pieces, held);
        }
    }
    assert!(!pick(
        &mut pieces,
        &id,
        Side::Own,
        Some(String::new()),
        None
    ));
    assert!(pick(&mut pieces, &id, Side::Own, None, None));
    assert_eq!(pieces, held, "words to come take none away");
    let now = saw(&pieces[1]);
    assert!(pick(&mut pieces, &id, Side::Theirs, None, Some(&now)));
    assert_eq!(pieces[1].now, "theirs\n");
    Ok(())
}

/// Dies with two clashes of the same texts told apart by nothing, so one's answer is the other's.
#[test]
fn clashes_with_the_same_texts_have_their_own_ids() -> TestResult {
    let hunk = |at: usize| Hunk {
        old: at..at + 1,
        new: at..at + 1,
    };
    let pieces = compared("x\n-\nx\n", "y\n-\ny\n", &[hunk(0), hunk(2)]);
    let ids = pieces.iter().filter_map(|piece| id_of(&pieces, piece));
    let ids: Vec<String> = ids.collect();
    assert_ne!(ids[0], ids[1]);
    assert_eq!(
        (place(&pieces, &ids[0]), place(&pieces, &ids[1])),
        (Some(0), Some(2))
    );
    assert_eq!(place(&pieces, WHOLE), None);
    Ok(())
}

/// `n` clashes of the same three texts, the answers in `settled` given, lines between them.
fn twins(n: usize, settled: &[usize]) -> Vec<Piece> {
    let line = |at: usize| Hunk {
        old: at * 2..at * 2 + 1,
        new: at * 2..at * 2 + 1,
    };
    let hunks: Vec<Hunk> = (0..n).map(line).collect();
    let text = |of: &str| -> String { (0..n).map(|at| format!("{of}\n日{at}\n")).collect() };
    let (yours, theirs) = (text("mine"), text("theirs"));
    let mut pieces = merged(&text("x"), (&yours, &hunks), (&theirs, &hunks));
    for at in settled {
        settle(&mut pieces, at * 2, Side::Theirs, None);
    }
    pieces
}

/// Dies with an answer given to one clash landing on its twin once there are fewer or more of
/// them, or lost while there are as many.
#[test]
fn an_answer_is_carried_only_among_as_many_twins() {
    let old = twins(2, &[1]);
    let answers = |pieces: &[Piece]| -> Vec<Option<Side>> {
        let clashes = pieces.iter().filter(|piece| piece.is_clash());
        clashes.map(|piece| piece.answer.clone()).collect()
    };
    for (now, kept, gone) in [
        (1, vec![None], vec![2]),
        (2, vec![None, Some(Side::Theirs)], vec![]),
        (3, vec![None, None, None], vec![2]),
    ] {
        let mut new = twins(now, &[]);
        assert_eq!(carry(&old, &mut new, &[]), gone, "{now} now");
        assert_eq!(answers(&new), kept, "{now} now");
    }
    let id = old.get(2).and_then(|piece| id_of(&old, piece));
    let id = id.unwrap_or_default();
    let places = [1, 2, 3].map(|now| place(&twins(now, &[]), &id));
    assert_eq!(places, [None, Some(2), None]);
}

/// Dies with a clash called settled by a press that only said its words are still to come, one
/// that stays open once they are typed, or no way to settle it with nothing.
#[test]
fn own_words_settle_a_clash_once_there_are_some() {
    let mut open = pieces();
    settle(&mut open, 1, Side::Own, None);
    assert_eq!((left(&open), text_of(&open)), (1, text_of(&pieces())));
    typed(&mut open, "a\nmine 日\nc\n日\né\n");
    assert_eq!(left(&open), 0);
    assert_eq!(open.get(1).and_then(|p| p.answer.clone()), Some(Side::Own));

    let mut changed = pieces();
    settle(&mut changed, 1, Side::Own, None);
    settle(&mut changed, 1, Side::Yours, None);
    settle(&mut changed, 1, Side::Own, None);
    assert_eq!(left(&changed), 0, "an answer given stays until words come");

    let mut neither = pieces();
    settle(&mut neither, 1, Side::Own, Some(String::new()));
    assert_eq!(
        (left(&neither), text_of(&neither)),
        (0, "a\nc\n日\né\n".into())
    );
}

/// Dies with a line end changed in a file that holds both kinds, or two lines run together.
#[test]
fn both_keeps_each_line_and_its_end() {
    let hunk = |at: usize| Hunk {
        old: at..at + 1,
        new: at..at + 1,
    };
    for (was, yours, theirs, both) in [
        (
            "a\r\nb\n",
            "a\r\nmine\n",
            "a\r\nyi\r\n",
            "a\r\nmine\nyi\r\n",
        ),
        ("a\r\nb", "a\r\nmine", "a\r\nyi", "a\r\nmine\r\nyi"),
        ("a\nb", "a\nmine", "a\nyi\r\n", "a\nmine\nyi\r\n"),
    ] {
        let mut pieces = merged(was, (yours, &[hunk(1)]), (theirs, &[hunk(1)]));
        settle(&mut pieces, 1, Side::Both, None);
        assert_eq!(text_of(&pieces), both);
    }
}

/// Dies with twins counted once for each other: 20,000 of them held the app for a minute.
#[test]
fn twenty_thousand_twins_are_told_apart_in_one_pass() {
    let from = std::time::Instant::now();
    let old = twins(20_000, &[19_999]);
    let mut new = twins(20_000, &[]);
    assert!(carry(&old, &mut new, &[]).is_empty());
    assert_eq!(left(&new), 19_999);
    let id = new.last().and_then(|_| id_of(&new, new.get(39_998)?));
    assert_eq!(id.and_then(|id| place(&new, &id)), Some(39_998));
    assert!(from.elapsed().as_secs() < 10, "{:?}", from.elapsed());
}
