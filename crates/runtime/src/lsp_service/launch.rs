//! How a language server is started: which program, and for a session whose read rules close files
//! a box that it and what it runs cannot read them from.

use std::path::{Path, PathBuf};
use std::process::Command;

use yi_lsp::model::LanguageRef;
use yi_lsp::server;
use yi_tools::Sandbox;

use super::Refusal;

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
    walls: &[PathBuf],
) -> Result<Command, Refusal> {
    let program = server::which(language.program())
        .or_else(|| crate::lsp_distribution::managed_program(home?, language))
        .ok_or_else(|| Refusal::Missing(install_hint(language)))?;
    let mut command = match walls.is_empty() {
        true => server::command(&program, root),
        false => boxed(language, &program, root, home, walls)?,
    };
    command.args(language.args());
    for variable in yi_ai::auth::custom_key_vars() {
        command.env_remove(variable);
    }
    Ok(command)
}

/// `program` in a box that reads none of `walls` and writes one cache folder and the package stores.
fn boxed(
    language: &LanguageRef,
    program: &Path,
    root: &Path,
    home: Option<&Path>,
    walls: &[PathBuf],
) -> Result<Command, Refusal> {
    let home = home.filter(|_| Sandbox::available()).ok_or_else(|| {
        Refusal::Other(
            "this session may not read some files, and nothing on this machine keeps a language server from telling what is in them".to_owned(),
        )
    })?;
    let cache = cache(home, language, root, walls);
    let made = std::fs::create_dir_all(cache.join("tmp"));
    made.map_err(|error| Refusal::Failed(format!("{}: {error}", cache.display())))?;
    crate::retention::hold(&cache);
    let sandbox = Sandbox::for_languages(&cache, home, root, walls).with_caches(home);
    let (launcher, args) = sandbox.wrap(&program.to_string_lossy(), &[]);
    let mut command = server::command(Path::new(&launcher), root);
    command.args(args);
    for (key, folder) in [
        ("TMPDIR", "tmp"),
        ("XDG_CACHE_HOME", "cache"),
        ("CARGO_TARGET_DIR", "target"),
        ("GOCACHE", "go-build"),
    ] {
        command.env(key, cache.join(folder));
    }
    Ok(command)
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
