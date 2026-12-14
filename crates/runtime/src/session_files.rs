//! The boards a session keeps beside its file, removed with it: a conversation that goes leaves no
//! agent board, kernel, schedule or mailbox naming an id nothing answers to.

use std::path::Path;

/// Where every project's sessions live, which is where the boards beside them live too.
pub fn root(home: &Path) -> std::path::PathBuf {
    home.join(".yi/sessions")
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
