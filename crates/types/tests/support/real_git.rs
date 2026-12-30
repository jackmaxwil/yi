use std::path::PathBuf;

/// The folder of the git behind macOS's `/usr/bin` stub, first on a test's `PATH`. Incident: a box
/// that keeps the stub from its cache pays an `xcodebuild` run, 1.7 s, for each git it starts.
#[expect(
    clippy::disallowed_methods,
    reason = "the lookup is the test's own, not a command the binary runs"
)]
pub fn path() -> Option<std::ffi::OsString> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let found = std::process::Command::new("/usr/bin/xcrun")
        .args(["-f", "git"])
        .output()
        .ok()?;
    let git = PathBuf::from(String::from_utf8(found.stdout).ok()?.trim());
    let rest = std::env::var_os("PATH").unwrap_or_default();
    let dirs = std::iter::once(git.parent()?.to_path_buf()).chain(std::env::split_paths(&rest));
    std::env::join_paths(dirs).ok()
}
