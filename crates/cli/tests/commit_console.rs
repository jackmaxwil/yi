//! A commit made with the keys alone: the real console on a real server, over a real repository.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::acp_protocol::git_in;
use crate::commit_wire::set_up;
use crate::daemon::spawn_daemon;
use crate::scratch::Scratch;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

const UPLOAD: &str = "\
use axum::extract::Multipart;

use crate::limit::Limit;

/// Takes one file from a person and keeps it.
pub async fn upload(mut form: Multipart) -> Result<StatusCode, AppError> {
    let mut bytes = 0;
    while let Some(field) = form.next_field().await? {
        let chunk = field.bytes().await?;
        store(&chunk).await?;
    }
    Ok(StatusCode::OK)
}

/// What a person is told when their file is refused.
fn refused(why: &AppError) -> StatusCode {
    match why {
        AppError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        _ => StatusCode::BAD_REQUEST,
    }
}

fn store_at(root: &Path, name: &str) -> PathBuf {
    root.join(name)
}

fn name_of(field: &Field) -> String {
    field.file_name().unwrap_or(\"未命名\").to_owned()
}
";

const LIMIT: &str = "\
//! 上传大小的上限。

pub struct Limit {
    max: usize,
}

impl Limit {
    pub fn new(max: usize) -> Self {
        Self { max }
    }

    pub fn allows(&self, bytes: usize) -> bool {
        bytes <= self.max
    }
}
";

/// The one checkout beside `root`, once made: git cannot list any while one is half made.
fn lane(root: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_secs(30) {
        let trees = git_in(root, &["worktree", "list", "--porcelain"]).unwrap_or_default();
        let mut trees = trees
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "));
        // Listed before its files are written: it is ready once git finds nothing changed in it.
        if let Some(tree) = trees.nth(1).map(PathBuf::from)
            && git_in(&tree, &["status", "--porcelain"]).is_ok_and(|said| said.is_empty())
        {
            return Ok(tree);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err("the session made no folder of its own".into())
}

/// Dies when the keys alone cannot commit one piece of a file with a message and push it, or the
/// piece left unticked goes with it.
#[test]
fn the_keys_alone_commit_a_ticked_piece_and_push_it() -> TestResult {
    let dir = Scratch::new("yi-commit-keys")?;
    dir.home()?;
    let root = dir.join("repo");
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::write(root.join("src/upload.rs"), UPLOAD)?;
    set_up(&root)?;
    let far = dir.join("far.git");
    let far = far.to_str().ok_or("path")?;
    git_in(&root, &["init", "-q", "--bare", far])?;
    git_in(&root, &["remote", "add", "origin", far])?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let keys = dir.join("script.keys");
    let script = "wait-frame 15000 no sessions for this root\n\
         key alt-n\nwait-frame 15000 ask below, or start with\n\
         key alt-g\nwait-frame 30000 uncommitted 2\nclick 56 3\n\
         wait-frame 8000 3 of 3 pieces\n\
         key down\nkey down\nkey down\nkey space\nwait-frame 8000 2 of 3 pieces\nsnap picked\n\
         key e\ntype Stop uploads that are too large\nkey enter\nkey enter\ntype 日本: reads stop at the limit.\n\
         snap written\nkey esc\nkey p\nwait-frame 8000 any other key cancels\nkey p\nwait-frame 20000 Pushed to\nsnap pushed\nquit\n";
    std::fs::write(&keys, script)?;
    let frames = dir.join("frames");
    let console = yi_command(&dir.join("home"))
        .args(["console", "--headless", "--size", "110x44", "--socket"])
        .arg(&socket)
        .arg("--cwd")
        .arg(&root)
        .arg("--keys")
        .arg(&keys)
        .arg("--frames")
        .arg(&frames)
        .stdin(Stdio::null())
        .spawn()?;
    let mut console = crate::reaped::Reaped(console);
    let here = lane(&root)?;
    std::fs::write(here.join("src/limit.rs"), LIMIT)?;
    let with =
        "        bytes += chunk.len();\n        Limit::check(bytes)?;\n        store(&chunk)";
    let edited = UPLOAD
        .replace("        store(&chunk)", with)
        .replace("root.join(name)", "root.join(DIR).join(name)");
    std::fs::write(here.join("src/upload.rs"), &edited)?;
    assert!(
        console.0.wait()?.success(),
        "{}",
        crate::session_files::frames_text(&frames)?
    );
    let shown = git_in(&here, &["show", "--format=%B", "HEAD"])?;
    assert!(
        shown.starts_with("Stop uploads that are too large\n\n日本: reads stop at the limit."),
        "{shown}"
    );
    assert!(shown.contains("+        bytes += chunk.len();"), "{shown}");
    assert!(shown.contains("+pub struct Limit {"), "{shown}");
    assert!(
        !shown.contains("join(DIR)"),
        "the unticked piece went too: {shown}"
    );
    assert_eq!(std::fs::read_to_string(here.join("src/upload.rs"))?, edited);
    let refs = git_in(&here, &["ls-remote", "origin"])?;
    let head = git_in(&here, &["rev-parse", "HEAD"])?;
    assert!(refs.starts_with(head.trim()), "{refs}");
    Ok(())
}
