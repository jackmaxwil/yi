//! The apps' shared side of language help: what is asked, and where an answer lands.

use std::error::Error;

use serde_json::json;
use yi_types::acp_method::{AcpLspParams, AcpLspResult, LspEdit, LspItem, LspSpan};
use yi_types::edits::EditsAsk;
use yi_types::lang::{Ask, Help, MOVED, SETTLE_FIRST, Sent, bytes, place, rows};
use yi_types::search::{SearchFile, SearchHit};

fn span(line: u32, col: u32, end_col: u32) -> LspSpan {
    LspSpan {
        line,
        col,
        end_line: line,
        end_col,
    }
}

fn item(text: &str, at: LspSpan) -> LspItem {
    LspItem {
        path: "a.rs".to_owned(),
        at: Some(at),
        text: text.to_owned(),
        ..LspItem::default()
    }
}

fn completion(text: &str, at: LspSpan, id: &str) -> LspItem {
    LspItem {
        id: Some(id.to_owned()),
        edits: vec![edit(at, text)],
        ..item(text, at)
    }
}

fn edit(at: LspSpan, put: &str) -> LspEdit {
    LspEdit {
        path: "a.rs".to_owned(),
        at,
        put: put.to_owned(),
        ..LspEdit::default()
    }
}

fn ready(asked: &AcpLspParams, items: Vec<LspItem>) -> AcpLspResult {
    AcpLspResult {
        operation: asked.operation.clone(),
        state: "ready".to_owned(),
        items,
        hash: asked.over.clone(),
        server: Some("fake".to_owned()),
        ..AcpLspResult::default()
    }
}

/// The one question of `operation` in `sent`.
fn asked(sent: &[Sent], operation: &str) -> Result<AcpLspParams, String> {
    let mut found = sent.iter().filter(|(_, one)| one.operation == operation);
    let one = found
        .next()
        .ok_or_else(|| format!("no {operation} in {sent:?}"))?;
    Ok(one.1.clone())
}

fn ticket(asked: &AcpLspParams) -> &str {
    asked.ticket.as_deref().unwrap_or_default()
}

/// A help over `text` whose first look at the problems was answered with none.
fn open(text: &str) -> Result<Help, String> {
    open_as("a.rs", text)
}

fn open_as(path: &str, text: &str) -> Result<Help, String> {
    let mut help = Help::new(path, "app");
    help.look(text, 0);
    let problems = asked(&help.next("s", 0), "diagnostics")?;
    help.answered(ticket(&problems), ready(&problems, Vec::new()), 0);
    Ok(help)
}

/// Dies with a squiggle left where the text was: the line above grew while the answer was out.
#[test]
fn a_problem_lands_where_its_text_is_now() -> Result<(), Box<dyn Error>> {
    let text = "let ünï = 1;\nlet b: u8 = \"é\";\n";
    let mut help = Help::new("a.rs", "app");
    help.look(text, 0);
    let problems = asked(&help.next("s", 0), "diagnostics")?;
    let now = format!("// ñ\n{text}");
    help.typed(&now, 5, 10);
    let told = vec![
        item("mismatched", span(2, 13, 16)),
        item("gone", span(1, 5, 8)),
    ];
    help.answered(ticket(&problems), ready(&problems, told), 20);
    let words: Vec<_> = (help.problems().iter())
        .map(|(at, item)| (now.get(at.clone()), item.text.as_str()))
        .collect();
    assert_eq!(
        words,
        [(Some("\"é\""), "mismatched"), (Some("ünï"), "gone")]
    );
    // Typing through one drops it: nothing says that problem is still there.
    let fixed = now.replace("\"é\"", "3");
    help.typed(&fixed, now.find("\"é\"").ok_or("no é")? + 1, 30);
    assert_eq!(help.problems().len(), 1);
    Ok(())
}

/// Dies with Enter putting in a word nobody chose, and with a list that ends one letter behind.
#[test]
fn a_completion_is_taken_only_once_chosen_and_over_what_was_typed_since()
-> Result<(), Box<dyn Error>> {
    let mut help = open("é = ")?;
    help.typed("é = p", 6, 10);
    let one = asked(&help.next("s", 10), "completion")?;
    assert_eq!((one.line, one.col), (Some(1), Some(6)));
    let at = span(1, 5, 6);
    let mut print = completion("print", at, "1:0");
    print.edits.push(edit(span(1, 1, 1), "import x\n"));
    let list = vec![completion("push", at, "1:1"), print];
    help.typed("é = pr", 7, 20);
    assert!(
        help.next("s", 20).is_empty(),
        "the list on its way is enough"
    );
    help.answered(ticket(&one), ready(&one, list), 30);
    let offer = help.offer().ok_or("nothing offered")?;
    assert_eq!(
        offer.rows().map(|row| &*row.text).collect::<Vec<_>>(),
        ["print"]
    );
    assert_eq!(offer.chosen, None);
    assert_eq!(help.clone().accept(40), None);
    help.choose(false, 40);
    let (text, caret) = help.accept(50).ok_or("not taken")?;
    assert_eq!(text, "import x\né = print");
    assert_eq!(text.get(..caret), Some("import x\né = print"));
    assert_eq!(help.offer(), None);
    // The text it made is no key: nothing opens again.
    help.typed(&text, caret, 60);
    assert!(
        help.next("s", 60)
            .iter()
            .all(|(_, one)| one.operation != "completion")
    );
    Ok(())
}

/// Dies with an import lost because the server named it after the word was taken.
#[test]
fn an_import_that_comes_after_the_word_was_taken_still_lands() -> Result<(), Box<dyn Error>> {
    let mut help = open("x\n")?;
    help.typed("x\nH", 3, 10);
    let one = asked(&help.next("s", 10), "completion")?;
    let list = vec![completion("HashMap", span(2, 1, 2), "1:0")];
    help.answered(ticket(&one), ready(&one, list), 20);
    help.choose(false, 30);
    let rest = asked(&help.next("s", 30), "resolve")?;
    assert_eq!(rest.id.as_deref(), Some("1:0"));
    let (text, caret) = help.accept(40).ok_or("not taken")?;
    assert_eq!((text.as_str(), caret), ("x\nHashMap", 9));
    let mut whole = completion("HashMap", span(2, 1, 2), "1:0");
    whole.edits.push(edit(span(1, 1, 1), "use m;\n"));
    help.answered(ticket(&rest), ready(&rest, vec![whole]), 50);
    let (text, caret) = help.late(60).ok_or("no import")?;
    assert_eq!((text.as_str(), caret), ("use m;\nx\nHashMap", 16));
    Ok(())
}

/// Dies with a list opening at a place the caret has left, and with its question left running.
#[test]
fn leaving_the_word_ends_its_question() -> Result<(), Box<dyn Error>> {
    let mut help = open("a")?;
    help.typed("a.", 2, 10);
    let one = asked(&help.next("s", 10), "completion")?;
    assert_eq!(one.query.as_deref(), Some("."));
    help.typed("a.", 0, 20);
    let sent = help.next("s", 20);
    let cancels: Vec<_> = sent
        .iter()
        .filter(|(way, _)| *way == "_yi/lsp_cancel")
        .collect();
    assert_eq!(cancels.len(), 1);
    assert_eq!(
        cancels.first().map(|(_, gone)| ticket(gone)),
        Some(ticket(&one))
    );
    let list = vec![completion("b", span(1, 3, 3), "1:0")];
    assert!(!help.answered(ticket(&one), ready(&one, list), 30));
    assert_eq!(help.offer(), None);
    Ok(())
}

/// Dies with a rename made on text it was not worked out for.
#[test]
fn edits_for_text_that_moved_are_not_offered() -> Result<(), Box<dyn Error>> {
    for (typed, found) in [("ab", true), ("abc", false)] {
        let mut help = open("ab")?;
        help.renames(0).ok_or("no name")?;
        help.ask(Ask::Rename("z".to_owned()), 0, 10);
        let one = asked(&help.next("s", 10), "rename")?;
        assert_eq!(one.new_name.as_deref(), Some("z"));
        help.typed(typed, typed.len(), 20);
        let whole = LspItem {
            edits: vec![edit(span(1, 1, 3), "z")],
            ..LspItem::default()
        };
        help.answered(ticket(&one), ready(&one, vec![whole]), 30);
        assert_eq!(help.found().is_some(), found, "{typed}");
        assert_eq!(help.note().is_some(), !found, "{typed}");
    }
    Ok(())
}

/// Dies with an app that gives up on a server that needed a minute, asks it without a pause, or
/// sends every key as a question where no server runs or none where one never calls a file clean.
#[test]
fn a_server_that_is_starting_is_asked_again() -> Result<(), Box<dyn Error>> {
    let mut help = Help::new("a.rs", "app");
    help.look("ab", 0);
    let one = asked(&help.next("s", 0), "diagnostics")?;
    let mut unheard = help.clone();
    unheard.typed("ab.", 3, 10);
    let sent = unheard.next("s", 20);
    assert!(sent.is_empty(), "no server is known yet: {sent:?}");
    let starting = AcpLspResult {
        state: "starting".to_owned(),
        note: Some("rust-analyzer is starting".to_owned()),
        ..AcpLspResult::default()
    };
    help.answered(ticket(&one), starting, 100);
    assert_eq!(help.note(), Some("rust-analyzer is starting"));
    assert!(help.next("s", 1_099).is_empty());
    assert_eq!(help.due(1_099), Some(1));
    asked(&help.next("s", 1_100), "diagnostics")?;
    help.typed("ab.", 3, 1_200);
    asked(&help.next("s", 1_300), "completion")?;
    Ok(())
}

/// Dies with a person asked about a folder before its server is up and not told what the machine
/// lacks, or told why a chat could not start with the host's own tag behind the words.
#[test]
fn a_limit_is_told_before_the_server_is_up_and_a_refusal_in_plain_words()
-> Result<(), Box<dyn Error>> {
    let mut help = Help::new("a.rs", "app");
    help.look("ab", 0);
    let one = asked(&help.next("s", 0), "diagnostics")?;
    let starting = AcpLspResult {
        state: "starting".to_owned(),
        trust: Some("unasked".to_owned()),
        lacks: Some("no sandbox".to_owned()),
        ..AcpLspResult::default()
    };
    help.answered(ticket(&one), starting, 0);
    assert_eq!(help.lacks(), Some("no sandbox"));
    let two = asked(&help.next("s", 5_000), "diagnostics")?;
    let why = "this project needs a first commit [refusal:lane]".to_owned();
    help.refused(ticket(&two), Some(why), false, 5_000);
    assert_eq!(help.note(), Some("this project needs a first commit"));
    Ok(())
}

/// Dies with an older host asked at every key, and with a newer one never asked after an update.
#[test]
fn an_older_host_is_asked_once_a_connection() -> Result<(), Box<dyn Error>> {
    let mut help = Help::new("a.rs", "app");
    help.look("ab", 0);
    let one = asked(&help.next("s", 0), "diagnostics")?;
    help.refused(ticket(&one), Some("Yi is older".to_owned()), true, 10);
    help.typed("ab.", 3, 20);
    assert_eq!((help.due(20), help.note()), (None, Some("Yi is older")));
    help.again(30);
    asked(&help.next("s", 30), "diagnostics")?;
    Ok(())
}

/// Dies with a place that is counted in bytes: every line here has a wider character first.
#[test]
fn places_count_characters() {
    let text = "a\n日本 x\n";
    assert_eq!(place(text, text.find('x').unwrap_or(0)), (2, 4));
    assert_eq!(text.get(bytes(text, span(2, 4, 5))), Some("x"));
    assert_eq!(bytes(text, span(9, 1, 2)), text.len()..text.len());
}

/// Dies with an app that asks several times a second, for ever, about a file whose text on its
/// screen is older than the host's.
#[test]
fn a_text_the_host_does_not_have_is_asked_about_less_and_less() -> Result<(), Box<dyn Error>> {
    let mut help = Help::new("a.rs", "app");
    help.look("one", 0);
    let (mut now, mut waits) = (0, Vec::new());
    for _ in 0..9 {
        let problems = asked(&help.next("s", now), "diagnostics")?;
        let mut stale = ready(&problems, Vec::new());
        stale.state = "stale".to_owned();
        help.answered(ticket(&problems), stale, now);
        let wait = help.due(now).ok_or("given up")?;
        waits.push(wait);
        now += wait;
    }
    let want = [150, 300, 600, 1_200, 2_400, 4_800, 9_600, 10_000, 10_000];
    assert_eq!(waits, want);
    help.look("two", now);
    let problems = asked(&help.next("s", now), "diagnostics")?;
    let mut stale = ready(&problems, Vec::new());
    stale.state = "stale".to_owned();
    help.answered(ticket(&problems), stale, now);
    assert_eq!(help.due(now), Some(150), "a new text is news");
    Ok(())
}

/// The file a real server renamed `café` in, with `src/menü.rs` that uses it.
const CAFES: &str = "mod menü;\n\npub fn café() -> u32 {\n    7\n}\n";

/// The answer to `operation` that a worker wrote for rust-analyzer, for a question of `ask`'s name.
fn recorded(operation: &str, ask: &AcpLspParams) -> Result<AcpLspResult, Box<dyn Error>> {
    let from = crate::workspace_root()?.join("crates/types/tests/fixtures/acp/methods");
    let read = |file: &str| std::fs::read_to_string(from.join(file));
    let lines = [read("lsp-v1.jsonl")?, read("lsp-v2.jsonl")?].concat();
    for line in lines.lines() {
        let frame: serde_json::Value = serde_json::from_str(line)?;
        let result = &frame["result"];
        let same = result["hash"].as_str() == ask.over.as_deref();
        if same && result["operation"] == operation && result["state"] == "ready" {
            return Ok(serde_json::from_value(result.clone())?);
        }
    }
    Err(format!("no {operation} was recorded").into())
}

/// Dies with an app and a real worker that count a place or name a field differently: every place
/// here comes after `é`, `数` or a crab, which is two units to the server and four bytes to Rust.
#[test]
fn a_real_servers_answers_land_on_their_words() -> Result<(), Box<dyn Error>> {
    let text = "/// Twice `n`.\npub fn twice(n: u32) -> u32 {\n    n * 2\n}\n\npub fn café() -> u32 {\n    \
        let 数 = \"🦀\"; let four = twice(2);\n    f\u{6f}\n}\n\npub fn bad() -> u32 {\n  twice()\n}\n";
    let caret = text.find("f\u{6f}\n").ok_or("the word")? + 2;
    let mut help = open_as("src/lib.rs", &[&text[..caret - 1], &text[caret..]].concat())?;
    help.typed(text, caret, 10);
    let one = asked(&help.next("s", 10), "completion")?;
    help.answered(ticket(&one), recorded("completion", &one)?, 20);
    let offer = help.offer().ok_or("nothing offered")?;
    assert_eq!(offer.rows().next().map(|row| &*row.text), Some("four"));

    let problems = asked(&help.next("s", 1_000), "diagnostics")?;
    help.answered(
        ticket(&problems),
        recorded("diagnostics", &problems)?,
        1_010,
    );
    let words: Vec<_> = (help.problems().iter())
        .map(|(at, _)| text.get(at.clone()))
        .collect();
    assert_eq!(words, [Some("()")]);

    let call = text.find("twice(2)").ok_or("the call")?;
    help.renames(call).ok_or("no name")?;
    help.ask(Ask::Rename("double".to_owned()), call, 1_020);
    let rename = asked(&help.next("s", 1_020), "rename")?;
    assert_eq!((rename.line, rename.col), (Some(7), Some(29)));
    help.answered(ticket(&rename), recorded("rename", &rename)?, 1_030);
    let edits = &help.found().ok_or("no rename")?.items[0].edits;
    let (renamed, _) = help.with(edits, 0).ok_or("the edits do not fit")?;
    assert_eq!(renamed, text.replace("twice(", "double("));

    help.ask(Ask::Definition, call, 1_040);
    let to = asked(&help.next("s", 1_040), "definition")?;
    help.answered(ticket(&to), recorded("definition", &to)?, 1_050);
    let place = help
        .found()
        .and_then(|found| found.items[0].at)
        .ok_or("no place")?;
    assert_eq!(
        text.get(help.byte(place.line, place.col)..help.byte(place.end_line, place.end_col)),
        Some("twice")
    );
    Ok(())
}

/// Dies with a rename that reaches other files made in the open one alone or without being seen,
/// with a line left out that is changed all the same, or with a change lost while it is on its way.
#[test]
fn a_change_to_several_files_waits_for_a_word_and_is_made_whole() -> Result<(), Box<dyn Error>> {
    let mut help = open_as("src/lib.rs", CAFES)?;
    help.typed(CAFES, CAFES.find("café").ok_or("the name")?, 10);
    help.renames(help.caret()).ok_or("no name")?;
    help.ask(Ask::Rename("thé".to_owned()), help.caret(), 10);
    let rename = asked(&help.next("s", 10), "rename")?;
    help.answered(ticket(&rename), recorded("rename", &rename)?, 20);
    assert_eq!(help.own_edits(), None, "nothing is made unseen");
    let shown = |help: &Help| -> Vec<String> {
        let rows = help.change().into_iter().flat_map(rows);
        rows.map(|(file, hit)| match hit {
            Some(hit) => format!("{} {}", hit.line, hit.text),
            None => file.path.clone(),
        })
        .collect()
    };
    let all = [
        "src/lib.rs",
        "3 pub fn café() -> u32 {",
        "src/menü.rs",
        "1 use crate::café;",
        "4 let 数 = \"🦀\"; café() + café()",
    ];
    assert_eq!(shown(&help), all);

    help.tick(3);
    let sent = help.make("s", false).ok_or("nothing to send")?;
    let EditsAsk::Apply { keep: Some(keep) } = &sent.ask else {
        return Err("it is asked to make them".into());
    };
    let names: Vec<_> = sent.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!((names, keep.len()), (vec!["src/lib.rs", "src/menü.rs"], 3));
    assert!(help.make("s", false).is_none(), "one at a time");
    help.close();
    assert!(
        help.change().is_some(),
        "what comes of it is still to be told"
    );

    let made = |state: &str| {
        let file = |path: &str| json!({"path": path, "state": state, "hash": "h", "edits": 1});
        json!({"files": [file("src/lib.rs"), file("src/menü.rs")],
            "undo": [{"path": "src/lib.rs", "hash": "h", "edits": []}]})
    };
    help.change_done(Some(Ok(made("made"))));
    let said = |help: &Help| Some(help.change()?.said()?.text.clone());
    assert_eq!(said(&help).as_deref(), Some("Renamed 2 in 2 files"));
    assert!(help.make("s", false).is_none(), "it is made once");
    assert!(help.make("s", true).is_some(), "and can be put back");
    help.change_done(Some(Err(json!({"code": -32000, "message": "swap"}))));
    assert!(said(&help).is_some_and(|said| said.contains("nothing was changed")));
    assert!(help.make("s", true).is_some(), "so it can be tried again");
    help.again(30);
    assert!(said(&help).is_some_and(|said| said.starts_with("No answer came.")));
    assert!(help.close() && help.change().is_none());
    Ok(())
}

/// Dies with a fix from the list that is made in the open file though it reaches another.
#[test]
fn a_fix_that_reaches_another_file_is_seen_first() -> Result<(), Box<dyn Error>> {
    let mut help = open("let a = 1;\n")?;
    let here = LspItem {
        edits: vec![edit(span(1, 5, 6), "é")],
        ..item("Rename", span(1, 5, 6))
    };
    let put = help.fix(&here, 10).ok_or("not made")?;
    assert_eq!(put.0, "let é = 1;\n");
    let file = SearchFile {
        path: "b.rs".to_owned(),
        hits: vec![SearchHit::default()],
        ..SearchFile::default()
    };
    let there = LspItem {
        files: vec![file],
        ..here
    };
    assert_eq!(help.fix(&there, 20), None);
    assert!(help.change().is_some());
    Ok(())
}

/// A help over `text`, which starts with `a.f`, and the list the `f` opened.
fn offered(text: &str) -> Result<Help, String> {
    let mut help = open(&text.replacen('f', "", 1))?;
    help.typed(text, 3, 10);
    let one = asked(&help.next("s", 10), "completion")?;
    let list = vec![completion("first", span(1, 3, 4), "1:0")];
    help.answered(ticket(&one), ready(&one, list), 10);
    Ok(help)
}

/// Dies with a completion that eats what a second caret or another app wrote below it: its end was
/// counted from the end of the text.
#[test]
fn a_completion_replaces_its_word_and_nothing_written_elsewhere() -> Result<(), Box<dyn Error>> {
    // The text the list was about, the text and caret when it is taken, and what that gives.
    let cases = [
        ("a.f\nb.\n", ("a.fi\nb.i\n", 4), "a.first\nb.i\n"),
        (
            "a.f\nkeep\n",
            ("a.f\nkeep and more\n", 3),
            "a.first\nkeep and more\n",
        ),
        (
            "a.f\nkeep and more\n",
            ("a.f\nkeep\n", 3),
            "a.first\nkeep\n",
        ),
        ("a.f\nkeep\n", ("é\na.f\nkeep\n", 6), "é\na.first\nkeep\n"),
    ];
    for (over, (now, caret), taken) in cases {
        let mut help = offered(over)?;
        help.typed(now, caret, 30);
        help.choose(false, 40);
        let took = help.accept(50).map(|(text, _)| text);
        assert_eq!(took.as_deref(), Some(taken), "{now:?}");
    }
    Ok(())
}

/// Dies with a quick fix written to the place its words had before the person typed on.
#[test]
fn a_list_of_fixes_closes_when_the_text_moves() -> Result<(), Box<dyn Error>> {
    let mut help = open("let x = val;\n")?;
    help.ask(Ask::Fixes, 8, 10);
    let one = asked(&help.next("s", 10), "codeActions")?;
    let fix = LspItem {
        edits: vec![edit(span(1, 9, 12), "vol")],
        ..item("rename to vol", span(1, 9, 12))
    };
    help.answered(ticket(&one), ready(&one, vec![fix]), 20);
    assert!(help.finding().is_some());
    help.typed("// hello\nlet x = val;\n", 9, 30);
    assert_eq!(help.finding(), None);
    Ok(())
}

/// Dies with an import left in a file whose completion was undone before the import came.
#[test]
fn an_import_of_an_undone_completion_never_lands() -> Result<(), Box<dyn Error>> {
    for (after, caret, lands) in [("pr\n", 2, false), ("print(\n", 6, true)] {
        let mut help = open("p\n")?;
        help.typed("pr\n", 2, 10);
        let one = asked(&help.next("s", 10), "completion")?;
        let list = vec![completion("print", span(1, 1, 3), "1:0")];
        help.answered(ticket(&one), ready(&one, list), 20);
        help.choose(false, 30);
        let rest = asked(&help.next("s", 30), "resolve")?;
        assert_eq!(help.accept(40), Some(("print\n".to_owned(), 5)));
        help.typed(after, caret, 50);
        let mut more = completion("print", span(1, 1, 3), "1:0");
        more.edits.push(edit(span(1, 1, 1), "import print\n"));
        help.answered(ticket(&rest), ready(&rest, vec![more]), 60);
        assert_eq!(help.late(70).is_some(), lands, "{after:?}");
    }
    Ok(())
}

/// Dies with a call's parameters over a word that is not in the call.
#[test]
fn a_calls_parameters_go_when_the_caret_leaves_the_call() -> Result<(), Box<dyn Error>> {
    // Where the caret goes, and whether that is still in the call.
    let text = "g(f(1, x), 2)\nother\n";
    for (caret, within) in [(8, true), (4, true), (9, false), (1, false), (16, false)] {
        for early in [true, false] {
            let mut help = open("g(f(1 x), 2)\nother\n")?;
            help.typed(text, 6, 10);
            let one = asked(&help.next("s", 10), "signature")?;
            let said = ready(&one, vec![item("f(a, b)", span(1, 1, 2))]);
            if early {
                help.answered(ticket(&one), said.clone(), 20);
                assert!(help.signature().is_some());
            }
            help.typed(text, caret, 30);
            help.answered(ticket(&one), said, 40);
            assert_eq!(help.signature().is_some(), within, "{caret}, early {early}");
        }
    }
    Ok(())
}

/// Dies with "starting" shown for ever: after a while it is said how long, and what to do.
#[test]
fn a_server_that_goes_on_starting_is_called_slow_and_asked_less() -> Result<(), Box<dyn Error>> {
    let mut help = Help::new("a.rs", "app");
    help.look("x\n", 0);
    let (mut asks, mut last) = (0, None);
    for now in (0..600_000).step_by(100) {
        for (_, one) in help.next("s", now) {
            asks += 1;
            let said = AcpLspResult {
                state: "starting".to_owned(),
                note: Some("fake is starting".to_owned()),
                ..ready(&one, Vec::new())
            };
            help.answered(ticket(&one), said, now);
            last = Some(one);
        }
        if now == 29_000 {
            assert_eq!(help.note(), Some("fake is starting"));
        }
    }
    assert!(asks < 100, "{asks} questions in ten minutes");
    let slow = "no answer for 59[0-9] s. Restart Language Servers starts it again.";
    let note = help.note().unwrap_or_default();
    let (head, tail) = slow.split_once("9[0-9]").ok_or("a pattern")?;
    assert!(
        note.starts_with(&format!("fake is starting: {head}")) && note.ends_with(tail),
        "{note}"
    );
    // It is still listened to.
    let one = last.ok_or("never asked")?;
    help.told(None, 600_000);
    let one = asked(&help.next("s", 600_000), "diagnostics").unwrap_or(one);
    help.answered(ticket(&one), ready(&one, Vec::new()), 600_000);
    assert_eq!((help.state(), help.note()), ("ready", None));
    Ok(())
}

/// Dies with all help off because one kind of question has no answer: gopls 0.19 and its problems.
#[test]
fn one_question_without_an_answer_leaves_the_rest_working() -> Result<(), Box<dyn Error>> {
    let mut help = Help::new("a.go", "app");
    help.look("f\n", 0);
    help.ask(Ask::Hints, 0, 0);
    let sent = help.next("s", 0);
    let failed = |one: &AcpLspParams| AcpLspResult {
        state: "unanswered".to_owned(),
        note: Some("gopls: no reading of it".to_owned()),
        ..ready(one, Vec::new())
    };
    let problems = asked(&sent, "diagnostics")?;
    help.answered(ticket(&problems), failed(&problems), 10);
    assert!(help.ready());
    assert_eq!(help.note(), Some("gopls: no reading of it"));
    // What is asked in passing is not a person's news.
    let hints = asked(&help.next("s", 10), "hints")?;
    let quiet = AcpLspResult {
        note: Some("no hints".to_owned()),
        ..failed(&hints)
    };
    help.answered(ticket(&hints), quiet, 20);
    assert_eq!(help.note(), Some("gopls: no reading of it"));
    help.typed("f.\n", 2, 30);
    asked(&help.next("s", 30), "completion")?;
    Ok(())
}

/// Dies with an app that has no room beside its lines showing no list of the problems, or one that
/// names their places in a text that is gone.
#[test]
fn the_problems_make_a_list_of_the_places_they_are_at_now() -> Result<(), Box<dyn Error>> {
    let mut help = Help::new("a.rs", "app");
    help.look("x é y\n", 0);
    let one = asked(&help.next("s", 0), "diagnostics")?;
    let mut said = ready(&one, vec![item("no y", span(1, 5, 6))]);
    said.total = Some(1200);
    help.answered(ticket(&one), said, 0);
    help.typed("// a\nx é y\n", 5, 10);
    help.ask(Ask::Problems, 0, 0);
    let found = help.found().ok_or("no list")?;
    assert_eq!((&found.ask, found.total), (&Ask::Problems, Some(1200)));
    let places: Vec<_> = found.items.iter().map(|item| item.at).collect();
    assert_eq!(places, [Some(span(2, 5, 6))]);
    let mut clean = open("x\n")?;
    clean.ask(Ask::Problems, 0, 0);
    assert_eq!(
        (clean.finding(), clean.note()),
        (None, Some("No problems in this file."))
    );
    Ok(())
}

/// Dies with a format, a rename, an answer about the folder or a restart that was pressed without
/// a connection carried out minutes later, when it is back, or let go without a word.
#[test]
fn what_is_asked_without_a_connection_is_never_sent_later() -> Result<(), Box<dyn Error>> {
    const LOST: &str = "The connection was lost. Ask again.";
    let format = || Ask::Format(None);
    let rename = || Ask::Rename("né".to_owned());
    for ask in [format(), rename(), Ask::Trust(true), Ask::Restart] {
        for sent in [false, true] {
            let mut help = open("one\n")?;
            help.renames(0);
            help.ask(ask.clone(), 0, 0);
            if sent {
                help.next("s", 0);
            }
            help.dropped();
            assert_eq!(
                (help.note(), help.waiting()),
                (Some(LOST), false),
                "{ask:?}"
            );
            help.renames(0);
            help.ask(ask.clone(), 0, 10);
            assert_eq!(help.note(), Some("Not connected, so nothing was changed."));
            help.again(60_000);
            let later = help.next("s", 60_000);
            let later: Vec<_> = later.iter().map(|(_, one)| &*one.operation).collect();
            assert_eq!(later, ["diagnostics"], "{ask:?}");
        }
    }
    let mut help = open("one\n")?;
    help.dropped();
    help.ask(Ask::References, 0, 0);
    assert_eq!(help.note(), Some("Not connected, so nothing was asked."));
    // The problems of before are no answer while nothing can be asked.
    for typed in ["one\n", "one é\n"] {
        help.typed(typed, 0, 0);
        help.ask(Ask::Problems, 0, 0);
        assert_eq!(help.note(), Some("Not connected, so nothing was asked."));
    }
    help.again(0);
    help.ask(Ask::Problems, 0, 0);
    assert_eq!(help.note(), Some("Still checking this file."));
    help.dropped();
    assert_eq!(help.note(), Some("Not connected, so nothing was asked."));
    help.again(0);
    help.ask(Ask::References, 0, 0);
    assert!(asked(&help.next("s", 0), "references").is_ok());
    Ok(())
}

/// Dies with the marks of a server that crashed left on the lines as if they still held.
#[test]
fn the_problems_of_a_server_that_is_gone_go_with_it() -> Result<(), Box<dyn Error>> {
    let mut help = Help::new("a.rs", "app");
    help.look("né\n", 0);
    help.ask(Ask::Hints, 0, 0);
    for (operation, text) in [("diagnostics", "bad"), ("hints", ": é")] {
        let one = asked(&help.next("s", 0), operation)?;
        let said = ready(&one, vec![item(text, span(1, 1, 3))]);
        help.answered(ticket(&one), said, 0);
    }
    assert_eq!((help.problems().len(), help.hints().len()), (1, 1));
    help.told(None, 0);
    let one = asked(&help.next("s", 0), "diagnostics")?;
    let gone = AcpLspResult {
        state: "failed".to_owned(),
        note: Some("fake was stopped by signal 9".to_owned()),
        ..ready(&one, Vec::new())
    };
    help.answered(ticket(&one), gone, 0);
    assert_eq!((help.problems().len(), help.hints().len()), (0, 0));
    Ok(())
}

/// Dies with "No problems" said of a file no server has read: one that starts, failed, is not
/// installed or never answered, or one whose last words it was not asked about yet.
#[test]
fn no_problems_is_said_only_of_the_text_a_server_has_read() -> Result<(), Box<dyn Error>> {
    const NONE: &str = "No problems in this file.";
    const STILL: &str = "Still checking this file.";
    let pressed = |help: &mut Help| {
        help.ask(Ask::Problems, 0, 0);
        help.note().map(str::to_owned)
    };
    for state in ["starting", "failed", "missing"] {
        let mut help = Help::new("a.rs", "app");
        help.look("né\n", 0);
        assert_eq!(pressed(&mut help).as_deref(), Some(STILL), "no answer yet");
        let one = asked(&help.next("s", 0), "diagnostics")?;
        let said = AcpLspResult {
            state: state.to_owned(),
            note: Some(format!("fake: {state}")),
            ..ready(&one, Vec::new())
        };
        help.answered(ticket(&one), said, 0);
        assert_eq!(pressed(&mut help), Some(format!("fake: {state}")));
    }
    let mut help = open("né\n")?;
    assert_eq!(pressed(&mut help).as_deref(), Some(NONE));
    help.typed("né bad\n", 7, 0);
    assert_eq!(pressed(&mut help).as_deref(), Some(STILL), "just typed");
    let one = asked(&help.next("s", 1_000), "diagnostics")?;
    assert_eq!(pressed(&mut help).as_deref(), Some(STILL), "on its way");
    let wrong = ready(&one, vec![item("bad", span(1, 4, 7))]);
    help.answered(ticket(&one), wrong, 1_000);
    let found = help.found().ok_or("the list asked for does not come")?;
    assert_eq!((found.items.len(), help.note()), (1, None));
    // Another file changed, and this one is asked about again.
    let mut help = open("né\n")?;
    help.told(None, 0);
    assert_eq!(pressed(&mut help).as_deref(), Some(STILL));
    let one = asked(&help.next("s", 0), "diagnostics")?;
    help.answered(ticket(&one), ready(&one, Vec::new()), 0);
    assert_eq!(help.note(), Some(NONE), "said once it is so");
    help.told(None, 1_000);
    let one = asked(&help.next("s", 1_000), "diagnostics")?;
    let none = AcpLspResult {
        state: "unanswered".to_owned(),
        ..ready(&one, Vec::new())
    };
    help.answered(ticket(&one), none, 0);
    assert_ne!(pressed(&mut help).as_deref(), Some(NONE));
    Ok(())
}

/// Dies with the problems of before a write left on screen: the word that files moved came while
/// they were asked for, and was dropped. Or with a question asked over and over for one such word.
#[test]
fn news_that_comes_while_the_problems_are_asked_is_asked_about_after() -> Result<(), Box<dyn Error>>
{
    let mut help = open("né\n")?;
    help.told(None, 0);
    let one = asked(&help.next("s", 0), "diagnostics")?;
    help.told(Some("b.rs"), 5);
    assert_eq!(help.due(5), None, "of another file");
    help.told(None, 5);
    help.told(Some("a.rs"), 6);
    assert_eq!((help.due(6), help.next("s", 6)), (None, Vec::new()));
    help.answered(ticket(&one), ready(&one, Vec::new()), 9);
    assert_eq!(help.due(9), Some(996), "a second after the first news");
    let sent = help.next("s", 1_005);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let two = asked(&sent, "diagnostics")?;
    help.answered(
        ticket(&two),
        ready(&two, vec![item("new", span(1, 1, 3))]),
        1_009,
    );
    assert_eq!((help.problems().len(), help.due(1_009)), (1, None));
    Ok(())
}

/// Dies with a server asked without a pause because each answer brings news: one that says "ask
/// again" at every question was asked 681 times in 3 s, and "Still checking" never ended.
#[test]
fn a_server_with_news_at_every_question_is_asked_once_a_second() -> Result<(), Box<dyn Error>> {
    // The news comes while the question is out, or right after its answer.
    for meanwhile in [true, false] {
        let mut help = open("né\n")?;
        help.told(None, 0);
        help.ask(Ask::Problems, 0, 0);
        assert_eq!(help.note(), Some("Still checking this file."));
        let mut asks = 0;
        for now in (0..3_000).step_by(5) {
            for (_, one) in help.next("s", now) {
                if meanwhile {
                    help.told(None, now);
                }
                help.answered(ticket(&one), ready(&one, Vec::new()), now);
                help.told(None, now);
                asks += 1;
                assert_eq!(help.note(), Some("No problems in this file."), "{now}");
            }
        }
        assert_eq!(asks, 3, "{meanwhile}");
    }
    Ok(())
}

/// Dies with "No problems" said in any state but one: a server that read this very text whole, in
/// a project it hears every change of, with nothing asked since. Every app says these words.
#[test]
fn no_problems_stands_in_one_row_of_all_the_states() -> Result<(), Box<dyn Error>> {
    const NONE: &str = "No problems in this file.";
    const STILL: &str = "Still checking this file.";
    const PART: &str = "Only 2 of the 4 files are watched";
    type Told = Result<Help, Box<dyn Error>>;
    let answer = |mut help: Help, now: u64, state: &str, note: Option<&str>| -> Told {
        let one = asked(&help.next("s", now), "diagnostics")?;
        let said = AcpLspResult {
            state: state.to_owned(),
            note: note.map(str::to_owned),
            ..ready(&one, Vec::new())
        };
        help.answered(ticket(&one), said, now);
        Ok(help)
    };
    let looks = || {
        let mut help = Help::new("a.rs", "app");
        help.look("né\n", 0);
        help
    };
    let said = |state: &str| answer(looks(), 0, state, Some(state));
    let and = |mut help: Help, then: &dyn Fn(&mut Help)| {
        then(&mut help);
        help
    };
    let clean = || open("né\n");
    let rows: Vec<(&str, Help, Option<&str>)> = vec![
        ("never asked", looks(), Some(STILL)),
        (
            "the first question out",
            and(looks(), &|help| drop(help.next("s", 0))),
            Some(STILL),
        ),
        ("starting", said("starting")?, Some("starting")),
        ("failed", said("failed")?, Some("failed")),
        ("stopped", said("off")?, Some("off")),
        ("not installed", said("missing")?, Some("missing")),
        ("no room for one more", said("full")?, Some("full")),
        (
            "no answer to this one",
            said("unanswered")?,
            Some("unanswered"),
        ),
        (
            "no answer and no reason",
            answer(looks(), 0, "unanswered", None)?,
            Some("This file was not checked."),
        ),
        ("read whole", clean()?, Some(NONE)),
        (
            "watched in part",
            answer(looks(), 0, "ready", Some(PART))?,
            Some(PART),
        ),
        (
            "watched in part, and the hints came after",
            {
                let mut help = answer(looks(), 0, "ready", Some(PART))?;
                help.ask(Ask::Hints, 0, 0);
                let one = asked(&help.next("s", 0), "hints")?;
                help.answered(ticket(&one), ready(&one, Vec::new()), 0);
                help
            },
            Some(PART),
        ),
        (
            "an answer about another text",
            {
                let mut help = looks();
                let one = asked(&help.next("s", 0), "diagnostics")?;
                let said = AcpLspResult {
                    hash: Some("another".to_owned()),
                    ..ready(&one, Vec::new())
                };
                help.answered(ticket(&one), said, 0);
                help
            },
            Some("This file was not checked."),
        ),
        (
            "typed since",
            and(clean()?, &|help| help.typed("né b\n", 5, 0)),
            Some(STILL),
        ),
        (
            "written by another since",
            and(clean()?, &|help| help.look("né b\n", 0)),
            Some(STILL),
        ),
        (
            "news",
            and(clean()?, &|help| help.told(None, 0)),
            Some(STILL),
        ),
        (
            "asked again",
            and(clean()?, &|help| {
                help.told(None, 0);
                help.next("s", 0);
            }),
            Some(STILL),
        ),
        (
            "answered, and news came meanwhile",
            {
                let mut help = clean()?;
                help.told(None, 0);
                let one = asked(&help.next("s", 0), "diagnostics")?;
                help.told(None, 0);
                help.answered(ticket(&one), ready(&one, Vec::new()), 0);
                help
            },
            Some(STILL),
        ),
        (
            "news, and its question ended by the host",
            {
                let mut help = clean()?;
                help.told(None, 0);
                answer(help, 0, "cancelled", None)?
            },
            Some(STILL),
        ),
        (
            "not connected",
            and(clean()?, &|help| help.dropped()),
            Some("Not connected, so nothing was asked."),
        ),
        (
            "connected again",
            and(clean()?, &|help| {
                help.dropped();
                help.again(0);
            }),
            Some(STILL),
        ),
        (
            "a problem",
            {
                let mut help = looks();
                let one = asked(&help.next("s", 0), "diagnostics")?;
                let wrong = vec![item("bad", span(1, 1, 3))];
                help.answered(ticket(&one), ready(&one, wrong), 0);
                help
            },
            None,
        ),
    ];
    let mut none = Vec::new();
    for (state, mut help, says) in rows {
        assert_ne!(help.note(), Some(NONE), "{state}, and nobody asked");
        help.ask(Ask::Problems, 0, 0);
        assert_eq!(help.note(), says, "{state}");
        assert_eq!(help.finding().is_some(), state == "a problem", "{state}");
        none.extend((help.note() == Some(NONE)).then_some(state));
    }
    assert_eq!(none, ["read whole"]);
    Ok(())
}

/// Dies with "No problems" left standing after what made it true is over, or with a list that
/// opens by itself long after it was asked for.
#[test]
fn no_problems_goes_with_what_made_it_true() -> Result<(), Box<dyn Error>> {
    const NONE: &str = "No problems in this file.";
    type End<'a> = (&'a str, &'a dyn Fn(&mut Help));
    let ends: [End; 3] = [
        ("another writes the file", &|help| help.look("né b\n", 10)),
        ("the connection goes", &|help| help.dropped()),
        ("a problem comes", &|help| {
            help.told(None, 2_000);
            for (_, one) in help.next("s", 2_000) {
                let wrong = vec![item("bad", span(1, 1, 3))];
                help.answered(ticket(&one), ready(&one, wrong), 2_000);
            }
        }),
    ];
    for (what, end) in ends {
        let mut help = open("né\n")?;
        help.ask(Ask::Problems, 0, 0);
        assert_eq!(help.note(), Some(NONE));
        end(&mut help);
        assert_eq!((help.note(), help.finding()), (None, None), "{what}");
    }
    Ok(())
}

/// Dies with a new name given to the word on the line above once another app added a line while it
/// was typed, or to a word that is no longer the one asked about.
#[test]
fn a_new_name_is_for_the_word_it_was_asked_for() -> Result<(), Box<dyn Error>> {
    let text = "let one = 1;\nlet é = one;\n";
    for (now, place) in [
        ("// é\nlet one = 1;\nlet é = one;\n", Some((3, 5))),
        ("let one = 1;\nlet éa = one;\n", None),
        ("let one = 1;\n", None),
    ] {
        let mut help = open(text)?;
        let at = bytes(text, span(2, 5, 6)).start;
        assert_eq!(help.renames(at).as_deref(), Some("é"));
        help.look(now, 10);
        help.ask(Ask::Rename("total".to_owned()), at, 20);
        let one = asked(&help.next("s", 20), "rename").ok();
        let asked = one.and_then(|one| one.line.zip(one.col));
        assert_eq!(asked, place, "{now}");
        let note = "The text changed meanwhile. Ask again.";
        assert_eq!(help.note() == Some(note), place.is_none(), "{now}");
    }
    Ok(())
}

/// Dies with a text changed while its clashes or its timeline stand in its place: by a question
/// asked then, or by the answer to one asked just before.
#[test]
fn a_covered_text_is_asked_about_and_never_changed() -> Result<(), Box<dyn Error>> {
    let mut help = open("né one\n")?;
    let format = |help: &mut Help| {
        help.ask(Ask::Format(None), 0, 0);
        help.next("s", 0)
    };
    let early = asked(&format(&mut help), "format")?;
    help.shut(Some(SETTLE_FIRST.to_owned()));
    let mut put = item("", span(1, 1, 2));
    put.edits = vec![edit(span(1, 1, 3), "é")];
    help.answered(ticket(&early), ready(&early, vec![put.clone()]), 0);
    assert!(help.own_edits().is_none() && help.found().is_none());
    assert_eq!(help.note(), Some(SETTLE_FIRST));
    assert!(help.fix(&put, 0).is_none());
    for ask in [
        Ask::Format(None),
        Ask::Rename("deux".to_owned()),
        Ask::Fixes,
    ] {
        help.ask(ask, 0, 0);
        assert_eq!(help.next("s", 0), []);
        assert_eq!(help.note(), Some(SETTLE_FIRST));
    }
    help.ask(Ask::Hover, 0, 0);
    asked(&help.next("s", 0), "hover")?;
    help.shut(None);
    asked(&format(&mut help), "format")?;
    assert_eq!(help.fix(&put, 0), Some(("é one\n".to_owned(), 0)));
    Ok(())
}

/// Dies with the word on another line renamed: another app's line came in after the host had said
/// "stale" and before the question was asked again, or the one word went and its double stayed.
#[test]
fn a_rename_keeps_to_its_word_until_it_is_answered() -> Result<(), Box<dyn Error>> {
    let text = "let one = 1;\nlet é = one;\n";
    let stale = |asked: &AcpLspParams| AcpLspResult {
        state: "stale".to_owned(),
        ..ready(asked, Vec::new())
    };
    let mut help = open(text)?;
    let at = bytes(text, span(2, 5, 6)).start;
    help.renames(at).ok_or("no name")?;
    help.ask(Ask::Rename("total".to_owned()), at, 0);
    let mut now = text.to_owned();
    for (ms, line) in [(1_000, 2), (2_000, 3), (3_000, 4)] {
        let one = asked(&help.next("s", ms), "rename")?;
        let place = (one.line, one.col, one.old_name.as_deref());
        assert_eq!(place, (Some(line), Some(5), Some("é")));
        help.answered(ticket(&one), stale(&one), ms);
        now = format!("// ñ\n{now}");
        help.look(&now, ms);
    }
    help.look(&now.replace("let é", "let éa"), 3_100);
    assert!(asked(&help.next("s", 9_000), "rename").is_err());
    assert_eq!(help.note(), Some(MOVED));
    // The next one is for the word it names, and the one before it is given up.
    help.look(text, 9_100);
    help.renames(at).ok_or("no name")?;
    help.ask(Ask::Rename("total".to_owned()), at, 9_100);
    assert!(!help.close(), "nothing was open");
    let one = asked(&help.next("s", 9_100), "rename")?;
    assert_eq!((one.line, one.old_name.as_deref()), (Some(2), Some("é")));
    help.answered(ticket(&one), stale(&one), 9_100);
    help.renames(5).ok_or("no name")?;
    assert!(asked(&help.next("s", 20_000), "rename").is_err());
    Ok(())
}

/// Dies with the word of a rename that was given up renamed two lines down, once a new one was
/// begun where no name is, or with a rename sent that does not say which word it is for.
#[test]
fn a_rename_that_was_given_up_keeps_no_word() -> Result<(), Box<dyn Error>> {
    let mut help = open("let é = 1;\n\n    é\n")?;
    let none = |help: &mut Help, at: usize| {
        help.ask(Ask::Rename("total".to_owned()), at, 0);
        asked(&help.next("s", 0), "rename").is_err()
    };
    assert!(none(&mut help, 4), "no word was picked");
    help.renames(4).ok_or("no name")?;
    help.close();
    assert!(none(&mut help, 4), "the word was let go");
    help.renames(4).ok_or("no name")?;
    assert_eq!(help.renames(12), None);
    let note = "Put the cursor on a name to rename it.";
    assert_eq!(help.note(), Some(note));
    assert!(none(&mut help, 12), "there is no word there");
    help.renames(4).ok_or("no name")?;
    help.ask(Ask::Rename("total".to_owned()), 4, 0);
    assert_eq!(help.renames(12), None);
    let sent = asked(&help.next("s", 0), "rename")?;
    assert_eq!(sent.old_name.as_deref(), Some("é"), "the first one goes on");
    Ok(())
}

/// Dies with "Settle this file first" said of a file that is settled, or with another refusal gone
/// with it.
#[test]
fn a_cover_that_goes_takes_its_refusal_along() -> Result<(), Box<dyn Error>> {
    let mut help = open("né   one\n")?;
    help.shut(Some(SETTLE_FIRST.to_owned()));
    help.ask(Ask::Format(None), 0, 0);
    assert_eq!(help.note(), Some(SETTLE_FIRST));
    help.shut(None);
    assert_eq!(help.note(), None);
    help.renames(4);
    help.shut(Some(SETTLE_FIRST.to_owned()));
    help.shut(None);
    assert!(help.note().is_some(), "another refusal is not the cover's");
    Ok(())
}

/// Dies with "Ask again" gone 200 ms after it came, unread, or with one that stays for ever.
#[test]
fn a_refusal_stays_until_the_person_does_something() -> Result<(), Box<dyn Error>> {
    let mut help = open("né one\n")?;
    let refused = |help: &mut Help, text: &str| -> Result<(), String> {
        help.ask(Ask::Format(None), 0, 0);
        let one = asked(&help.next("s", 0), "format")?;
        help.look(text, 0);
        help.answered(ticket(&one), ready(&one, vec![item("", span(1, 1, 2))]), 0);
        assert_eq!(help.note(), Some(MOVED));
        Ok(())
    };
    refused(&mut help, "né one two\n")?;
    let problems = asked(&help.next("s", 0), "diagnostics")?;
    help.answered(ticket(&problems), ready(&problems, Vec::new()), 200);
    assert_eq!(help.note(), Some(MOVED), "the next problems came");
    help.typed("né one two é\n", 0, 300);
    assert_eq!(help.note(), Some(MOVED), "another app typed");
    help.typed("xné one two é\n", 1, 400);
    assert_eq!(help.note(), None, "a key");
    refused(&mut help, "né\n")?;
    help.typed("né\n", 2, 500);
    assert_eq!(help.note(), None, "the caret moved");
    refused(&mut help, "né é\n")?;
    help.close();
    assert_eq!(help.note(), None, "Escape");
    refused(&mut help, "né\n")?;
    help.ask(Ask::Hover, 0, 600);
    assert_eq!(help.note(), None, "another question");
    Ok(())
}

const INTERRUPTS: [Ask; 5] = [
    Ask::Definition,
    Ask::References,
    Ask::Outline,
    Ask::Fixes,
    Ask::Hover,
];

/// Dies with an answer that moves the caret, or takes the keys, of a person who typed, moved or
/// pressed Escape since they asked: `fn ZZmain() {`.
#[test]
fn what_was_asked_before_a_key_ends_with_it() -> Result<(), Box<dyn Error>> {
    const TEXT: &str = "fn main() {}\né(main)\n";
    let typed = "fn main() {} // é\né(main)\n";
    type Act = fn(&mut Help, &str);
    let acts: [(&str, Act); 5] = [
        ("typed", |help, typed| help.typed(typed, 18, 10)),
        ("moved", |help, _| help.typed(TEXT, 13, 10)),
        ("took a letter back", |help, _| {
            help.typed(&TEXT.replacen("{}", "{", 1), 11, 10)
        }),
        ("took the next letter", |help, _| {
            help.typed(&TEXT.replacen("{}\n", "{}", 1), 12, 10)
        }),
        ("closed", |help, _| _ = help.close()),
    ];
    for ask in INTERRUPTS {
        for (what, act) in acts {
            // Asked and on its way, or put off by a server that starts.
            for starting in [false, true] {
                let mut help = open(TEXT)?;
                help.typed(TEXT, 12, 0);
                help.ask(ask.clone(), 3, 0);
                let operation = match ask {
                    Ask::Definition => "definition",
                    Ask::References => "references",
                    Ask::Outline => "outline",
                    Ask::Fixes => "codeActions",
                    _ => "hover",
                };
                let one = asked(&help.next("s", 0), operation)?;
                if starting {
                    let mut said = ready(&one, Vec::new());
                    "starting".clone_into(&mut said.state);
                    said.note = Some("fake is still checking this file".to_owned());
                    help.answered(ticket(&one), said, 0);
                }
                assert!(help.waiting());
                act(&mut help, typed);
                assert!(!help.waiting(), "{ask:?}, {what}: nobody waits");
                let place = vec![item("main", span(1, 4, 8))];
                help.answered(ticket(&one), ready(&one, place), 20);
                assert_eq!(
                    (help.finding(), help.card()),
                    (None, None),
                    "{ask:?}, {what}"
                );
                let later = help.next("s", 60_000);
                assert!(asked(&later, operation).is_err(), "{ask:?}, {what}");
                if let Ok(one) = asked(&later, "diagnostics") {
                    help.answered(ticket(&one), ready(&one, Vec::new()), 60_000);
                }
                assert_eq!(help.note(), None, "{ask:?}, {what}");
            }
        }
    }
    Ok(())
}

/// Dies with a question the person waits for ended by what another app types or the agent writes,
/// or by a caret that only went along with it.
#[test]
fn what_others_write_ends_nobodys_question() -> Result<(), Box<dyn Error>> {
    let text = "// ñ\nfn main() {}\né(main)\n";
    let caret = text.find("() {}").ok_or("no call")?;
    for (theirs, caret_then) in [
        (format!("// 日本\n{text}"), caret + 10),
        (format!("{text}// after\n"), caret),
        (
            format!("// 日本\n{}", text.replacen("é(main)", "é(main, 2)", 1)),
            caret + 10,
        ),
        // Written where the caret is, which stays before it.
        (text.replacen("()", "_two()", 1), caret),
        (
            text.replacen("// ñ", "// ñ\n// 2", 1)
                .replacen("é(", "è(", 1),
            caret + 5,
        ),
    ] {
        let mut help = open(text)?;
        help.typed(text, caret, 0);
        help.ask(Ask::References, caret - 2, 0);
        let one = asked(&help.next("s", 0), "references")?;
        help.typed(&theirs, caret_then, 10);
        assert!(help.waiting(), "{theirs}");
        let place = vec![item("main", span(2, 4, 8))];
        help.answered(ticket(&one), ready(&one, place), 20);
        let found = help.finding().and_then(|found| found.items.first()?.at);
        let at = found.map(|at| help.byte(at.line, at.col));
        assert_eq!(
            at,
            theirs.find("main() {}").or(theirs.find("main_two")),
            "{theirs}"
        );
    }
    Ok(())
}

/// Dies with "Nothing is known about this." said of a name whose card came once its text had moved.
#[test]
fn a_card_for_a_text_that_moved_says_nothing() -> Result<(), Box<dyn Error>> {
    let mut help = open("né one\n")?;
    help.ask(Ask::Hover, 0, 0);
    let one = asked(&help.next("s", 0), "hover")?;
    help.look("né one\n// two\n", 10);
    help.answered(
        ticket(&one),
        ready(&one, vec![item("né: u8", span(1, 1, 3))]),
        20,
    );
    assert_eq!((help.card(), help.note()), (None, None));
    Ok(())
}

/// Dies with the lines above a selection formatted in its place, once another app added one.
#[test]
fn a_question_waits_with_the_words_it_is_about() -> Result<(), Box<dyn Error>> {
    let text = "one\n\tdeux é\n";
    let mut help = open(text)?;
    let at = bytes(text, span(2, 2, 6));
    help.ask(Ask::Format(Some(at.end)), at.start, 100);
    help.look(&format!("// ñ\n{text}"), 50);
    let one = asked(&help.next("s", 100), "format")?;
    assert_eq!((one.line, one.col), (Some(3), Some(2)));
    assert_eq!((one.end_line, one.end_col), (Some(3), Some(6)));
    help.ask(Ask::Definition, at.start, 300);
    help.look("two\n", 200);
    assert!(asked(&help.next("s", 300), "definition").is_err());
    assert_eq!(help.note(), Some(MOVED));
    Ok(())
}

/// Dies with every command gone from a phone's keys, and refused in the terminal, while a server
/// that has answered works over the file again.
#[test]
fn a_server_that_works_over_a_file_again_can_still_be_asked() -> Result<(), Box<dyn Error>> {
    let starting = |asked: &AcpLspParams, server: Option<&str>| AcpLspResult {
        state: "starting".to_owned(),
        note: Some("fake is still checking this file".to_owned()),
        server: server.map(str::to_owned),
        ..ready(asked, Vec::new())
    };
    let mut help = Help::new("é.rs", "app");
    help.look("né\n", 0);
    let one = asked(&help.next("s", 0), "diagnostics")?;
    help.answered(ticket(&one), starting(&one, None), 0);
    assert!(!help.ready(), "it never answered");
    let one = asked(&help.next("s", 10_000), "diagnostics")?;
    help.answered(ticket(&one), ready(&one, Vec::new()), 10_000);
    help.typed("né é\n", 5, 20_000);
    let one = asked(&help.next("s", 30_000), "diagnostics")?;
    help.answered(ticket(&one), starting(&one, None), 30_000);
    assert_eq!((help.state(), help.ready()), ("starting", true));
    assert_eq!(help.note(), Some("fake is still checking this file"));
    Ok(())
}
