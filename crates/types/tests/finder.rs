//! [`Finder`], the side of search and replace every app shares: what it asks, which answers it
//! reads and what a press of Replace sends.

use std::error::Error;

use serde_json::json;
use yi_types::edits::{EditState, EditedFile, EditsAsk, EditsResult, FileEdits};
use yi_types::search::{
    Count, Finder, Query, SearchAfter, SearchFile, SearchHit, SearchRange, SearchResult, Tick,
    refusal,
};

type TestResult = Result<(), Box<dyn Error>>;

fn typed(query: &str, replace: Option<&str>) -> Query {
    Query {
        query: query.to_owned(),
        replace: replace.map(str::to_owned),
        ..Query::default()
    }
}

/// A file as it stood at `hash`, a match on each of `lines`.
fn file(path: &str, hash: &str, lines: &[usize]) -> SearchFile {
    let hit = |line: &usize| SearchHit {
        line: *line,
        at: line * 10,
        text: "naïve LIMIT".to_owned(),
        ranges: vec![SearchRange {
            at: line * 10 + 7,
            cut: 5,
            put: Some("CAP".to_owned()),
        }],
        cut: None,
    };
    SearchFile {
        path: path.to_owned(),
        hash: hash.to_owned(),
        unsaved: false,
        hits: lines.iter().map(hit).collect(),
    }
}

fn page(files: Vec<SearchFile>, next: Option<SearchAfter>) -> SearchResult {
    SearchResult {
        files,
        next,
        ..SearchResult::default()
    }
}

fn count(matches: usize, files: usize) -> Count {
    Count { matches, files }
}

/// Typed, asked and answered in one page.
fn found(files: Vec<SearchFile>) -> Result<Finder, Box<dyn Error>> {
    let mut finder = Finder::new("one".to_owned());
    assert!(finder.want(typed("LIMIT", Some("CAP"))));
    let (ask, _) = finder.ask("s").ok_or("a search")?;
    finder.answered(ask, Ok(page(files, None)));
    Ok(finder)
}

/// Dies with the answer to what was typed before drawn over the answer to what is typed now.
#[test]
fn an_answer_to_older_words_changes_nothing() -> TestResult {
    let mut finder = Finder::new("one".to_owned());
    finder.want(typed("L", None));
    let (old, _) = finder.ask("s").ok_or("a search")?;
    finder.want(typed("LIMIT", None));
    let (new, params) = finder.ask("s").ok_or("a newer search")?;
    assert_eq!((params.app.as_str(), params.after), ("one", None));
    let older = || Ok(page(vec![file("b.rs", "1", &[1, 2])], None));
    finder.answered(old, older());
    assert!(!finder.settled(), "the newer words are still out");
    finder.answered(new, Ok(page(vec![file("a.rs", "1", &[3])], None)));
    finder.answered(old, older());
    assert_eq!(finder.found(), count(1, 1));
    assert!(finder.settled());
    assert!(finder.ask("s").is_none(), "nothing more to ask");
    Ok(())
}

/// Dies with a later page replacing the ones before it, or a file cut by a page shown twice.
#[test]
fn pages_are_asked_until_there_are_no_more_and_joined() -> TestResult {
    let mut finder = Finder::new("one".to_owned());
    finder.want(typed("LIMIT", Some("CAP")));
    let (first, _) = finder.ask("s").ok_or("a search")?;
    let after = SearchAfter {
        path: "a.rs".to_owned(),
        line: 3,
        seen: 1,
        ..SearchAfter::default()
    };
    let half = page(vec![file("a.rs", "1", &[3])], Some(after.clone()));
    finder.answered(first, Ok(half));
    assert_eq!(finder.replaces(), None, "half an answer replaces nothing");
    let (next, params) = finder.ask("s").ok_or("the next page")?;
    assert_eq!(params.after, Some(after));
    assert!(finder.ask("s").is_none(), "one page is out at a time");
    let rest = vec![file("a.rs", "1", &[9]), file("b.rs", "2", &[1])];
    finder.answered(next, Ok(page(rest, None)));
    assert_eq!(finder.found(), count(3, 2));
    assert_eq!(finder.replaces(), Some(count(3, 2)));
    Ok(())
}

/// Dies with lines of a file as it was replaced in the file as it is.
#[test]
fn a_file_that_changed_between_pages_is_searched_again() -> TestResult {
    let mut finder = Finder::new("one".to_owned());
    finder.want(typed("LIMIT", Some("CAP")));
    let (first, _) = finder.ask("s").ok_or("a search")?;
    let after = Some(SearchAfter::default());
    finder.answered(first, Ok(page(vec![file("a.rs", "1", &[3])], after)));
    let (next, _) = finder.ask("s").ok_or("the next page")?;
    finder.answered(next, Ok(page(vec![file("a.rs", "2", &[9])], None)));
    assert_eq!(finder.replaces(), None);
    let (_, params) = finder.ask("s").ok_or("the search again")?;
    assert_eq!(params.after, None);
    Ok(())
}

/// Dies with a dropped line sent as kept, or a file with no line left still sent to be checked.
#[test]
fn a_replace_sends_the_lines_kept_and_the_files_they_are_in() -> TestResult {
    let mut finder = found(vec![file("a.rs", "1", &[3, 4]), file("b.rs", "2", &[1])])?;
    finder.toggle("a.rs", Some(4));
    finder.toggle("b.rs", None);
    let ticks: Vec<Tick> = finder.files().iter().map(|f| finder.tick(f)).collect();
    assert_eq!(ticks, [Tick::Some, Tick::None]);
    assert_eq!(finder.chosen(), count(1, 1));
    let sent = finder.replace("s").ok_or("a replace")?;
    let paths: Vec<_> = sent.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["a.rs"]);
    let EditsAsk::Apply { keep: Some(keep) } = sent.ask else {
        return Err("an apply that names what is kept".into());
    };
    assert_eq!(keep, ["a.rs:37"]);
    assert_eq!(finder.replace("s"), None, "one change is out at a time");
    finder.toggle("b.rs", None);
    assert_eq!(finder.chosen(), count(2, 2), "a file's tick puts it back");
    Ok(())
}

/// Dies with a second press of Replace making UPLOAD_UPLOAD_LIMIT of the lines just replaced.
#[test]
fn lines_just_replaced_are_not_replaced_again_until_they_are_searched_for() -> TestResult {
    let mut finder = found(vec![file("a.rs", "1", &[3])])?;
    finder.replace("s").ok_or("a replace")?;
    let back = FileEdits {
        path: "a.rs".to_owned(),
        hash: Some("2".to_owned()),
        edits: Vec::new(),
    };
    let made = EditedFile {
        path: "a.rs".to_owned(),
        state: EditState::Made,
        edits: 1,
        ..EditedFile::default()
    };
    finder.changed(Ok(EditsResult {
        files: vec![made],
        undo: vec![back],
        ..EditsResult::default()
    }));
    let said = finder.said().ok_or("what came of it")?;
    assert_eq!(said.text, "Replaced 1 in 1 file");
    let (ask, params) = finder.ask("s").ok_or("the search again")?;
    assert_eq!(params.query.replace, None, "the lines show as they are");
    finder.answered(ask, Ok(page(vec![file("a.rs", "2", &[3])], None)));
    assert!(finder.settled());
    assert_eq!(finder.replace("s"), None);
    assert!(finder.can_undo());
    finder.again();
    let (ask, params) = finder.ask("s").ok_or("the person's search")?;
    assert_eq!(params.query.replace.as_deref(), Some("CAP"));
    finder.answered(ask, Ok(page(vec![file("a.rs", "2", &[3])], None)));
    assert_eq!(finder.replaces(), Some(count(1, 1)));
    Ok(())
}

/// Dies with lines added to the chat as they read before a replace or a put back: the files say
/// something else by then.
#[test]
fn lines_from_before_a_change_are_not_picked_until_they_are_found_again() -> TestResult {
    let told = |state| {
        Ok(EditsResult {
            files: vec![stands("é.rs", state, "")],
            undo: vec![FileEdits::default()],
            ..EditsResult::default()
        })
    };
    let mut finder = found(vec![file("é.rs", "1", &[3, 4])])?;
    finder.replace("s").ok_or("a replace")?;
    for answer in [
        Some(told(EditState::Made)),
        Some(told(EditState::Moved)),
        None,
    ] {
        assert_eq!(finder.picked().count(), 0, "while it is made");
        match answer {
            Some(answer) => finder.changed(answer),
            None => finder.lost(),
        }
        assert_eq!((finder.found(), finder.picked().count()), (count(2, 1), 0));
        let (ask, _) = finder.ask("s").ok_or("the search again")?;
        assert_eq!(finder.picked().count(), 0, "while it is searched");
        finder.answered(ask, Ok(page(vec![file("é.rs", "2", &[3, 4])], None)));
        assert_eq!(finder.picked().count(), 2);
        finder.undo("s").ok_or("an undo")?;
    }
    let read = |hash| Ok(page(vec![file("é.rs", hash, &[3])], None));
    finder.want(typed("é", None));
    let (early, _) = finder.ask("s").ok_or("a search beside the undo")?;
    finder.changed(told(EditState::Made));
    finder.answered(early, read("2"));
    assert_eq!(finder.picked().count(), 0, "read before the put back");
    let (ask, _) = finder.ask("s").ok_or("the search it owes")?;
    assert_eq!(finder.picked().count(), 0);
    finder.answered(ask, read("3"));
    assert_eq!(finder.picked().count(), 1);
    finder.undo("s").ok_or("an undo")?;
    finder.want(typed("", None));
    finder.changed(told(EditState::Made));
    assert!(!finder.old(), "no line is there to be found again");
    Ok(())
}

fn stands(path: &str, state: EditState, why: &str) -> EditedFile {
    EditedFile {
        path: path.to_owned(),
        state,
        edits: 1,
        why: Some(why.to_owned()).filter(|why| !why.is_empty()),
        ..EditedFile::default()
    }
}

/// A replace made in each of `paths`, ready to be undone.
fn replaced(paths: &[String]) -> Result<Finder, Box<dyn Error>> {
    let files = paths.iter().map(|path| file(path, "1", &[3])).collect();
    let mut finder = found(files)?;
    finder.replace("s").ok_or("a replace")?;
    let back = |path: &String| FileEdits {
        path: path.clone(),
        hash: Some("2".to_owned()),
        edits: Vec::new(),
    };
    finder.changed(Ok(EditsResult {
        files: (paths.iter())
            .map(|path| stands(path, EditState::Made, ""))
            .collect(),
        undo: paths.iter().map(back).collect(),
        ..EditsResult::default()
    }));
    Ok(finder)
}

/// Dies with a change that a full disk stopped half way told as if only one file were missing.
#[test]
fn a_change_that_a_failed_write_stops_says_what_became_of_the_others() -> TestResult {
    let paths = ["a.rs", "é.rs", "z.rs"].map(str::to_owned);
    let files = paths.iter().map(|path| file(path, "1", &[3])).collect();
    let mut finder = found(files)?;
    finder.replace("s").ok_or("a replace")?;
    finder.changed(Ok(EditsResult {
        files: vec![
            stands("a.rs", EditState::Made, ""),
            stands("é.rs", EditState::Failed, "No space left on device"),
            stands("z.rs", EditState::Untouched, ""),
        ],
        undo: vec![FileEdits {
            path: "a.rs".to_owned(),
            hash: Some("2".to_owned()),
            edits: Vec::new(),
        }],
        ..EditsResult::default()
    }));
    let said = finder.said().ok_or("what came of it")?;
    assert_eq!(
        said.text,
        "Replaced 1 in 1 file: é.rs: No space left on device. The files after it are as they were. Undo puts back what was changed."
    );
    assert!(said.failed && finder.can_undo());
    Ok(())
}

/// Dies with one file that takes no edit in the way of every undo, or set aside and not named.
#[test]
fn an_undo_sets_aside_what_it_cannot_put_back_and_names_each() -> TestResult {
    let paths = ["a.rs", "b.rs", "é.rs", "d.rs"].map(str::to_owned);
    let mut finder = replaced(&paths)?;
    let mut press = |files: Vec<EditedFile>| -> Result<(Vec<String>, String), Box<dyn Error>> {
        let sent = finder.undo("s").ok_or("an undo")?;
        finder.changed(Ok(EditsResult {
            files,
            ..EditsResult::default()
        }));
        let said = finder.said().ok_or("what came of it")?.text.clone();
        Ok((sent.files.into_iter().map(|file| file.path).collect(), said))
    };
    let (sent, said) = press(vec![
        stands("a.rs", EditState::Untouched, ""),
        stands("b.rs", EditState::Refused, "Permission denied"),
        stands("é.rs", EditState::Moved, ""),
        stands("d.rs", EditState::Untouched, ""),
    ])?;
    assert_eq!(sent, paths);
    assert_eq!(
        said,
        "Nothing was put back: b.rs stays as it is (Permission denied); é.rs changed since and stays as it is. Undo again puts back the others."
    );
    let (sent, _) = press(vec![
        stands("a.rs", EditState::Failed, "the disk is full"),
        stands("d.rs", EditState::Untouched, ""),
    ])?;
    assert_eq!(sent, ["a.rs", "d.rs"]);
    let (sent, said) = press(vec![
        stands("d.rs", EditState::Made, ""),
        stands("a.rs", EditState::Made, ""),
    ])?;
    assert_eq!(sent, ["d.rs", "a.rs"], "one that failed never goes first");
    assert_eq!(said, "Put back 2 in 2 files");
    assert!(!finder.can_undo());
    for (count, ends) in [
        (10, "09.rs changed since and stays as it is"),
        (
            11,
            "; [… 10 of 11 files named (SAID_FILES 10); search again to see them all]",
        ),
    ] {
        let paths: Vec<String> = (0..count).map(|at| format!("{at:02}.rs")).collect();
        let mut finder = replaced(&paths)?;
        finder.undo("s").ok_or("an undo")?;
        let files = (paths.iter()).map(|path| stands(path, EditState::Moved, ""));
        finder.changed(Ok(EditsResult {
            files: files.collect(),
            ..EditsResult::default()
        }));
        let said = &finder.said().ok_or("what came of it")?.text;
        assert!(said.ends_with(ends), "{said}");
    }
    Ok(())
}

/// Dies with a file whose every line was put back left out whole once it changes, or with the
/// lines still to come of a file left out ticked.
#[test]
fn a_file_with_nothing_left_out_is_as_if_never_unticked() -> TestResult {
    for lines in [vec![Some(3), Some(3)], vec![None, Some(3), Some(4)]] {
        let mut finder = found(vec![file("a.rs", "1", &[3, 4])])?;
        lines.iter().for_each(|line| finder.toggle("a.rs", *line));
        assert_eq!(finder.chosen(), count(2, 1));
        finder.again();
        let (ask, _) = finder.ask("s").ok_or("a search")?;
        finder.answered(ask, Ok(page(vec![file("a.rs", "2", &[5, 6])], None)));
        assert_eq!(finder.chosen(), count(2, 1), "{lines:?}");
        assert!(!finder.changed_since("a.rs"));
    }
    let mut finder = Finder::new("one".to_owned());
    finder.want(typed("LIMIT", Some("CAP")));
    let (first, _) = finder.ask("s").ok_or("a search")?;
    let after = Some(SearchAfter::default());
    finder.answered(first, Ok(page(vec![file("a.rs", "1", &[3])], after)));
    finder.toggle("a.rs", None);
    finder.toggle("a.rs", Some(3));
    let (next, _) = finder.ask("s").ok_or("the next page")?;
    finder.answered(next, Ok(page(vec![file("a.rs", "1", &[9])], None)));
    assert_eq!(finder.chosen(), count(1, 1), "line 9 was left out unseen");
    Ok(())
}

/// Dies with ticks lost each time a letter of the replacement is typed, or kept for other words.
#[test]
fn a_dropped_line_outlives_a_new_replacement_and_no_other_change() -> TestResult {
    let mut finder = found(vec![file("a.rs", "1", &[3, 4])])?;
    finder.toggle("a.rs", Some(3));
    finder.want(typed("LIMIT", Some("CEILING")));
    assert!(!finder.keeps("a.rs", 3));
    finder.want(typed("LIMITS", Some("CEILING")));
    assert!(finder.keeps("a.rs", 3));
    Ok(())
}

/// Dies with a search hung for good after the connection dropped, or a replace sent twice.
#[test]
fn a_dropped_connection_asks_the_search_again_and_never_the_replace() -> TestResult {
    let mut finder = found(vec![file("a.rs", "1", &[3])])?;
    finder.replace("s").ok_or("a replace")?;
    finder.lost();
    assert!(finder.said().is_some_and(|said| said.failed));
    let (ask, _) = finder.ask("s").ok_or("the search again")?;
    finder.lost();
    assert!(finder.ask("s").is_some_and(|(newer, _)| newer != ask));
    Ok(())
}

/// Dies with a host older than the verb answering in protocol words.
#[test]
fn an_older_host_is_named_in_plain_words() {
    let old = json!({"code": -32601, "message": "method not found: _yi/search"});
    assert_eq!(
        refusal(&old),
        "This Yi is too old to search files. Update Yi there, then search again."
    );
    let pattern = json!({"code": -32602, "message": "Not a pattern: unclosed group"});
    assert_eq!(refusal(&pattern), "Not a pattern: unclosed group");
}
