//! Local inference engines: each a plugin (`splash`, `llama-cpp`, `mlx`) that `yi local` starts
//! as a loopback server, addressed by a provider of the same name (`splash/<model>`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_tools::plugin::{MLX, Plugin};
use yi_types::config::{CustomApi, CustomProvider, LocalConfig, Providers};

mod mlx;

pub use mlx::install as install_mlx;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Splash,
    LlamaCpp,
    Mlx,
}

pub const ENGINES: [Engine; 3] = [Engine::Splash, Engine::LlamaCpp, Engine::Mlx];

/// Incident: a first start downloads the model, 18 GB for Inkling's Q4_K_M, before it serves.
pub const FIRST_START: Duration = Duration::from_secs(60 * 60);

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Self::Splash => "splash",
            Self::LlamaCpp => "llama-cpp",
            Self::Mlx => MLX,
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        let name = if name == "llama" { "llama-cpp" } else { name };
        ENGINES.into_iter().find(|engine| engine.name() == name)
    }

    pub fn plugin(self) -> Option<&'static Plugin> {
        Plugin::named(self.name())
    }

    fn default_port(self) -> u16 {
        match self {
            Self::Splash => 8740,
            Self::LlamaCpp => 8741,
            Self::Mlx => 8742,
        }
    }

    /// Splash resumes a turn past the model's last reply only on Anthropic messages, whose
    /// thinking blocks come back as sent; on chat completions it re-reads the reply each turn.
    fn api(self) -> CustomApi {
        match self {
            Self::Splash => CustomApi::AnthropicMessages,
            Self::LlamaCpp | Self::Mlx => CustomApi::OpenAiCompletions,
        }
    }

    fn base_url(self, port: u16) -> String {
        match self.api() {
            CustomApi::AnthropicMessages => format!("http://127.0.0.1:{port}"),
            CustomApi::OpenAiCompletions | CustomApi::OpenAiResponses => {
                format!("http://127.0.0.1:{port}/v1")
            }
        }
    }

    pub fn port(self, config: &LocalConfig) -> u16 {
        (config.engine(self.name()))
            .and_then(|engine| engine.port)
            .unwrap_or_else(|| self.default_port())
    }

    fn config_key(self) -> &'static str {
        match self {
            Self::Splash => "splash",
            Self::LlamaCpp => "llamaCpp",
            Self::Mlx => "mlx",
        }
    }
}

pub fn config(home: &Path) -> LocalConfig {
    crate::settings::user_config(home)
        .and_then(|config| config.local)
        .unwrap_or_default()
}

/// A provider the person declared under an engine's name is theirs: never started for them.
fn declared(home: &Path, provider: &str) -> bool {
    (crate::settings::user_config(home).and_then(|config| config.providers))
        .is_some_and(|providers| providers.iter().any(|(id, _)| id == provider))
}

fn state_dir(home: &Path) -> PathBuf {
    home.join(".yi").join("local")
}

pub fn log_path(home: &Path, engine: Engine) -> PathBuf {
    state_dir(home).join(format!("{}.log", engine.name()))
}

fn record_path(home: &Path, engine: Engine) -> PathBuf {
    state_dir(home).join(format!("{}.json", engine.name()))
}

/// One engine as `yi local status` and the `/local` page show it.
#[derive(Debug, Clone)]
pub struct Status {
    pub engine: Engine,
    pub version: &'static str,
    pub installed: bool,
    supported: bool,
    pub pid: Option<u32>,
    pub port: u16,
    pub model: Option<String>,
    /// The model ids `/v1/models` answers with; empty while nothing serves.
    pub served: Vec<String>,
}

impl Status {
    pub fn state(&self) -> &'static str {
        match (self.installed, self.pid, self.served.is_empty()) {
            (false, _, _) if !self.supported => "unsupported",
            (false, _, _) => "not installed",
            (true, Some(_), false) => "serving",
            (true, Some(_), true) => "starting",
            (true, None, false) => "serving (not started by yi)",
            (true, None, true) => "stopped",
        }
    }

    pub fn json(&self) -> Value {
        json!({
            "engine": self.engine.name(),
            "version": self.version,
            "state": self.state(),
            "installed": self.installed,
            "pid": self.pid,
            "port": self.port,
            "model": self.model,
            "served": self.served,
            "provider": self.engine.name(),
        })
    }
}

pub fn status(home: &Path, engine: Engine) -> Status {
    let config = config(home);
    let record = read_record(home, engine);
    let port = record
        .as_ref()
        .map_or_else(|| engine.port(&config), |r| r.port);
    let model = (record.as_ref().map(|r| r.model.clone()))
        .or_else(|| config.engine(engine.name()).and_then(|e| e.model.clone()));
    let plugin = engine.plugin();
    Status {
        engine,
        version: plugin.map_or("", |plugin| plugin.version),
        installed: plugin.is_some_and(|plugin| plugin.installed(home).is_some()),
        supported: plugin.is_some_and(Plugin::supported),
        pid: record.map(|record| record.pid),
        port,
        model,
        served: served(port),
    }
}

fn served(port: u16) -> Vec<String> {
    let url = format!("http://127.0.0.1:{port}/v1/models");
    let Ok(listed) = yi_ai::request::get_json(&url, &[], None, 1024 * 1024) else {
        return Vec::new();
    };
    (listed
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten())
    .filter_map(|model| model.get("id").and_then(Value::as_str))
    .map(str::to_owned)
    .collect()
}

struct Record {
    pid: u32,
    port: u16,
    model: String,
}

/// The record of a process yi started that is still alive; a dead one is removed as read, and so
/// is one whose number another program has since.
fn read_record(home: &Path, engine: Engine) -> Option<Record> {
    let path = record_path(home, engine);
    let value: Value = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
    let record = Record {
        pid: u32::try_from(value.get("pid")?.as_u64()?).ok()?,
        port: u16::try_from(value.get("port")?.as_u64()?).ok()?,
        model: value.get("model")?.as_str()?.to_owned(),
    };
    let runs = match value.get("program").and_then(Value::as_str) {
        Some(said) => yi_tools::Program::said(said).is_some_and(|program| program.runs()),
        // An older Yi's record has the number alone.
        None => alive(record.pid),
    };
    if runs {
        return Some(record);
    }
    let _ = std::fs::remove_file(path);
    None
}

pub(crate) fn pid_of(pid: u32) -> Option<rustix::process::Pid> {
    rustix::process::Pid::from_raw(i32::try_from(pid).ok()?)
}

pub(crate) fn alive(pid: u32) -> bool {
    pid_of(pid).is_some_and(|pid| rustix::process::test_kill_process(pid).is_ok())
}

/// The command line an engine serves `model` with; `extra` follows Yi's own flags.
pub struct Launch {
    pub argv: Vec<String>,
    pub env: Vec<(&'static str, String)>,
}

pub fn launch(
    home: &Path,
    engine: Engine,
    model: &str,
    port: u16,
    extra: &[String],
) -> Result<Launch, String> {
    let plugin = engine.plugin().ok_or("no engine row")?;
    let program = plugin
        .installed(home)
        .ok_or_else(|| not_installed(engine))?;
    let path = |p: &Path| p.display().to_string();
    let local = Path::new(model).exists();
    let port = port.to_string();
    let mut argv = match engine {
        Engine::Splash => {
            let root = program
                .parent()
                .and_then(Path::parent)
                .ok_or("no splash root")?;
            let mut argv = vec![
                path(&root.join("python/bin/python3")),
                "-u".to_owned(),
                path(&root.join("install/launcher.py")),
                "serve".to_owned(),
            ];
            match local {
                true => argv.extend(["--model".to_owned(), stem(model), "--model-dir".to_owned()]),
                false => argv.push("--model".to_owned()),
            }
            argv.push(model.to_owned());
            argv.extend(
                [
                    "--port",
                    &port,
                    "--idle-release",
                    "off",
                    "--persistent-cache",
                ]
                .map(str::to_owned),
            );
            argv
        }
        Engine::LlamaCpp => {
            let source = if local { "-m" } else { "-hf" };
            [path(&program), source.to_owned(), model.to_owned()]
                .into_iter()
                .chain(
                    [
                        "--alias",
                        model,
                        "--host",
                        "127.0.0.1",
                        "--port",
                        &port,
                        "--jinja",
                    ]
                    .map(str::to_owned),
                )
                .chain(["-ngl", "999", "--cache-reuse", "256"].map(str::to_owned))
                .collect()
        }
        Engine::Mlx => [path(&program), "--model".to_owned(), model.to_owned()]
            .into_iter()
            .chain(["--host", "127.0.0.1", "--port", &port].map(str::to_owned))
            .collect(),
    };
    argv.extend(extra.iter().cloned());
    Ok(Launch {
        argv,
        env: vec![("PYTHONDONTWRITEBYTECODE", "1".to_owned())],
    })
}

fn stem(model: &str) -> String {
    let name = Path::new(model)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned());
    format!("local/{}", name.unwrap_or_else(|| "model".to_owned()))
}

fn not_installed(engine: Engine) -> String {
    format!(
        "{0} is not installed: yi local install {0} (or i on the /local page)",
        engine.name()
    )
}

/// Starts `engine` serving `model` (the configured one when `None`) and waits until it lists a
/// model or `wait` passes; a running engine serving another model is stopped first.
pub fn start(
    home: &Path,
    engine: Engine,
    model: Option<&str>,
    port: Option<u16>,
    wait: Duration,
) -> Result<Status, String> {
    let config = config(home);
    let configured = config.engine(engine.name());
    let model = (model.map(str::to_owned))
        .or_else(|| configured.and_then(|e| e.model.clone()))
        .ok_or_else(|| {
            format!(
                "no model to serve: yi local start {} <owner/repo[:variant]|path>",
                engine.name()
            )
        })?;
    let port = port.unwrap_or_else(|| engine.port(&config));
    if let Some(record) = read_record(home, engine) {
        if record.model == model && record.port == port {
            return wait_ready(home, engine, record.pid, port, wait);
        }
        stop(home, engine)?;
    }
    let extra = configured.and_then(|e| e.args.clone()).unwrap_or_default();
    let launch = launch(home, engine, &model, port, &extra)?;
    let pid = spawn(home, engine, &launch)?;
    let program = yi_tools::Program::of(pid).map(|program| program.to_string());
    let record = json!({"pid": pid, "port": port, "model": model, "program": program});
    std::fs::write(record_path(home, engine), record.to_string())
        .map_err(|error| format!("{}: {error}", record_path(home, engine).display()))?;
    let key = engine.config_key();
    crate::settings::write(
        home,
        &[
            (vec!["local", key, "model"], json!(model)),
            (vec!["local", key, "port"], json!(port)),
        ],
    )?;
    wait_ready(home, engine, pid, port, wait)
}

pub fn spawn(home: &Path, engine: Engine, launch: &Launch) -> Result<u32, String> {
    use std::os::unix::process::CommandExt;
    let dir = state_dir(home);
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let log_path = log_path(home, engine);
    let log = std::fs::File::create(&log_path)
        .map_err(|error| format!("{}: {error}", log_path.display()))?;
    let err = log.try_clone().map_err(|error| error.to_string())?;
    let (program, args) = launch.argv.split_first().ok_or("an empty command line")?;
    let mut command = yi_tools::keyless_command(program);
    command
        .args(args)
        .envs(launch.env.iter().map(|(key, value)| (*key, value)))
        .stdin(std::process::Stdio::null())
        .stdout(log)
        .stderr(err)
        .process_group(0);
    yi_tools::spawn_reaped(&mut command).map_err(|error| format!("{program}: {error}"))
}

/// Waits on the engine's own model list, the readiness every engine answers alike.
fn wait_ready(
    home: &Path,
    engine: Engine,
    pid: u32,
    port: u16,
    wait: Duration,
) -> Result<Status, String> {
    let deadline = Instant::now()
        .checked_add(wait)
        .unwrap_or_else(Instant::now);
    loop {
        if !alive(pid) {
            let _ = std::fs::remove_file(record_path(home, engine));
            return Err(format!(
                "{} exited before serving; the end of {}:\n{}",
                engine.name(),
                log_path(home, engine).display(),
                log_tail(home, engine, 1500)
            ));
        }
        if !served(port).is_empty() {
            return Ok(status(home, engine));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{} is still starting after {} s (pid {pid}); `yi local status` shows when it serves, {} its progress",
                engine.name(),
                wait.as_secs(),
                log_path(home, engine).display()
            ));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The log's last `chars` characters, so a failed start names the engine's own words.
pub fn log_tail(home: &Path, engine: Engine, chars: usize) -> String {
    let text = std::fs::read_to_string(log_path(home, engine)).unwrap_or_default();
    let mut tail: Vec<char> = text.chars().rev().take(chars).collect();
    tail.reverse();
    tail.into_iter().collect::<String>().trim().to_owned()
}

/// Stops the process group yi started; `Ok(false)` when none was running.
pub fn stop(home: &Path, engine: Engine) -> Result<bool, String> {
    let Some(record) = read_record(home, engine) else {
        return Ok(false);
    };
    let group = pid_of(record.pid).ok_or("a pid out of range")?;
    let _ = rustix::process::kill_process_group(group, rustix::process::Signal::Term);
    let deadline = Instant::now().checked_add(Duration::from_secs(15));
    while alive(record.pid) && deadline.is_some_and(|at| Instant::now() < at) {
        std::thread::sleep(Duration::from_millis(200));
    }
    if alive(record.pid) {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::Kill);
    }
    let _ = std::fs::remove_file(record_path(home, engine));
    Ok(true)
}

/// Stops the engine and deletes its install; the models it downloaded stay in their caches.
pub fn remove(home: &Path, engine: Engine) -> Result<bool, String> {
    stop(home, engine)?;
    let plugin = engine.plugin().ok_or("no engine row")?;
    crate::plugin::remove(plugin, home)
}

pub fn install(home: &Path, engine: Engine) -> Result<PathBuf, String> {
    let plugin = engine.plugin().ok_or("no engine row")?;
    crate::plugin::add(plugin, home, crate::plugin::fetch)
}

/// The config's providers plus one per installed engine the user did not declare, each with a
/// placeholder key: the engines run with no authentication on loopback.
pub fn providers(user: Option<&Providers>, home: &Path) -> Option<Providers> {
    let mut all: BTreeMap<String, CustomProvider> = (user.into_iter())
        .flat_map(Providers::iter)
        .map(|(id, provider)| (id.to_owned(), provider.clone()))
        .collect();
    let config = config(home);
    for engine in ENGINES {
        let installed = engine.plugin().is_some_and(|p| p.installed(home).is_some());
        if !installed || all.contains_key(engine.name()) {
            continue;
        }
        let provider = CustomProvider {
            base_url: engine.base_url(engine.port(&config)),
            api: Some(engine.api()),
            api_key_env: None,
            api_key: Some("local".to_owned()),
            models: Vec::new(),
        };
        all.insert(engine.name().to_owned(), provider);
    }
    (!all.is_empty())
        .then(|| Providers::try_from(all).ok())
        .flatten()
}

/// A session picked `provider/id` and nothing answered: start that engine on that model, unless
/// `local.autoStart` is off. `None` when `provider` is no engine or one the person declared.
pub fn on_demand(provider: &str, id: &str) -> Option<Result<(), String>> {
    let home = yi_tools::plugin::home()?;
    on_demand_in(&home, provider, id)
}

fn on_demand_in(home: &Path, provider: &str, id: &str) -> Option<Result<(), String>> {
    let engine = Engine::named(provider).filter(|e| e.name() == provider)?;
    if declared(home, provider) {
        return None;
    }
    if config(home).auto_start == Some(false) {
        return Some(Err(format!(
            "local.autoStart is off: yi local start {provider} {id}"
        )));
    }
    Some(start(home, engine, Some(id), None, FIRST_START).map(|_| ()))
}

/// `/local` and `yi local`: one line of words in, the reply's text out.
pub fn verb(home: &Path, args: &str) -> String {
    let words: Vec<&str> = args.split_whitespace().collect();
    let engine = |at: usize| {
        let name = words.get(at).copied().unwrap_or_default();
        Engine::named(name)
            .ok_or_else(|| format!("no engine named `{name}`: splash, llama-cpp or mlx"))
    };
    let outcome = match words.as_slice() {
        [] | ["status"] => Ok(table(home)),
        ["install" | "add", _] => engine(1).and_then(|e| {
            install(home, e).map(|path| format!("{} installed at {}", e.name(), path.display()))
        }),
        ["start", _, rest @ ..] => engine(1).and_then(|e| {
            start(home, e, rest.first().copied(), None, FIRST_START).map(|s| {
                format!(
                    "{0} serving {1} on port {2}: pick {0}/{1}",
                    e.name(),
                    s.served.join(", "),
                    s.port
                )
            })
        }),
        ["stop", _] => engine(1).and_then(|e| {
            stop(home, e).map(|was| match was {
                true => format!("{} stopped", e.name()),
                false => format!("{} was not running", e.name()),
            })
        }),
        ["remove" | "delete", _] => engine(1).and_then(|e| {
            remove(home, e).map(|was| match was {
                true => format!(
                    "{} removed; its downloaded models stay in their caches",
                    e.name()
                ),
                false => format!("{} was not installed", e.name()),
            })
        }),
        ["model", _, model] => engine(1).and_then(|e| {
            let key = vec!["local", e.config_key(), "model"];
            crate::settings::write(home, &[(key, json!(model))])
                .map(|_| format!("{} will serve {model} on its next start", e.name()))
        }),
        ["log", _] => engine(1).map(|e| log_tail(home, e, 4000)),
        _ => Err(USAGE.to_owned()),
    };
    outcome.unwrap_or_else(|error| format!("error: {error}"))
}

pub const USAGE: &str = "usage: local [status] | install <engine> | start <engine> [model] | \
                         stop <engine> | remove <engine> | model <engine> <model> | log <engine>";

fn table(home: &Path) -> String {
    ENGINES
        .into_iter()
        .map(|engine| {
            let s = status(home, engine);
            let model = s.model.as_deref().unwrap_or("no model set");
            format!(
                "{:<10} {:<9} {:<28} port {} · {model}",
                engine.name(),
                s.version,
                s.state(),
                s.port
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// The engines pin macOS arm64 builds only, so a stand-in engine has a pinned path only there.
#[cfg(all(test, target_os = "macos", target_arch = "aarch64"))]
mod tests;
