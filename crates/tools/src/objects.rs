//! Many of git's objects through one process: what each name stands for, and its bytes.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::checkpoint::CheckpointError;

/// One object git holds, `bytes` empty where only its name was asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    pub id: String,
    pub size: u64,
    /// The name is a tree's, so it has no content of its own.
    pub folder: bool,
    pub bytes: Vec<u8>,
}

fn failed(message: impl ToString) -> CheckpointError {
    CheckpointError::Git {
        command: "cat-file".to_owned(),
        message: message.to_string(),
    }
}

/// `names` (each an id or `<tree>:<path>`) against `cwd`'s own repository: the ones git has.
pub fn repo_objects(
    cwd: &Path,
    names: &[String],
    whole: bool,
) -> Result<HashMap<String, Object>, CheckpointError> {
    let mut git = crate::process::host_command("git", cwd)
        .map_err(|error| CheckpointError::GitMissing(error.to_string()))?;
    git.current_dir(cwd);
    objects(git, names, whole)
}

pub(crate) fn objects(
    mut git: Command,
    names: &[String],
    whole: bool,
) -> Result<HashMap<String, Object>, CheckpointError> {
    // Invariant: git reads a name a line, so one holding a line break is never asked.
    let asked: Vec<&String> = names.iter().filter(|name| !name.contains('\n')).collect();
    let mut found = HashMap::new();
    if asked.is_empty() {
        return Ok(found);
    }
    let batch = if whole { "--batch" } else { "--batch-check" };
    let mut child = git
        .args(["cat-file", batch])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    let input: String = asked
        .iter()
        .flat_map(|name| [name.as_str(), "\n"])
        .collect();
    let fed = child.stdin.take();
    // Invariant: git answers while it still reads, so its input is fed beside the read.
    let feeding = std::thread::spawn(move || {
        if let Some(mut stdin) = fed {
            let _a_git_that_stopped_reading_fails_below = stdin.write_all(input.as_bytes());
        }
    });
    let output = child.wait_with_output().map_err(failed)?;
    let _the_feed_ends_with_the_child = feeding.join();
    let mut rest = output.stdout.as_slice();
    for name in asked {
        let Some(end) = rest.iter().position(|byte| *byte == b'\n') else {
            return Err(failed("git stopped before it answered every name"));
        };
        let (line, after) = rest.split_at(end);
        rest = after.get(1..).unwrap_or_default();
        let line = String::from_utf8_lossy(line);
        let mut parts = line.split(' ');
        let (Some(id), Some(kind @ ("blob" | "tree")), Some(size), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(size) = size.parse::<u64>() else {
            continue;
        };
        let mut bytes = Vec::new();
        if whole {
            let len = usize::try_from(size).map_err(failed)?;
            bytes = rest.get(..len).ok_or_else(|| failed("cut short"))?.to_vec();
            rest = rest.get(len.saturating_add(1)..).unwrap_or_default();
        }
        let object = Object {
            id: id.to_owned(),
            size,
            folder: kind == "tree",
            bytes,
        };
        found.insert(name.clone(), object);
    }
    Ok(found)
}
