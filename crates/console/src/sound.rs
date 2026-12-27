use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

const PING: &[u8] = include_bytes!("../assets/ping.wav");

const PLAYERS: &[(&str, &[&str])] = &[
    ("afplay", &[]),
    ("pw-play", &[]),
    ("paplay", &[]),
    ("aplay", &["-q"]),
];

static CURRENT: Mutex<Option<Child>> = Mutex::new(None);

/// Invariant: only a regular file holding [`PING`] is played; anything else there is replaced
/// by rename, never written through or read.
fn cached_in(dir: &Path) -> Option<PathBuf> {
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join(format!("ping-{}.wav", PING.len()));
    let kept = std::fs::symlink_metadata(&path)
        .is_ok_and(|meta| meta.is_file() && meta.len() == PING.len() as u64)
        && std::fs::read(&path).is_ok_and(|bytes| bytes == PING);
    if !kept {
        let staged = path.with_extension(format!("{}.tmp", std::process::id()));
        let _ = std::fs::remove_file(&staged);
        std::fs::File::create_new(&staged)
            .and_then(|mut file| file.write_all(PING))
            .and_then(|()| std::fs::rename(&staged, &path))
            .ok()?;
    }
    Some(path)
}

/// Plays the finished-turn chime, cutting whatever the last one left running. Silent, without a
/// word to the caller, on a machine where none of the known players will start.
#[expect(
    clippy::disallowed_methods,
    reason = "the ping is the console's own sound: it runs the player the platform ships, with no tool and no shell in between"
)]
pub fn ping() {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let Some(path) = home.and_then(|home| cached_in(&home.join(".yi/cache"))) else {
        return;
    };
    let Ok(mut current) = CURRENT.lock() else {
        return;
    };
    if let Some(mut child) = current.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    for (program, args) in PLAYERS {
        let spawned = Command::new(program)
            .args(*args)
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(child) = spawned {
            *current = Some(child);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chime_is_a_whole_wav() {
        assert_eq!(&PING[..4], b"RIFF");
        assert_eq!(&PING[8..12], b"WAVE");
        assert!(
            PING.len() > 4_000,
            "a truncated chime: {} bytes",
            PING.len()
        );
    }

    #[test]
    fn every_player_is_named_once() {
        let mut seen = std::collections::BTreeSet::new();
        for (program, _) in PLAYERS {
            assert!(seen.insert(*program), "listed twice: {program}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_a_regular_file_of_the_chime_is_trusted() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("yi-ping-{}", std::process::id()));
        let path = dir.join(format!("ping-{}.wav", PING.len()));
        let victim = dir.join("victim");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(&victim, b"mine")?;
        let _ = std::fs::remove_file(&path);
        std::os::unix::fs::symlink(&victim, &path)?;
        assert_eq!(cached_in(&dir), Some(path.clone()));
        assert_eq!(std::fs::read(&victim)?, b"mine", "written through the link");
        assert!(std::fs::symlink_metadata(&path)?.is_file());
        std::fs::write(&victim, PING)?;
        std::fs::remove_file(&path)?;
        std::os::unix::fs::symlink(&victim, &path)?;
        assert_eq!(cached_in(&dir), Some(path.clone()));
        assert!(
            std::fs::symlink_metadata(&path)?.is_file(),
            "a link was trusted"
        );
        std::fs::write(&path, vec![0; PING.len()])?;
        assert_eq!(cached_in(&dir), Some(path.clone()));
        assert_eq!(
            std::fs::read(&path)?,
            PING,
            "a same-length stranger was kept"
        );
        std::fs::remove_dir_all(&dir)
    }
}
