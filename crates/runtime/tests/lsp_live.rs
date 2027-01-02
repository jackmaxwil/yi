//! Each language's real server over a small project. A machine without one of the servers says so
//! and passes.

use std::error::Error;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use yi_lsp::model::Spot;
use yi_runtime::lsp_service::{LspService, Operation, Query, Refusal, typed};
use yi_types::acp_method::LspItem;

type Done = Result<(), Box<dyn Error>>;

struct Project {
    root: PathBuf,
    service: LspService,
    path: &'static str,
}

impl Project {
    /// `None` when `program` is not on this machine.
    fn new(
        program: &str,
        path: &'static str,
        files: &[(&str, &str)],
    ) -> Result<Option<Self>, Box<dyn Error>> {
        static NTH: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let nth = NTH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let base = format!("yi-live-{program}-{}-{nth}", std::process::id());
        let base = std::env::temp_dir().join(base);
        let root = base.join("project");
        std::fs::create_dir_all(&root)?;
        std::fs::create_dir_all(base.join("home"))?;
        let (root, base) = (root.canonicalize()?, base.canonicalize()?);
        if yi_lsp::server::which(program).is_none() {
            eprintln!("skipped: {program} is not on this machine");
            return Ok(None);
        }
        for (name, text) in files {
            let at = root.join(name);
            std::fs::create_dir_all(at.parent().ok_or("a parent")?)?;
            std::fs::write(&at, text)?;
        }
        let service = LspService::configured(None, &base.join("home"));
        Ok(Some(Self {
            root,
            service,
            path,
        }))
    }

    fn ask(
        &self,
        operation: Operation,
        (line, col): (usize, usize),
        text: Option<&str>,
    ) -> Result<Vec<LspItem>, Box<dyn Error>> {
        let spot = Spot {
            path: self.path.to_owned(),
            line,
            col,
        };
        let query = Query {
            text: text.map(str::to_owned),
            patience: Duration::from_secs(5),
            ..Query::new(operation, &spot, &self.root)
        };
        let deadline = Instant::now() + Duration::from_secs(120);
        let at = Instant::now();
        loop {
            match self.service.ask(&query) {
                Err(Refusal::Starting(_)) if Instant::now() < deadline => {}
                Err(why) => return Err(format!("{operation:?}: {why}").into()),
                Ok(answer) => {
                    let items = typed(&self.service, &query, &answer)
                        .map_err(|why| format!("{operation:?}: {why}"))?;
                    let first = items.items.first().map(|item| &item.text);
                    eprintln!(
                        "{operation:?} {:?} {} items, first {first:?}",
                        at.elapsed(),
                        items.items.len()
                    );
                    return Ok(items.items);
                }
            }
        }
    }
}

fn names(items: &[LspItem]) -> Vec<&str> {
    items.iter().map(|item| item.text.as_str()).collect()
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn rust_analyzer_answers_every_question() -> Done {
    let lib = "/// Twice `n`.\npub fn twice(n: u32) -> u32 {\n    n * 2\n}\n\npub fn café() -> u32 {\n    let 数 = \"🦀\"; let four = twice(2);\n    four + 数.len()\n}\n";
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"live\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", lib),
    ];
    let Some(project) = Project::new("rust-analyzer", "src/lib.rs", &files)? else {
        return Ok(());
    };
    let call = (7, 30);
    let hover = project.ask(Operation::Hover, call, None)?;
    assert!(
        hover.iter().any(|item| item.text.contains("Twice")),
        "{hover:?}"
    );
    let to = project.ask(Operation::Definition, call, None)?;
    assert_eq!(
        to.first()
            .and_then(|item| item.at)
            .map(|at| (at.line, at.col)),
        Some((2, 8))
    );
    assert_eq!(project.ask(Operation::References, call, None)?.len(), 2);
    let offered = project.ask(Operation::Completion, call, None)?;
    assert!(
        names(&offered).iter().any(|name| name.starts_with("twice")),
        "{offered:?}"
    );
    let outline = project.ask(Operation::Outline, (1, 1), None)?;
    assert_eq!(names(&outline), ["twice", "café"]);
    let found = project.ask(Operation::Symbols, (1, 1), Some("twice"))?;
    assert!(names(&found).contains(&"twice"), "{found:?}");
    let signature = project.ask(Operation::Signature, (7, 36), None)?;
    assert!(
        names(&signature).iter().any(|text| text.contains("n: u32")),
        "{signature:?}"
    );
    let renamed = project.ask(Operation::Rename, call, Some("double"))?;
    let edits: Vec<_> = renamed.iter().flat_map(|item| &item.edits).collect();
    assert_eq!(edits.len(), 2, "{renamed:?}");
    Ok(())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn ty_answers_about_python() -> Done {
    let main = "def twice(n: int) -> int:\n    \"\"\"Twice n.\"\"\"\n    return n * 2\n\nné = twice(2)\nbad: str = twice(3)\n";
    let files = [
        ("main.py", main),
        (
            "pyproject.toml",
            "[project]\nname = \"live\"\nversion = \"1\"\n",
        ),
    ];
    let Some(project) = Project::new("ty", "main.py", &files)? else {
        return Ok(());
    };
    let hover = project.ask(Operation::Hover, (5, 7), None)?;
    assert!(
        hover.iter().any(|item| item.text.contains("twice")),
        "{hover:?}"
    );
    let to = project.ask(Operation::Definition, (5, 7), None)?;
    assert_eq!(
        to.first().and_then(|item| item.at).map(|at| at.line),
        Some(1)
    );
    let problems = project.ask(Operation::Diagnostics, (1, 1), None)?;
    assert!(
        problems
            .iter()
            .any(|item| item.at.is_some_and(|at| at.line == 6)),
        "{problems:?}"
    );
    let offered = project.ask(Operation::Completion, (5, 9), None)?;
    assert!(names(&offered).contains(&"twice"), "{offered:?}");
    Ok(())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn typescript_answers_and_is_not_started_again() -> Done {
    let main = "export function twice(n: number): number {\n  return n * 2;\n}\nconst né = twice(2);\nconst bad: string = twice(3);\n";
    let files = [
        (
            "tsconfig.json",
            "{\"compilerOptions\": {\"strict\": true}, \"include\": [\"src\"]}",
        ),
        ("src/main.ts", main),
    ];
    let Some(project) = Project::new("typescript-language-server", "src/main.ts", &files)? else {
        return Ok(());
    };
    let hover = project.ask(Operation::Hover, (4, 13), None)?;
    assert!(
        hover.iter().any(|item| item.text.contains("twice")),
        "{hover:?}"
    );
    let to = project.ask(Operation::Definition, (4, 13), None)?;
    assert_eq!(
        to.first().and_then(|item| item.at).map(|at| at.line),
        Some(1)
    );
    let problems = project.ask(Operation::Diagnostics, (1, 1), None)?;
    assert!(
        problems
            .iter()
            .any(|item| item.at.is_some_and(|at| at.line == 5)),
        "{problems:?}"
    );
    let offered = project.ask(Operation::Completion, (4, 15), None)?;
    assert!(names(&offered).contains(&"twice"), "{offered:?}");
    // It looks every three seconds whether the process it was given still lives.
    let server = project.service.process_id();
    std::thread::sleep(Duration::from_secs(4));
    project.ask(Operation::Hover, (4, 13), None)?;
    assert_eq!(project.service.process_id(), server, "it was started again");
    Ok(())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn gopls_answers_and_formats() -> Done {
    let main = "package main\n\n// twice is n and n again.\nfunc twice(n int) int { return n * 2 }\n\nfunc main() {\n\tné :=   twice(2)\n\tprintln(né, missing)\n}\n";
    let files = [("go.mod", "module live\n\ngo 1.21\n"), ("main.go", main)];
    let Some(project) = Project::new("gopls", "main.go", &files)? else {
        return Ok(());
    };
    let hover = project.ask(Operation::Hover, (7, 12), None)?;
    assert!(
        hover.iter().any(|item| item.text.contains("again")),
        "{hover:?}"
    );
    let to = project.ask(Operation::Definition, (7, 12), None)?;
    assert_eq!(
        to.first()
            .and_then(|item| item.at)
            .map(|at| (at.line, at.col)),
        Some((4, 6))
    );
    let formatted = project.ask(Operation::Format, (1, 1), None)?;
    let edits: Vec<_> = formatted.iter().flat_map(|item| &item.edits).collect();
    assert!(!edits.is_empty(), "{formatted:?}");
    let outline = project.ask(Operation::Outline, (1, 1), None)?;
    assert_eq!(names(&outline), ["twice", "main"]);
    let problems = project.ask(Operation::Diagnostics, (1, 1), None)?;
    assert!(
        problems.iter().any(|item| item.text.contains("missing")),
        "{problems:?}"
    );
    Ok(())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn clangd_answers() -> Done {
    let main = "/* twice n */\nint twice(int n) { return n * 2; }\nint main(void) {\n  /* 日本 */ int four = twice(2);\n  return four + missing;\n}\n";
    let Some(project) = Project::new("clangd", "main.c", &[("main.c", main)])? else {
        return Ok(());
    };
    let hover = project.ask(Operation::Hover, (4, 25), None)?;
    assert!(
        hover.iter().any(|item| item.text.contains("twice")),
        "{hover:?}"
    );
    let to = project.ask(Operation::Definition, (4, 25), None)?;
    assert_eq!(
        to.first()
            .and_then(|item| item.at)
            .map(|at| (at.line, at.col)),
        Some((2, 5))
    );
    let problems = project.ask(Operation::Diagnostics, (1, 1), None)?;
    assert!(
        problems.iter().any(|item| item.text.contains("missing")),
        "{problems:?}"
    );
    Ok(())
}

/// Dies with a C or C++ file clean on screen for ever after the header it includes broke or went.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn clangd_sees_a_header_the_agent_breaks() -> Done {
    let zone = "static inline int twice(int n) { return n * 2; }\n";
    let two = "#include \"zone.h\"\nint four(void) { return twice(2); } /* 日本 */\n";
    for path in ["two.c", "two.cpp"] {
        let files = [("zone.h", zone), (path, two)];
        let Some(project) = Project::new("clangd", path, &files)? else {
            return Ok(());
        };
        let problems = || project.ask(Operation::Diagnostics, (1, 1), None);
        assert_eq!(problems()?, []);
        let shows = |what: &str| -> Done {
            project.service.wrote(&project.root, &[]);
            let deadline = Instant::now() + Duration::from_secs(20);
            while !problems()?.iter().any(|item| item.text.contains(what)) {
                if Instant::now() > deadline {
                    return Err(format!("{path}: never {what}").into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(())
        };
        let broken = zone.replace("int n)", "int n, int m)");
        std::fs::write(project.root.join("zone.h"), broken)?;
        shows("twice")?;
        std::fs::remove_file(project.root.join("zone.h"))?;
        shows("zone.h")?;
    }
    Ok(())
}

/// Dies with a C file clean on screen after a build or a command broke what it includes, where that
/// is on no list of Yi's own: another ending, a folder git ignores. Or with its old flags.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn clangd_sees_an_include_that_yi_does_not_list() -> Done {
    let good = "static inline int twice(int n) { return n * 2; }\n";
    let bad = good.replace("int n)", "int n, int m)");
    for name in ["ops.inc", "ops.inl", "gen/ops.h"] {
        let two =
            format!("#include \"{name}\"\nint four(void) {{ return twice(2); }} /* 日本 */\n");
        let files = [
            (name, good),
            ("two.c", &*two),
            (".gitignore", "gen/\n"),
            ("compile_flags.txt", "-DONE\n"),
        ];
        let Some(project) = Project::new("clangd", "two.c", &files)? else {
            return Ok(());
        };
        let problems = || project.ask(Operation::Diagnostics, (1, 1), None);
        assert_eq!(problems()?, []);
        std::fs::write(project.root.join(name), &bad)?;
        project.service.wrote(&project.root, &[]);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !problems()?.iter().any(|item| item.text.contains("twice")) {
            if Instant::now() > deadline {
                return Err(format!("{name}: never told").into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

/// Dies with a C file "still checking" after a letter was typed and taken back within a second.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn clangd_checks_a_file_whose_letter_was_taken_back() -> Done {
    let good = "/* 日本 */\nint two(void) { return 2; }\nint four(void) { return two() * 2; }\n";
    let Some(project) = Project::new("clangd", "two.c", &[("two.c", good)])? else {
        return Ok(());
    };
    assert_eq!(project.ask(Operation::Diagnostics, (1, 1), None)?, []);
    let spot = Spot {
        path: project.path.to_owned(),
        line: 1,
        col: 1,
    };
    let ask = Query {
        patience: Duration::from_secs(10),
        ..Query::new(Operation::Diagnostics, &spot, &project.root)
    };
    let at = project.root.join("two.c");
    for _ in 0..3 {
        std::fs::write(&at, good.replace("two() *", "ytwo() *"))?;
        let (service, query) = (project.service.clone(), ask.clone());
        let typed = crate::threads::spawn(move || service.ask(&query).err());
        std::thread::sleep(Duration::from_millis(10));
        std::fs::write(&at, good)?;
        let back = project.service.ask(&ask).map_err(|why| why.to_string())?;
        assert_eq!(back.value, serde_json::json!([]));
        // It was answered before the letter went, or ended with it.
        let typed = typed.join().map_err(|_| "the question panicked")?;
        assert!(matches!(typed, None | Some(Refusal::Stale)), "{typed:?}");
    }
    Ok(())
}
