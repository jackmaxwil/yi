//! The finished-turn chime: the terminal's own file through the player macOS ships.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};

const PING: &[u8] = include_bytes!("../../../../crates/console/assets/ping.wav");
const PLAYER: &str = "/usr/bin/afplay";

static FILE: OnceLock<Option<PathBuf>> = OnceLock::new();
static CURRENT: Mutex<Option<Child>> = Mutex::new(None);

/// The one copy in `dir`, which every run plays: a file named by its process was left by each.
/// Never written through a file or a link already there.
fn kept(dir: &Path) -> Option<PathBuf> {
    let path = dir.join("yi-desktop-ping.wav");
    let whole = std::fs::symlink_metadata(&path).is_ok_and(|kept| kept.is_file())
        && std::fs::read(&path).is_ok_and(|kept| kept == PING);
    if whole {
        return Some(path);
    }
    let _ = std::fs::remove_file(&path);
    let mut file = std::fs::File::create_new(&path).ok()?;
    file.write_all(PING).ok()?;
    Some(path)
}

/// Plays it, cutting whatever the last one left running; silent where the player will not start.
pub fn ping() {
    let Some(path) = FILE.get_or_init(|| kept(&std::env::temp_dir())) else {
        return;
    };
    let Ok(mut current) = CURRENT.lock() else {
        return;
    };
    if let Some(mut last) = current.take() {
        let _ = last.kill();
        let _ = last.wait();
    }
    #[allow(clippy::disallowed_methods, reason = "the chime's player")]
    let started = Command::new(PLAYER)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    *current = started.ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A link left at the name, as another user of a shared folder may, is replaced: what it
    /// points at is not written.
    #[cfg(unix)]
    #[test]
    fn the_players_file_is_the_whole_chime_and_no_link() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("yd-ping-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let other = dir.join("other");
        std::fs::write(&other, "mine")?;
        let name = dir.join("yi-desktop-ping.wav");
        std::os::unix::fs::symlink(&other, &name)?;
        let path = kept(&dir).ok_or_else(|| std::io::Error::other("not kept"))?;
        assert_eq!(kept(&dir).as_ref(), Some(&path));
        let copies = std::fs::read_dir(&dir)?.count();
        assert_eq!(copies, 2, "each run leaves a copy of its own");
        let (played, left) = (std::fs::read(&path)?, std::fs::read(&other)?);
        std::fs::remove_dir_all(&dir)?;
        assert!(played == PING && played.starts_with(b"RIFF"));
        assert!(left == b"mine", "the file it pointed at was written");
        Ok(())
    }
}
