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
