//! What a person's undo takes back after another app, the agent or a reload changed the text.

use std::error::Error;

use yi_types::draft::Splice;
use yi_types::steps::{Step, Swap, carry};

type TestResult = Result<(), Box<dyn Error>>;

/// One app's editor: its text, and what undo and redo would do next, the nearest last.
#[derive(Default)]
struct Hand {
    text: String,
    undo: Vec<Step>,
    redo: Vec<Step>,
}

impl Hand {
    fn on(text: &str) -> Self {
        let text = text.to_owned();
        Self {
            text,
            ..Self::default()
        }
    }

    /// One step of the person's: `(at, cut, put)` in the text now, in order.
    fn types(&mut self, edits: &[(usize, usize, &str)]) -> TestResult {
        let swaps = edits.iter().map(|(at, cut, put)| {
            let here = self.text.get(*at..at + cut).ok_or("no such text")?;
            let (at, here, there) = (*at, here.to_owned(), (*put).to_owned());
            Ok::<_, &str>(Swap { at, here, there })
        });
        let swaps = swaps.collect::<Result<Vec<_>, _>>()?;
        let step = Step(swaps);
        self.text = step.apply(&self.text).ok_or("the step does not fit")?;
        self.undo.push(step.back());
        self.redo.clear();
        Ok(())
    }

    fn elsewhere(&mut self, text: &str) -> usize {
        let mut lost = 0;
        for steps in [&mut self.undo, &mut self.redo] {
            steps.reverse();
            lost += carry(steps, &self.text, text);
            // An editor's history refuses a step whose places touch or pass one another.
            for pair in steps.iter().flat_map(|step| step.0.windows(2)) {
                let end = pair[0].at + pair[0].here.len();
                assert!(end < pair[1].at, "{pair:?} in {text:?}");
            }
            steps.reverse();
        }
        self.text = text.to_owned();
        lost
    }

    fn step(&mut self, back: bool) -> Result<bool, Box<dyn Error>> {
        let (from, to) = match back {
            true => (&mut self.undo, &mut self.redo),
            false => (&mut self.redo, &mut self.undo),
        };
        let Some(step) = from.pop() else {
            return Ok(false);
        };
        self.text = step.apply(&self.text).ok_or("the step does not fit")?;
        to.push(step.back());
        Ok(true)
    }

    fn all(&mut self, back: bool) -> Result<&str, Box<dyn Error>> {
        while self.step(back)? {}
        Ok(&self.text)
    }
}

/// Dies with undo taking another app's words, or leaving the person's, wherever theirs came in.
#[test]
fn undo_takes_back_only_what_was_typed_here() -> TestResult {
    // `日本🦀` typed after `one `; then the text as the other side left it, and undone.
    let typed = "one 日本🦀two\r\nthree\r\n";
    let cases = [
        (
            "before",
            "né\r\none 日本🦀two\r\nthree\r\n",
            "né\r\none two\r\nthree\r\n",
        ),
        (
            "after",
            "one 日本🦀two\r\n漢\r\nthree\r\n",
            "one two\r\n漢\r\nthree\r\n",
        ),
        (
            "at its start",
            "one é日本🦀two\r\nthree\r\n",
            "one étwo\r\nthree\r\n",
        ),
        (
            "at its end",
            "one 日本🦀étwo\r\nthree\r\n",
            "one étwo\r\nthree\r\n",
        ),
        (
            "inside",
            "one 日é\r\n本🦀two\r\nthree\r\n",
            "one é\r\ntwo\r\nthree\r\n",
        ),
        (
            "part taken",
            "one 🦀two\r\nthree\r\n",
            "one two\r\nthree\r\n",
        ),
        ("across its end", "one 日+ee\r\n", "one +ee\r\n"),
        (
            "across its start",
            "on+本🦀two\r\nthree\r\n",
            "on+two\r\nthree\r\n",
        ),
        (
            "either side",
            "é\r\none 日本🦀two\r\nx\r\nthree",
            "é\r\none two\r\nx\r\nthree",
        ),
    ];
    for (name, theirs, undone) in cases {
        let mut hand = Hand::on("one two\r\nthree\r\n");
        hand.types(&[(4, 0, "日本🦀")])?;
        assert_eq!(hand.text, typed);
        // Words of the person's that the other side took are gone, and that is said.
        let part = name.contains("across") || name == "part taken";
        assert_eq!(hand.elsewhere(theirs), usize::from(part), "{name}");
        assert_eq!(hand.all(true)?, undone, "{name}");
        assert_eq!(hand.all(false)?, theirs, "{name}: and back again");
    }
    Ok(())
}

/// Dies with a step guessed at once the other side changed what it would put back, not counted,
/// or taking the steps before it along.
#[test]
fn a_step_whose_place_is_gone_is_dropped_and_counted() -> TestResult {
    let mut hand = Hand::on("one two three\n");
    hand.types(&[(0, 0, "Q ")])?;
    hand.types(&[(6, 3, "2")])?;
    assert_eq!(hand.text, "Q one 2 three\n");
    assert_eq!(hand.elsewhere("Q one second three\n"), 1);
    assert_eq!(hand.all(true)?, "one second three\n");
    assert_eq!(hand.all(false)?, "Q one second three\n");
    // Words of the person's that are gone leave nothing to take back.
    assert_eq!(hand.elsewhere("all new\n"), 1);
    assert_eq!(hand.all(true)?, "all new\n");
    Ok(())
}

/// Dies with a change of many places, or a block put over another, holding the lines between that
/// it left alone: another app's words there would be moved, taken out or put back.
#[test]
fn a_change_of_many_lines_is_only_the_words_it_changed() -> TestResult {
    let before = "use(LIMIT);\r\nb = 2\nc = 3\nLIMIT 日本\nLIMIT\n";
    let after = before.replace("LIMIT", "CAP");
    let changed = |theirs: &str, undone: &str, less: usize| -> TestResult {
        let mut hand = Hand::on(before);
        hand.types(&[(0, before.len(), &after)])?;
        assert_eq!(hand.elsewhere(theirs), less, "{theirs:?}");
        assert!(hand.step(true)?);
        assert_eq!(hand.text, undone, "{theirs:?}");
        assert!(hand.step(false)?);
        assert_eq!(hand.text, theirs, "and again");
        Ok(())
    };
    for (old, new) in [
        ("b = 2\n", "b = 25\n"),
        ("c = 3\n", "c = 3\n// 漢\n"),
        ("c = 3\n", ""),
    ] {
        changed(&after.replace(old, new), &before.replace(old, new), 0)?;
    }
    // Between two changed lines, and in one: that one is left as they have it, and said.
    let theirs = after.replace("日本\n", "日本\nnew\n");
    changed(&theirs, &before.replace("日本\n", "日本\nnew\n"), 0)?;
    let theirs = after.replace("CAP 日本", "MOST 日本");
    changed(&theirs, &before.replace("LIMIT 日本", "MOST 日本"), 1)?;
    // More places than another app's change is told apart in.
    let many = |word: &str| {
        (0..600)
            .map(|n| format!("{word} {n}\nkept {n}\n"))
            .collect::<String>()
    };
    let mut hand = Hand::on(&many("LIMIT"));
    let (old, new) = (many("LIMIT"), many("CAP"));
    hand.types(&[(0, old.len(), &new)])?;
    let theirs = |text: &str| text.replace("kept 300\n", "kept 300\nnew\n");
    assert_eq!(hand.elsewhere(&theirs(&new)), 0);
    assert_eq!(hand.all(true)?, theirs(&old));
    Ok(())
}

/// Dies with undone steps landing on other letters when a change came in between.
#[test]
fn redo_lands_where_it_was_after_changes_between() -> TestResult {
    let mut hand = Hand::on("a\nb\nc\n");
    hand.types(&[(1, 0, "1")])?;
    hand.types(&[(4, 0, "2")])?;
    hand.types(&[(6, 1, "")])?;
    assert_eq!(hand.text, "a1\nb2\n\n");
    hand.step(true)?;
    hand.step(true)?;
    assert_eq!(hand.elsewhere("new\na1\nb\nc\n"), 0);
    hand.step(true)?;
    assert_eq!(hand.text, "new\na\nb\nc\n");
    assert_eq!(hand.elsewhere("new\na\nb\nmid\nc\n"), 0);
    assert_eq!(hand.all(false)?, "new\na1\nb2\nmid\n\n");
    assert_eq!(hand.all(true)?, "new\na\nb\nmid\nc\n");
    Ok(())
}

/// Dies with one of two carets' words left behind, or two swaps of one step
/// left touching, which an editor's history refuses.
#[test]
fn two_carets_are_one_step_still() -> TestResult {
    let mut hand = Hand::on("a b\nc d\n");
    hand.types(&[(1, 0, "é"), (5, 0, "é")])?;
    assert_eq!(hand.text, "aé b\ncé d\n");
    assert_eq!(hand.elsewhere("x\naé b\ny\ncé d\n"), 0);
    assert!(hand.step(true)?);
    assert_eq!(hand.text, "x\na b\ny\nc d\n");
    assert!(!hand.step(true)?);
    let mut hand = Hand::on("a b c\n");
    hand.types(&[(1, 0, "é"), (3, 0, "é")])?;
    assert_eq!(hand.elsewhere("aéé c\n"), 0);
    let step = hand.undo.last().ok_or("no step")?;
    assert_eq!(step.0.len(), 1, "{step:?}");
    assert_eq!(hand.all(true)?, "a c\n");
    Ok(())
}

/// Dies with a change of many places read as one, which would drop every step between them, or
/// with one that does not lead to the new text.
#[test]
fn changes_apart_are_told_apart_up_to_a_limit() -> TestResult {
    let old = |n: usize| {
        (0..n)
            .map(|n| format!("line {n}\nkept {n}\n"))
            .collect::<String>()
    };
    for (places, found) in [(512, 512), (513, 1)] {
        let old = old(places);
        let new = old.replace("line", "日本");
        let all = Splice::all_between(&old, &new);
        assert_eq!(all.len(), found, "{places} places");
        let last = all.iter().try_fold(old, |text, one| one.apply(&text));
        assert_eq!(last, Some(new));
    }
    Ok(())
}

/// Dies with words another side put back put in a second time by undo or by redo, or without a
/// word of the step given up for them, or with a step given up for words at another place.
#[test]
fn words_put_back_elsewhere_are_not_put_back_twice() -> TestResult {
    let old = "top\nx é\nx é\ny\n{\n  日本\n}\nend\n";
    let block = "{\n  日本\n}\n";
    for (at, cut) in [
        (6, "é"),
        (4, "x é\n"),
        (9, "x é\n"),
        (8, "\nx é"),
        (16, block),
    ] {
        let mut hand = Hand::on(old);
        hand.types(&[(at, cut.len(), "")])?;
        let gone = hand.text.clone();
        // With a line of theirs before it and one after.
        let theirs = format!("a\n{old}b\n");
        assert_eq!(hand.elsewhere(&theirs), 1, "{cut:?}");
        assert!(!hand.step(true)?, "{cut:?} is there already");
        assert_eq!(hand.all(false)?, theirs);
        // The same words typed, undone, and put in by the other side.
        let mut hand = Hand::on(&gone);
        hand.types(&[(at, 0, cut)])?;
        hand.step(true)?;
        assert_eq!(hand.elsewhere(&theirs), 1, "{cut:?}");
        assert!(!hand.step(false)?, "{cut:?} is there already");
    }
    // Presses side by side, the first of them last: one piece brings back what all of them took.
    let old = "a\nfoo é\nb);\nend\n";
    let lines: &[(usize, usize, &str)] = &[(2, 7, ""), (2, 4, "")];
    let signs = &[(11, 1, ""), (10, 1, ""), (9, 1, "")];
    let letters = &[(6, 2, ""), (5, 1, ""), (4, 1, "")];
    let over = &[(2, 7, ""), (2, 1, "C!")];
    for (name, presses) in [
        ("lines", lines),
        ("signs", signs),
        ("letters", letters),
        ("over", over),
    ] {
        let mut hand = Hand::on(old);
        for press in presses {
            hand.types(&[*press])?;
        }
        assert_eq!(hand.elsewhere(old), presses.len(), "{name}");
        assert_eq!(hand.all(true)?, old, "{name}");
        assert_eq!(hand.all(false)?, old, "{name}");
    }
    let old = "a\nfoo é\nbar\nend\n";
    // One press with a line of theirs under it, one of two places, and the same words at another
    // place, which are not the ones it took.
    let two: &[(usize, usize, &str)] = &[(0, 2, ""), (9, 4, "")];
    let one: &[(usize, usize, &str)] = &[(2, 11, "")];
    for (presses, theirs, less, undone) in [
        (one, "a\nfoo é\nbar\nX\nend\n", 1, "a\nfoo é\nbar\nX\nend\n"),
        (two, "a\nfoo é\nend\n", 1, old),
        (
            one,
            "a\nend\nfoo é\nbar\n",
            0,
            "a\nfoo é\nbar\nend\nfoo é\nbar\n",
        ),
    ] {
        let mut hand = Hand::on(old);
        hand.types(presses)?;
        assert_eq!(hand.elsewhere(theirs), less, "{theirs:?}");
        assert_eq!(hand.all(true)?, undone, "{theirs:?}");
        assert_eq!(hand.all(false)?, theirs);
    }
    Ok(())
}

/// Dies with words a person deleted lost for good as another side writes something else at their
/// place, or with redo not taking them out again.
#[test]
fn other_words_at_their_place_lose_none_of_what_was_deleted() -> TestResult {
    let old = "a\nfoo bar\nthree\nfour\nfive\nend é\n";
    let code = "a {\n  b\n}\nend\n";
    let lines: &[(usize, usize, &str)] = &[(10, 16, "")];
    let word: &[(usize, usize, &str)] = &[(2, 4, "")];
    let typed: &[(usize, usize, &str)] = &[(10, 0, "日本 kept"), (10, 11, "")];
    let block: &[(usize, usize, &str)] = &[(0, 10, "")];
    for (old, presses, theirs, undone) in [
        // Another line, a blank one, and one letter, which the deleted lines hold too.
        (
            old,
            lines,
            "a\nfoo bar\nNEW\nend é\n",
            "a\nfoo bar\nNEW\nthree\nfour\nfive\nend é\n",
        ),
        (
            old,
            lines,
            "a\nfoo bar\n\nend é\n",
            "a\nfoo bar\n\nthree\nfour\nfive\nend é\n",
        ),
        (
            old,
            lines,
            "a\nfoo bar\nfend é\n",
            "a\nfoo bar\nfthree\nfour\nfive\nend é\n",
        ),
        (
            old,
            word,
            "a\nNEW\nbar\nthree\nfour\nfive\nend é\n",
            "a\nNEW\nfoo bar\nthree\nfour\nfive\nend é\n",
        ),
        (
            old,
            word,
            "a\nobar\nthree\nfour\nfive\nend é\n",
            "a\nofoo bar\nthree\nfour\nfive\nend é\n",
        ),
        // A block of theirs that ends as the deleted one did.
        (
            code,
            block,
            "c {\n  d\n}\nend\n",
            "c {\n  d\n}\na {\n  b\n}\nend\n",
        ),
    ] {
        let mut hand = Hand::on(old);
        hand.types(presses)?;
        assert_eq!(hand.elsewhere(theirs), 0, "{theirs:?}");
        assert_eq!(hand.all(true)?, undone);
        assert_eq!(hand.all(false)?, theirs);
    }
    // Words typed, deleted and never saved are nowhere else.
    let mut hand = Hand::on(old);
    for press in typed {
        hand.types(&[*press])?;
    }
    let theirs = old.replace("three", "NEW\nthree");
    assert_eq!(hand.elsewhere(&theirs), 0);
    hand.step(true)?;
    assert_eq!(hand.text, old.replace("three", "NEW\n日本 keptthree"));
    assert_eq!(hand.all(true)?, theirs);
    assert_eq!(hand.all(false)?, theirs);
    Ok(())
}

/// Dies with a deletion given up for some of its words, or for words that only hold its own.
#[test]
fn a_deletion_is_given_up_only_when_all_of_it_came_back() -> TestResult {
    let block = "one alpha\nreturn Ok(())\nlast omega\n";
    // Before it, what is deleted, after it, and what theirs put there.
    let cases = [
        ("top\n", block, "end\n", "fn new() {\nreturn Ok(())\n}\n"),
        ("", "import os\nimport mine é\n", "end\n", "import os\n"),
        ("top\n", "日本\nmy words\n", "end\n", "日本\n"),
        ("top\n", "x é\nx é\n", "end\n", "x é\n"),
        ("top\n", "\nmy words\n", "\nend\n", "\n"),
        ("let x = ", "compute(total, tax)", ";\n", "total"),
        ("日 ", "one café two", "\n", "café"),
        ("the ", "connection is open", "\nend\n", "on"),
        ("x ", "a", " y\n", "banana"),
        ("what ", "is", " it\n", "this"),
        ("do ", "not", " stop\n", "nothing"),
        ("x ", "cat", " y\n", "attic"),
        ("top\n", "secret words", "\nend\n", "the crowd is steered"),
        ("x ", "é日", " y\n", "日é"),
        ("x ", "é", " y\n", "né"),
    ];
    for (before, took, after, put) in cases {
        for lines in ["\n", "\r\n"] {
            let [before, took, after, put] =
                [before, took, after, put].map(|text| text.replace('\n', lines));
            let old = [&*before, &*took, &*after].concat();
            let gone = [&*before, &*after].concat();
            let theirs = [&*before, &*put, &*after].concat();
            // In one press, and letter by letter as Backspace takes it.
            let whole = vec![(before.len(), took.len(), "")];
            let letters = took.char_indices().rev();
            let letters = letters.map(|(at, c)| (before.len() + at, c.len_utf8(), ""));
            for presses in [whole, letters.collect()] {
                let mut hand = Hand::on(&old);
                for press in &presses {
                    hand.types(&[*press])?;
                }
                assert_eq!(hand.elsewhere(&theirs), 0, "{took:?}, {put:?}");
                let undone = hand.all(true)?;
                assert!(undone.contains(&took), "{took:?} in {undone:?}");
                assert_eq!(hand.all(false)?, theirs);
                // And where all of it came back, among words of theirs, every press is given up.
                hand = Hand::on(&old);
                for press in &presses {
                    hand.types(&[*press])?;
                }
                let theirs = [&*before, "// ", &*took, " //", &*after].concat();
                assert_eq!(hand.elsewhere(&theirs), presses.len(), "{took:?}");
                assert_eq!(hand.all(true)?, theirs);
                assert_eq!(hand.all(false)?, theirs);
            }
            // The same words put in, undone, and put in again by redo.
            let mut hand = Hand::on(&gone);
            hand.types(&[(before.len(), 0, &took)])?;
            hand.step(true)?;
            assert_eq!(hand.elsewhere(&theirs), 0, "{took:?}, {put:?}");
            assert!(hand.all(false)?.contains(&took), "{took:?}");
            assert_eq!(hand.all(true)?, theirs);
        }
    }
    Ok(())
}

/// Dies with a word a person deleted nowhere in the text once all is undone, one of theirs gone,
/// or a skip not said; and with one there twice after all that was taken came back as it was.
#[test]
fn undo_brings_back_every_word_that_was_deleted() -> TestResult {
    let mut dice = Dice(20_261_226);
    let (mut skipped, mut twice, mut mixed, mut whole) = (0, 0, 0, 0);
    for round in 0..4_000 {
        let mut next = 0x4E00;
        let mut fresh = || {
            next += 1;
            char::from_u32(next).unwrap_or('?')
        };
        let end = [" ", "\n", "\r\n", "\n\n"][round % 4];
        // Each word, and whether it is gone.
        let mut all: Vec<(char, bool)> = (0..20).map(|_| (fresh(), false)).collect();
        let shown = |all: &[(char, bool)]| -> String {
            let shown = all.iter().filter(|(_, gone)| !gone);
            shown.map(|(word, _)| format!("{word}{end}")).collect()
        };
        let mut hand = Hand::on(&shown(&all));
        let (mut lost, mut other, mut carets) = (0, false, false);
        for _ in 0..1 + dice.roll(2) {
            for _ in 0..1 + dice.roll(3) {
                let seen: Vec<usize> = (0..all.len()).filter(|at| !all[*at].1).collect();
                let len = 1 + dice.roll(2);
                let from = dice.roll(seen.len() - len);
                let word = '\u{4E00}'.len_utf8() + end.len();
                // At times from two carets.
                let other = from + len + 1 + dice.roll(3);
                let other = Some(other).filter(|at| dice.roll(3) == 0 && *at < seen.len());
                carets |= other.is_some();
                let mut cuts = vec![(from * word, len * word, "")];
                cuts.extend(other.map(|at| (at * word, word, "")));
                hand.types(&cuts)?;
                let cut = seen[from..from + len].iter();
                for at in cut.chain(other.map(|at| &seen[at])) {
                    all[*at].1 = true;
                }
            }
            if dice.roll(3) > 0 {
                let gone: Vec<usize> = (0..all.len()).filter(|at| all[*at].1).collect();
                let one = gone[dice.roll(gone.len())];
                let first = (0..one).rev().take_while(|at| all[*at].1).last();
                let run = (first.unwrap_or(one)..all.len()).take_while(|at| all[*at].1);
                let part = dice.roll(3) == 0;
                for at in run.collect::<Vec<_>>() {
                    all[at].1 = part && dice.roll(2) == 0;
                    other |= all[at].1;
                }
            }
            if dice.roll(3) == 0 {
                all.insert(dice.roll(all.len() + 1), (fresh(), false));
                other = true;
            }
            lost += hand.elsewhere(&shown(&all));
        }
        let theirs = hand.text.clone();
        let undone = hand.all(true)?.to_owned();
        let words = |text: &str| {
            let words = text.chars().filter(|c| c.is_alphanumeric());
            words.collect::<Vec<_>>()
        };
        let mut now = words(&undone);
        let mut left = now.iter();
        let kept = words(&theirs).iter().all(|one| left.any(|w| w == one));
        assert!(kept, "round {round}: {theirs:?}, {undone:?}");
        for (word, _) in &all {
            assert!(
                undone.contains(*word),
                "round {round}: {word} in {undone:?}"
            );
        }
        now.sort_unstable();
        let double = now.windows(2).any(|pair| pair[0] == pair[1]);
        twice += usize::from(double && other);
        whole += usize::from(double && !other && !carets);
        mixed += usize::from(other);
        skipped += usize::from(lost > 0);
        assert_eq!(hand.all(false)?, theirs, "round {round}");
    }
    // Words may stand twice, as after presses at one place with one elsewhere between them, and
    // more often where a press was from two carets.
    assert!(whole < 40, "{whole} twice, {twice} of {mixed} mixed");
    assert!(skipped > 500, "{skipped} skipped");
    Ok(())
}

/// Dies with a line or a letter lost or doubled by undo where many are alike and one run of what was
/// deleted in one press comes back, as a review puts a piece back.
#[test]
fn undo_doubles_none_of_many_alike() -> TestResult {
    let mut dice = Dice(20_261_228);
    for round in 0..40_000 {
        let end = if round % 2 == 1 { "\n" } else { "" };
        // Each line, and whether it is gone.
        let mut all: Vec<(&str, bool)> = (0..3 + dice.roll(8))
            .map(|_| (["x", "é", "日本"][dice.roll(3)], false))
            .collect();
        let shown = |all: &[(&str, bool)]| -> String {
            let shown = all.iter().filter(|(_, gone)| !gone);
            shown.map(|(line, _)| format!("{line}{end}")).collect()
        };
        let old = shown(&all);
        let mut hand = Hand::on(&old);
        let from = dice.roll(all.len());
        let to = (from + 1 + dice.roll(3)).min(all.len());
        let (at, cut) = (shown(&all[..from]).len(), shown(&all[from..to]).len());
        // At times from two carets, whose places stay apart.
        let other = to + 1 + dice.roll(3);
        let two = dice.roll(4) == 0 && other < all.len();
        match all.get(other).filter(|_| two) {
            Some((line, _)) => {
                let second = (shown(&all[..other]).len(), line.len() + end.len(), "");
                hand.types(&[(at, cut, ""), second])?;
                all[other].1 = true;
            }
            None => hand.types(&[(at, cut, "")])?,
        }
        all[from..to].iter_mut().for_each(|one| one.1 = true);
        let gone = hand.text.clone();
        all.iter_mut().for_each(|one| one.1 = false);
        // Then with lines of theirs, some like those. Those may stand twice, as may one of two
        // carets: every step still fits.
        let more = round % 4 > 1;
        for _ in 0..if more { 1 + dice.roll(3) } else { 0 } {
            all.insert(dice.roll(all.len() + 1), (["x", "z"][dice.roll(2)], false));
        }
        let theirs = shown(&all);
        hand.elsewhere(&theirs);
        hand.all(true)?;
        let many = |text: &str, one: &str| text.matches(one).count();
        for one in ["x", "é", "日本"] {
            let (now, then) = (many(&hand.text, one), many(&old, one));
            assert!(
                now >= then && (more || two || now == then),
                "round {round}: {old:?}, {gone:?}, {theirs:?}, {:?}",
                hand.text
            );
        }
        assert_eq!(hand.all(false)?, theirs, "round {round}");
    }
    Ok(())
}

/// A letter, who wrote it and who took it away: what the text would be without the person's
/// steps, worked out with no step at all.
struct Letter {
    said: String,
    mine: bool,
    /// How many of the person's steps, not undone, took it.
    cut: Option<usize>,
    /// The person's step that wrote it.
    by: usize,
    gone: bool,
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from((self.0 >> 33) % sides.max(1) as u64).unwrap_or(0)
    }
}

/// Dies with a byte of the other app's changed by the person's undo, over many rounds of both
/// typing, deleting, undoing and redoing. Every letter is written once, so none is mistaken.
#[test]
fn every_step_undone_leaves_exactly_the_others_text() -> TestResult {
    let mut dice = Dice(20_261_225);
    let (mut next, mut whole) = (0_u32, 0);
    for round in 0..400 {
        let mut fresh = |line: bool| {
            next += 1;
            let letter = char::from_u32([0x4E00, 0x1F300, 0xAC00][next as usize % 3] + next % 1200);
            let kind = [0x4E00, 0xAC00, 0x3400][(next / 1200) as usize % 3];
            let letter = letter
                .filter(|_| next < 1200)
                .or(char::from_u32(kind + next % 6000));
            let end = if line { "\r\n" } else { "" };
            format!("{}{end}", letter.unwrap_or('?'))
        };
        let mut all: Vec<Letter> = Vec::new();
        for n in 0..24 {
            let said = fresh(n % 5 == 4);
            all.push(Letter {
                said,
                mine: false,
                cut: None,
                by: 0,
                gone: false,
            });
        }
        // Steps count from one; those past `done` are undone.
        let (mut done, mut made) = (0, 0);
        let text = |all: &[Letter], done: usize| -> String {
            let seen = all
                .iter()
                .filter(|l| !(l.gone || l.mine && l.by > done) && l.cut.is_none_or(|by| by > done));
            seen.map(|l| l.said.as_str()).collect()
        };
        let mut hand = Hand::on(&text(&all, 0));
        let mut lost = 0;
        for _ in 0..14 {
            let seen: Vec<usize> = (0..all.len())
                .filter(|at| {
                    let l = &all[*at];
                    !(l.gone || l.mine && l.by > done) && l.cut.is_none_or(|by| by > done)
                })
                .collect();
            let place = dice.roll(seen.len());
            let byte: usize = seen.iter().take(place).map(|at| all[*at].said.len()).sum();
            // What the person took away or took back stands after a letter put in its place.
            let at = seen.iter().take(place).next_back().map_or(0, |at| at + 1);
            match dice.roll(6) {
                0 | 1 => {
                    // What was undone is given up for good.
                    all.retain(|l| !(l.mine && l.by > done));
                    for l in &mut all {
                        l.cut = l.cut.filter(|by| *by <= done);
                    }
                    done += 1;
                    made = done;
                    let at = (0..=all.len()).find(|at| {
                        let head = all.iter().take(*at);
                        let shown = head.filter(|l| !l.gone && l.cut.is_none());
                        shown.count() == place
                    });
                    let at = at.ok_or("no place")?;
                    let mut put = String::new();
                    for n in 0..=dice.roll(3) {
                        let said = fresh(false);
                        put.push_str(&said);
                        all.insert(
                            at + n,
                            Letter {
                                said,
                                mine: true,
                                cut: None,
                                by: done,
                                gone: false,
                            },
                        );
                    }
                    hand.types(&[(byte, 0, &put)])?;
                }
                2 => {
                    all.retain(|l| !(l.mine && l.by > done));
                    for l in &mut all {
                        l.cut = l.cut.filter(|by| *by <= done);
                    }
                    let taken = all.iter_mut().filter(|l| !l.gone && l.cut.is_none());
                    let taken: Vec<_> = taken.skip(place).take(1 + dice.roll(3)).collect();
                    let len = taken.iter().map(|l| l.said.len()).sum();
                    if len == 0 {
                        continue;
                    }
                    done += 1;
                    made = done;
                    taken.into_iter().for_each(|l| l.cut = Some(done));
                    hand.types(&[(byte, len, "")])?;
                }
                3 => {
                    done -= usize::from(done > 0);
                    if lost == 0 {
                        hand.step(true)?;
                    }
                }
                4 => {
                    done += usize::from(done < made);
                    if lost == 0 {
                        hand.step(false)?;
                    }
                }
                _ => {
                    if dice.roll(2) == 0 {
                        for n in 0..=dice.roll(3) {
                            let said = fresh(n == 1);
                            all.insert(
                                at + n,
                                Letter {
                                    said,
                                    mine: false,
                                    cut: None,
                                    by: 0,
                                    gone: false,
                                },
                            );
                        }
                    } else {
                        for at in seen.iter().skip(place).take(1 + dice.roll(4)) {
                            all[*at].gone = true;
                        }
                    }
                    let held = |hand: &Hand| {
                        let steps = hand.undo.iter().chain(&hand.redo);
                        let put_back: usize = steps
                            .clone()
                            .flat_map(|step| &step.0)
                            .map(|swap| swap.there.len())
                            .sum();
                        (steps.count(), put_back)
                    };
                    let before = held(&hand);
                    let less = hand.elsewhere(&text(&all, done));
                    // A step that only takes less out than it did still leaves the right text.
                    let whole = held(&hand) == before;
                    assert!(whole || less > 0, "round {round} says nothing");
                    lost += usize::from(!whole);
                }
            }
            if lost > 0 {
                break;
            }
            assert_eq!(hand.text, text(&all, done), "round {round}");
        }
        let theirs = text(&all, 0);
        let left = hand.all(true)?;
        if lost == 0 {
            whole += 1;
            assert_eq!(left, theirs, "round {round}");
        } else {
            // A step given up leaves its own words; the other app's all stand, but for those it cut.
            let known = |l: &&Letter| !l.mine && !l.gone && l.cut.is_none();
            let mut rest = left;
            for l in all.iter().filter(known) {
                let at = rest
                    .find(&l.said)
                    .ok_or(format!("round {round} lost {}", l.said))?;
                rest = rest.get(at + l.said.len()..).unwrap_or_default();
            }
        }
    }
    assert!(whole > 200, "only {whole} rounds kept every step");
    Ok(())
}

/// Dies with the changes between two texts not leading from one to the other: a line put in beside
/// one like it was not told, and every later change landed in another place.
#[test]
fn the_changes_lead_to_the_text_whatever_lines_are_alike() -> TestResult {
    let mut dice = Dice(20_261_227);
    let lines = ["x é\n", "y\n", "{\n", "}\n", "\n", "日本\n", "z"];
    let mut text = |most| -> String {
        let len = dice.roll(most);
        (0..len)
            .filter_map(|_| lines.get(dice.roll(lines.len())))
            .copied()
            .collect()
    };
    for _ in 0..4_000 {
        let (old, new) = (text(9), text(12));
        let all = Splice::all_between(&old, &new);
        let last = all
            .iter()
            .try_fold(old.clone(), |text, one| one.apply(&text));
        assert_eq!(last.as_ref(), Some(&new), "{old:?}: {all:?}");
    }
    Ok(())
}

/// Dies with undo stuck, or leaving out a word a person deleted, after another app put some of the
/// words back or others like them: a deletion with a blank line in it, words of two carets, words
/// that stood in what the other app replaced, and a word that is a part of a longer one.
#[test]
fn a_deletion_beside_what_another_app_wrote_comes_back() -> TestResult {
    type Press = &'static [(usize, usize, &'static str)];
    let blank: &[Press] = &[&[(6, 12, "")], &[(0, 13, "")], &[(0, 1, "")]];
    let two: &[Press] = &[&[(5, 5, "")], &[(15, 1, "")], &[(8, 3, ""), (12, 3, "")]];
    let calls: &[Press] = &[&[(0, 6, ""), (12, 6, "")]];
    let apart: &[Press] = &[&[(0, 3, "")], &[(4, 1, "")]];
    let alike: &[Press] = &[&[(0, 2, ""), (4, 2, "")]];
    let three: &[Press] = &[&[(0, 2, ""), (4, 2, ""), (8, 2, "")]];
    let turned: &[Press] = &[&[(5, 1, "")], &[(1, 6, ""), (8, 2, "")]];
    let far: &[Press] = &[&[(20, 1, "")], &[(0, 3, "")], &[(4, 13, "")]];
    for (old, presses, theirs, undone) in [
        (
            "één\ntwé\nüdrei\n\n日本\n",
            blank,
            "NEW\néén\n日本\n",
            "NEW\néén\n日本\néén\ntwé\nüdrei\n\n日本\n",
        ),
        (
            "keep mine é\n甲\n丁\n",
            two,
            "keep é\n甲\n丁\n",
            "keep mine é\n甲\n丁\n",
        ),
        (
            "await f(1); await g(2);\n",
            calls,
            "await h(2);\n",
            "await hawait (2);\n",
        ),
        ("甲\n甲\n", apart, "4\n甲\n", "甲4\n甲\n"),
        ("x\nx\nx\n", alike, "x\nx\n", "x\nx\nx\n"),
        (
            "x\nx\nx\nx\nx\n",
            three,
            "x\nx\nx\nx\n",
            "x\nx\nx\nx\nx\nx\n",
        ),
        ("x 甲 é x ", turned, "x 甲 x ", "x 甲 é 甲 x "),
        (
            "甲甲\n乙甲\n甲甲\n",
            far,
            "甲甲\n乙甲\n甲",
            "甲甲\n乙甲\n甲甲乙甲\n甲甲\n",
        ),
        (
            "a = b + 1 + 1;\n",
            &[&[(5, 4, "")]],
            "a = c + 1 + d;\n",
            "a = c + 1 + d + 1;\n",
        ),
        (
            "log(log(x));\n",
            &[&[(0, 4, "")]],
            "dbg(log(y));\n",
            "log(dbg(log(y));\n",
        ),
        (
            "user.id = id;\n",
            &[&[(10, 2, "")]],
            "user.id = user_id;\n",
            "user.id = user_idid;\n",
        ),
        (
            "x e y\n",
            &[&[(2, 1, "")]],
            "x e\u{301} y\n",
            "x e\u{301}e y\n",
        ),
    ] {
        let mut hand = Hand::on(old);
        for press in presses {
            hand.types(press)?;
        }
        hand.elsewhere(theirs);
        assert_eq!(hand.all(true)?, undone);
        assert_eq!(hand.all(false)?, theirs);
    }
    Ok(())
}

/// Dies with words standing twice after a word or a line is written anew, the piece is taken back in
/// the review, and all is undone.
#[test]
fn a_piece_taken_back_is_not_doubled_by_undo() -> TestResult {
    for (old, new) in [("foo é", "bar"), ("return one(é);", "// 日本"), ("é", "e")] {
        for (before, after) in [("a\n", "\nend\n"), ("let ", " = 1;\n"), ("", "")] {
            let text = [before, old, after].concat();
            let letters = old.char_indices().rev();
            let letters = letters.map(|(at, c)| (before.len() + at, c.len_utf8(), ""));
            for deletes in [vec![(before.len(), old.len(), "")], letters.collect()] {
                let mut hand = Hand::on(&text);
                for press in deletes {
                    hand.types(&[press])?;
                }
                hand.types(&[(before.len(), 0, new)])?;
                hand.elsewhere(&text);
                assert_eq!(hand.all(true)?, text, "{old:?} and {new:?}");
                assert_eq!(hand.all(false)?, text);
            }
        }
    }
    Ok(())
}
