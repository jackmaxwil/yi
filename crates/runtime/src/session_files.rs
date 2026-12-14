//! The boards a session keeps beside its file, removed with it: a conversation that goes leaves no
//! agent board, kernel, schedule or mailbox naming an id nothing answers to.

use std::path::Path;

/// Where every project's sessions live, which is where the boards beside them live too.
pub fn root(home: &Path) -> std::path::PathBuf {
    home.join(".yi/sessions")
}

/// Every session the store holds, in one pass, so a row naming a conversation that is gone is
/// dropped instead of listed.
pub fn ids(sessions_root: &Path) -> std::collections::HashSet<String> {
    let mut ids = std::collections::HashSet::new();
    let Ok(projects) = std::fs::read_dir(sessions_root) else {
        return ids;
    };
    for project in projects.flatten() {
        if !project.path().is_dir() {
            continue;
        }
        let Ok(files) = std::fs::read_dir(project.path()) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            let Some(stem) = name.strip_suffix(".jsonl") else {
                continue;
            };
            if let Some((_, id)) = stem.split_once('_') {
                ids.insert(id.to_owned());
            }
        }
    }
    ids
}

/// Drops every id the store no longer holds, reporting whether a row went, so a list cannot name a
/// conversation that is gone.
pub fn retain_present<V>(
    sessions_root: &Path,
    rows: &mut std::collections::HashMap<String, V>,
) -> bool {
    let present = ids(sessions_root);
    let before = rows.len();
    rows.retain(|id, _| present.contains(id));
    rows.len() != before
}

/// Removes every board this session made; one already gone is what we wanted.
pub fn remove(sessions_root: &Path, id: &str) -> std::io::Result<()> {
    crate::session_store::validate_session_id(id).map_err(|error| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, error.to_string())
    })?;
    let gone = |result: std::io::Result<()>| match result {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    let clock = crate::schedule::schedules_root(sessions_root).join(id);
    for dir in [
        sessions_root.join("family").join(id),
        sessions_root.join("kernels").join(id),
        clock,
    ] {
        gone(std::fs::remove_dir_all(dir))?;
    }
    for ext in ["jsonl", "json", "lock"] {
        gone(std::fs::remove_file(
            sessions_root.join(format!("channels/mail-{id}.{ext}")),
        ))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Dies with a list that names a conversation whose file is gone, or one that reports a
    /// change on every call.
    #[test]
    fn only_a_row_whose_file_is_present_survives_a_load() -> Result<(), Box<dyn std::error::Error>>
    {
        let root = crate::scratch::Scratch::new("yi-session-files")?;
        let sessions = root.join("sessions");
        std::fs::create_dir_all(sessions.join("proj"))?;
        std::fs::write(sessions.join("proj/1_kept.jsonl"), "")?;
        let mut rows =
            std::collections::HashMap::from([("kept".to_owned(), 1), ("gone".to_owned(), 2)]);
        assert!(super::retain_present(&sessions, &mut rows));
        assert_eq!(rows.keys().collect::<Vec<_>>(), ["kept"]);
        assert!(!super::retain_present(&sessions, &mut rows));
        Ok(())
    }
}
