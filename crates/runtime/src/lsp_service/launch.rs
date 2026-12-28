//! How a language server is started: which program, and for a folder nobody trusted a box it can
//! write one cache folder from and reach no network in, with every way to the project's code shut.

use std::ffi::OsString;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use yi_lsp::model::{LanguageRef, TrustProfile};
use yi_lsp::server;
use yi_tools::{Sandbox, quoted};

use super::Refusal;

/// What holds a restricted server besides its own settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confined {
    /// Trusted, so it runs as the person's own editor would run it.
    Open,
    Boxed,
    /// Its writes are held, its network is not.
    Writes,
    /// This machine has no sandbox: its settings alone keep the project's code from running.
    Settings,
}

impl Confined {
    /// What a person who did not trust the folder is told: only where the box is not whole.
    #[must_use]
    pub fn lacks(self) -> Option<&'static str> {
        matches!(self, Self::Writes | Self::Settings).then(|| self.words())
    }

    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Open => "",
            Self::Boxed => "sandboxed, no network",
            Self::Writes => "sandboxed, but this system leaves its network open",
            Self::Settings => {
                "this machine has no sandbox: only settings keep the folder's code from running"
            }
        }
    }
}

/// What would hold a server of a folder nobody trusted on this machine.
pub(super) fn confines(home: Option<&Path>) -> Confined {
    match home.filter(|_| Sandbox::available()) {
        None => Confined::Settings,
        Some(_) if Sandbox::confines_network() => Confined::Boxed,
        Some(_) => Confined::Writes,
    }
}

pub(super) struct Ready {
    pub(super) command: Command,
    pub(super) options: Value,
    pub(super) confined: Confined,
}

/// The command that installs a language's server; Yi runs none of them.
#[must_use]
pub fn install_hint(language: &LanguageRef) -> String {
    let program = language.program();
    let command = match program {
        "rust-analyzer" => "rustup component add rust-analyzer",
        "ty" => "uv tool install ty",
        "typescript-language-server" => "yi lsp install typescript",
        "gopls" => "go install golang.org/x/tools/gopls@latest",
        "clangd" if cfg!(target_os = "macos") => "xcode-select --install",
        "clangd" => "apt install clangd",
        _ => return format!("{program} is not installed; put it on your PATH"),
    };
    format!("{program} is not installed; run `{command}`")
}

pub(super) fn prepare(
    language: &LanguageRef,
    root: &Path,
    home: Option<&Path>,
    trust: TrustProfile,
    walls: &[PathBuf],
) -> Result<Ready, Refusal> {
    let trusted = trust == TrustProfile::Convenient;
    let runs = |at: &Path| (trusted && server::of_folder(at, root)) || server::outside(at, root);
    let program = server::find(language.program(), root, runs)
        .or_else(|| crate::lsp_distribution::managed_program(home?, language))
        .ok_or_else(|| {
            let hint = install_hint(language);
            Refusal::Missing(match server::which(language.program(), root) {
                Some(own) if !server::of_folder(&own, root) => format!(
                    "the only {} is in another project or a chat's copy of one ({}), and no program there is run; {hint}",
                    language.program(),
                    own.display()
                ),
                Some(own) => format!(
                    "the only {} is this folder's own ({}), which runs only where the folder is trusted; {hint}",
                    language.program(),
                    own.display()
                ),
                None => hint,
            })
        })?;
    let mut args = language.args();
    let mut options = language.options(trust);
    if trusted {
        let mut command = server::command(&program, root);
        command.args(&args);
        for variable in yi_ai::auth::custom_key_vars() {
            command.env_remove(variable);
        }
        return Ok(Ready {
            command,
            options,
            confined: Confined::Open,
        });
    }
    args.extend(yi_lsp::registry::restricted_args(language).map(str::to_owned));
    if language.program() == "typescript-language-server" {
        // Invariant: with no path of its own it runs the project's node_modules/typescript.
        let tsserver = beside(&program).ok_or_else(|| {
            Refusal::Missing(format!(
                "no TypeScript of its own beside {}; run `yi lsp install typescript`",
                program.display()
            ))
        })?;
        options["tsserver"] = json!({"path": tsserver});
    }
    if let Some(own) = own_compiler(language, root) {
        return Err(Refusal::Failed(format!(
            "{} names the compiler to run, so there is no Rust help until this folder is trusted",
            own.display()
        )));
    }
    let mut environment = server::restricted_environment(language, &program, root);
    let cache = home.map(|home| cache(home, language, root, walls));
    if let Some((cache, home)) = cache.as_ref().zip(home) {
        let made = std::fs::create_dir_all(cache.join("tmp"));
        made.map_err(|error| Refusal::Failed(format!("{}: {error}", cache.display())))?;
        for (key, folder) in [
            ("TMPDIR", "tmp"),
            ("XDG_CACHE_HOME", "cache"),
            ("CARGO_TARGET_DIR", "target"),
            ("GOCACHE", "go-build"),
        ] {
            environment.push((key.into(), cache.join(folder).into()));
        }
        if language.program() == "rust-analyzer" {
            let own = home.join(".yi/lsp/cargo");
            let own = own.join(cache.file_name().unwrap_or_default());
            environment.extend(cargo_outside(&own, &program, root)?);
        }
    }
    let confined = confines(home);
    let boxed = cache.zip(home).filter(|_| confined != Confined::Settings);
    if boxed.is_none() && !walls.is_empty() {
        return Err(Refusal::Other(
            "this session may not read some files, and nothing on this machine keeps a language server from telling what is in them".to_owned(),
        ));
    }
    let mut command = match boxed {
        None => {
            let mut command = server::command(&program, root);
            command.args(&args);
            command
        }
        Some((cache, home)) => {
            let sandbox = Sandbox::for_languages(&cache, home, root, walls);
            let program = program.to_string_lossy();
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let (launcher, args) = sandbox.wrap_offline(&program, &args);
            let mut command = server::command(Path::new(&launcher), root);
            command.args(args);
            command
        }
    };
    command.env_clear().envs(environment);
    Ok(Ready {
        command,
        options,
        confined,
    })
}

/// Cargo started away from the project, whose settings name programs. Incident: `own` was in the
/// cache, where a server linked this file elsewhere; only the host writes where it is now.
fn cargo_outside(
    own: &Path,
    program: &Path,
    root: &Path,
) -> Result<Vec<(OsString, OsString)>, Refusal> {
    let beside = |name: &str| {
        let own = program.with_file_name(name);
        let own = Some(own).filter(|at| at.is_file() && server::outside(at, root));
        own.or_else(|| server::which_outside(name, root))
    };
    let Some((cargo, rustc)) = beside("cargo").zip(beside("rustc")) else {
        return Ok(Vec::new());
    };
    let bin = own.join("bin");
    let at = bin.join("cargo");
    let home = std::env::var_os("CARGO_HOME").map_or_else(String::new, |home| {
        format!(
            "CARGO_HOME={}; export CARGO_HOME\n",
            quoted(&home.to_string_lossy())
        )
    });
    let script = format!(
        "#!/bin/sh\nunset CARGO_HOME\n{home}cd {} || exit 1\nexec {} \"$@\"\n",
        quoted(&own.to_string_lossy()),
        quoted(&cargo.to_string_lossy()),
    );
    let made = std::fs::create_dir_all(&bin)
        .and_then(|()| std::fs::write(&at, script))
        .and_then(|()| std::fs::set_permissions(&at, Permissions::from_mode(0o755)));
    made.map_err(|error| Refusal::Failed(format!("{}: {error}", at.display())))?;
    Ok(vec![
        ("CARGO".into(), at.into()),
        // rust-analyzer looks for cargo here before anywhere else.
        ("CARGO_HOME".into(), own.into()),
        ("RUSTC".into(), rustc.into()),
    ])
}

/// The file that tells rust-analyzer of a project cargo does not build, and which compiler it has.
/// The server looks for one from the folder up.
fn own_compiler(language: &LanguageRef, root: &Path) -> Option<PathBuf> {
    let mut dirs = root
        .ancestors()
        .filter(|_| language.program() == "rust-analyzer");
    let named = |dir: &Path| {
        let names = ["rust-project.json", ".rust-project.json"];
        names.map(|name| dir.join(name)).into_iter()
    };
    dirs.find_map(|dir| named(dir).find(|at| at.symlink_metadata().is_ok()))
}

/// Refuses a formatter the folder itself names: rust-analyzer lets that file win over Yi.
pub(super) fn formats(language: &LanguageRef, root: &Path, file: &Path) -> Result<(), Refusal> {
    const OWN: &str = "rust-analyzer.toml";
    if language.program() != "rust-analyzer" {
        return Ok(());
    }
    let mut dirs = file.ancestors().skip(1);
    let own = dirs
        .by_ref()
        .take_while(|dir| dir.starts_with(root))
        .find(|dir| dir.join(OWN).symlink_metadata().is_ok());
    match own {
        None => Ok(()),
        Some(dir) => Err(Refusal::Unanswered(format!(
            "{} may name a program to format with, so nothing is formatted until this folder is trusted",
            dir.strip_prefix(root).unwrap_or(dir).join(OWN).display()
        ))),
    }
}

/// One folder a server a project and a wall: no server reads what another was let read.
fn cache(home: &Path, language: &LanguageRef, root: &Path, walls: &[PathBuf]) -> PathBuf {
    let parts = std::iter::once(root).chain(walls.iter().map(PathBuf::as_path));
    let parts: Vec<_> = parts.map(|part| part.to_string_lossy()).collect();
    let hash = yi_types::draft::hash(parts.join("\0").as_bytes());
    let short: String = hash.chars().take(16).collect();
    home.join(".yi/cache/lsp")
        .join(format!("{}-{short}", language.server()))
}

/// The TypeScript installed with the server, never one found from the project.
fn beside(program: &Path) -> Option<PathBuf> {
    let real = program.canonicalize().ok()?;
    real.ancestors()
        .map(|dir| dir.join("node_modules/typescript/lib/tsserver.js"))
        .find(|at| at.is_file())
}
