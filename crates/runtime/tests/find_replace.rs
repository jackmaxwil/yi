//! A search of a folder and the replace made from it, end to end: the apps' own [`Finder`] against
//! the host's search and edit sets over real files.
use std::error::Error;
use std::path::{Path, PathBuf};

use yi_runtime::draft::edits::{PREVIEW_BYTES, answer, answer_after};
use yi_runtime::find::search;
use yi_types::draft::{DraftAsk, MAX_DRAFT, hash};
use yi_types::edits::{Edit, EditState, EditsAsk, EditsParams, EditsResult, FileEdits};
use yi_types::search::{
    Count, Finder, Query, SEARCH_LINE, SEARCH_PAGE, SEARCH_TOTAL, SearchAfter, SearchResult, Tick,
};

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

const LIMIT: &str = "src/rate_limit.rs";
const README: &str = "README.md";
const CODE: &str =
    "// 日本 naïve\nconst LIMIT: u32 = 30;\nself.tokens = LIMIT; // UPLIMIT é LIMIT\n";
const SENTENCE: &str = "LIMIT sets how many.\r\nOne line.\r\n";

struct Desk {
    home: PathBuf,
    root: PathBuf,
    _dir: Scratch,
}

impl Desk {
    fn new(files: &[(&str, &[u8])]) -> Result<Self, Box<dyn Error>> {
        let dir = Scratch::new("yi-find")?;
        let (home, root) = (dir.join("home"), dir.join("repo"));
        std::fs::create_dir_all(&home)?;
        std::fs::create_dir_all(&root)?;
        let desk = Self {
            home,
            root,
            _dir: dir,
        };
        for (path, bytes) in files {
            desk.put(path, bytes)?;
        }
        Ok(desk)
    }

    fn small() -> Result<Self, Box<dyn Error>> {
        Self::new(&[(LIMIT, CODE.as_bytes()), (README, SENTENCE.as_bytes())])
    }

    fn put(&self, path: &str, bytes: &[u8]) -> std::io::Result<()> {
        let file = self.root.join(path);
        std::fs::create_dir_all(file.parent().unwrap_or(&self.root))?;
        std::fs::write(file, bytes)
    }

    fn file(&self, path: &str) -> std::io::Result<String> {
        std::fs::read_to_string(self.root.join(path))
    }

    fn page(&self, query: &Query, after: Option<SearchAfter>) -> Result<SearchResult, String> {
        search(&self.home, &self.root, query, after, &|| false)
    }

    fn edit(&self, asked: &EditsParams) -> Result<EditsResult, String> {
        answer(&self.home, &self.root, &asked.files, &asked.ask)
    }

    /// Types `text` over the whole of `path` and keeps it as a draft.
    fn draft(&self, path: &str, text: &str) -> TestResult {
        let ask = |ask| yi_runtime::draft::answer(&self.home, &self.root, path, ask);
        let open = ask(DraftAsk::Open)?;
        let was = open.text.unwrap_or_default();
        let kept = ask(DraftAsk::Edit {
            at: 0,
            cut: was.len(),
            put: text.to_owned(),
            over: open.hash,
            hash: hash(text.as_bytes()),
            was: None,
            base: None,
        })?;
        assert!(kept.dirty);
        Ok(())
    }

    fn drafted(&self, path: &str) -> Result<Option<String>, Box<dyn Error>> {
        let open = yi_runtime::draft::answer(&self.home, &self.root, path, DraftAsk::Open)?;
        Ok(open.text.filter(|_| open.dirty))
    }
}

fn words(query: &str) -> Query {
    Query {
        query: query.to_owned(),
        case: true,
        ..Query::default()
    }
}

fn replacing(query: &str, put: &str) -> Query {
    Query {
        replace: Some(put.to_owned()),
        ..words(query)
    }
}

/// A search pane whose every ask is answered at once.
struct App {
    finder: Finder,
}

impl App {
    fn searched(desk: &Desk, query: Query) -> Self {
        let mut app = Self {
            finder: Finder::new("app".to_owned()),
        };
        app.finder.want(query);
        app.settle(desk);
        app
    }

    fn settle(&mut self, desk: &Desk) {
        while let Some((ask, params)) = self.finder.ask("s") {
            let page = desk.page(&params.query, params.after);
            self.finder.answered(ask, page);
        }
    }

    fn replace(&mut self, desk: &Desk) -> TestResult {
        let asked = self.finder.replace("s").ok_or("nothing to replace")?;
        self.finder.changed(desk.edit(&asked));
        self.settle(desk);
        Ok(())
    }

    fn undo(&mut self, desk: &Desk) -> TestResult {
        let asked = self.finder.undo("s").ok_or("nothing to undo")?;
        self.finder.changed(desk.edit(&asked));
        self.settle(desk);
        Ok(())
    }

    fn said(&self) -> &str {
        self.finder.said().map_or("", |said| said.text.as_str())
    }

    fn lines(&self) -> Vec<(String, usize)> {
        let picked = self.finder.picked();
        picked
            .map(|(file, hit)| (file.path.clone(), hit.line))
            .collect()
    }
}

fn count(matches: usize, files: usize) -> Count {
    Count { matches, files }
}

/// Dies with a dropped line replaced, an offset counted in characters, a `\r\n` file given bare
/// `\n`s, a mode lost, or an undo that leaves a byte different.
#[cfg(unix)]
#[test]
fn a_word_is_replaced_where_it_is_kept_and_undone_byte_for_byte() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let desk = Desk::small()?;
    let sheet = desk.root.join(README);
    std::fs::set_permissions(&sheet, std::fs::Permissions::from_mode(0o755))?;
    let mut app = App::searched(
        &desk,
        Query {
            word: true,
            ..replacing("LIMIT", "UPLOAD")
        },
    );
    assert_eq!(app.finder.found(), count(4, 2));
    app.finder.toggle(LIMIT, Some(2));
    let file = app.finder.files().last().cloned().ok_or("no files")?;
    assert_eq!(
        (file.path.as_str(), app.finder.tick(&file)),
        (LIMIT, Tick::Some)
    );
    assert_eq!(app.finder.replaces(), Some(count(3, 2)));
    app.replace(&desk)?;
    assert_eq!(app.said(), "Replaced 3 in 2 files");
    let kept = "// 日本 naïve\nconst LIMIT: u32 = 30;\nself.tokens = UPLOAD; // UPLIMIT é UPLOAD\n";
    assert_eq!(desk.file(LIMIT)?, kept);
    assert_eq!(desk.file(README)?, SENTENCE.replace("LIMIT", "UPLOAD"));
    assert_eq!(
        std::fs::metadata(&sheet)?.permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(app.finder.found(), count(1, 1), "searched again");
    app.undo(&desk)?;
    assert_eq!(app.said(), "Put back 3 in 2 files");
    assert_eq!(
        (desk.file(LIMIT)?, desk.file(README)?),
        (CODE.to_owned(), SENTENCE.to_owned())
    );
    assert!(!app.finder.can_undo());
    Ok(())
}

/// Dies with any switch read backwards or not at all.
#[test]
fn case_word_and_regex_choose_the_lines() -> TestResult {
    let text = "limit\nLimit x\nunlimited\nétélimit\nlimit_a\nfoo(limit)\nl.mit\nLÉ lé\n";
    let desk = Desk::new(&[("a.txt", text.as_bytes())])?;
    let lines = |query: &str, case: bool, word: bool, regex: bool| {
        let query = Query {
            query: query.to_owned(),
            case,
            word,
            regex,
            ..Query::default()
        };
        let app = App::searched(&desk, query);
        app.lines()
            .into_iter()
            .map(|(_, line)| line)
            .collect::<Vec<_>>()
    };
    assert_eq!(lines("limit", false, false, false), [1, 2, 3, 4, 5, 6]);
    assert_eq!(lines("limit", true, false, false), [1, 3, 4, 5, 6]);
    assert_eq!(lines("limit", false, true, false), [1, 2, 6]);
    assert_eq!(
        lines("(limit", false, true, false),
        [6],
        "a mark at the edge is no word"
    );
    assert_eq!(lines("l.mit", false, false, false), [7]);
    assert_eq!(lines("^l.mit$", false, false, true), [1, 7]);
    assert_eq!(lines("lé", false, false, false), [8]);
    let app = App::searched(
        &desk,
        Query {
            regex: true,
            ..words("(limit")
        },
    );
    let why = app
        .finder
        .refused()
        .ok_or("a broken pattern was searched for")?;
    assert!(why.contains("unclosed group"), "{why}");
    assert!(!app.finder.searching());
    Ok(())
}

/// Dies with a bare name matched only at the top, a brace split at its comma, or a folder that
/// does not cover what is in it.
#[test]
fn in_and_skip_name_files_folders_and_globs() -> TestResult {
    let names = ["Cargo.lock", "a/b.rs", "a/target/c.ts", "é/b.rs", "z.tsx"];
    let files: Vec<(&str, &[u8])> = names
        .iter()
        .map(|name| (*name, b"LIMIT\n".as_slice()))
        .collect();
    let desk = Desk::new(&files)?;
    let found = |include: &str, exclude: &str| {
        let query = Query {
            include: include.to_owned(),
            exclude: exclude.to_owned(),
            ..words("LIMIT")
        };
        let app = App::searched(&desk, query);
        app.lines()
            .into_iter()
            .map(|(path, _)| path)
            .collect::<Vec<_>>()
    };
    assert_eq!(found("", "").len(), 5);
    assert_eq!(found("", "target, *.lock"), ["z.tsx", "a/b.rs", "é/b.rs"]);
    assert_eq!(found("*.{ts,tsx}", ""), ["z.tsx", "a/target/c.ts"]);
    assert_eq!(found("./a/", ""), ["a/b.rs", "a/target/c.ts"]);
    assert_eq!(found("a/target", ""), ["a/target/c.ts"]);
    assert_eq!(found("é, z.tsx", "*.tsx"), ["é/b.rs"]);
    let app = App::searched(
        &desk,
        Query {
            include: "a[".to_owned(),
            ..words("LIMIT")
        },
    );
    assert!(
        app.finder
            .refused()
            .is_some_and(|why| why.starts_with("a[: "))
    );
    Ok(())
}

/// Dies with `$1a` read as a capture named `1a`, whose text is nothing: the replace would delete.
#[test]
fn a_replacement_reads_captures_and_leaves_every_other_dollar() -> TestResult {
    let cases = [
        ("$2, $1", "b, a"),
        ("$1x", "ax"),
        ("${1}2", "a2"),
        ("${last}!", "b!"),
        ("$0$0", "a-ba-b"),
        ("$9 $HOME ${no} $", "$9 $HOME ${no} $"),
        ("$$1", "$1"),
    ];
    for (put, want) in cases {
        let desk = Desk::new(&[("a.txt", "é a-b;\n".as_bytes())])?;
        let query = Query {
            regex: true,
            ..replacing("(a)-(?P<last>b)", put)
        };
        App::searched(&desk, query).replace(&desk)?;
        assert_eq!(desk.file("a.txt")?, format!("é {want};\n"), "{put}");
    }
    let desk = Desk::new(&[("a.txt", b"a-b\n")])?;
    App::searched(&desk, replacing("a-b", "$1")).replace(&desk)?;
    assert_eq!(desk.file("a.txt")?, "$1\n", "plain text is put as typed");
    Ok(())
}

/// Dies with the file's own text searched under unsaved words, or the replace written over it.
#[test]
fn unsaved_words_are_searched_and_changed_in_place_of_the_file() -> TestResult {
    let desk = Desk::small()?;
    let typed = "fn mine() { LIMIT; LIMIT } // 日本\n";
    desk.draft(LIMIT, typed)?;
    let mut app = App::searched(&desk, replacing("LIMIT", "UPLOAD"));
    let found: Vec<_> = (app.finder.files().iter())
        .map(|file| (file.path.as_str(), file.unsaved, file.hits.len()))
        .collect();
    assert_eq!(found, [(README, false, 1), (LIMIT, true, 1)]);
    app.replace(&desk)?;
    assert_eq!(app.said(), "Replaced 3 in 2 files");
    assert_eq!(desk.file(LIMIT)?, CODE, "the file waits for a save");
    assert_eq!(desk.drafted(LIMIT)?, Some(typed.replace("LIMIT", "UPLOAD")));
    app.undo(&desk)?;
    assert_eq!(desk.drafted(LIMIT)?.as_deref(), Some(typed));
    Ok(())
}

/// Dies with the files before the moved one written, or an undo made over newer words.
#[test]
fn one_file_that_moved_means_nothing_is_written() -> TestResult {
    let desk = Desk::small()?;
    let mut app = App::searched(&desk, replacing("LIMIT", "UPLOAD"));
    desk.put(LIMIT, b"LIMIT moved\n")?;
    app.replace(&desk)?;
    let nothing = "Nothing was replaced: src/rate_limit.rs changed since";
    assert_eq!(app.said(), nothing);
    assert_eq!(desk.file(README)?, SENTENCE);
    assert_eq!(app.finder.found(), count(2, 2), "the new text was searched");
    app.replace(&desk)?;
    assert_eq!(desk.file(LIMIT)?, "UPLOAD moved\n");
    desk.draft(README, "typed since\n")?;
    app.undo(&desk)?;
    assert_eq!(app.said(), "Nothing was put back: README.md changed since");
    assert_eq!(desk.file(LIMIT)?, "UPLOAD moved\n");
    assert!(app.finder.can_undo(), "it can be tried again");
    Ok(())
}

/// Dies with a stop half way reported as all made or none, or with no way back for what was made.
#[test]
fn a_write_that_stops_half_way_names_what_was_made_and_what_was_not() -> TestResult {
    let files = ["a.txt", "b.txt", "c.txt"].map(|name| (name, b"LIMIT\n".as_slice()));
    let desk = Desk::new(&files)?;
    let mut app = App::searched(&desk, replacing("LIMIT", "é"));
    let asked = app.finder.replace("s").ok_or("nothing to replace")?;
    let mut held = |file: &Path| {
        if file.ends_with("b.txt") {
            let _late = std::fs::write(file, "another program's\n");
        }
    };
    let result = answer_after(&desk.home, &desk.root, &asked.files, &asked.ask, &mut held)?;
    let states: Vec<&EditState> = result.files.iter().map(|file| &file.state).collect();
    assert_eq!(
        states,
        [&EditState::Made, &EditState::Moved, &EditState::Untouched]
    );
    app.finder.changed(Ok(result));
    app.settle(&desk);
    assert_eq!(app.said(), "Replaced 1 in 1 file: b.txt changed since");
    let now = files.map(|(name, _)| desk.file(name).unwrap_or_default());
    assert_eq!(now, ["é\n", "another program's\n", "LIMIT\n"]);
    app.undo(&desk)?;
    assert_eq!(desk.file("a.txt")?, "LIMIT\n");
    Ok(())
}

/// Dies with a page short of its limit, a match lost or shown twice where two pages meet, or the
/// end of the list not said.
#[test]
fn pages_meet_and_the_last_match_listed_is_named() -> TestResult {
    for (matches, pages, capped) in [
        (SEARCH_PAGE, 1, false),
        (SEARCH_PAGE + 1, 2, false),
        (SEARCH_TOTAL, 10, false),
        (SEARCH_TOTAL + 1, 10, true),
    ] {
        // Files of 300 lines, so a page ends inside one.
        let text = |n: usize| (0..n).map(|n| format!("é LIMIT {n}\n")).collect::<String>();
        let texts: Vec<(String, String)> = (0..matches.div_ceil(300))
            .map(|at| (format!("{at:03}.txt"), text(300.min(matches - at * 300))))
            .collect();
        let files: Vec<(&str, &[u8])> = (texts.iter())
            .map(|(name, text)| (name.as_str(), text.as_bytes()))
            .collect();
        let desk = Desk::new(&files)?;
        let mut finder = Finder::new("app".to_owned());
        finder.want(words("LIMIT"));
        let mut asked = 0_usize;
        while let Some((ask, params)) = finder.ask("s") {
            asked += 1;
            finder.answered(ask, desk.page(&params.query, params.after));
        }
        let listed = matches.min(SEARCH_TOTAL);
        assert_eq!(
            (asked, finder.found()),
            (pages, count(listed, listed.div_ceil(300)))
        );
        let lines = finder
            .files()
            .iter()
            .map(|file| file.hits.len())
            .sum::<usize>();
        assert_eq!(lines, listed);
        let rows = finder.cut();
        assert_eq!(rows.len(), usize::from(capped), "{matches}: {rows:?}");
        if capped {
            assert_eq!(
                rows,
                [
                    "[… the first 5000 matches are listed, and there are more (SEARCH_TOTAL 5000); narrow the search with In or Skip]"
                ]
            );
        }
    }
    Ok(())
}

/// Dies with the rest of an answer built on a folder it no longer describes.
#[test]
fn a_page_whose_file_is_gone_starts_over() -> TestResult {
    let line = "LIMIT\n".repeat(SEARCH_PAGE + 1);
    let desk = Desk::new(&[("a.txt", line.as_bytes()), ("b.txt", b"LIMIT\n")])?;
    let mut app = App::searched(&desk, Query::default());
    app.finder.want(words("LIMIT"));
    let (ask, params) = app.finder.ask("s").ok_or("no ask")?;
    app.finder
        .answered(ask, desk.page(&params.query, params.after));
    std::fs::remove_file(desk.root.join("a.txt"))?;
    app.settle(&desk);
    assert_eq!(app.lines(), [("b.txt".to_owned(), 1)]);
    Ok(())
}

/// Dies with a long line sent whole, cut inside a character, or cut with its match outside.
#[test]
fn a_long_line_is_shown_round_its_match_and_says_so() -> TestResult {
    let whole = format!("LIMIT{}", "é".repeat(SEARCH_LINE - 5));
    let over = format!("{}LIMIT{}", "日".repeat(1000), "é".repeat(1000));
    let past = format!("{whole}é");
    let text = format!("    {whole}\n{past}\n{over}\n");
    let desk = Desk::new(&[("a.txt", text.as_bytes())])?;
    let mut app = App::searched(&desk, replacing("LIMIT", "UPLOAD"));
    let hits = app.finder.files().first().ok_or("no file")?.hits.clone();
    let [short, past, long] = hits.as_slice() else {
        return Err("three lines".into());
    };
    assert_eq!(
        (&short.text, &short.cut),
        (&whole, &None),
        "indentation is left off"
    );
    assert_eq!(past.text, whole);
    let row = "[… 400 of 401 characters shown (SEARCH_LINE 400); open the file for the rest]";
    assert_eq!(past.cut.as_deref(), Some(row));
    assert_eq!(long.text.chars().count(), SEARCH_LINE);
    assert!(long.text.contains("日LIMITé"));
    let row = "[… 400 of 2005 characters shown (SEARCH_LINE 400); open the file for the rest]";
    assert_eq!(long.cut.as_deref(), Some(row));
    assert!(
        long.pieces()
            .contains(&yi_types::search::Piece::Match("LIMIT"))
    );
    app.replace(&desk)?;
    assert_eq!(desk.file("a.txt")?, text.replace("LIMIT", "UPLOAD"));
    Ok(())
}

/// Dies with a file left out and not said, or one at the size limit left out.
#[test]
fn files_that_are_not_searched_are_counted() -> TestResult {
    let mut fits = b"LIMIT\n".to_vec();
    fits.resize(MAX_DRAFT, b'x');
    let over = [fits.as_slice(), b"x"].concat();
    let desk = Desk::new(&[
        ("fits.txt", &fits),
        ("over.txt", &over),
        ("latin.txt", b"LIMIT \xe9t\xe9\n"),
        ("nul.bin", b"LIMIT\0"),
    ])?;
    let app = App::searched(&desk, words("LIMIT"));
    assert_eq!(app.lines(), [("fits.txt".to_owned(), 1)]);
    assert_eq!(
        app.finder.cut(),
        [
            "[… 1 file over 2 MiB not searched (MAX_DRAFT 2097152 bytes); use rg in a terminal for them]",
            "[… 2 files not UTF-8 text, so not searched; use rg -a in a terminal for them]",
        ]
    );
    Ok(())
}

#[test]
fn a_search_that_was_stopped_shows_nothing_and_is_asked_again() -> TestResult {
    let desk = Desk::small()?;
    let page = search(&desk.home, &desk.root, &words("LIMIT"), None, &|| true)?;
    assert!(page.stopped && page.files.is_empty());
    let mut finder = Finder::new("app".to_owned());
    finder.want(words("LIMI"));
    let (older, _) = finder.ask("s").ok_or("no ask")?;
    finder.want(words("LIMIT"));
    let (newer, params) = finder
        .ask("s")
        .ok_or("a newer search waits for the older one")?;
    finder.answered(newer, desk.page(&params.query, params.after));
    finder.answered(older, Ok(page));
    assert_eq!(
        finder.found(),
        count(5, 2),
        "the older answer changed the newer one"
    );
    Ok(())
}

fn one(path: &str, text: &str, edits: &[(usize, usize, &str)]) -> FileEdits {
    let edit = |(id, (at, cut, put)): (usize, &(usize, usize, &str))| Edit {
        id: id.to_string(),
        at: *at,
        cut: *cut,
        put: (*put).to_owned(),
    };
    FileEdits {
        path: path.to_owned(),
        hash: Some(hash(text.as_bytes())),
        edits: edits.iter().enumerate().map(edit).collect(),
    }
}

/// Each bad file comes with a good one, which must be left as it was.
#[test]
fn a_set_with_one_bad_edit_is_refused_whole() -> TestResult {
    let desk = Desk::small()?;
    desk.put(".git/config", b"[core]\n")?;
    desk.put("latin.txt", b"\xe9t\xe9\n")?;
    std::fs::write(desk.home.join("key"), "secret\n")?;
    let good = one(
        README,
        "LIMIT sets how many.\nOne line.\n",
        &[(0, 5, "UPLOAD")],
    );
    let japanese = CODE.find('日').ok_or("no 日")?;
    let bad = [
        (one(LIMIT, CODE, &[(3, 6, "a"), (5, 1, "b")]), "overlaps"),
        (
            one(LIMIT, CODE, &[(japanese + 1, 2, "a")]),
            "splits a character",
        ),
        (
            one(LIMIT, CODE, &[(CODE.len(), 1, "a")]),
            "ends past the text",
        ),
        (one(LIMIT, CODE, &[(1, usize::MAX, "")]), "out of the text"),
        (
            one(LIMIT, CODE, &[(0, 0, &"x".repeat(MAX_DRAFT))]),
            "MAX_DRAFT",
        ),
        (one(".git/config", "[core]\n", &[(0, 0, "a")]), ""),
        (one("latin.txt", "", &[(0, 0, "a")]), "not UTF-8"),
        (one("../home/key", "secret\n", &[(0, 0, "a")]), "outside"),
        (
            one(
                "./README.md",
                "LIMIT sets how many.\nOne line.\n",
                &[(6, 0, "a")],
            ),
            "named twice",
        ),
    ];
    for (bad, why) in bad {
        let files = [good.clone(), bad];
        let result = answer(
            &desk.home,
            &desk.root,
            &files,
            &EditsAsk::Apply { keep: None },
        )?;
        let [first, second] = result.files.as_slice() else {
            return Err("two files".into());
        };
        assert_eq!(
            (&first.state, &second.state),
            (&EditState::Untouched, &EditState::Refused),
            "{why}"
        );
        let said = second.why.as_deref().unwrap_or_default();
        assert!(said.contains(why) && !said.is_empty(), "{why}: {said}");
        assert!(result.undo.is_empty());
        assert_eq!(desk.file(README)?, SENTENCE, "{why}");
        assert_eq!(desk.file(".git/config")?, "[core]\n");
    }
    let unnamed = FileEdits {
        hash: None,
        ..good.clone()
    };
    let refused = answer(
        &desk.home,
        &desk.root,
        &[unnamed],
        &EditsAsk::Apply { keep: None },
    );
    assert!(refused.is_err_and(|why| why.contains("names the text")));
    let gone = one("gone.txt", "", &[(0, 0, "a")]);
    let result = answer(
        &desk.home,
        &desk.root,
        &[good, gone],
        &EditsAsk::Apply { keep: None },
    )?;
    let states: Vec<&EditState> = result.files.iter().map(|file| &file.state).collect();
    assert_eq!(states, [&EditState::Untouched, &EditState::Moved]);
    Ok(())
}

/// Dies with a line end the edit did not touch changed, or one lost by an undo of the last `\n`.
#[test]
fn line_ends_are_kept_through_an_edit_and_its_undo() -> TestResult {
    let cases = [
        ("a\r\nb\nc\n", "a\r\nb\nc\n", (0, 1, "é"), "é\r\nb\nc\n"),
        ("a\r\nb\r\n", "a\nb\n", (0, 1, "x\ny"), "x\r\ny\r\nb\r\n"),
        ("a\r\n", "a\n", (0, 2, "a"), "a"),
    ];
    for (disk, text, edit, want) in cases {
        let desk = Desk::new(&[("a.txt", disk.as_bytes())])?;
        let apply = EditsAsk::Apply { keep: None };
        let files = [one("a.txt", text, &[edit])];
        let made = answer(&desk.home, &desk.root, &files, &apply)?;
        assert_eq!(desk.file("a.txt")?, want);
        let undone = answer(&desk.home, &desk.root, &made.undo, &apply)?;
        assert_eq!(undone.stopped().count(), 0, "{undone:?}");
        assert_eq!(desk.file("a.txt")?, disk);
    }
    Ok(())
}

/// Dies with a preview that writes, or a cut diff that does not say so.
#[test]
fn a_preview_shows_each_file_and_writes_nothing() -> TestResult {
    let desk = Desk::small()?;
    let file = FileEdits {
        hash: None,
        ..one(LIMIT, CODE, &[(CODE.len(), 0, "// é\n")])
    };
    let seen = answer(&desk.home, &desk.root, &[file], &EditsAsk::Preview)?;
    let row = seen.files.first().ok_or("no file")?;
    assert_eq!(
        (&row.state, row.hash.as_str()),
        (&EditState::Ready, hash(CODE.as_bytes()).as_str())
    );
    assert!(
        row.diff
            .as_ref()
            .is_some_and(|diff| diff.contains("\n+// é\n")),
        "{row:?}"
    );
    assert!(seen.undo.is_empty());
    assert_eq!(desk.file(LIMIT)?, CODE);
    let long = "x\n".repeat(PREVIEW_BYTES / 2);
    let files = [
        one(
            README,
            "LIMIT sets how many.\nOne line.\n",
            &[(0, 0, &long)],
        ),
        one(LIMIT, CODE, &[(0, 0, "a\n")]),
    ];
    let seen = answer(&desk.home, &desk.root, &files, &EditsAsk::Preview)?;
    for row in &seen.files {
        let diff = row.diff.as_deref().unwrap_or_default();
        let last = diff.lines().last().unwrap_or_default();
        assert!(
            last.starts_with("[… ") && last.contains("PREVIEW_BYTES 524288"),
            "{last}"
        );
    }
    Ok(())
}

/// Dies with the check and the writes of one set open to another's: a file of each.
#[test]
fn two_apps_replacing_at_once_leave_one_whole_change() -> TestResult {
    let names: Vec<String> = (0..12).map(|n| format!("{n:02}.txt")).collect();
    let files: Vec<(&str, &[u8])> = names
        .iter()
        .map(|name| (name.as_str(), "é LIMIT\n".as_bytes()))
        .collect();
    let desk = Desk::new(&files)?;
    let puts: Vec<String> = (0..8).map(|n| format!("APP{n}")).collect();
    let said: Vec<String> = std::thread::scope(|scope| {
        let apps: Vec<_> = (puts.iter())
            .map(|put| {
                let mut app = App::searched(&desk, replacing("LIMIT", put));
                let desk = &desk;
                scope.spawn(move || {
                    let _nothing_to_replace = app.replace(desk);
                    app.said().to_owned()
                })
            })
            .collect();
        apps.into_iter()
            .map(|app| app.join().unwrap_or_default())
            .collect()
    });
    let won: Vec<&String> = said
        .iter()
        .filter(|said| *said == "Replaced 12 in 12 files")
        .collect();
    assert_eq!(won.len(), 1, "{said:?}");
    let now: std::collections::BTreeSet<String> =
        names.iter().flat_map(|name| desk.file(name)).collect();
    assert_eq!(now.len(), 1, "{now:?}");
    Ok(())
}
