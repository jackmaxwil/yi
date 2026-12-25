//! How a language server is started: which program, and for a folder nobody trusted a box it can
//! write one cache folder from and reach no network in, with every way to the project's code shut.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use yi_lsp::model::{LanguageRef, TrustProfile};
use yi_lsp::server;
use yi_tools::Sandbox;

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
            Self::Writes => "sandboxed; this system cannot shut its network",
            Self::Settings => "no sandbox on this machine; held by its settings alone",
        }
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
) -> Result<Ready, Refusal> {
    let program = server::which(language.program(), root)
        .or_else(|| crate::lsp_distribution::managed_program(home?, language))
        .ok_or_else(|| Refusal::Missing(install_hint(language)))?;
    let mut args = language.args();
    let mut options = language.options(trust);
    if trust == TrustProfile::Convenient {
        let mut command = server::command(&program, root);
        command.args(&args);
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
    let mut environment = server::restricted_environment(language, &program);
    let cache = home.map(|home| cache(home, language, root));
    if let Some(cache) = &cache {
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
    }
    let boxed = cache.zip(home).filter(|_| Sandbox::available());
    let (mut command, confined) = match boxed {
        None => {
            let mut command = server::command(&program, root);
            command.args(&args);
            (command, Confined::Settings)
        }
        Some((cache, home)) => {
            let sandbox = Sandbox::for_languages(&cache, home);
            let program = program.to_string_lossy();
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let (launcher, args) = sandbox.wrap_offline(&program, &args);
            let mut command = server::command(Path::new(&launcher), root);
            command.args(args);
            let confined = match Sandbox::confines_network() {
                true => Confined::Boxed,
                false => Confined::Writes,
            };
            (command, confined)
        }
    };
    command.env_clear().envs(environment);
    Ok(Ready {
        command,
        options,
        confined,
    })
}

/// One folder a server a project: two projects' servers never read each other's cache.
fn cache(home: &Path, language: &LanguageRef, root: &Path) -> PathBuf {
    let hash = yi_types::draft::hash(root.to_string_lossy().as_bytes());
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
