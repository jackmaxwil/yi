//! What typing into a merged text does to its pieces, and what "Ask Yi" quotes.
use std::error::Error;

use yi_types::settle::{Hunk, merged};
use yi_types::settle::{
    Piece, Side, WHOLE, compared, left, place, question, spots, text_of, typed,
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

/// Dies with words typed at the end of a settled clash of the person's own going to the next
/// piece, or typing in one settled with a side still called that side's.
#[test]
fn typing_in_a_settled_clash_makes_it_the_persons_own() -> TestResult {
    let mut pieces = pieces();
    let clash = pieces.iter_mut().find(|piece| piece.is_clash());
    clash.ok_or("no clash")?.settle(Some(Side::Theirs), None);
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

/// Dies with two clashes of the same texts told apart by nothing, so one's answer is the other's.
#[test]
fn clashes_with_the_same_texts_have_their_own_ids() -> TestResult {
    let hunk = |at: usize| Hunk {
        old: at..at + 1,
        new: at..at + 1,
    };
    let pieces = compared("x\n-\nx\n", "y\n-\ny\n", &[hunk(0), hunk(2)]);
    let ids: Vec<String> = spots(&pieces).into_iter().map(|spot| spot.id).collect();
    assert_ne!(ids[0], ids[1]);
    assert_eq!(
        (place(&pieces, &ids[0]), place(&pieces, &ids[1])),
        (Some(0), Some(2))
    );
    assert_eq!(place(&pieces, WHOLE), None);
    Ok(())
}

/// Dies with a quoted text that ends its own fence, or a long one cut with nothing saying so.
#[test]
fn what_is_asked_of_yi_quotes_each_side_whole_or_says_it_did_not() -> TestResult {
    for lines in [200, 201] {
        let mine = "`````\n".repeat(lines);
        let pieces = compared(
            &mine,
            "one\n",
            &[Hunk {
                old: 0..lines,
                new: 0..1,
            }],
        );
        let asked = question("src/é.rs", "Yi's", &spots(&pieces));
        assert!(asked.contains("Yi's:\n``````\none\n``````\n"), "{asked}");
        let row =
            "[… first 200 of 201 lines (QUOTED = 200) · read src/é.rs for what is around them]";
        assert_eq!(asked.contains(row), lines == 201, "{lines}");
    }
    Ok(())
}
