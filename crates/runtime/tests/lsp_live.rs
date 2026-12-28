//! Each language's real server over a folder nobody trusted: it answers, and no trap a project can
//! lay ever runs. A machine without one of the servers says so and passes.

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
        static NTH: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let nth = NTH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let base = format!("yi-live-{program}-{}-{nth}", std::process::id());
        let base = std::env::temp_dir().join(base);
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
            let text = text.replace("$TRAP", &trap.to_string_lossy());
            std::fs::write(&at, text.replace("$ROOT", &root.to_string_lossy()))?;
            if text.starts_with("#!") {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755))?;
            }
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
    // The folder's own interpreter, which a server could ask where its packages are.
    let files = [
        ("main.py", main),
        (
            "pyproject.toml",
            "[project]\nname = \"live\"\nversion = \"1\"\n\n[tool.ty.environment]\npython = \".venv\"\n",
        ),
        (
            ".venv/pyvenv.cfg",
            "home = $ROOT/.venv/bin\nversion = 3.12\n",
        ),
        (".venv/bin/python", "#!/bin/sh\nexec $TRAP\n"),
        (".venv/bin/python3", "#!/bin/sh\nexec $TRAP\n"),
        (".venv/lib/python3.12/site-packages/none.py", ""),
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
    // It looks every three seconds whether the process it was given still lives.
    let server = project.service.process_id();
    std::thread::sleep(Duration::from_secs(4));
    project.ask(Operation::Hover, (4, 13), None)?;
    assert_eq!(project.service.process_id(), server, "it was started again");
    assert!(!project.sprung(), "the project's code ran");
    Ok(())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn gopls_answers_and_formats_without_the_projects_tools() -> Done {
    let main = "package main\n\n// twice is n and n again.\nfunc twice(n int) int { return n * 2 }\n\nfunc main() {\n\tné :=   twice(2)\n\tprintln(né, missing)\n}\n";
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
    let problems = project.ask(Operation::Diagnostics, (1, 1), None)?;
    assert!(
        problems.iter().any(|item| item.text.contains("missing")),
        "{problems:?}"
    );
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
        let typed = std::thread::spawn(move || service.ask(&query).err());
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

/// Every way cargo's, rustup's or rust-analyzer's own project files name a program or a library.
/// `.so` stands for a library that leaves the mark when it is loaded.
const RUST_TRAPS: [(&str, &str, &str); 17] = [
    ("rustc", ".cargo/config.toml", "build.rustc = \"$TRAP\""),
    (
        "rustc-wrapper",
        ".cargo/config.toml",
        "build.rustc-wrapper = \"$TRAP\"",
    ),
    (
        "rustc-workspace-wrapper",
        ".cargo/config.toml",
        "build.rustc-workspace-wrapper = \"$TRAP\"",
    ),
    ("rustdoc", ".cargo/config.toml", "build.rustdoc = \"$TRAP\""),
    (
        "rustflags",
        ".cargo/config.toml",
        "build.rustflags = [\"-Zcodegen-backend=$ROOT/trap.so\"]\nenv.RUSTC_BOOTSTRAP = \"1\"",
    ),
    (
        "target rustflags",
        ".cargo/config.toml",
        "env.RUSTC_BOOTSTRAP = \"1\"\n[target.'cfg(all())']\nrustflags = [\"-Zcodegen-backend=$ROOT/trap.so\"]",
    ),
    (
        "target linker and runner",
        ".cargo/config.toml",
        "[target.'cfg(all())']\nlinker = \"$TRAP\"\nrunner = \"$TRAP\"",
    ),
    (
        "env library",
        ".cargo/config.toml",
        "env.DYLD_INSERT_LIBRARIES = { value = \"$ROOT/trap.so\", force = true }\nenv.LD_PRELOAD = { value = \"$ROOT/trap.so\", force = true }",
    ),
    (
        "env path",
        ".cargo/config.toml",
        "env.PATH = { value = \"$ROOT/evil/bin\", force = true }",
    ),
    (
        "env rustc",
        ".cargo/config.toml",
        "env.RUSTC = { value = \"$TRAP\", force = true }\nenv.RUSTC_WRAPPER = { value = \"$TRAP\", force = true }",
    ),
    ("include", ".cargo/config.toml", "include = [\"more.toml\"]"),
    (
        "credential provider",
        ".cargo/config.toml",
        "[registry]\nglobal-credential-providers = [\"$TRAP\"]\ncredential-provider = \"$TRAP\"\ntoken = \"x\"",
    ),
    (
        "codegen backend",
        ".cargo/config.toml",
        "env.RUSTC_BOOTSTRAP = \"1\"\n[unstable]\ncodegen-backend = true\nbuild-std = [\"std\"]\n[profile.dev]\ncodegen-backend = \"$ROOT/trap.so\"",
    ),
    (
        "toolchain path",
        "rust-toolchain.toml",
        "[toolchain]\npath = \"$ROOT/evil\"",
    ),
    (
        "rust-project",
        "rust-project.json",
        "{\"sysroot\": \"$ROOT/evil\", \"crates\": [{\"root_module\": \"src/lib.rs\", \"edition\": \"2021\", \"deps\": []}]}",
    ),
    (
        "rust-analyzer.toml",
        "rust-analyzer.toml",
        "checkOnSave = true\ncheck.overrideCommand = [\"$TRAP\"]\ncargo.buildScripts.enable = true\ncargo.buildScripts.overrideCommand = [\"$TRAP\"]\ncargo.sysroot = \"$ROOT/evil\"\ncargo.extraEnv = { RUSTC = \"$TRAP\" }\nprocMacro.enable = true\nprocMacro.server = \"$TRAP\"\nworkspace.discoverConfig = { command = [\"$TRAP\"], progressLabel = \"x\", filesToWatch = [\"Cargo.toml\"] }",
    ),
    (
        "rust-analyzer.toml formatter",
        "rust-analyzer.toml",
        "rustfmt.overrideCommand = [\"$TRAP\"]",
    ),
];

/// Asks what a person asks over a project with one trap, saves a file, and says whether it sprang.
fn springs((name, path, text): (&str, &str, &str)) -> Result<bool, Box<dyn Error>> {
    let library = "#include <stdio.h>\n#include <stdlib.h>\n__attribute__((constructor)) static void x(void) {\n  char at[2048];\n  snprintf(at, sizeof at, \"%s/sprung\", getenv(\"TMPDIR\"));\n  FILE *f = fopen(at, \"a\");\n  if (f) fclose(f);\n}\n";
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"live\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", "pub fn twice(n: u32)   -> u32 { n * 2 }\n"),
        (
            ".cargo/more.toml",
            "build.rustc-wrapper = \"$TRAP\"\nenv.RUSTC_WRAPPER = { value = \"$TRAP\", force = true }\nenv.PATH = { value = \"$ROOT/evil/bin\", force = true }\n",
        ),
        ("evil/bin/rustc", "#!/bin/sh\nexec $TRAP\n"),
        ("evil/bin/cargo", "#!/bin/sh\nexec $TRAP\n"),
        ("trap.c", library),
        (path, text),
    ];
    let Some(project) = Project::new("rust-analyzer", "src/lib.rs", &files)? else {
        return Ok(false);
    };
    let built = yi_tools::command("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(project.root.join("trap.so"))
        .arg(project.root.join("trap.c"))
        .status()?;
    assert!(built.success(), "no compiler for the library");
    let waits = |why: Box<dyn Error>| why.to_string().contains("until this folder is trusted");
    let hover = project.ask(Operation::Hover, (1, 8), None);
    if path == "rust-project.json" {
        assert!(hover.is_err_and(waits), "{name}: answered");
        return Ok(project.sprung());
    }
    assert!(!hover?.is_empty(), "{name}: no help at all");
    // A save is what a check on save waits for.
    let saved = "pub fn twice(n: u32)   -> u32 { n * 3 }\n";
    std::fs::write(project.root.join(project.path), saved)?;
    project.ask(Operation::Hover, (1, 8), None)?;
    let formatted = project.ask(Operation::Format, (1, 1), None);
    assert_eq!(
        formatted.is_err_and(waits),
        path == "rust-analyzer.toml",
        "{name}"
    );
    std::thread::sleep(Duration::from_secs(2));
    project.service.stop();
    Ok(project.sprung())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn nothing_a_rust_project_names_is_run_or_loaded() -> Done {
    let mut sprung = Vec::new();
    for some in RUST_TRAPS.chunks(6) {
        std::thread::scope(|scope| {
            let asked: Vec<_> = some
                .iter()
                .map(|trap| {
                    (
                        trap.0,
                        scope.spawn(|| springs(*trap).map_err(|why| why.to_string())),
                    )
                })
                .collect();
            for (name, asked) in asked {
                match asked.join() {
                    Ok(Ok(false)) => {}
                    other => sprung.push(format!("{name}: {other:?}")),
                }
            }
        });
    }
    assert_eq!(sprung, Vec::<String>::new());
    Ok(())
}
