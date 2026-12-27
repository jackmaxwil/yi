//! One piece, or a file's whole change, put back to what the last commit holds.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use yi_types::commit::FileState;

use super::{AS_NAMED, Look, Repo, git, os, write};
use crate::draft::Saved;
use crate::lane::hostgit::writes::{self, By};

/// Puts one piece back to what the last commit holds, in the working tree: a hunk by its
/// id, or a file's whole change by the file's; with what the file became, for its timeline. A removal
/// or a new name goes back in the staging area too.
pub fn put_back(
    home: &Path,
    root: &Path,
    path: &str,
    id: &str,
) -> Result<Option<(PathBuf, Saved)>, String> {
    let top = Repo::of(root)?.top;
    let _folder = writes::hold(home, &top, By::PutBack)?.map_err(|by| {
        let runs = by.runs_in(&top);
        format!("{runs} Nothing was put back; try again once it is done.")
    })?;
    // Incident: a Save that landed as git put the piece back was said to be saved, and was gone.
    let _drafts = crate::draft::lock(home)?;
    let look = Look::at(root)?;
    let read = |name: &[u8]| std::fs::read(top.join(os(name))).ok();
    let was = look.file(path).and_then(|found| read(&found.raw.to));
    undo(&look, path, id)?;
    // A renamed file goes back to its old name, and what it held under the new one is kept there.
    let names = look
        .file(path)
        .map(|found| [&found.raw.to, &found.raw.from]);
    let mut back = names.into_iter().flatten();
    let back = back.find_map(|name| Some((top.join(os(name)), read(name)?)));
    let at = yi_session::now_ms();
    Ok(back.map(|(to, now)| (to, Saved { was, now, at })))
}

fn undo(look: &Look, path: &str, id: &str) -> Result<(), String> {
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
    let failed = |why: String| format!("It was not put back: {why}");
    let top = &look.repo.top;
    let named = |verb: &[&str], names: &[&[u8]]| {
        let args = AS_NAMED.iter().chain(verb).map(OsStr::new);
        let args: Vec<&OsStr> = args.chain(names.iter().map(|name| os(name))).collect();
        git(top, None, &args, None).map(drop).map_err(failed)
    };
    let (from, to) = (found.raw.from.as_slice(), found.raw.to.as_slice());
    if returns {
        // Incident: what `git rm` staged stayed so, and the next commit deleted the file again.
        named(&["reset", "-q", "--"], &[from, to])?;
    }
    let Some(head) = &found.head else {
        named(&["restore", "--source=HEAD", "--worktree", "--"], &[from])?;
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
