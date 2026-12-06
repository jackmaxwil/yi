//! The ledger and the directory above it are readable by their owner alone.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use yi_session::{CreateOptions, JsonlRepo, SessionRepo};

fn loose(path: &Path) -> Result<bool, Box<dyn std::error::Error>> {
    let mode = std::fs::metadata(path)?.permissions().mode();
    Ok(mode & 0o077 != 0)
}

fn walk(dir: &Path, files: &mut Vec<std::path::PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            walk(&path, files)?;
        } else if path.extension().is_some_and(|ext| ext == "jsonl") {
            files.push(path);
        }
    }
    Ok(())
}

#[test]
fn a_new_session_is_owner_only() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::temp_dir().join(format!("yi-owner-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut repo = JsonlRepo::new(root.clone(), "/tmp");
    repo.create(CreateOptions {
        id: None,
        parent_session_id: None,
        metadata: None,
    })?;
    let mut files = Vec::new();
    walk(&root, &mut files)?;
    assert_eq!(files.len(), 1, "one session file");
    assert!(
        !loose(&root)?,
        "the sessions directory is readable by others"
    );
    assert!(!loose(&files[0])?, "the session file is readable by others");
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}
