//! Language help in the console's editor, end to end: the built binary's own keys and frames, a
//! real `yi serve`, and a scripted language server in place of an installed one.

use std::error::Error;
use std::path::Path;

use serde_json::{Value, json};

use crate::console_drive::run_console;
use crate::daemon::spawn_daemon;
use crate::lsp_wire::folder;
use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

/// A session, then the file of [`folder`] with its server up: `i32 é` is a problem on line 2.
const OPEN: &str = "wait-frame 8000 no sessions for this root\n\
     key alt-n\n\
     wait-frame 8000 ask below, or start with\n\
     key alt-/\n\
     type e src/lib.rs\n\
     key enter\n\
     wait-frame 15000 1 error\n";

fn span(line: u32, from: u32, to: u32) -> Value {
    json!({"start": {"line": line, "character": from}, "end": {"line": line, "character": to}})
}

fn script() -> Value {
    let put = |name: &str| {
        json!({"label": name, "kind": 2, "detail": "fn() -> i32", "textEdit": {
            "newText": name, "range": span(1, 23, 23)}})
    };
    let symbol = |name: &str, kind: u32, line: u32| {
        json!({"name": name, "kind": kind, "range": span(line, 0, 2),
               "selectionRange": span(line, 0, 2)})
    };
    let place = |line: u32| json!({"uri": "$ROOT/src/lib.rs", "range": span(line, 3, 7)});
    let named = |line: u32, to: u32| json!({"range": span(line, 8, to), "newText": "né"});
    json!({
        "initialize": [{"result": {"capabilities": {
            "textDocumentSync": 1, "hoverProvider": true, "definitionProvider": true,
            "referencesProvider": true, "documentSymbolProvider": true,
            "workspaceSymbolProvider": true,
            "renameProvider": true, "diagnosticProvider": {
                "interFileDependencies": false, "workspaceDiagnostics": false},
            "completionProvider": {"triggerCharacters": ["."]},
            "signatureHelpProvider": {"triggerCharacters": ["("]},
        }}}],
        "textDocument/diagnostic": [{"result": {"kind": "full", "items": [
            {"range": span(1, 19, 22), "severity": 1, "message": "no value called val"},
        ]}}],
        "textDocument/completion": [{"result": [put("first"), put("second"), put("third")]}],
        "textDocument/signatureHelp": [{"result": {"signatures": [
            {"label": "val(é: i32, b: i32)", "parameters": [{"label": "é: i32"}, {"label": "b: i32"}]},
        ], "activeSignature": 0, "activeParameter": 0}}],
        "textDocument/hover": [{"result": {"contents": {
            "kind": "markdown", "value": "`let 日本: &str`\n\nThe crab."}}}],
        "textDocument/definition": [{"result": [place(0)]}],
        "textDocument/references": [{"result": [place(0), place(2)]}],
        "textDocument/rename": [{"result": {"changes": {"$ROOT/src/lib.rs": [named(1, 10)]}}}],
        "workspace/symbol": [{"result": [{"name": "tail", "kind": 12, "location": place(2)}]}],
        "textDocument/documentSymbol": [{"result": [symbol("main", 12, 0), symbol("tail", 12, 2)]}],
    })
}

/// Plays `steps` over the open file and gives back the rows of every screen it drew. The steps
/// wait for what each key brings, so a drive that ends well has seen it all.
fn play(trust: &str, steps: &str) -> Result<Vec<Vec<String>>, Box<dyn Error>> {
    let dir = Scratch::new("yi-code")?;
    let root = folder(&dir, script(), trust)?;
    // The question about a folder must be whole on the narrowest common terminal.
    let size = if trust.is_empty() { "80x26" } else { "110x26" };
    played(&dir, &root, size, steps)
}

fn played(
    dir: &Scratch,
    root: &Path,
    size: &str,
    steps: &str,
) -> Result<Vec<Vec<String>>, Box<dyn Error>> {
    let (daemon, socket) = spawn_daemon(dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let frames = dir.join("frames");
    let said = frames.display().to_string();
    let script = format!("{OPEN}{steps}quit\n");
    let flags = ["--frames", &said, "--size", size];
    run_console(dir, &socket, root, &script, &flags)?;
    let files = crate::session_files::frame_entries(&frames)?;
    let read = files.iter().map(|file| {
        let text = std::fs::read_to_string(file.path())?;
        Ok(text.lines().map(str::to_owned).collect())
    });
    read.collect()
}

/// The row that holds `what` in the last screen that had it, and that screen.
fn seen<'a>(screens: &'a [Vec<String>], what: &str) -> Option<(usize, &'a Vec<String>)> {
    let rows =
        |rows: &'a Vec<String>| Some((rows.iter().position(|row| row.contains(what))?, rows));
    screens.iter().rev().find_map(rows)
}

/// Dies with Enter taken from the text before a completion is chosen, with the list over the line
/// being typed, with Escape closing nothing, or with Tab taking the keys out of the text.
#[test]
fn enter_is_the_texts_until_a_completion_is_chosen() -> TestResult {
    let screens = play(
        "restricted",
        "key down\nkey end\ntype .\n\
         wait-frame 8000 first\n\
         key escape\n\
         wait-frame 8000 !first\n\
         key backspace\ntype .\n\
         wait-frame 8000 second\n\
         key enter\n\
         wait-frame 8000 !second\n\
         wait-frame 8000 4 }\n\
         key backspace\nkey backspace\ntype .\n\
         wait-frame 8000 3 · ↓ chooses, then ↵\n\
         key tab\ntype 7\n\
         wait-frame 8000 val.   7\n\
         key ctrl-backspace\nkey backspace\ntype .\n\
         wait-frame 8000 3 · ↓ chooses, then ↵\n\
         key down\nkey down\n\
         wait-frame 8000 2 of 3\n\
         key tab\n\
         wait-frame 8000 val.second\n",
    )?;
    let (list, rows) = seen(&screens, "▸ second").ok_or("nothing was chosen")?;
    let line = rows.iter().position(|row| row.contains("; val."));
    assert!(line.is_some_and(|line| line < list), "{rows:#?}");
    Ok(())
}

/// Dies with a rename that undo takes back in halves, or a card or call that is not shown.
#[test]
fn a_rename_is_one_step_to_undo_and_a_card_says_what_a_name_is() -> TestResult {
    let end = "key right\n".repeat(20);
    let screens = play(
        "convenient",
        &format!(
            "key down\n{end}\
             key alt-i\n\
             wait-frame 8000 The crab.\n\
             key alt-r\n\
             wait-frame 8000 › val\n\
             key ctrl-u\ntype né\nkey enter\n\
             wait-frame 8000 let né =\n\
             wait-frame 8000 unsaved · kept safe\n\
             key ctrl-z\n\
             wait-frame 8000 !let né\n\
             wait-frame 8000 !unsaved\n\
             key end\ntype (\n\
             wait-frame 8000 val(é: i32, b: i32)\n"
        ),
    )?;
    let (card, rows) = seen(&screens, "The crab.").ok_or("no card")?;
    let line = rows.iter().position(|row| row.contains("; val"));
    assert!(line.is_some_and(|line| line < card), "{rows:#?}");
    let (_, rows) = seen(&screens, "● no value called val").ok_or("no problem is told")?;
    assert!(rows.iter().any(|row| row.contains("fake")), "{rows:#?}");
    Ok(())
}

/// Dies with a rename over two files that changes only the one on screen, or either before the
/// person saw it, with an undo that leaves one of them changed, or with one made no step of the
/// open file's own undo.
#[test]
fn a_rename_over_two_files_is_seen_before_it_is_made() -> TestResult {
    let mut script = script();
    let other = json!({"range": span(0, 6, 9), "newText": "né"});
    script["textDocument/rename"][0]["result"]["changes"]["$ROOT/src/menü.rs"] = json!([other]);
    let dir = Scratch::new("yi-code")?;
    let root = folder(&dir, script, "convenient")?;
    let menu = root.join("src/menü.rs");
    std::fs::write(&menu, "// 🦀 val\n")?;
    let end = "key right\n".repeat(20);
    let screens = played(
        &dir,
        &root,
        "110x26",
        &format!(
            "key down\n{end}\
             key alt-r\n\
             wait-frame 8000 › val\n\
             key ctrl-u\ntype né\nkey enter\n\
             wait-frame 8000 src/menü.rs\n\
             wait-frame 8000 2 of 2 in 2 files\n\
             key down\nkey space\n\
             wait-frame 8000 1 of 2 in 1 file ·\n\
             key space\n\
             type y\n\
             wait-frame 8000 Renamed 2 in 2 files · u puts it back\n\
             type u\n\
             wait-frame 8000 Put back 2 in 2 files\n\
             key escape\n\
             wait-frame 8000 !Changes\n\
             wait-frame 8000 ; val\n\
             key alt-r\n\
             wait-frame 8000 › val\n\
             key ctrl-u\ntype né\nkey enter\n\
             wait-frame 8000 2 of 2 in 2 files\n\
             type y\n\
             wait-frame 8000 Renamed 2 in 2 files\n\
             key escape\n\
             wait-frame 8000 let né =\n\
             key ctrl-z\n\
             wait-frame 8000 !let né\n"
        ),
    )?;
    let (_, rows) = seen(&screens, "Changes").ok_or("no list")?;
    assert!(
        rows.iter().any(|row| row.contains("[x] src/menü.rs")),
        "{rows:#?}"
    );
    // Made a second time over a change that was not taken back, it would be `nén`.
    assert_eq!(std::fs::read_to_string(&menu)?, "// 🦀 né\n");
    Ok(())
}

/// Dies with a list that does not take its row, a definition that is not gone to, or a symbol not
/// looked for as its name is typed. The cursor's place is read from the line the problem is on.
#[test]
fn a_name_is_followed_to_its_places() -> TestResult {
    let screens = play(
        "convenient",
        "key alt-a\n\
         wait-frame 8000 Outline\n\
         wait-frame 8000 ▸ main\n\
         key down\n\
         wait-frame 8000 ▸ tail\n\
         key enter\n\
         wait-frame 8000 !Outline\n\
         key up\n\
         wait-frame 8000 ● no value called val\n\
         key alt-u\n\
         wait-frame 8000 src/lib.rs:3\n\
         key escape\n\
         wait-frame 8000 !References\n\
         key alt-o\n\
         wait-frame 8000 1 error\n\
         key alt-m\ntype ta\n\
         wait-frame 8000 ▸ tail\n\
         key enter\n\
         key up\n\
         wait-frame 8000 ● no value called val\n",
    )?;
    let (_, rows) = seen(&screens, "References").ok_or("no list")?;
    assert!(
        rows.iter().any(|row| row.contains("▸ fn main() {")),
        "{rows:#?}"
    );
    Ok(())
}

/// Plays `steps` with a server that takes 2.1 s to answer `what`: it answers in order, so words it
/// offers after that, or a second problem, come behind that answer.
fn late(what: &str, steps: &str) -> TestResult {
    let mut script = script();
    script[what][0]["progress"] = json!(7);
    let one = json!({"range": span(0, 3, 7), "severity": 1, "message": "said after it"});
    script[what][0]["notify"] = json!([{"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
        "params": {"uri": "$ROOT/src/lib.rs", "diagnostics": [one]}}]);
    let dir = Scratch::new("yi-code")?;
    let root = folder(&dir, script, "restricted")?;
    let steps = format!("key down\nkey end\n{steps}");
    played(&dir, &root, "110x26", &steps)?;
    Ok(())
}

/// Dies with letters typed after a definition was asked for put on the line it is on, as in
/// `fn ZZmain() {`.
#[test]
fn a_definition_that_comes_late_leaves_the_cursor_where_it_types() -> TestResult {
    late(
        "textDocument/definition",
        "key alt-o\ntype .\n\
         wait-frame 20000 first\n\
         key escape\ntype ZZ\n\
         wait-frame 8000 val.ZZ\n",
    )
}

/// Dies with Escape leaving the question it was pressed for.
#[test]
fn escape_ends_a_definition_that_is_on_its_way() -> TestResult {
    late(
        "textDocument/definition",
        "key alt-o\nkey escape\n\
         wait-frame 20000 │ !1 fn main\n\
         type ZZ\n\
         wait-frame 8000 valZZ\n",
    )
}

/// Dies with a list of references that takes the keys of one who types on.
#[test]
fn references_that_come_late_take_no_keys() -> TestResult {
    late(
        "textDocument/references",
        "key alt-u\ntype .\n\
         wait-frame 20000 first\n\
         key escape\ntype QQ\n\
         wait-frame 8000 val.QQ\n\
         wait-frame 8000 !References\n",
    )
}

/// Dies with the question about the folder's own code asked where nobody can answer it, or asked
/// again once it is answered.
#[test]
fn the_folder_is_asked_about_once() -> TestResult {
    let screens = play(
        "",
        "wait-frame 8000 build scripts, for more help?\n\
         key alt-c\n\
         wait-frame 8000 Keep this folder's code off\n\
         key down\nkey enter\n\
         wait-frame 8000 !Run this folder's code\n\
         key alt-c\n\
         wait-frame 8000 Go to definition\n\
         wait-frame 8000 !Keep this folder's code off\n",
    )?;
    // The editor's rows of a terminal 80 cells wide, with the whole question.
    let (at, rows) = seen(&screens, "Run this folder's code, such as").ok_or("not asked")?;
    let ends = rows.iter().position(|row| row.contains("⌥c answers"));
    let asks = rows
        .get(at..=ends.ok_or("cut")?)
        .ok_or("no question")?
        .iter();
    let asks: Vec<&str> = asks.filter_map(|row| row.rsplit('│').nth(1)).collect();
    let asks: Vec<&str> = asks.into_iter().map(str::trim).collect();
    let whole = [yi_types::lang::MAY_IT_RUN, "⌥c answers"].join(" ");
    assert_eq!(asks.join(" "), whole, "{rows:#?}");
    let later = "Code written here later, by the agent too, then runs outside Yi's sandbox";
    assert!(whole.contains(later), "{whole}");
    Ok(())
}
