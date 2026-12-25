//! The half of a file's timeline every app shares: what it asks, in what order, and what a person
//! is left looking at when the file moves under them.
use std::error::Error;

use yi_types::acp_method::AcpWhyAnswer;
use yi_types::draft::{Buffer, DraftAsk, DraftResult, GONE, hash};
use yi_types::history::{HistoryAsk, HistoryKind, HistoryResult, HistoryRow};
use yi_types::past::{Against, Past, line_before, who_wrote};

type TestResult = Result<(), Box<dyn Error>>;

fn row(id: &str, was: Option<&str>, now: Option<&str>) -> HistoryRow {
    let version = |text: &str| format!("git://{text}/日 本.rs");
    HistoryRow {
        id: id.to_owned(),
        kind: HistoryKind::Commit,
        title: format!("Change {id}"),
        was: was.map(version),
        now: now.map(version),
        ..HistoryRow::default()
    }
}

fn page(rows: &[&str], next: Option<&str>, total: u64) -> HistoryResult {
    let mut rows: Vec<HistoryRow> = rows.iter().map(|id| row(id, None, Some(id))).collect();
    let was: Vec<Option<String>> = rows.iter().skip(1).map(|row| row.now.clone()).collect();
    for (row, was) in rows.iter_mut().zip(was) {
        row.was = was;
    }
    HistoryResult {
        rows,
        next: next.map(str::to_owned),
        total,
        ..HistoryResult::default()
    }
}

fn list(after: Option<&str>) -> HistoryAsk {
    HistoryAsk::List {
        after: after.map(str::to_owned),
    }
}

/// Answers every ask with `lists` in turn and an empty patch, and returns what was asked.
fn settle(past: &mut Past, lists: &[HistoryResult]) -> Result<Vec<HistoryAsk>, Box<dyn Error>> {
    let (mut asked, mut lists) = (Vec::new(), lists.iter());
    while let Some(ask) = past.ask() {
        assert_eq!(past.ask(), None, "one ask is out at a time");
        let answer = match &ask {
            HistoryAsk::List { .. } => lists.next().ok_or("a list nobody expected")?.clone(),
            _ => HistoryResult::default(),
        };
        past.answered(Ok(answer))?;
        asked.push(ask);
    }
    Ok(asked)
}

/// Dies with the person moved off the row they read when a change lands on top, a page already
/// read thrown away, or the next page asked for twice or never.
#[test]
fn a_list_read_again_keeps_the_person_on_their_row_and_the_pages_read() -> TestResult {
    let mut past = Past::new("日 本.rs", None);
    settle(&mut past, &[page(&["d", "c"], Some("c"), 4)])?;
    past.step(true);
    past.step(true);
    let asked = settle(&mut past, &[page(&["b", "a"], None, 4)])?;
    assert_eq!(asked.first(), Some(&list(Some("c"))));
    assert_eq!(past.row().map(|row| row.id.as_str()), Some("b"));
    past.moved();
    settle(&mut past, &[page(&["e", "d"], Some("d"), 5)])?;
    let ids: Vec<&str> = past.rows().iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, ["e", "d", "c", "b", "a"]);
    assert_eq!(past.row().map(|row| row.id.as_str()), Some("b"));
    assert!(!past.goes_on(), "the pages below it were read");
    past.step(true);
    past.step(true);
    settle(&mut past, &[])?;
    past.step(true);
    assert_eq!(past.ask(), None, "nothing past the last page");
    Ok(())
}

/// Dies with a patch of one row shown under another, or a compare with the file kept after the
/// file moved.
#[test]
fn a_patch_is_shown_only_for_the_pair_it_was_asked_for() -> TestResult {
    let mut past = Past::new("日 本.rs", None);
    settle(&mut past, &[page(&["b", "a"], None, 2)])?;
    assert!(past.patch().is_some());
    past.step(true);
    assert_eq!(past.patch(), None);
    let asked = past.ask();
    past.step(false);
    past.answered(Ok(HistoryResult::default()))?;
    assert_eq!(past.patch(), None, "that was the older row's");
    let first = HistoryAsk::Compare {
        was: None,
        now: Some("git://a/日 本.rs".to_owned()),
    };
    assert_eq!(asked, Some(first));
    past.compare(Against::Now);
    let now = HistoryAsk::Compare {
        was: Some("git://b/日 本.rs".to_owned()),
        now: Some("local://日 本.rs".to_owned()),
    };
    assert_eq!(settle(&mut past, &[])?, std::slice::from_ref(&now));
    past.moved();
    let asked = settle(&mut past, &[page(&["b", "a"], None, 2)])?;
    assert_eq!(asked, [list(None), now]);
    Ok(())
}

/// Dies with a restore lost to a dropped connection, a deletion's row restoring nothing, or a
/// refusal taken for the text.
#[test]
fn a_restore_outlives_a_dropped_connection_and_a_deletion_gives_back_what_it_took() -> TestResult {
    let mut past = Past::new("日 本.rs", None);
    let mut told = page(&["b", "a"], None, 2);
    told.rows.insert(0, row("c", Some("b"), None));
    settle(&mut past, std::slice::from_ref(&told))?;
    assert_eq!(
        past.row().map(HistoryRow::back),
        Some("bring the file back")
    );
    assert!(!past.has_before());
    past.restore();
    let text = HistoryAsk::Text {
        version: "git://b/日 本.rs".to_owned(),
    };
    assert_eq!(past.ask().as_ref(), Some(&text));
    past.lost();
    assert_eq!(past.ask().as_ref(), Some(&text));
    let whole = HistoryResult {
        text: Some("日本\n".to_owned()),
        ..HistoryResult::default()
    };
    assert_eq!(past.answered(Ok(whole))?.as_deref(), Some("日本\n"));
    past.step(true);
    assert_eq!(
        past.row().map(HistoryRow::back),
        Some("restore this version")
    );
    past.restore_before();
    let older = HistoryAsk::Text {
        version: "git://a/日 本.rs".to_owned(),
    };
    assert_eq!(past.ask(), Some(older));
    assert_eq!(
        past.answered(Err("gone".to_owned())),
        Err("gone".to_owned())
    );
    Ok(())
}

/// Dies with a refused list asked for in a loop, or an empty one a blank pane.
#[test]
fn an_empty_or_refused_list_says_why_and_is_not_asked_for_again() -> TestResult {
    let mut past = Past::new("a", None);
    assert_eq!(past.instead(), Some("Reading what changed this file…"));
    settle(&mut past, &[page(&[], None, 0)])?;
    assert_eq!(
        past.instead(),
        Some("No change to this file is recorded yet")
    );
    let mut past = Past::new("a", None);
    assert_eq!(past.ask(), Some(list(None)));
    past.answered(Err("outside".to_owned()))?;
    assert_eq!(past.instead(), Some("outside"));
    past.moved();
    assert_eq!(past.ask(), None);
    Ok(())
}

/// Dies with "who wrote this line" leading to the newest row: blame's commit is a shorter name
/// than the row's.
#[test]
fn the_row_that_wrote_a_line_is_the_one_picked() -> TestResult {
    let mut past = Past::new("a", Some("aaaaaaaaaaaa".to_owned()));
    let whole = "a".repeat(40);
    settle(&mut past, &[page(&["d", &whole], None, 2)])?;
    assert_eq!(past.picked(), 1);
    Ok(())
}

/// Dies with a line asked about by the number the typed text gives it, or a typed line taken for
/// one that was there.
#[test]
fn a_typed_text_maps_its_lines_back_to_the_file() {
    let was = "use a;\n\nfn 日本() {\n    1\n}\n";
    let now = "// mine\nuse a;\n\nfn 日本() {\n    2\n}\n";
    let lines: Vec<Option<usize>> = (0..7).map(|at| line_before(was, now, at)).collect();
    let kept = [None, Some(0), Some(1), Some(2), None, Some(4), Some(5)];
    assert_eq!(lines, kept);
    assert_eq!(line_before(was, was, 3), Some(3));
    assert_eq!(line_before("a\nb\nc", "a\nc", 1), Some(2));
    assert_eq!(line_before(was, now, 99), None);
}

/// Dies with an uncommitted line credited to nobody, or a commit's row unreachable from its line.
#[test]
fn who_wrote_a_line_is_said_in_one_sentence() -> TestResult {
    let answer = |text: &str| serde_json::from_str::<AcpWhyAnswer>(text);
    let by = r#"{"line":3,"uncommitted":true,"by":{"id":"r1","kind":"step","at":1,"title":"edit a","was":null,"now":null,"turn":"Fix it"}}"#;
    let (said, id) = who_wrote(&answer(by)?);
    assert_eq!(
        (said.as_str(), id.as_deref()),
        ("edit a · Yi · Fix it", Some("r1"))
    );
    let (said, id) = who_wrote(&answer(r#"{"line":3,"uncommitted":true}"#)?);
    assert_eq!(said, "Changed outside Yi and not committed yet");
    assert_eq!(id, None);
    Ok(())
}

/// Dies with a deleted file that cannot be typed into to bring it back, or a file only shown for
/// another reason opened to typing.
#[test]
fn only_a_gone_file_is_brought_back_over_nothing() {
    let opened = |why: &str| {
        let mut buffer = Buffer::new();
        buffer.next("");
        let told = DraftResult {
            read_only: Some(why.to_owned()),
            ..DraftResult::default()
        };
        buffer.answered(Ok(told), "");
        buffer.bring_back();
        buffer
    };
    let mut buffer = opened(GONE);
    assert_eq!(buffer.read_only(), None);
    let ask = buffer.next("日本\n");
    assert!(
        matches!(&ask, Some(DraftAsk::Edit { base: None, was: Some(was), put, .. })
            if was.is_empty() && put == "日本\n"),
        "{ask:?}"
    );
    assert_eq!(opened("a picture").read_only(), Some("a picture"));

    // Deleted while it was open: the same text goes back too, over nothing.
    let mut buffer = Buffer::new();
    let held = |text: &str, why: Option<&str>| DraftResult {
        hash: hash(text.as_bytes()),
        text: Some(text.to_owned()),
        read_only: why.map(str::to_owned),
        ..DraftResult::default()
    };
    buffer.next("");
    buffer.answered(Ok(held("日本\n", None)), "");
    buffer.look();
    buffer.next("日本\n");
    buffer.answered(Ok(held("", Some(GONE))), "日本\n");
    assert!(buffer.bring_back());
    let ask = buffer.next("日本\n");
    assert!(
        matches!(&ask, Some(DraftAsk::Edit { cut: 0, put, over, .. })
            if put == "日本\n" && *over == hash(b"")),
        "{ask:?}"
    );
}

/// Dies with the person shown the newest change for the one that wrote their line, because that
/// one is past the first page, or left on it in silence once every page was read.
#[test]
fn a_row_past_the_first_page_is_read_on_to_and_a_missing_one_is_said() -> TestResult {
    let sought = "a".repeat(40);
    let mut past = Past::new("日 本.rs", Some("aaaaaaaaaaaa".to_owned()));
    let first = past.ask().ok_or("an ask")?;
    assert_eq!(first, list(None));
    past.answered(Ok(page(&["d", "c"], Some("c"), 4)))?;
    assert_eq!(past.instead(), Some("Looking for that change…"));
    let asked = settle(
        &mut past,
        &[page(&["b"], Some("b"), 4), page(&[&sought], None, 4)],
    )?;
    assert_eq!(asked.first(), Some(&list(Some("c"))));
    assert_eq!(asked.get(1), Some(&list(Some("b"))));
    assert_eq!(past.row().map(|row| row.id.as_str()), Some(&*sought));
    assert_eq!((past.instead(), past.notes("more").len()), (None, 0));

    let mut past = Past::new("日 本.rs", Some("gone".to_owned()));
    settle(
        &mut past,
        &[page(&["d", "c"], Some("c"), 3), page(&["b"], None, 3)],
    )?;
    let notes = past.notes("more");
    let note = notes.first().ok_or("a note")?;
    assert!(note.starts_with("[… 0 of 3 changes read"), "{note}");

    // A person who picks for themselves is not carried off by the next page.
    let mut past = Past::new("日 本.rs", Some("a".to_owned()));
    drop(past.ask());
    past.answered(Ok(page(&["d", "c"], Some("c"), 3)))?;
    past.pick(1);
    settle(&mut past, &[page(&["a"], None, 3)])?;
    assert_eq!(past.row().map(|row| row.id.as_str()), Some("c"));

    // A host that refuses the page is not asked for ever.
    let mut past = Past::new("日 本.rs", Some("a".to_owned()));
    drop(past.ask());
    past.answered(Ok(page(&["d", "c"], Some("c"), 3)))?;
    assert_eq!(past.ask(), Some(list(Some("c"))));
    past.answered(Err("no".to_owned()))?;
    settle(&mut past, &[])?;
    assert_eq!(
        past.notes("more").len(),
        2,
        "why, and that it was not found"
    );
    Ok(())
}
