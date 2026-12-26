//! The editor's undo steps, moved through a change that was made elsewhere.

use rune::edit::Caret;
use rune::rune_json::{Value, json};
use rune::{Ime, TextEdit};
use yd_core::reduce::drafts::{Splice, Step, Swap, carry, follow};

/// The steps `named` in the history an editor writes out, the next one first, each as it was made;
/// none past one that does not read.
fn read(history: &Value, named: &str) -> Vec<Step> {
    let swap = |at: &Value, here: &Value, there: &Value| {
        Some(Swap {
            at: usize::try_from(at.as_u64()?).ok()?,
            here: here.as_str()?.to_owned(),
            there: there.as_str()?.to_owned(),
        })
    };
    let step = |step: &Value| match step.get("h") {
        Some(all) => {
            let all = all.as_array()?.iter();
            let all = all.map(|one| swap(one.index(0)?, one.index(1)?, one.index(2)?));
            all.collect::<Option<_>>().map(Step)
        }
        None => swap(step.get("at")?, step.get("r")?, step.get("i")?).map(|one| Step(vec![one])),
    };
    let steps = history.get(named).and_then(Value::as_array);
    let steps = steps.unwrap_or_default().iter().rev();
    steps.map_while(step).collect()
}

/// `steps`, the next one first and leading on from a text of `len` bytes, as such a history has
/// them; those of an undo are written as they were made. Each leaves the caret at its first swap.
fn write(steps: &[Step], undo: bool, mut len: usize) -> Vec<Value> {
    let caret = |at: usize, words: &str| {
        let at = at.saturating_add(words.len());
        json!({"a": at, "f": at, "m": [], "k": [], "s": []})
    };
    let step = |step: &Step| {
        let from = len;
        for Swap { here, there, .. } in &step.0 {
            len = len.saturating_add(there.len()).saturating_sub(here.len());
        }
        let (made, before, after) = match undo {
            true => (step.back(), len, from),
            false => (step.clone(), from, len),
        };
        let all = made.0.iter();
        let all: Vec<_> = all
            .map(|swap| json!([swap.at, swap.here.as_str(), swap.there.as_str()]))
            .collect();
        let first = made.0.first()?;
        let (from, to) = (caret(first.at, &first.here), caret(first.at, &first.there));
        Some(json!({"h": all, "bl": before, "al": after, "b": from, "a": to}))
    };
    let mut steps: Vec<_> = steps.iter().filter_map(step).collect();
    steps.reverse();
    steps
}

/// Makes `edit` hold `text`, which came from elsewhere, as no step of its own; a word being
/// composed goes on. Says how many of its steps no longer take back all they did.
pub(super) fn take_in(edit: &mut TextEdit, text: &str) -> usize {
    if edit.text == text {
        return 0;
    }
    let history = edit.history_json(usize::MAX, usize::MAX);
    settle(edit, text, history.as_ref())
}

/// [`take_in`] with the steps `history` tells of; one that does not read costs them all.
fn settle(edit: &mut TextEdit, text: &str, history: Option<&Value>) -> usize {
    let count = |edit: &TextEdit| edit.history_len().0.saturating_add(edit.history_len().1);
    let had = count(edit);
    let read = |named| history.map(|all| read(all, named)).unwrap_or_default();
    let mut back: Vec<_> = read("undo").iter().map(Step::back).collect();
    let mut again = read("redo");
    let less = carry(&mut back, &edit.text, text) + carry(&mut again, &edit.text, text);

    let all = Splice::all_between(&edit.text, text);
    let carets = edit.carets().into_iter().map(|caret| {
        let (from, to) = (caret.anchor.min(caret.focus), caret.anchor.max(caret.focus));
        let (from, to) = follow(&all, from, to);
        match caret.anchor <= caret.focus {
            true => Caret::selection(from, to),
            false => Caret::selection(to, from),
        }
    });
    let mut carets: Vec<_> = carets.collect();
    text.clone_into(&mut edit.text);
    let undo = write(&back, true, text.len());
    let redo = write(&again, false, text.len());
    let moved = json!({"v": 2, "d": text, "undo": undo, "redo": redo});
    let mut composed = None;
    if had > 0 && !edit.restore_history_json(&moved) {
        // The one way to be rid of steps that are none of this text's.
        let composing = edit.preedit().map(|(word, at)| (word.to_owned(), at));
        let clauses = edit.preedit_clauses();
        edit.replace_text(text);
        composed = composing.map(|(word, at)| Ime::Preedit(word, at, clauses));
    }
    let rest = carets.split_off(1.min(carets.len()));
    if let Some(first) = carets.pop() {
        edit.set_carets(first, rest);
    }
    if let Some(word) = composed {
        edit.ime(&word);
    }
    less.max(had.saturating_sub(count(edit)))
}

#[cfg(test)]
mod tests {
    use rune::edit::Clause;
    use rune::{Key, KeyEvent};

    use super::*;

    fn typed(edit: &mut TextEdit, words: &str) {
        for c in words.chars() {
            let key = Key::Text(c.to_string());
            edit.key(&KeyEvent::from(key), None);
        }
    }

    /// Dies with a block pasted over another holding the lines it left alone, or with a word being
    /// composed lost as the last step goes.
    #[test]
    fn a_pasted_block_is_what_it_changed_and_a_word_being_composed_goes_on() {
        let mut edit = TextEdit::new("fn a() {\n  x = 1\n  y = 2\n  z = 3\n}\n");
        edit.set_selection(9, 33);
        edit.paste("  x = 10\n  y = 2\n  z = 30\n");
        let theirs = "fn a() {\n  x = 10\n  y = 200\n  // 漢\n  z = 30\n}\n";
        assert_eq!(take_in(&mut edit, theirs), 0);
        edit.undo();
        let undone = "fn a() {\n  x = 1\n  y = 200\n  // 漢\n  z = 3\n}\n";
        assert_eq!(edit.text, undone);

        let mut edit = TextEdit::new("one\n");
        edit.set_caret(3);
        typed(&mut edit, "Q");
        let clause = Clause::new(0..6);
        edit.ime(&Ime::Preedit(
            "にほ".to_owned(),
            Some((3, 6)),
            vec![clause.clone()],
        ));
        assert_eq!(take_in(&mut edit, "new\none\n"), 1);
        assert_eq!(edit.history_len(), (0, 0));
        assert_eq!(edit.preedit(), Some(("にほ", Some((3, 6)))));
        assert_eq!(edit.preedit_clauses(), [clause]);
        edit.ime(&Ime::Commit("日本".to_owned()));
        assert_eq!(edit.text, "new\none日本\n");
    }

    /// Dies with every step lost as another app puts the file back whole after words were deleted
    /// from two carets, or puts back some of the lines of a deletion with an empty one among them.
    #[test]
    fn steps_outlive_words_another_app_put_back() {
        let lines = "één\ntwé\nüdrei\n\n日本\n";
        let blank: &[&[(usize, usize)]] = &[&[(6, 18)], &[(0, 13)], &[(0, 1)]];
        let two: &[&[(usize, usize)]] = &[&[(5, 10)], &[(15, 16)], &[(8, 11), (12, 15)]];
        for (old, cuts, theirs, back) in [
            (lines, blank, "NEW\néén\n日本\n", "twé\nüdrei\n"),
            (
                "keep mine é\n甲\n丁\n",
                two,
                "keep é\n甲\n丁\n",
                "keep mine é\n",
            ),
        ] {
            let mut edit = TextEdit::new(old);
            for cut in cuts {
                let mut carets = cut.iter().map(|(from, to)| Caret::selection(*from, *to));
                let first = carets.next().unwrap_or(Caret::caret(0));
                edit.set_carets(first, carets.collect::<Vec<_>>());
                edit.insert("");
            }
            take_in(&mut edit, theirs);
            assert!(edit.history_len().0 > 0, "{old:?}");
            while edit.history_len().0 > 0 {
                edit.undo();
            }
            assert!(edit.text.contains(back), "{:?}", edit.text);
            while edit.history_len().1 > 0 {
                edit.redo();
            }
            assert_eq!(edit.text, theirs);
        }
    }

    /// Dies with a history of a shape this does not know costing text, a caret or a selection, or
    /// left behind as steps that no longer fit.
    #[test]
    fn a_history_that_does_not_read_is_forgotten_and_nothing_else() {
        let shapes = [
            json!({}),
            json!({"v": 3, "undo": "none", "redo": 7}),
            json!({"undo": [{"at": "4", "r": "", "i": "Q"}], "redo": []}),
            json!({"undo": [{"h": [[4, "", "Q", 1], [2]]}], "redo": [{}]}),
            json!({"undo": [{"at": 4_000, "r": "", "i": "Q"}], "redo": []}),
            json!({"undo": [{"at": 1, "r": "", "i": "本"}], "redo": []}),
        ];
        for shape in shapes {
            let mut edit = TextEdit::new("日本 one two\n");
            edit.set_caret(7);
            typed(&mut edit, "Q");
            edit.set_carets(Caret::selection(11, 8), [Caret::caret(15)]);
            let lost = settle(&mut edit, "é\n日本 Qone two\n", Some(&shape));
            assert_eq!(edit.text, "é\n日本 Qone two\n", "{shape}");
            let carets = [Caret::selection(14, 11), Caret::caret(18)];
            assert_eq!(edit.carets(), carets, "{shape}");
            assert_eq!((lost, edit.history_len()), (1, (0, 0)), "{shape}");
            edit.undo();
            assert_eq!(edit.text, "é\n日本 Qone two\n", "{shape}");
        }
        // The ones before a step that does not read led on from it, so they go with it.
        let mut edit = TextEdit::new("本 one\n");
        for (at, word) in [(0, "日"), (7, "Q")] {
            edit.set_caret(at);
            typed(&mut edit, word);
        }
        let (old, new) = (
            json!({"at": 0, "r": "", "i": "日"}),
            json!({"at": 7, "r": "", "i": "Q"}),
        );
        let half = json!({"undo": [old, {}, new], "redo": []});
        settle(&mut edit, "é日本 Qone\n", Some(&half));
        assert_eq!(edit.history_len(), (1, 0));
        edit.undo();
        assert_eq!(edit.text, "é日本 one\n");
    }

    /// Dies with words selected here, or a caret, on other letters once a change came in at either
    /// side of them.
    #[test]
    fn carets_and_selections_stay_on_their_letters() {
        let mut edit = TextEdit::new("one two three\n");
        typed(&mut edit, "Q");
        edit.set_carets(Caret::selection(4, 7), [Caret::selection(13, 8)]);
        let picked = |edit: &TextEdit| {
            let carets = edit.carets().into_iter();
            let words = carets.map(|at| at.anchor.min(at.focus)..at.anchor.max(at.focus));
            words
                .map(|at| edit.text.get(at).unwrap_or("?").to_owned())
                .collect::<Vec<_>>()
        };
        let before = picked(&edit);
        assert_eq!(before, ["two", "three"]);
        for theirs in [
            "🦀\none two three\nQ",
            "🦀\none étwo three\nQ",
            "🦀\none étwoé three\nQ",
            "🦀\none étwoé éthree\nQ",
            "🦀\none étwoé éthreeé\nQ",
        ] {
            assert_eq!(take_in(&mut edit, theirs), 0);
            assert_eq!(picked(&edit), before, "{theirs}");
        }
        let last = edit.carets().pop().map(|at| at.anchor > at.focus);
        assert_eq!(last, Some(true), "still from its end to its start");
    }

    /// Dies with a change made elsewhere holding the window up, however much was typed, or with a
    /// step the editor keeps lost to it.
    #[test]
    fn a_long_history_moves_quickly_and_whole() {
        let old: String = (0..10_000)
            .map(|n| format!("let line_{n} = {n};\n"))
            .collect();
        // The editor keeps 128 steps; one more and its oldest is gone before any change comes.
        for typed_here in [128, 129] {
            let mut edit = TextEdit::new(old.clone());
            for n in 0..typed_here {
                let line = edit.line_range(n * 7);
                edit.set_caret(line.start);
                typed(&mut edit, "Q");
            }
            assert_eq!(edit.history_len(), (128, 0));
            let mut best = std::time::Duration::MAX;
            for _ in 0..5 {
                let theirs = format!("// one more\n{}", edit.text);
                let began = std::time::Instant::now();
                assert_eq!(take_in(&mut edit, &theirs), 0);
                best = best.min(began.elapsed());
            }
            assert_eq!(edit.history_len(), (128, 0));
            assert!(best.as_millis() < 400, "{best:?}");
        }
    }
}
