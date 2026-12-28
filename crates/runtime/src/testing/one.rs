//! One test under the debugger: the command line that runs it alone, with nothing of its runner's
//! to end it while it is held, and the line it stops at first.

use std::path::Path;

use yi_types::testing::{Found, outline};

use super::runners::{Kind, Marks, Pick, Unit, titled, under};

/// A test as the debugger is asked for it: its words, the folder it runs in, and its first line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub argv: Vec<String>,
    pub cwd: String,
    pub stop: (String, u64),
}

/// Longer than a person looks at one line: a test held is not one that hangs.
const HELD: &str = "86400000";

/// Why no debugger runs a test of this kind.
pub(super) fn refused(kind: Kind) -> Option<&'static str> {
    (kind == Kind::Go).then_some(
        "Go tests cannot be debugged here yet: Yi's debugger runs Rust, Python and JavaScript.",
    )
}

/// The one test `pick` of `unit`; `built` is the program cargo put it in and its name there.
pub(super) fn launch(
    marks: &Marks<'_>,
    unit: &Unit,
    pick: &Pick,
    built: Option<(String, String)>,
    stop: u64,
) -> Result<Launch, String> {
    let words = unit.program.clone()?;
    let mut argv = Vec::new();
    let mut folder = unit.dir.clone();
    let file = under(&unit.dir, &pick.path).to_owned();
    let mut say = |words: &[&str]| argv.extend(words.iter().map(|word| (*word).to_owned()));
    match unit.kind {
        Kind::Nextest | Kind::Cargo => {
            let Some((program, full)) = built else {
                return Err(format!(
                    "Cargo built no test named {}. It may need a feature that is off.",
                    pick.name
                ));
            };
            // With one thread the harness prints nothing over a test that runs past a minute.
            say(&[
                &text(&marks.root.join(&unit.dir).join(program)),
                &full,
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ]);
            // Where cargo runs it: a test opens its files from there.
            folder = marks.package(&pick.path).map_or(folder, |(dir, _)| dir);
        }
        Kind::Pytest => {
            // Whole, as the debugger takes a file of that name in the folder before one on PATH.
            let (program, rest) = words.split_first().ok_or("no pytest")?;
            let whole = yi_tools::host_path(program, marks.root);
            say(&[&whole.map_or_else(|| program.clone(), |whole| text(&whole))]);
            say(&rest.iter().map(String::as_str).collect::<Vec<_>>());
            say(&["-s", &[&file, "::", &pick.name].concat()]);
        }
        Kind::Vitest | Kind::Jest => {
            // `node_modules/.bin/vitest` is a shell script where pnpm made it.
            let modules = (words.first()).and_then(|bin| Path::new(bin).ancestors().nth(2));
            let modules = modules.ok_or("its folder has no node_modules")?;
            let filter = ["^", &titled(&pick.name), "$"].concat();
            if unit.kind == Kind::Vitest {
                say(&["node", &text(&modules.join("vitest/vitest.mjs")), "run"]);
                say(&["--testTimeout", HELD, "--hookTimeout", HELD]);
                say(&["-t", &filter, &file]);
            } else {
                say(&["node", &text(&modules.join("jest/bin/jest.js"))]);
                say(&["--runInBand", "--testTimeout", HELD, "-t", &filter]);
                say(&["--runTestsByPath", &file]);
            }
        }
        Kind::Go => return Err(refused(Kind::Go).unwrap_or_default().to_owned()),
    }
    Ok(Launch {
        argv,
        cwd: text(&marks.root.join(folder)),
        stop: (text(&marks.root.join(&pick.path)), stop),
    })
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Builds the tests of `package` and has each name its own, its program said over them.
pub(super) fn listed(package: &str) -> String {
    format!(
        "cargo test --color never --tests -p {} -- --list --format terse",
        yi_types::debug::quoted(package)
    )
}

/// The first line inside the test on `line`: its own is run as the file is read, by Python and
/// by Node, before any test is. The line itself where the body is not seen to begin.
pub(super) fn body(path: &str, text: &str, line: usize) -> usize {
    let python = path.ends_with(".py");
    let next = outline(path, text)
        .into_iter()
        .map(|Found { line, .. }| line);
    let next = next.filter(|next| *next > line).min().unwrap_or(usize::MAX);
    let mut rows = (text.lines().map(str::trim).zip(1..))
        .skip_while(|(_, at)| *at < line)
        .take_while(|(_, at)| *at < next);
    // Written on one line it has no line inside, and the next one to open is another's.
    let more = |row: &str| row.ends_with(['{', ':', '(', ',', '[']);
    if !rows.clone().next().is_some_and(|(row, _)| more(row)) {
        return line;
    }
    let opens = |row: &str| match path.rsplit_once('.').map_or("", |(_, kind)| kind) {
        "py" => row.ends_with(':'),
        "rs" => row.ends_with('{'),
        _ => row.ends_with('{') && (row.contains("=>") || row.contains("function")),
    };
    if !rows.any(|(row, _)| opens(row)) {
        return line;
    }
    let mut quote: Option<&str> = None;
    let first = rows.find(|(row, _)| {
        if let Some(open) = quote {
            quote = Some(open).filter(|open| !row.contains(open));
            return false;
        }
        let words = row.trim_start_matches(['r', 'R', 'u', 'U']);
        let opened = ["\"\"\"", "'''"]
            .into_iter()
            .find(|open| python && words.starts_with(open));
        if let Some(open) = opened {
            let whole = words
                .get(open.len()..)
                .is_some_and(|rest| rest.contains(open));
            quote = Some(open).filter(|_| !whole);
            return false;
        }
        let comment = match python {
            true => row.starts_with('#'),
            false => row.starts_with("//") || row.starts_with("/*") || row.starts_with('*'),
        };
        !row.is_empty() && !comment
    });
    first.map_or(line, |(_, at)| at)
}
