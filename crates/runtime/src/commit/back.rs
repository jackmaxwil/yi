//! One piece, or a file's whole change, put back to what the last commit holds.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use yi_types::commit::FileState;

use super::{AS_NAMED, Found, Hunk, Look, Repo, git, lossy, os, write};
use crate::draft::Saved;
use crate::lane::hostgit::writes::{self, By};

/// What a put back did to one file, and the words that say where what it held is.
pub struct Back {
    top: PathBuf,
    /// From the repository's top, as git's trees spell it.
    pub path: String,
    pub saved: Saved,
    kept: String,
}

impl Back {
    /// Lists it in the file's timeline, from the repository's top: a chat in a part of it puts back
    /// files outside that part too. A failure says where the old text is.
    pub fn record(&self, home: &Path, store: &yi_session::SharedSession) -> Result<(), String> {
        let listed =
            crate::timeline::record_at(home, &self.top, store, (&self.path, &self.saved), None);
        listed.map_err(|why| {
            let kept = &self.kept;
            format!("It was put back, but the timeline does not list it: {why}.{kept}")
        })
    }
}

/// Runs `act`, which makes `file` something else, once `was`, what it holds, is stored: a put back
/// that leaves no copy of a person's text is refused before anything moves.
pub(crate) fn keeping(
    home: &Path,
    top: &Path,
    file: PathBuf,
    was: Option<Vec<u8>>,
    act: impl FnOnce() -> Result<(), String>,
) -> Result<Option<Back>, String> {
    let path = file.strip_prefix(top).unwrap_or(&file).to_string_lossy();
    let mut path = path.into_owned();
    let keep = |bytes: &Vec<u8>| -> Result<String, yi_tools::CheckpointError> {
        let store = crate::checkpoint::checkpoint_root(home);
        let store = yi_tools::Checkpoints::open(&store, top)?;
        path = store.spelled(&path);
        let tree = store.keep(&path, bytes)?;
        let at = crate::timeline::address("checkpoint", tree.as_str(), &path);
        Ok(format!(" What it held is at {at}."))
    };
    let kept = was.as_ref().map(keep).transpose();
    let kept = kept.map_err(|error| not_kept(&error))?.unwrap_or_default();
    act().map_err(|why| format!("{why}{kept}"))?;
    let at = yi_session::now_ms();
    let now = held(&file);
    let now = now.map_err(|why| format!("It was put back, but cannot be read: {why}.{kept}"))?;
    let top = top.to_owned();
    Ok(now.map(|now| Back {
        top,
        path,
        saved: Saved { was, now, at },
        kept,
    }))
}

pub(crate) fn not_kept(why: &dyn std::fmt::Display) -> String {
    format!("What it holds could not be kept, so nothing was put back: {why}")
}

/// What is on disk at `at`, a link's own text for a link; none only where nothing is there.
pub(crate) fn held(at: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let read = std::fs::symlink_metadata(at).and_then(|meta| match meta.is_symlink() {
        true => std::fs::read_link(at).map(|to| to.into_os_string().into_vec()),
        false => std::fs::read(at),
    });
    match read {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Puts back a hunk by its id, or a file's whole change by the file's, and tells what the file
/// became, for its timeline. A removal or a new name goes back in the staging area too.
pub fn put_back(home: &Path, root: &Path, path: &str, id: &str) -> Result<Option<Back>, String> {
    let top = Repo::of(root)?.top;
    let _folder = writes::hold(home, &top, By::PutBack)?.map_err(|by| {
        let runs = by.runs_in(&top);
        format!("{runs} Nothing was put back; try again once it is done.")
    })?;
    // Incident: a Save that landed as git put the piece back was said to be saved, and was gone.
    let _drafts = crate::draft::lock(home)?;
    let look = Look::at(root)?;
    let (found, hunk, returns) = chosen(&look, path, id)?;
    let forget = if returns {
        unstaged(&top, found)?
    } else {
        Vec::new()
    };
    let was = held(&top.join(os(&found.raw.to))).map_err(|why| not_kept(&why))?;
    // A renamed file goes back to its old name, and what it held under the new one is kept there.
    let name = if returns {
        &found.raw.from
    } else {
        &found.raw.to
    };
    keeping(home, &top, top.join(os(name)), was, || {
        undo(&look, found, hunk, &forget)
    })
}

/// The names of a returning file that the staging area has to forget: its removal and its new name.
/// Refused where words staged under that name are in neither the disk's text nor the last commit's.
fn unstaged<'a>(top: &Path, found: &'a Found) -> Result<Vec<&'a OsStr>, String> {
    let ask = |verb: &[&str], names: &[&OsStr]| {
        let args = AS_NAMED.iter().chain(verb).map(OsStr::new);
        let args: Vec<&OsStr> = args.chain(names.iter().copied()).collect();
        git(top, None, &args, None).map_err(|why| not_kept(&why))
    };
    let (from, to) = (os(&found.raw.from), os(&found.raw.to));
    let staged = |name: &OsStr| -> Result<Option<String>, String> {
        let row = lossy(&ask(&["ls-files", "-s", "-z", "--"], &[name])?);
        Ok(row.split(' ').nth(1).map(str::to_owned))
    };
    // What is staged under its own name is the person's still, and stays.
    let mut names = match staged(from)? {
        Some(_) => Vec::new(),
        None => vec![from],
    };
    let Some(oid) = staged(to)?.filter(|_| from != to) else {
        return Ok(names);
    };
    names.push(to);
    let diff = ["diff", "--no-ext-diff", "--no-textconv", "--numstat"];
    let gone = match oid.starts_with(&found.raw.blob) {
        true => String::new(),
        false => lossy(&ask(&[&diff[..], &[&oid, "--"]].concat(), &[to])?),
    };
    // Text that only grew on disk since it was staged is all there.
    if gone.split('\t').nth(1).is_some_and(|gone| gone != "0") {
        let path = &found.file.path;
        return Err(format!(
            "{path} has other text staged than on disk, and only one of the two would be kept. Nothing was put back; `git add` or `git reset` it first."
        ));
    }
    Ok(names)
}

/// The file of `path`, its hunk of the id unless that is the file's, and whether a removed or
/// renamed file returns; or why nothing of it can be put back.
fn chosen<'a>(
    look: &'a Look,
    path: &str,
    id: &str,
) -> Result<(&'a Found, Option<&'a Hunk>, bool), String> {
    let moved = "It changed since it was shown, so nothing was put back. Look at it again.";
    let found = look.file(path).ok_or(moved)?;
    if found.file.fixed {
        return Err(found.file.note.clone().unwrap_or_default());
    }
    if found.file.state == FileState::New {
        return Err("A new file has no earlier version to put back.".to_owned());
    }
    let hunk = found.hunks.iter().find(|hunk| hunk.id == id);
    if hunk.is_none() && found.file.id != id {
        return Err(moved.to_owned());
    }
    let own = Path::new(os(&found.raw.from));
    let returns = matches!(found.file.state, FileState::Deleted | FileState::Renamed);
    let returns = returns && hunk.is_none();
    if let Some((at, meta)) = look.repo.held(own).filter(|_| returns) {
        // Git would clear what is in its way, with all that is in it.
        let why = if at == own && !meta.is_dir() {
            let path = yi_tools::quoted(path);
            format!(
                "Only its staged removal would be put back: the file itself is still here. `git reset -- {path}` does that."
            )
        } else {
            let at = at.display();
            format!("{at} is in its place now. Move that first; nothing was put back.")
        };
        return Err(why);
    }
    Ok((found, hunk, returns))
}

fn undo(look: &Look, found: &Found, hunk: Option<&Hunk>, forget: &[&OsStr]) -> Result<(), String> {
    let failed = |why: String| format!("It was not put back: {why}");
    let top = &look.repo.top;
    let named = |verb: &[&str], names: &[&OsStr]| {
        let args = AS_NAMED.iter().chain(verb).map(OsStr::new);
        let args: Vec<&OsStr> = args.chain(names.iter().copied()).collect();
        git(top, None, &args, None).map(drop).map_err(failed)
    };
    let (from, to) = (found.raw.from.as_slice(), found.raw.to.as_slice());
    // Without a name git would reset all that is staged.
    if !forget.is_empty() {
        // Incident: what `git rm` staged stayed so, and the next commit deleted the file again.
        named(&["reset", "-q", "--"], forget)?;
    }
    let Some(head) = &found.head else {
        named(
            &["restore", "--source=HEAD", "--worktree", "--"],
            &[os(from)],
        )?;
        return match from == to {
            true => Ok(()),
            false => {
                std::fs::remove_file(top.join(os(to))).map_err(|error| failed(error.to_string()))
            }
        };
    };
    let at = look.scratch.at("undo");
    write(&at, &found.undo(head, hunk))?;
    let apply = ["apply", "-R", "--whitespace=nowarn", "-"];
    git(top, None, &apply, Some(&at)).map(drop).map_err(failed)
}
