//! A checkout's workspace id and the two files that place it: the client's bindings, which name
//! each workspace's home, and a daemon's workspaces, which name its checkout on that machine.

use std::path::{Path, PathBuf};

use crate::lane::hostgit::settings::sets;
use yi_types::workspace::{Bindings, FoldersResult, Home, WorkspaceId, WorkspaceRow, Workspaces};

const GIT_KEY: &str = "yi.workspace";
pub const BINDINGS: &str = "bindings.json";
pub const WORKSPACES: &str = "workspaces.json";

/// The tree a workspace id is kept in: a git checkout's top level, or a plain directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checkout {
    Git(PathBuf),
    Dir(PathBuf),
}

impl Checkout {
    pub fn find(cwd: &Path) -> Self {
        let top = git(cwd, &["rev-parse", "--show-toplevel"]).ok().flatten();
        match top {
            Some(top) => Self::Git(PathBuf::from(top)),
            None => Self::Dir(cwd.to_path_buf()),
        }
    }

    pub fn path(&self) -> &Path {
        match self {
            Self::Git(path) | Self::Dir(path) => path,
        }
    }

    /// Invariant: an id that is not 32 lowercase hex characters reads as none, so a hand edit
    /// leaves the checkout unbound rather than routed on a value Yi never minted.
    pub fn stored(&self) -> Result<Option<WorkspaceId>, String> {
        let text = match self {
            Self::Git(top) => git(top, &["config", "--local", "--get", GIT_KEY])?,
            Self::Dir(dir) => match std::fs::read_to_string(dir.join(".yi/workspace")) {
                Ok(text) => Some(text),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(format!("{}/.yi/workspace: {error}", dir.display())),
            },
        };
        Ok(text.and_then(|text| WorkspaceId::parse(text.trim())))
    }

    pub fn store(&self, id: &WorkspaceId) -> Result<(), String> {
        match self {
            Self::Git(top) => {
                let home = yi_tools::plugin::home().ok_or("no home folder")?;
                sets(&home, top, "[yi]", &[("workspace", id.as_str())])
            }
            Self::Dir(dir) => {
                let file = dir.join(".yi/workspace");
                std::fs::create_dir_all(dir.join(".yi"))
                    .and_then(|()| std::fs::write(&file, format!("{id}\n")))
                    .map_err(|error| format!("{}: {error}", file.display()))
            }
        }
    }

    /// The stored id, or a new random one written into the checkout first.
    pub fn mint(&self) -> Result<WorkspaceId, String> {
        if let Some(id) = self.stored()? {
            return Ok(id);
        }
        let hex = yi_kernel::connection::random_hex(Path::new("/dev/urandom"), 16)?;
        let id = WorkspaceId::parse(&hex).ok_or("/dev/urandom gave a short id")?;
        self.store(&id)?;
        Ok(id)
    }
}

/// `git -C dir args`, its trimmed stdout; exit 1 with nothing on stderr (an unset key) is none.
pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<Option<String>, String> {
    allowed(args)?;
    let output = yi_tools::host_command("git", dir)
        .map_err(|error| error.to_string())?
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|error| format!("git: {error}"))?;
    if output.status.success() {
        return Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        ));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    match (output.status.code(), stderr.trim()) {
        (Some(1), "") => Ok(None),
        _ if args.first() == Some(&"rev-parse") => Ok(None),
        (_, why) => Err(format!("git {}: {why}", args.join(" "))),
    }
}

/// Which daemon a console in `cwd` joins: the one named on the command line, else the
/// checkout's binding, else this machine's. Never a value derived from the remote URL.
pub fn home(named: Option<&str>, cwd: &Path, yi: &Path) -> Result<Home, String> {
    if let Some(name) = named {
        return Ok(Home::from(name.to_owned()));
    }
    // One spawn on bare `yi`: `config --local` finds the repository from any directory in it.
    let id = match git(cwd, &["config", "--local", "--get", GIT_KEY]) {
        Ok(text) => text.and_then(|text| WorkspaceId::parse(&text)),
        Err(_) => Checkout::Dir(cwd.to_path_buf()).stored()?,
    };
    let Some(id) = id else {
        return Ok(Home::Local);
    };
    Ok(read_bindings(yi)?.0.remove(&id).unwrap_or(Home::Local))
}

/// The checkouts this machine is home to, each with its `origin` URL read from the checkout.
pub fn listing(yi: &Path) -> Result<Vec<WorkspaceRow>, String> {
    let rows = read_workspaces(yi)?.0.into_iter();
    Ok(rows
        .map(|(workspace, path)| WorkspaceRow {
            origin: origin(Path::new(&path)),
            workspace,
            path,
        })
        .collect())
}

/// Folders one `_yi/folders` answer names; the rest and any name not UTF-8 count in `more`.
pub const FOLDERS_CAP: usize = 1000;

/// The folders in `at`, by name in case-blind order, hidden ones left out: what a client picking
/// where a new session starts is shown. A link to a folder is a folder.
pub fn folders(at: &Path) -> Result<FoldersResult, String> {
    if !at.is_absolute() {
        return Err(format!(
            "{}: a folder is named by its absolute path",
            at.display()
        ));
    }
    let listed = std::fs::read_dir(at).map_err(|error| format!("{}: {error}", at.display()))?;
    let (named, unnamed): (Vec<_>, Vec<_>) = listed
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().into_string())
        .partition(Result::is_ok);
    let mut folders: Vec<String> = named.into_iter().flatten().collect();
    folders.retain(|name| !name.starts_with('.'));
    folders.sort_by_key(|name| name.to_lowercase());
    let more = folders
        .len()
        .saturating_sub(FOLDERS_CAP)
        .saturating_add(unnamed.len());
    folders.truncate(FOLDERS_CAP);
    Ok(FoldersResult {
        path: at.display().to_string(),
        folders,
        more: (more > 0).then(|| u64::try_from(more).unwrap_or(u64::MAX)),
    })
}

pub fn origin(checkout: &Path) -> Option<String> {
    git(checkout, &["remote", "get-url", "origin"])
        .ok()
        .flatten()
}

/// Refuses a git that would write the settings of a repository, which only [`add_remote`] and its
/// like may; for the gits of the binary that are run outside this crate.
pub fn allowed(args: &[&str]) -> Result<(), String> {
    crate::lane::hostgit::settings::allowed(args)
}

/// Names `url` as the remote `name` of the repository at `top`; refused where one has that name.
pub fn add_remote(top: &Path, name: &str, url: &str) -> Result<(), String> {
    if git(
        top,
        &["config", "--local", "--get", &format!("remote.{name}.url")],
    )?
    .is_some()
    {
        return Err(format!("a remote named {name} is there already"));
    }
    let home = yi_tools::plugin::home().ok_or("no home folder")?;
    let fetch = format!("+refs/heads/*:refs/remotes/{name}/*");
    let head = format!("[remote \"{name}\"]");
    sets(&home, top, &head, &[("url", url), ("fetch", &fetch)])
}

/// Makes this machine home to `row`: its checkout takes the id, unless it already holds another.
pub fn record(row: &WorkspaceRow, yi: &Path) -> Result<(), String> {
    let checkout = Checkout::find(Path::new(&row.path));
    match checkout.stored()? {
        Some(held) if held != row.workspace => {
            return Err(format!("{} already holds workspace {held}", row.path));
        }
        Some(_) => {}
        None => checkout.store(&row.workspace)?,
    }
    bind(&checkout, Home::Local, yi).map(drop)
}

pub fn read_bindings(yi: &Path) -> Result<Bindings, String> {
    read(&yi.join(BINDINGS))?.map_or(Ok(Bindings::default()), |text| {
        serde_json::from_str(&text).map_err(|error| format!("~/.yi/{BINDINGS}: {error}"))
    })
}

pub fn read_workspaces(yi: &Path) -> Result<Workspaces, String> {
    read(&yi.join(WORKSPACES))?.map_or(Ok(Workspaces::default()), |text| {
        serde_json::from_str(&text).map_err(|error| format!("~/.yi/{WORKSPACES}: {error}"))
    })
}

/// Binds `checkout` to `home`, minting its id first. On `local` this machine's daemon also
/// learns where the checkout is. Returns the id written.
pub fn bind(checkout: &Checkout, home: Home, yi: &Path) -> Result<WorkspaceId, String> {
    std::fs::create_dir_all(yi).map_err(|error| format!("{}: {error}", yi.display()))?;
    let lock = locked(yi)?;
    let id = checkout.mint()?;
    if home == Home::Local {
        let mut workspaces = read_workspaces(yi)?;
        let path = checkout.path().to_string_lossy().into_owned();
        workspaces.0.insert(id.clone(), path);
        write(
            &yi.join(WORKSPACES),
            serde_json::to_string_pretty(&workspaces),
        )?;
    }
    let mut bindings = read_bindings(yi)?;
    bindings.0.insert(id.clone(), home);
    write(&yi.join(BINDINGS), serde_json::to_string_pretty(&bindings))?;
    drop(lock);
    Ok(id)
}

/// Invariant: every read-modify-write of either file holds this lock, or two binds at once each
/// read the file before the other wrote it and one binding is lost.
fn locked(yi: &Path) -> Result<std::fs::File, String> {
    let path = yi.join(".bindings.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    file.lock()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(file)
}

fn read(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn write(path: &Path, text: serde_json::Result<String>) -> Result<(), String> {
    let text = text.map_err(|error| error.to_string())?;
    static STAGED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = STAGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let staging = path.with_extension(format!("json.{}.{n}", std::process::id()));
    let written = std::fs::write(&staging, format!("{text}\n"))
        .and_then(|()| std::fs::rename(&staging, path))
        .map_err(|error| format!("{}: {error}", path.display()));
    if written.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    written
}
