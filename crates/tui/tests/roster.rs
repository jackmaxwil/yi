//! Every live child as one block: one child a plain row, more a framed table.
use std::error::Error;

use unicode_width::UnicodeWidthStr;
use yi_tui::cell::{TaskCell, TaskStatus};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::roster::{self, Child, REPLY_HINT};
use yi_types::subagent::{ChildActivity, ChildFlag};

use crate::common::{flat, recorded_answer};

type TestResult = Result<(), Box<dyn Error>>;

fn working(name: &str) -> TaskCell {
    TaskCell {
        child_id: name.to_owned(),
        description: name.to_owned(),
        status: TaskStatus::Running,
        last_tool: Some("read src/lib.rs".to_owned()),
        toolcalls: 2,
        tokens: 1500,
        elapsed_ms: 3000,
        error: None,
        spawn: None,
        answer: None,
        activity: ChildActivity::Executing,
        flag: None,
        outcome: None,
        cost: None,
    }
}

fn asks(name: &str, question: &str) -> TaskCell {
    let note = format!("asks {name}-1: {question}");
    TaskCell {
        flag: Some(ChildFlag::NeedsYou { note }),
        ..working(name)
    }
}

fn stuck(name: &str) -> TaskCell {
    let note = "idle 312s".to_owned();
    TaskCell {
        flag: Some(ChildFlag::Stuck { note }),
        ..working(name)
    }
}

fn failed(name: &str, error: &str) -> TaskCell {
    TaskCell {
        status: TaskStatus::Failed,
        error: Some(error.to_owned()),
        ..working(name)
    }
}

fn starting(name: &str) -> TaskCell {
    TaskCell {
        last_tool: None,
        toolcalls: 0,
        tokens: 0,
        ..working(name)
    }
}

fn done(name: &str, answer: &str) -> TaskCell {
    let mut cell = TaskCell {
        status: TaskStatus::Done,
        ..working(name)
    };
    cell.keep_answer(answer);
    cell
}

/// The block for `cells` in spawn order, each row as the screen would show it, padding kept.
fn drawn(cells: &[TaskCell], width: usize) -> Vec<String> {
    let children: Vec<Child<'_>> = cells
        .iter()
        .map(|cell| Child {
            cell,
            elapsed_ms: cell.elapsed_ms,
            leaves_in: None,
            held: false,
        })
        .collect();
    let theme = Theme::new(ColorTier::TrueColor, true);
    flat(&roster::lines(&children, width, &theme))
}

/// A framed row's cells between its borders, trimmed: mark, name, state, now, time.
fn cells(row: &str) -> Vec<&str> {
    let inner = row.trim().trim_start_matches('│').trim_end_matches('│');
    inner.split('│').map(str::trim).collect()
}

/// The rows that name a child: framed, five cells, a mark in the first.
fn child_rows(rows: &[String]) -> Vec<Vec<&str>> {
    let framed = rows.iter().filter(|row| row.trim_start().starts_with('│'));
    let framed = framed.map(|row| cells(row));
    framed
        .filter(|cells| cells.len() == 5 && cells.first().is_some_and(|mark| !mark.is_empty()))
        .collect()
}

fn column<'a>(rows: &[Vec<&'a str>], at: usize) -> Vec<&'a str> {
    let cell = |row: &Vec<&'a str>| row.get(at).copied().unwrap_or_default();
    rows.iter().map(cell).collect()
}

fn width_of(row: &str) -> usize {
    UnicodeWidthStr::width(row)
}

/// How many framed rows there are when each is as wide as the top border and fits `width`.
fn framed_alike(rows: &[String], width: usize) -> Option<usize> {
    let boxed = |row: &&String| row.trim_start().starts_with(['┌', '├', '│', '└']);
    let widths: Vec<usize> = rows.iter().filter(boxed).map(|row| width_of(row)).collect();
    let top = widths.first().copied()?;
    let alike = top <= width && widths.iter().all(|w| *w == top);
    alike.then_some(widths.len())
}

/// Dies with a lone child drawn as a table: five rows of frame and header round one row of news.
#[test]
fn one_child_is_a_single_row_with_no_frame_and_no_headline() {
    let rows = drawn(&[working("guardrail-scout")], 112);
    let said: Vec<Vec<&str>> = (rows.iter().map(|row| row.split_whitespace().collect())).collect();
    let row = ["◐", "Guardrail", "scout", "Read", "src/lib.rs", "3s"];
    assert_eq!(said, [vec![], row.to_vec(), vec![]], "{rows:#?}");
    assert_eq!(drawn(&[], 112), Vec::<String>::new(), "no child, no block");
}

/// Dies with a table whose borders do not meet: a header, a rule or a row a column off the rest.
#[test]
fn two_children_get_a_headline_a_header_and_a_frame_of_one_width() -> TestResult {
    let rows = drawn(&[working("reader"), done("writer", "wrote notes.md")], 112);
    let [_, headline, top, header, under, first, second, bottom, _] = rows.as_slice() else {
        return Err(
            format!("headline, frame top, header, rule, two rows, bottom: {rows:#?}").into(),
        );
    };
    let said: Vec<&str> = headline.split_whitespace().collect();
    assert_eq!(
        said,
        ["2", "Agents", "Working", "1", "·", "Done", "1", "3s"],
        "{headline:?}"
    );
    assert_eq!(cells(header), ["", "Name", "State", "Now", "Time"]);
    assert_eq!(cells(first), ["◐", "Reader", "", "Read src/lib.rs", "3s"]);
    assert_eq!(
        cells(second),
        ["●", "Writer", "Done", "wrote notes.md", "3s"]
    );
    for (rule, ends) in [(top, ('┌', '┐')), (under, ('├', '┤')), (bottom, ('└', '┘'))] {
        let rule = rule.trim();
        assert!(
            rule.starts_with(ends.0) && rule.ends_with(ends.1),
            "{rule:?}"
        );
    }
    assert_eq!(
        framed_alike(&rows, 112),
        Some(6),
        "every framed row is as wide as the frame: {rows:#?}"
    );
    Ok(())
}

/// Dies with a landed table headed `Now` over what its children said as they ended, or a live
/// one headed `Result` over a child still at work.
#[test]
fn the_fourth_column_reads_result_once_every_child_has_ended() -> TestResult {
    let header = |rows: &[String]| -> Result<Vec<String>, String> {
        let header = rows.iter().map(|row| cells(row));
        let header = header.into_iter().find(|row| row.get(1) == Some(&"Name"));
        let header = header.ok_or(format!("no header row: {rows:#?}"))?;
        Ok(header.into_iter().map(str::to_owned).collect())
    };
    let ended = [
        done("writer", "wrote notes.md"),
        failed("reader", "provider error: 429"),
    ];
    let landed = drawn(&ended, 112);
    assert_eq!(header(&landed)?, ["", "Name", "State", "Result", "Time"]);
    for running in [working("scout"), asks("scout", "Which file name?")] {
        let mut family = ended.to_vec();
        family.push(running);
        let live = drawn(&family, 112);
        assert_eq!(header(&live)?, ["", "Name", "State", "Now", "Time"]);
    }
    Ok(())
}

/// Dies with a block that runs into its neighbours, or stands two rows off them.
#[test]
fn the_block_leads_and_trails_one_blank_row() {
    for cells in [
        vec![working("reader")],
        vec![working("reader"), asks("writer", "Which file name?")],
    ] {
        let rows = drawn(&cells, 112);
        let blank: Vec<usize> = (rows.iter().enumerate())
            .filter(|(_, row)| row.trim().is_empty())
            .map(|(at, _)| at)
            .collect();
        assert_eq!(blank, [0, rows.len() - 1], "{rows:#?}");
    }
}

/// Dies with a child that asks sitting under five that are only working: the table lists what
/// needs the reader first, and children of one standing keep the order they were spawned in.
#[test]
fn rows_are_ordered_by_need_then_by_spawn_order() {
    let spawned = [
        done("done-one", "wrote notes.md"),
        working("working-one"),
        starting("starting-one"),
        stuck("stuck-one"),
        failed("failed-one", "provider error: 429"),
        asks("asking-one", "Which file name?"),
        working("working-two"),
        asks("asking-two", "Which branch?"),
    ];
    let rows = drawn(&spawned, 112);
    let table = child_rows(&rows);
    assert_eq!(
        column(&table, 1),
        [
            "Asking one",
            "Asking two",
            "Failed one",
            "Stuck one",
            "Working one",
            "Working two",
            "Starting one",
            "Done one"
        ],
        "{rows:#?}"
    );
    assert_eq!(
        column(&table, 2),
        [
            "Asks you", "Asks you", "Failed", "Stuck", "", "", "Starting", "Done"
        ],
        "a child that is simply working has no state word: {rows:#?}"
    );
}

/// Dies with a Now cell that says the wrong thing for a child's standing: an error where the
/// question belongs, a whole traceback where its first line does.
#[test]
fn the_now_cell_says_what_each_child_is_on() {
    let writing = TaskCell {
        last_tool: None,
        activity: ChildActivity::Writing,
        ..working("writing-one")
    };
    let spawned = [
        asks("asking-one", "Which file name?"),
        failed(
            "failed-one",
            "provider error: 429\nTraceback (most recent call last):",
        ),
        stuck("stuck-one"),
        working("working-one"),
        writing,
        starting("starting-one"),
        done("done-one", "wrote notes.md\n\nand ran the tests"),
    ];
    let rows = drawn(&spawned, 112);
    assert_eq!(
        column(&child_rows(&rows), 3),
        [
            "Which file name?",
            "provider error: 429",
            "Idle 312s",
            "Read src/lib.rs",
            "Writing",
            "",
            "wrote notes.md"
        ],
        "{rows:#?}"
    );
}

fn fleet(loud: usize, calm: usize) -> Vec<TaskCell> {
    let calm = (1..=calm).map(|n| working(&format!("working-{n}")));
    let loud = (1..=loud).map(|n| asks(&format!("asking-{n}"), "Which file name?"));
    calm.chain(loud).collect()
}

/// The dots a block draws and the count its `N more` cell gives, read off the rows under the
/// table's inner rule.
fn dots(rows: &[String]) -> (usize, Option<usize>) {
    let wide = rows.iter().filter(|row| row.trim_start().starts_with('│'));
    let wide: Vec<Vec<&str>> = wide
        .map(|row| cells(row))
        .filter(|c| c.len() == 3)
        .collect();
    let marks = column(&wide, 1).join("");
    let more = column(&wide, 2).into_iter().find(|cell| !cell.is_empty());
    let more = more.and_then(|cell| cell.strip_suffix(" more")?.parse().ok());
    (marks.chars().filter(|c| !c.is_whitespace()).count(), more)
}

/// Dies with a ninth child pushing the composer off a short screen, or with dots that hide a
/// child the count does not own up to. Eight still get a row each; nine do not.
#[test]
fn past_eight_children_the_calm_ones_become_dots_and_the_count_is_exact() {
    let eight = drawn(&fleet(1, 7), 112);
    assert_eq!(child_rows(&eight).len(), 8, "{eight:#?}");
    assert_eq!(dots(&eight), (0, None), "eight is no crowd: {eight:#?}");

    let mut nine = fleet(1, 4);
    nine.push(failed("failed-one", "provider error: 429"));
    nine.push(starting("starting-one"));
    nine.push(done("done-one", "wrote notes.md"));
    nine.push(done("done-two", "wrote hello.txt"));
    let rows = drawn(&nine, 112);
    assert_eq!(
        column(&child_rows(&rows), 1),
        [
            "Asking 1",
            "Failed one",
            "Working 1",
            "Working 2",
            "Working 3"
        ],
        "the loud ones and the first three at work: {rows:#?}"
    );
    assert_eq!(dots(&rows), (4, Some(4)), "{rows:#?}");
    let marks = rows.iter().find(|row| row.contains("4 more"));
    assert_eq!(
        marks.map(|row| cells(row)),
        Some(vec!["", "◐○●●", "4 more"]),
        "the rest keep the table's order: {rows:#?}"
    );
}

/// Dies with a child lost between the rows and the dots when a fleet is as wide as the host
/// allows: 128 children, every one counted once, at a wide and at a narrow screen.
#[test]
fn a_hundred_and_twenty_eight_children_are_each_counted_once() {
    for width in [112, 70] {
        let rows = drawn(&fleet(2, 126), width);
        let headline: Vec<&str> = (rows.get(1).iter())
            .flat_map(|row| row.split_whitespace())
            .collect();
        assert_eq!(headline.get(..2), Some(["128", "Agents"].as_slice()));
        let named = child_rows(&rows).len();
        let (marks, more) = dots(&rows);
        assert_eq!(
            (named, marks, more),
            (5, 123, Some(123)),
            "at {width}: {rows:#?}"
        );
        assert!(
            framed_alike(&rows, width).is_some(),
            "at {width} the dots stay inside the frame: {rows:#?}"
        );
    }
}

const NOW_AT_70: usize = 16;

/// The Now cells of the one child that asks, at 70 columns, where the column is 16 wide.
fn question_rows(question: &str) -> Result<Vec<String>, String> {
    let rows = drawn(&[asks("writer", question), working("reader")], 70);
    let framed: Vec<Vec<&str>> = (rows.iter())
        .filter(|row| row.trim_start().starts_with('│'))
        .map(|row| cells(row))
        .collect();
    let from = framed.iter().position(|c| c.get(1) == Some(&"Writer"));
    let to = framed.iter().position(|c| c.get(1) == Some(&"Reader"));
    let (Some(from), Some(to)) = (from, to) else {
        return Err(format!("no rows for the two children: {rows:#?}"));
    };
    let own = framed.get(from..to).unwrap_or_default();
    let stray = own.iter().skip(1).any(|c| {
        c.iter()
            .enumerate()
            .any(|(at, cell)| at != 3 && !cell.is_empty())
    });
    if stray || framed_alike(&rows, 70).is_none() {
        return Err(format!("the question left its column: {rows:#?}"));
    }
    Ok(column(own, 3).into_iter().map(str::to_owned).collect())
}

/// Dies with a question the reader cannot read: clipped to one row, spilled across the Time
/// column, or pushing every row under it off the screen. Three rows hold it whole; a fourth is cut.
#[test]
fn a_long_question_wraps_inside_its_column_and_is_cut_at_three_rows() -> TestResult {
    assert_eq!(question_rows("Which file name?")?, ["Which file name?"]);
    let three = "alpha beta gamma delta zeta kappa sigma omega tau";
    assert_eq!(
        question_rows(three)?,
        ["alpha beta gamma", "delta zeta kappa", "sigma omega tau"],
        "three rows are the limit, and are shown whole"
    );
    let four = question_rows(&format!("{three} upsilon and then some more words"))?;
    assert_eq!(
        four,
        ["alpha beta gamma", "delta zeta kappa", "sigma omega tau…"],
        "a fourth row is cut, and the cut is marked"
    );
    assert!(
        four.iter().all(|row| width_of(row) <= NOW_AT_70),
        "{four:?}"
    );
    Ok(())
}

/// Dies with every finished child's row reading its report's title, `Summary` or the task's own
/// name back, where the first thing the child found belongs.
#[test]
fn a_finished_childs_row_shows_the_prose_under_a_markdown_heading() -> TestResult {
    let report = recorded_answer()?;
    let mut lines = report.lines().map(str::trim).filter(|l| !l.is_empty());
    let heading = lines.next().ok_or("an empty report")?;
    let prose = lines.next().ok_or("a report of one line")?;
    assert!(
        heading.starts_with("# ") && !prose.starts_with('#'),
        "the fixture's shape moved"
    );
    let prose = prose.replace("**", "").replace('`', "");
    let said = |answer: &str| -> Result<String, String> {
        let rows = drawn(&[done("scout", answer), working("reader")], 112);
        let table = child_rows(&rows);
        let scout = table.iter().find(|c| c.get(1) == Some(&"Scout"));
        let now = scout.and_then(|c| c.get(3)).copied();
        now.map(str::to_owned).ok_or(format!("no row: {rows:#?}"))
    };
    let now = said(&report)?;
    let shown = now.trim_end_matches('…');
    assert!(
        shown.len() > 20 && shown.len() < prose.len() && prose.starts_with(shown),
        "{now:?} is not the cut head of {prose:?}"
    );
    assert_eq!(
        said("# Summary")?,
        "Summary",
        "a heading alone is all there is"
    );
    assert_eq!(said("")?, "", "nothing said, nothing shown");
    Ok(())
}

/// Dies with a row reading the middle of a report: a kept tail starts wherever the cap fell.
/// The head is kept, whole at the cap, and one byte past it is cut on a character.
#[test]
fn a_kept_answer_is_the_head_of_the_report_cut_at_the_cap_on_a_character() -> TestResult {
    const CAP: usize = 1024;
    let report = recorded_answer()?;
    let ascii: String = (report.chars().filter(char::is_ascii))
        .take(CAP + 1)
        .collect();
    let kept = |text: &str| done("scout", text).answer.unwrap_or_default();
    let at_cap = ascii
        .get(..CAP)
        .ok_or("the recorded report is under the cap")?;
    assert_eq!(kept(at_cap), at_cap, "at the cap nothing is cut");
    assert_eq!(kept(&ascii), at_cap, "one byte past it, the head stays");
    let euros = format!("é{}", "€".repeat(400));
    let cut = kept(&euros);
    assert!(euros.starts_with(&cut), "the head, on a character");
    assert_eq!(
        cut.len(),
        1022,
        "340 three-byte characters after the two-byte one"
    );
    Ok(())
}

/// Dies with the hint under a table nobody asked in, or missing under the one question on
/// screen: the row says how to answer, so it shows exactly when there is something to answer.
#[test]
fn the_reply_hint_follows_the_block_only_when_a_child_asks() -> TestResult {
    let hinted = |cells: &[TaskCell]| -> Vec<usize> {
        let rows = drawn(cells, 112);
        let at = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.trim() == REPLY_HINT);
        at.map(|(at, _)| rows.len() - at).collect()
    };
    let quiet = [
        working("reader"),
        stuck("stuck-one"),
        failed("failed-one", "provider error: 429"),
        done("done-one", "wrote notes.md"),
    ];
    assert_eq!(hinted(&quiet), Vec::<usize>::new(), "nobody asks");
    let asking = asks("writer", "Which file name?");
    assert_eq!(
        hinted(std::slice::from_ref(&asking)),
        [2],
        "one child, asking"
    );
    let mut table = quiet.to_vec();
    table.push(asking);
    table.push(asks("planner", "Which branch?"));
    assert_eq!(
        hinted(&table),
        [2],
        "one hint, last before the closing blank"
    );
    Ok(())
}

/// Dies with a row that wraps onto the next, or a panic, when a name or an error is not ASCII:
/// a byte index is not a character index, and a wide character is two columns.
#[test]
fn no_row_is_wider_than_the_screen_with_names_and_errors_that_are_not_ascii() {
    let spawned = [
        failed(
            "lecteur-de-données-naïve-café-résumé",
            "erreur: «données» introuvables — réessayez plus tard, s’il vous plaît €€€€€€€€€€€€",
        ),
        asks(
            "日本語のサブエージェントの名前がとても長い場合",
            "どのファイル名にしますか？ notes.md と hello.txt のどちらが良いですか？ ご指示ください",
        ),
        TaskCell {
            last_tool: Some("read crates/tui/src/日本語/café/naïve/résumé/données.rs".to_owned()),
            ..working("écrivain")
        },
        done(
            "校正",
            "# 概要\n\n結果は良好です。すべてのテストが通りました。詳細は以下の通りです。",
        ),
    ];
    for count in [1, spawned.len()] {
        let shown = spawned.get(..count).unwrap_or_default();
        for width in [112, 70] {
            let rows = drawn(shown, width);
            let wide: Vec<&String> = rows.iter().filter(|row| width_of(row) > width).collect();
            assert!(wide.is_empty(), "{count} at {width}: {wide:#?}");
        }
        // Every width the table fits, headline aside: it holds no name and no error.
        for width in 53..=112 {
            let rows = drawn(shown, width);
            let table = rows.iter().filter(|row| !row.contains(" Agents "));
            let wide: Vec<&String> = table.filter(|row| width_of(row) > width).collect();
            assert!(wide.is_empty(), "{count} at {width}: {wide:#?}");
            assert_eq!(
                rows.iter().filter(|row| row.contains('✕')).count(),
                1,
                "{count} at {width}: the failed child keeps its row: {rows:#?}"
            );
        }
        // Under 53 columns the table is wider than the screen by design; it must still draw.
        for width in 0..53 {
            let rows = drawn(shown, width);
            assert!(
                rows.iter().any(|row| row.contains('✕')),
                "at {width}: {rows:#?}"
            );
        }
    }
}

/// Dies with the headline's clock and counts pushed off the right edge: with a chip for each
/// kind of trouble the line outgrew a 70-column screen while the table under it still fit.
#[test]
fn the_headline_fits_the_screen_when_every_chip_shows() {
    let spawned = [
        asks("writer", "Which file name?"),
        failed("failed-one", "provider error: 429"),
        stuck("stuck-one"),
        working("reader"),
        done("done-one", "wrote notes.md"),
    ];
    for width in [112, 80, 70] {
        let rows = drawn(&spawned, width);
        let headline = rows.get(1).map(String::as_str).unwrap_or_default();
        let said: Vec<&str> = headline.split_whitespace().collect();
        assert_eq!(said.first().copied(), Some("5"), "{rows:#?}");
        assert!(
            width_of(headline) <= width,
            "at {width} the headline is {} wide: {headline:?}",
            width_of(headline)
        );
    }
}

#[test]
fn finished_rows_name_the_deadline_and_carry_the_close_control() {
    let cells = [done("writer", "wrote notes.md"), failed("reader", "error")];
    fn child<'a>(
        cell: &'a TaskCell,
        leaves_in: Option<std::time::Duration>,
        held: bool,
    ) -> Child<'a> {
        Child {
            cell,
            elapsed_ms: 1_000,
            leaves_in,
            held,
        }
    }
    let theme = Theme::new(ColorTier::TrueColor, true);
    let children: Vec<Child<'_>> = cells
        .iter()
        .map(|cell| child(cell, Some(std::time::Duration::from_secs(20)), false))
        .collect();
    let rows = flat(&roster::lines(&children, 112, &theme));
    let all = rows.join("\n");
    assert!(all.contains("leaves in 20s"), "{all}");
    assert!(all.contains("✕"), "{all}");
    let held: Vec<Child<'_>> = cells
        .iter()
        .map(|cell| child(cell, Some(std::time::Duration::from_secs(20)), true))
        .collect();
    let all = flat(&roster::lines(&held, 112, &theme)).join("\n");
    assert!(all.contains("held"), "{all}");
    let single = [child(
        &cells[0],
        Some(std::time::Duration::from_secs(5)),
        false,
    )];
    let all = flat(&roster::lines(&single, 80, &theme)).join("\n");
    assert!(all.contains("✕"), "{all}");
}
