//! Which debugger runs a file, where it is installed, and what is built before it starts.

use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use yi_types::debug::{DebugLaunch, DebugRole, quoted};

use super::link::{loaded, started};

/// How an adapter is spoken to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Speaks {
    Stdio,
    /// A server whose last argument is the socket it listens on, one connection a session.
    Socket,
}

/// A debugger found on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Adapter {
    /// What a person reads, as `LLDB`.
    pub(super) name: &'static str,
    /// The `adapterID` sent in `initialize`.
    pub(super) id: &'static str,
    pub(super) argv: Vec<String>,
    pub(super) speaks: Speaks,
}

/// An adapter to start and the request that begins the program under it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Plan {
    pub(super) adapter: Adapter,
    pub(super) request: &'static str,
    pub(super) arguments: Value,
    /// When what runs was made of the files on disk, in ms: a file written since is not in it.
    pub(super) made: u64,
}

/// Why nothing was started; `missing` is a debugger to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Refused {
    pub(super) missing: bool,
    pub(super) why: String,
}

impl From<String> for Refused {
    fn from(why: String) -> Self {
        Self {
            missing: false,
            why,
        }
    }
}

fn missing(why: String) -> Refused {
    Refused { missing: true, why }
}

/// A debugger of built programs, its first word found as a shell does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Native {
    pub name: &'static str,
    pub id: &'static str,
    pub argv: &'static [&'static str],
}

/// Tried in order; the first one installed runs.
const NATIVES: &[Native] = &[
    Native {
        name: "LLDB",
        id: "lldb-dap",
        argv: &["lldb-dap"],
    },
    Native {
        name: "GDB",
        id: "gdb",
        argv: &["gdb", "--interpreter=dap"],
    },
];

/// What debuggers there are. One is given up after `start`; after `answer` a person is told, and a
/// tool that only answers a question is waited for no longer. Neither ends a running program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tools {
    pub natives: &'static [Native],
    /// Says where Xcode keeps a tool, or runs it.
    pub xcrun: &'static str,
    /// Says which Python a project that uses it runs with.
    pub poetry: &'static str,
    pub start: Duration,
    pub answer: Duration,
}

pub const TOOLS: Tools = Tools {
    natives: NATIVES,
    xcrun: "xcrun",
    poetry: "poetry",
    start: Duration::from_secs(30),
    answer: Duration::from_secs(10),
};

/// The js-debug release the install command names, and where it is unpacked.
const JS_DEBUG: &str = "v1.151.0";
const JS_SERVER: &str = ".yi/debug/js-debug/src/dapDebugServer.js";
/// Bytes kept of a build's output: cargo names each file it made in one JSON line.
const BUILD_OUTPUT: usize = 16 << 20;

/// What a plan is made with: the session's folder, whether the person stopped it meanwhile, and
/// where a build's text goes.
pub(super) struct Site<'a> {
    pub(super) home: &'a Path,
    pub(super) root: &'a Path,
    pub(super) tools: Tools,
    pub(super) stopped: yi_tools::CancelFlag,
    pub(super) say: &'a dyn Fn(DebugRole, String),
    /// When the run was asked for, before anything is built or read for it.
    pub(super) asked: u64,
}

pub(super) fn attach(site: &Site<'_>, pid: u32) -> Result<Plan, Refused> {
    let began = started(pid).unwrap_or_default();
    // It may be an old build that was started late.
    let built = loaded(pid).map_or(began, |file| changed(&file));
    Ok(Plan {
        adapter: native(site)?,
        request: "attach",
        arguments: json!({"pid": pid}),
        made: began.min(built),
    })
}

/// Chooses by the file `launch` names, building it first when it is source.
pub(super) fn plan(site: &Site<'_>, launch: &DebugLaunch) -> Result<Plan, Refused> {
    let cwd = match launch.cwd.as_deref() {
        Some(cwd) => site.root.join(cwd),
        None => site.root.to_path_buf(),
    };
    let cwd = cwd.canonicalize().unwrap_or(cwd);
    if !cwd.is_dir() {
        return Err(format!("{} is not a folder", cwd.display()).into());
    }
    // Without its `.`s, so a breakpoint is sent for the name the program knows the file by. A link
    // stays one: an environment's `python` is a link, and the environment is found beside it.
    let file: PathBuf = cwd.join(&launch.program).components().collect();
    let named = launch.program.contains('/') || file.is_file();
    let program = match named {
        true => file,
        false => on_path(&launch.program)
            .ok_or_else(|| format!("no program {} here or on the PATH", launch.program))?,
    };
    if !program.is_file() {
        return Err(format!("no file {}", program.display()).into());
    }
    let line = Line {
        program: &program,
        args: &launch.args,
        cwd: &cwd,
        launch,
    };
    let ends = program.extension().and_then(|ends| ends.to_str());
    match ends.unwrap_or_default() {
        "py" => python(site, &line, None),
        "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" | "jsx" | "tsx" => node(site, &line, None),
        "rs" => built(site, &line, &cargo(site, &program)?),
        "c" => built(site, &line, &compiled(site, &program, "cc")?),
        "cc" | "cpp" | "cxx" => built(site, &line, &compiled(site, &program, "c++")?),
        _ => match interpreter(&program) {
            Some(Interpreter::Python(true)) => python(site, &line, Some(&program)),
            Some(Interpreter::Python(false)) => python(site, &line, None),
            Some(Interpreter::Node(true)) => node(site, &line, Some(&program)),
            Some(Interpreter::Node(false)) => node(site, &line, None),
            None => Ok(Plan {
                made: program.metadata().map_or(0, |meta| changed(&meta)),
                ..built(site, &line, &program)?
            }),
        },
    }
}

/// The command line a plan is made for, its program and folder whole.
struct Line<'a> {
    program: &'a Path,
    args: &'a [String],
    cwd: &'a Path,
    launch: &'a DebugLaunch,
}

/// When a program was built, by its text's own time: a link to it made since is no build.
fn changed(meta: &std::fs::Metadata) -> u64 {
    let part = meta.mtime_nsec().div_euclid(1_000_000);
    let at = meta.mtime().saturating_mul(1000).saturating_add(part);
    u64::try_from(at).unwrap_or_default()
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// A language's own runtime; true is the runtime itself, false a script that names it on its
/// first line, as `pytest` and `vitest` do.
enum Interpreter {
    Python(bool),
    Node(bool),
}

fn interpreter(program: &Path) -> Option<Interpreter> {
    let name = program.file_name()?.to_string_lossy().into_owned();
    if name.starts_with("python") {
        return Some(Interpreter::Python(true));
    }
    if name == "node" {
        return Some(Interpreter::Node(true));
    }
    let mut first = Vec::new();
    let file = std::fs::File::open(program).ok()?;
    let _read = BufReader::new(file.take(512)).read_until(b'\n', &mut first);
    let first = String::from_utf8(first).ok()?;
    let runs = first.strip_prefix("#!")?;
    (runs
        .contains("python")
        .then_some(Interpreter::Python(false)))
    .or_else(|| runs.contains("node").then_some(Interpreter::Node(false)))
}

fn on_path(name: &str) -> Option<PathBuf> {
    let path = yi_tools::keyless_command(name)
        .get_envs()
        .find_map(|(key, value)| (key == "PATH").then(|| value.map(ToOwned::to_owned))?)
        .or_else(|| std::env::var_os("PATH"))?;
    std::env::split_paths(&path)
        .map(|folder| folder.join(name))
        .find(|file| runnable(file))
}

fn runnable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    (file.metadata()).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// `argv`'s output when it exits well and none when it says no, asked where no project file stands
/// in for a library's; an error when it gave no answer: too slow, killed, or never run.
fn asked(site: &Site<'_>, argv: &[&str]) -> Result<Option<String>, ()> {
    let Some((program, args)) = argv.split_first() else {
        return Ok(None);
    };
    let mut command = yi_tools::keyless_command(program);
    command.args(args).current_dir("/");
    let stopped = Some(&site.stopped);
    let done = yi_tools::run_captured_until(
        command,
        None,
        stopped,
        site.tools.answer,
        yi_tools::OUTPUT_CAP,
    );
    match done {
        Ok(done) if done.cancelled => Err(()),
        Ok(done) if done.exit_code == Some(0) => Ok(Some(done.stdout.trim().to_owned())),
        Ok(done) if done.exit_code.is_some() => Ok(None),
        _ => Err(()),
    }
}

/// What starts the tool `name`. Xcode's are on no `PATH`, so `xcrun` is asked for one that is not.
fn located(site: &Site<'_>, name: &str) -> Option<Vec<String>> {
    if let Some(path) = on_path(name) {
        return Some(vec![text(&path)]);
    }
    let xcrun = text(&on_path(site.tools.xcrun)?);
    match asked(site, &[&xcrun, "-f", name]) {
        Ok(found) => Some(vec![found.filter(|path| runnable(Path::new(path)))?]),
        // It may be there: `xcrun` runs the tool itself, and says so when there is none.
        Err(()) => Some(vec![xcrun, name.to_owned()]),
    }
}

fn native(site: &Site<'_>) -> Result<Adapter, Refused> {
    let found = site.tools.natives.iter().find_map(|native| {
        let (name, args) = native.argv.split_first()?;
        Some((native, located(site, name)?, args))
    });
    let Some((native, starts, args)) = found else {
        let install = match cfg!(target_os = "macos") {
            true => "xcode-select --install",
            false => "sudo apt install gdb",
        };
        let names: Vec<&str> = site
            .tools
            .natives
            .iter()
            .map(|native| native.name)
            .collect();
        return Err(missing(format!(
            "{} is not installed. To install it, run: {install}",
            names.join(" or ")
        )));
    };
    let args = args.iter().map(|arg| (*arg).to_owned());
    Ok(Adapter {
        name: native.name,
        id: native.id,
        argv: starts.into_iter().chain(args).collect(),
        speaks: Speaks::Stdio,
    })
}

fn built(site: &Site<'_>, line: &Line<'_>, program: &Path) -> Result<Plan, Refused> {
    Ok(Plan {
        adapter: native(site)?,
        request: "launch",
        arguments: json!({
            "program": text(program), "args": line.args, "cwd": text(line.cwd),
            "env": line.launch.env, "stopOnEntry": false,
        }),
        made: site.asked,
    })
}

/// Runs a build to its end, its errors said as they were printed.
fn build(site: &Site<'_>, cwd: &Path, argv: &[&str]) -> Result<String, Refused> {
    let (program, args) = argv.split_first().ok_or_else(String::new)?;
    let mut command = yi_tools::keyless_command(program);
    command.args(args).current_dir(cwd);
    let done = yi_tools::run_captured(command, None, &site.stopped, BUILD_OUTPUT)
        .map_err(|error| format!("{program} did not run: {error}"))?;
    if done.exit_code == Some(0) {
        return Ok(done.stdout);
    }
    for line in done.stderr.lines() {
        (site.say)(DebugRole::Error, line.to_owned());
    }
    Err(format!("{program} could not build it; its errors are in the output").into())
}

/// The program cargo builds from `file`, found by where the file is in its package.
fn cargo(site: &Site<'_>, file: &Path) -> Result<PathBuf, Refused> {
    let package = (file.ancestors().skip(1))
        .find(|folder| folder.join("Cargo.toml").is_file())
        .ok_or_else(|| format!("{} is in no cargo package", file.display()))?;
    let under: Vec<String> = (file.strip_prefix(package).unwrap_or(file).components())
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    let under: Vec<&str> = under.iter().map(String::as_str).collect();
    let target = match under.as_slice() {
        ["src", "bin", name, ..] => Some(("--bin", *name)),
        ["examples", name, ..] => Some(("--example", *name)),
        ["tests", name, ..] => Some(("--test", *name)),
        _ => None,
    };
    let name = target.map(|(kind, name)| (kind, name.strip_suffix(".rs").unwrap_or(name)));
    let mut argv = match target {
        Some(("--test", _)) => vec!["cargo", "test", "--no-run"],
        _ => vec!["cargo", "build"],
    };
    argv.push("--message-format=json-render-diagnostics");
    argv.extend(name.iter().flat_map(|(kind, name)| [*kind, *name]));
    let made = build(site, package, &argv)?;
    let programs: Vec<PathBuf> = (made.lines())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        // A test's package builds its programs too, for the test to run.
        .filter(|line| {
            let is = |at: &str, what: &str| line.pointer(at).is_some_and(|held| held == what);
            name.is_none_or(|(kind, name)| {
                is("/target/name", name) && is("/target/kind/0", kind.trim_start_matches('-'))
            })
        })
        .filter_map(|line| line.get("executable")?.as_str().map(PathBuf::from))
        .collect();
    match programs.as_slice() {
        [program] => Ok(program.clone()),
        [] => Err(
            "cargo built no program from this file; open one with a main"
                .to_owned()
                .into(),
        ),
        several => {
            let names: Vec<String> = several.iter().map(|path| text(path)).collect();
            Err(format!(
                "this package has several programs; debug one: {}",
                names.join(", ")
            )
            .into())
        }
    }
}

/// One C or C++ file compiled for debugging, beside the others Yi compiled.
fn compiled(site: &Site<'_>, file: &Path, compiler: &str) -> Result<PathBuf, Refused> {
    let folder = site.home.join(".yi/debug/built");
    yi_session::create_owner_only_dir(&folder)
        .map_err(|error| format!("{}: {error}", folder.display()))?;
    let made = folder.join(yi_types::draft::hash(file.as_os_str().as_encoded_bytes()));
    let cwd = file.parent().unwrap_or(site.root);
    build(
        site,
        cwd,
        &[compiler, "-g", "-O0", "-o", &text(&made), &text(file)],
    )?;
    Ok(made)
}

/// The project's own Python: the nearest environment above the file, poetry's, else the system's.
fn environment(site: &Site<'_>, line: &Line<'_>) -> Result<Option<PathBuf>, String> {
    let from = [line.program.parent(), Some(line.cwd)];
    let near = from.into_iter().flatten().flat_map(Path::ancestors);
    let inside = near.filter(|folder| folder.starts_with(site.root));
    let inside: Vec<&Path> = inside.chain([site.root]).collect();
    let kept = inside
        .iter()
        .flat_map(|folder| [".venv", "venv"].map(|name| folder.join(name).join("bin/python")));
    if let Some(python) = kept.into_iter().find(|python| runnable(python)) {
        return Ok(Some(python));
    }
    let locked = inside.iter().find(|at| at.join("poetry.lock").is_file());
    if let Some((folder, poetry)) = locked.zip(on_path(site.tools.poetry)) {
        let (poetry, folder) = (text(&poetry), text(folder));
        let argv = [&poetry, "-C", &folder, "env", "info", "--executable"];
        // Another Python would lack what the project installed, so none is guessed.
        let python = asked(site, &argv).map_err(|()| {
            let took = site.tools.answer.as_secs_f32();
            format!("poetry did not say within {took} s which Python this project runs with; start it again")
        })?;
        if let Some(python) = python {
            return Ok(Some(PathBuf::from(python)));
        }
    }
    Ok(on_path("python3").or_else(|| on_path("python")))
}

/// Under `debugpy`, `runtime` being the Python the command line names itself.
fn python(site: &Site<'_>, line: &Line<'_>, runtime: Option<&Path>) -> Result<Plan, Refused> {
    let python = match runtime {
        Some(python) => Some(python.to_path_buf()),
        None => environment(site, line)?,
    };
    let python = python.ok_or_else(|| {
        missing("Python is not installed here, and this project has no environment".to_owned())
    })?;
    let at = text(&python);
    // One that is slow to answer may have it: its adapter is started, and says so if it does not.
    if asked(site, &[&at, "-c", "import debugpy.adapter"]) == Ok(None) {
        // uv makes an environment with no pip in it, and names itself in the environment's settings.
        let settings = python.ancestors().nth(2).map(|at| at.join("pyvenv.cfg"));
        let settings = settings.and_then(|at| std::fs::read_to_string(at).ok());
        let uv = settings.is_some_and(|held| held.lines().any(|line| line.starts_with("uv = ")));
        let python = quoted(&at);
        let install = match uv {
            true => format!("uv pip install --python {python} debugpy"),
            false => format!("{python} -m pip install debugpy"),
        };
        return Err(missing(format!(
            "debugpy is not in {at}. To install it, run: {install}"
        )));
    }
    let mut arguments = json!({
        "cwd": text(line.cwd), "env": line.launch.env, "console": "internalConsole",
        "redirectOutput": true, "subProcess": false,
    });
    let (flags, what, args) = match runtime {
        None => (&[][..], ("program", text(line.program)), line.args),
        Some(_) => run_by(line, PYTHON_TAKES, ("-m", "module"))?,
    };
    let mut interpreter = vec![at.clone()];
    interpreter.extend(flags.iter().cloned());
    arguments["python"] = json!(interpreter);
    arguments[what.0] = json!(what.1);
    arguments["args"] = json!(args);
    Ok(Plan {
        adapter: Adapter {
            name: "debugpy",
            id: "debugpy",
            argv: vec![at, "-m".to_owned(), "debugpy.adapter".to_owned()],
            speaks: Speaks::Stdio,
        },
        request: "launch",
        arguments,
        made: site.asked,
    })
}

/// Flags whose value is the next word, which is not the file to run.
const PYTHON_TAKES: &[&str] = &["-W", "-X", "--check-hash-based-pycs"];
const NODE_TAKES: &[&str] = &[
    "-r",
    "--require",
    "--import",
    "--loader",
    "--experimental-loader",
    "-C",
    "--conditions",
    "--env-file",
    "--input-type",
    "--title",
];

type RunBy<'a> = (&'a [String], (&'static str, String), &'a [String]);

/// Splits a runtime's own arguments: its flags, what it runs, and what that is given.
fn run_by<'a>(
    line: &Line<'a>,
    takes: &[&str],
    (module, key): (&str, &'static str),
) -> Result<RunBy<'a>, Refused> {
    let args = line.args;
    let mut value = false;
    let at = args.iter().position(|arg| {
        let flag = std::mem::replace(&mut value, takes.contains(&arg.as_str()));
        !flag && (arg == module || !arg.starts_with('-'))
    });
    let nothing = || format!("name the file {} is to run", line.program.display());
    let (flags, rest) = args
        .split_at_checked(at.ok_or_else(nothing)?)
        .ok_or_else(nothing)?;
    let (first, rest) = rest.split_first().ok_or_else(nothing)?;
    if first != module {
        return Ok((flags, ("program", text(&line.cwd.join(first))), rest));
    }
    let (name, rest) = rest.split_first().ok_or_else(nothing)?;
    Ok((flags, (key, name.clone()), rest))
}

/// Under `js-debug`, `runtime` being the Node the command line names itself.
fn node(site: &Site<'_>, line: &Line<'_>, runtime: Option<&Path>) -> Result<Plan, Refused> {
    let node = (runtime.map(Path::to_path_buf).or_else(|| on_path("node"))).ok_or_else(|| {
        let install = match cfg!(target_os = "macos") {
            true => "brew install node",
            false => "sudo apt install nodejs",
        };
        missing(format!(
            "Node is not installed. To install it, run: {install}"
        ))
    })?;
    let server = site.home.join(JS_SERVER);
    if !server.is_file() {
        return Err(missing(format!(
            "js-debug is not installed. To install it, run: mkdir -p ~/.yi/debug && curl -fsSL https://github.com/microsoft/vscode-js-debug/releases/download/{JS_DEBUG}/js-debug-dap-{JS_DEBUG}.tar.gz | tar -xz -C ~/.yi/debug"
        )));
    }
    let ends = line.program.extension().and_then(|ends| ends.to_str());
    let typed = matches!(ends, Some("ts" | "mts" | "cts" | "tsx"));
    let tool = |name: &str| {
        let near = line.program.ancestors().skip(1);
        near.take_while(|folder| folder.starts_with(site.root))
            .map(|folder| folder.join("node_modules/.bin").join(name))
            .find(|tool| runnable(tool))
    };
    let runs = tool("tsx")
        .filter(|_| typed)
        .unwrap_or_else(|| node.clone());
    let mut arguments = json!({
        "type": "pwa-node", "request": "launch", "name": "yi", "cwd": text(line.cwd),
        "env": line.launch.env, "console": "internalConsole",
        "runtimeExecutable": text(&runs), "skipFiles": ["<node_internals>/**"],
    });
    let (flags, what, args) = match runtime {
        None => (&[][..], ("program", text(line.program)), line.args),
        Some(_) => run_by(line, NODE_TAKES, ("", "program"))?,
    };
    arguments["runtimeArgs"] = json!(flags);
    arguments[what.0] = json!(what.1);
    arguments["args"] = json!(args);
    Ok(Plan {
        adapter: Adapter {
            name: "js-debug",
            id: "pwa-node",
            argv: vec![text(&node), text(&server)],
            speaks: Speaks::Socket,
        },
        request: "launch",
        arguments,
        made: site.asked,
    })
}
