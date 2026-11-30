//! The `mlx` engine is mlx-lm in a venv of its own, every wheel pinned by hash in
//! `mlx-lock.txt` (`uv pip compile --generate-hashes` of `mlx-lm==0.32.2`, macOS 14 arm64).

use std::path::{Path, PathBuf};

use yi_kernel::bootstrap::Toolchain;
use yi_tools::plugin::{MLX, Plugin};

const LOCK: &str = include_str!("mlx-lock.txt");

/// Builds the venv beside its final place and publishes it by one rename, so a failed or
/// interrupted install leaves no half venv that `installed` would take for the engine.
pub fn install(home: &Path) -> Result<PathBuf, String> {
    let plugin = Plugin::named(MLX).ok_or("no mlx row")?;
    if let Some(program) = plugin.installed(home) {
        return Ok(program);
    }
    if !plugin.supported() {
        return Err(format!(
            "mlx runs on Apple silicon only, not {}/{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
    }
    let uv = uv(home)?;
    let dir = plugin.dir(home);
    let parent = dir.parent().ok_or("no plugin root")?;
    std::fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    let staging = parent.join(format!(".staging-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let built = build(&uv, &staging).and_then(|()| {
        std::fs::rename(&staging, &dir).map_err(|error| format!("{}: {error}", dir.display()))
    });
    let _ = std::fs::remove_dir_all(&staging);
    built?;
    plugin
        .installed(home)
        .ok_or_else(|| format!("{} built but has no mlx_lm.server", dir.display()))
}

fn uv(home: &Path) -> Result<PathBuf, String> {
    if let Some(Toolchain::Uv(uv)) = yi_kernel::bootstrap::existing_toolchain(home) {
        return Ok(uv);
    }
    let release = yi_kernel::uv_install::Release::pinned()?;
    yi_kernel::uv_install::install(home, &release, yi_kernel::pinned::fetch)
}

fn build(uv: &Path, staging: &Path) -> Result<(), String> {
    std::fs::create_dir_all(staging).map_err(|error| format!("{}: {error}", staging.display()))?;
    let lock = staging.join("requirements.txt");
    std::fs::write(&lock, LOCK).map_err(|error| format!("{}: {error}", lock.display()))?;
    let venv = staging.join("venv");
    let venv_arg = venv.display().to_string();
    run(
        uv,
        &["venv", "--relocatable", "--python", "3.12", &venv_arg],
    )?;
    let python = venv.join("bin/python").display().to_string();
    let lock_arg = lock.display().to_string();
    run(
        uv,
        &[
            "pip",
            "install",
            "--python",
            &python,
            "--require-hashes",
            "--no-deps",
            "-r",
            &lock_arg,
        ],
    )
}

fn run(uv: &Path, args: &[&str]) -> Result<(), String> {
    let output = yi_tools::keyless_command(uv)
        .args(args)
        .env("MACOSX_DEPLOYMENT_TARGET", "14.0")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("{}: {error}", uv.display()))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let tail: String = stderr
        .chars()
        .rev()
        .take(800)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Err(format!(
        "uv {} failed: {}",
        args.first().copied().unwrap_or(""),
        tail.trim()
    ))
}
