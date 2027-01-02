//! One daemon per socket: the one that holds the lock beside it. The lock goes with its process,
//! however that ends; the file stays, and says which process holds it.

use std::fs::{File, TryLockError};
use std::io::{Seek as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Past every step of a daemon's ending; one that holds its lock longer is stuck.
pub const ENDING: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(20);

fn lock_file(socket: &Path) -> PathBuf {
    socket.with_extension("lock")
}

/// None where the folder takes no locks: a daemon there is told from another by its socket alone.
fn open(socket: &Path) -> Option<File> {
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    options.mode(0o600).open(lock_file(socket)).ok()
}

fn sign(mut lock: &File) {
    let _unnamed = (lock.set_len(0))
        .and_then(|()| lock.rewind())
        .and_then(|()| lock.write_all(std::process::id().to_string().as_bytes()));
}

fn inode(socket: &Path) -> Option<(u64, u64)> {
    let file = std::fs::symlink_metadata(socket).ok()?;
    Some((file.dev(), file.ino()))
}

/// This daemon's claim on its socket, for as long as it is held.
pub(crate) struct Sole {
    socket: PathBuf,
    /// Invariant: opened close-on-exec, so no worker and no successor holds it with this process.
    _lock: Option<File>,
    own: Option<(u64, u64)>,
}

impl Sole {
    /// Binds `socket` as its one daemon; nothing when another answers there. One that is ending is
    /// waited out. `go_on` is asked before each try, where two newcomers used to cross.
    pub(crate) fn claim(
        socket: &Path,
        go_on: impl Fn() -> bool,
    ) -> Result<Option<(OwnedFd, Self)>, String> {
        // A machine's first `yi serve` may come before anything made `~/.yi`.
        let _there = socket.parent().map(std::fs::create_dir_all);
        let lock = open(socket);
        let since = Instant::now();
        loop {
            if UnixStream::connect(socket).is_ok() {
                return Ok(None);
            }
            if !go_on() {
                return Err("yi serve was stopped before it served".to_owned());
            }
            if let Some(Err(TryLockError::WouldBlock)) = lock.as_ref().map(File::try_lock) {
                if since.elapsed() > ENDING {
                    return Err(format!(
                        "error: the daemon at {} has been ending for {} s; `yi kill --force` ends it",
                        socket.display(),
                        ENDING.as_secs()
                    ));
                }
                std::thread::sleep(LOOK);
                continue;
            }
            // Invariant: signed at once, as `kill --force` ends whoever the file of a held lock names.
            if let Some(lock) = &lock {
                sign(lock);
            }
            // Invariant: asked again under the lock: one that came and went between may serve now.
            if UnixStream::connect(socket).is_ok() {
                return Ok(None);
            }
            break;
        }
        let _stale = std::fs::remove_file(socket);
        let listener = UnixListener::bind(socket)
            .map_err(|error| format!("error: cannot bind {}: {error}", socket.display()))?;
        // The socket is a local trust boundary: owner-only.
        let _perms = std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600));
        Ok(Some((listener.into(), Self::of(socket, lock))))
    }

    /// Takes the lock over as the daemon that passed its socket on lets go of it, which is when it
    /// exits; until then a newcomer finds this one answering.
    pub(crate) fn succeed(socket: &Path) -> Self {
        let lock = open(socket);
        if let Some(waits) = lock.as_ref().and_then(|lock| lock.try_clone().ok()) {
            let _unnamed = std::thread::Builder::new().spawn(move || {
                if waits.lock().is_ok() {
                    sign(&waits);
                }
            });
        }
        Self::of(socket, lock)
    }

    fn of(socket: &Path, lock: Option<File>) -> Self {
        Self {
            socket: socket.to_path_buf(),
            _lock: lock,
            own: inode(socket),
        }
    }

    fn aside(&self) -> PathBuf {
        self.socket.with_extension("leaving")
    }

    /// Moves the path where no client looks, the socket still there. True once no path leads here,
    /// as when another build took it.
    pub(crate) fn step_aside(&self) -> bool {
        let here = inode(&self.socket) == self.own;
        self.own.is_some() && (!here || std::fs::rename(&self.socket, self.aside()).is_ok())
    }

    /// A build that takes no lock may have bound the path meanwhile; it keeps it.
    pub(crate) fn step_back(&self) {
        if inode(&self.aside()) == self.own && !self.socket.exists() {
            let _back = std::fs::rename(self.aside(), &self.socket);
        }
    }

    /// Takes the path away, so whoever connects next starts a daemon; not one that is another's.
    pub(crate) fn withdraw(&self) {
        for path in [&self.socket, &self.aside()] {
            if self.own.is_some() && inode(path) == self.own {
                let _gone = std::fs::remove_file(path);
            }
        }
    }
}

/// The daemon that holds the lock of `socket`: one that serves, or one that is ending. None for a
/// daemon older than the lock.
pub fn holder(socket: &Path) -> Option<u32> {
    let at = lock_file(socket);
    match File::open(&at).ok()?.try_lock_shared() {
        Err(TryLockError::WouldBlock) => std::fs::read_to_string(&at).ok()?.trim().parse().ok(),
        Ok(()) | Err(TryLockError::Error(_)) => None,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    type Check = Result<(), Box<dyn std::error::Error>>;

    pub(crate) fn scratch(name: &str) -> std::io::Result<PathBuf> {
        let dir = std::env::temp_dir().join(format!("yi-sole-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// Dies with two daemons started at once on one socket each binding it: the second took the
    /// path from the first, which went on with its workers and no client could reach it.
    #[test]
    fn two_newcomers_on_one_socket_leave_one_daemon_that_answers() -> Check {
        let dir = scratch("race")?;
        let socket = dir.join("s.sock");
        let at_the_crossing = AtomicUsize::new(0);
        // Each waits where the old code had looked and not yet bound, until the other is there too.
        let pause = || {
            at_the_crossing.fetch_add(1, Ordering::SeqCst);
            let since = Instant::now();
            while at_the_crossing.load(Ordering::SeqCst) < 2 && since.elapsed().as_secs() < 5 {
                std::thread::sleep(Duration::from_millis(1));
            }
            true
        };
        let claims = std::thread::scope(|scope| {
            let both = [(); 2].map(|()| scope.spawn(|| Sole::claim(&socket, pause)));
            both.map(|claim| claim.join().unwrap_or(Err("panicked".to_owned())))
        });
        let mut serving = Vec::new();
        for claim in claims {
            serving.extend(claim?);
        }
        assert_eq!(serving.len(), 1, "one of the two serves");
        let listener = UnixListener::from(serving.remove(0).0);
        listener.set_nonblocking(true)?;
        let _client = UnixStream::connect(&socket)?;
        assert!(listener.accept().is_ok(), "the path leads to it");
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// Dies with a daemon's end taking the path of the one that serves after it.
    #[test]
    fn a_daemon_withdraws_its_own_socket_and_no_other() -> Check {
        let dir = scratch("own")?;
        let socket = dir.join("s.sock");
        let first = Sole::claim(&dir.join("new/s.sock"), || true)?;
        assert!(
            first.is_some(),
            "a home with no folder for it got no daemon"
        );
        let (_listener, sole) = Sole::claim(&socket, || true)?.ok_or("nobody serves")?;
        assert_eq!(holder(&socket), Some(std::process::id()));
        // Kept under another name, so its number is not given to the next one.
        std::fs::rename(&socket, dir.join("first"))?;
        let _another = UnixListener::bind(&socket)?;
        sole.withdraw();
        assert!(socket.exists(), "the other's path was taken");
        std::fs::rename(dir.join("first"), &socket)?;
        sole.withdraw();
        assert!(!socket.exists(), "its own path was left");
        drop(sole);
        // A child another test forks holds every descriptor until it becomes its own program.
        let until = Instant::now() + Duration::from_secs(10);
        while holder(&socket).is_some() && Instant::now() < until {
            std::thread::sleep(LOOK);
        }
        assert_eq!(holder(&socket), None);
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
