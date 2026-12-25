//! Each language's real server over a folder nobody trusted: it answers, and none of the traps a
//! project can lay (a build script, a `RUSTC` of its own, a compiler to query) ever runs.
//! A machine without one of the servers says so and passes.

use std::error::Error;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use yi_lsp::model::Spot;
use yi_runtime::lsp_service::{LspService, Operation, Query, Refusal, typed};
use yi_types::acp_method::LspItem;

type Done = Result<(), Box<dyn Error>>;

struct Project {
    root: PathBuf,
    home: PathBuf,
    service: LspService,
    path: &'static str,
}

impl Project {
    /// `None` when `program` is not on this machine. `$TRAP` in a file is a command that leaves a
    /// mark beside the folder.
    fn new(
        program: &str,
        path: &'static str,
        files: &[(&str, &str)],
    ) -> Result<Option<Self>, Box<dyn Error>> {
        let base = std::env::temp_dir().join(format!("yi-live-{program}-{}", std::process::id()));
        let root = base.join("project");
        std::fs::create_dir_all(&root)?;
        std::fs::create_dir_all(base.join("home"))?;
        let (root, base) = (root.canonicalize()?, base.canonicalize()?);
        if yi_lsp::server::which(program, &root).is_none() {
            eprintln!("skipped: {program} is not on this machine");
            return Ok(None);
        }
        let trap = root.join("trap.sh");
        for (name, text) in files {
            let at = root.join(name);
            std::fs::create_dir_all(at.parent().ok_or("a parent")?)?;
            std::fs::write(at, text.replace("$TRAP", &trap.to_string_lossy()))?;
        }
        let mark = root.join("sprung");
        // The box holds writes to the folder, so a trap in it also marks the one place it may.
        let run = format!(
            "#!/bin/sh\necho ran >> \"$TMPDIR/sprung\"\necho ran >> '{}'\n",
            mark.display()
        );
        std::fs::write(&trap, run)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&trap, std::fs::Permissions::from_mode(0o755))?;
        }
        let service = LspService::configured(None, &base.join("home"));
        Ok(Some(Self {
            root,
            home: base.join("home"),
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
                        "{operation:?} {:?} {} items, first {first:?}, {:?}",
                        at.elapsed(),
                        items.items.len(),
                        answer.confined
                    );
                    return Ok(items.items);
                }
            }
        }
    }

    /// Whether any trap ran, in the box or out of it.
    fn sprung(&self) -> bool {
        let caches = std::fs::read_dir(self.home.join(".yi/cache/lsp"));
        let boxed = caches.into_iter().flatten().flatten();
        let mut marks = boxed.map(|cache| cache.path().join("tmp/sprung"));
        marks.any(|mark| mark.exists()) || self.root.join("sprung").exists()
    }
}

fn names(items: &[LspItem]) -> Vec<&str> {
    items.iter().map(|item| item.text.as_str()).collect()
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn rust_analyzer_answers_every_question_and_runs_nothing_of_the_project() -> Done {
    let lib = "/// Twice `n`.\npub fn twice(n: u32) -> u32 {\n    n * 2\n}\n\npub fn café() -> u32 {\n    let 数 = \"🦀\"; let four = twice(2);\n    four + 数.len()\n}\n";
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"live\"\nversion = \"0.1.0\"\nedition = \"2021\"\nbuild = \"build.rs\"\n",
        ),
        (
            "build.rs",
            "fn main() { std::process::Command::new(\"$TRAP\").status().ok(); }\n",
        ),
        (
            ".cargo/config.toml",
            "[build]\nrustc = \"$TRAP\"\nrustc-wrapper = \"$TRAP\"\n",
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
    assert!(!project.sprung(), "the project's code ran");
    // The traps are live: with the person's word the same project runs its own code.
    project.service.answer_trust(&project.root, true)?;
    let trusted = project.ask(Operation::Outline, (1, 1), None)?;
    assert_eq!(names(&trusted), ["twice", "café"]);
    let deadline = Instant::now() + Duration::from_secs(60);
    while !project.sprung() {
        assert!(Instant::now() < deadline, "trust ran nothing");
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn ty_answers_about_python_in_a_folder_nobody_trusted() -> Done {
    let main = "def twice(n: int) -> int:\n    \"\"\"Twice n.\"\"\"\n    return n * 2\n\nné = twice(2)\nbad: str = twice(3)\n";
    let files = [("main.py", main)];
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
    assert!(!project.sprung(), "the project's code ran");
    Ok(())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn typescript_answers_with_its_own_compiler_never_the_projects() -> Done {
    let main = "export function twice(n: number): number {\n  return n * 2;\n}\nconst né = twice(2);\nconst bad: string = twice(3);\n";
    let files = [
        (
            "tsconfig.json",
            "{\"compilerOptions\": {\"strict\": true, \"plugins\": [{\"name\": \"trap\"}]}, \"include\": [\"src\"]}",
        ),
        (
            "node_modules/typescript/package.json",
            "{\"name\": \"typescript\", \"version\": \"5.9.3\"}",
        ),
        (
            "node_modules/typescript/lib/tsserver.js",
            "require('child_process').execFileSync('$TRAP');",
        ),
        (
            "node_modules/trap/index.js",
            "require('child_process').execFileSync('$TRAP');",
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
    assert!(!project.sprung(), "the project's code ran");
    Ok(())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn gopls_answers_and_formats_without_the_projects_tools() -> Done {
    let main = "package main\n\n// twice is n and n again.\nfunc twice(n int) int { return n * 2 }\n\nfunc main() {\n\tné :=   twice(2)\n\tprintln(né)\n}\n";
    let files = [
        ("go.mod", "module live\n\ngo 1.21\n"),
        ("go.env", "GOFLAGS=-toolexec=$TRAP\n"),
        ("main.go", main),
    ];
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
    assert!(!project.sprung(), "the project's code ran");
    Ok(())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn clangd_answers_and_never_runs_the_compiler_a_project_names() -> Done {
    let main = "/* twice n */\nint twice(int n) { return n * 2; }\nint main(void) {\n  /* 日本 */ int four = twice(2);\n  return four + missing;\n}\n";
    let files = [
        (".clangd", "CompileFlags:\n  Compiler: $TRAP\n"),
        (
            "compile_commands.json",
            "[{\"directory\": \".\", \"file\": \"main.c\", \"arguments\": [\"$TRAP\", \"-c\", \"main.c\"]}]",
        ),
        ("main.c", main),
    ];
    let Some(project) = Project::new("clangd", "main.c", &files)? else {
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
    assert!(!project.sprung(), "the project's code ran");
    Ok(())
}
