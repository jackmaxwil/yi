//! The retention sweep over shadow checkpoint repos written by the real checkpointer.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use yi_tools::checkpoint::Checkpoints;

use crate::scratch::Scratch;

pub(crate) const HOUR: Duration = Duration::from_secs(3600);
pub(crate) const DAY: Duration = Duration::from_secs(24 * 3600);

#[expect(
    clippy::disallowed_methods,
    reason = "the sweep reads real ages, so the fixture sets real ones"
)]
pub(crate) fn ago(age: Duration) -> SystemTime {
    SystemTime::now() - age
}

pub(crate) fn age_dir(dir: &Path, age: Duration) -> std::io::Result<()> {
    std::fs::File::open(dir)?.set_modified(ago(age))
}

/// Ages every object written in the last `within`, so captures can sit a day or forty apart.
fn age_objects(git_dir: &Path, within: Duration, age: Duration) -> std::io::Result<()> {
    let mut stack = vec![git_dir.join("objects")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir)?.flatten() {
            if entry.file_type()?.is_dir() {
                stack.push(entry.path());
            } else if entry.metadata()?.modified()? > ago(within) {
                std::fs::File::open(entry.path())?.set_modified(ago(age))?;
            }
        }
    }
    Ok(())
}

/// One captured project; the shadow dir is the only entry the checkpointer adds to `root`.
fn captured(
    scratch: &Scratch,
    root: &Path,
    name: &str,
) -> Result<(PathBuf, PathBuf), Box<dyn Error>> {
    let project = scratch.join(name);
    std::fs::create_dir_all(&project)?;
    std::fs::write(project.join("main.rs"), "fn main() {}\n")?;
    let before: Vec<_> = std::fs::read_dir(root)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    Checkpoints::open(root, &project)?.capture()?;
    let shadow = std::fs::read_dir(root)?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| !before.contains(path))
        .ok_or("the capture made no shadow dir")?;
    Ok((project, shadow))
}

fn repoint(shadow: &Path, work_tree: &str) -> std::io::Result<()> {
    let config: Vec<String> = std::fs::read_to_string(shadow.join("config"))?
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("worktree = ") {
                format!("\tworktree = {work_tree}")
            } else {
                line.to_owned()
            }
        })
        .collect();
    std::fs::write(shadow.join("config"), config.join("\n"))
}

#[test]
fn only_an_orphan_past_seven_days_is_removed() -> Result<(), Box<dyn Error>> {
    let scratch = Scratch::new("yi-retention")?;
    let home = scratch.join("home");
    let root = yi_runtime::checkpoint::checkpoint_root(&home);
    let (gone_old, orphan_old) = captured(&scratch, &root, "gone-old")?;
    let (gone_young, orphan_young) = captured(&scratch, &root, "gone-young")?;
    let (nested, nested_orphan) = captured(&scratch, &root, "removed/project")?;
    let (_mounted, behind_mount) = captured(&scratch, &root, "mounted")?;
    // The real capture's config, its work tree moved onto a volume that is not mounted.
    let mount_root = ["/Volumes", "/mnt", "/media"]
        .into_iter()
        .find(|root| Path::new(root).is_dir())
        .ok_or("no mount root on this host")?;
    let away = format!("{mount_root}/yi-absent-{}/project", std::process::id());
    repoint(&behind_mount, &away)?;
    let (_idle, idle_live) = captured(&scratch, &root, "idle")?;
    let (_active, active) = captured(&scratch, &root, "active")?;
    // git escapes the backslash in its config, so the path read back is not this one.
    let (_escaped, escaped) = captured(&scratch, &root, "back\\slash")?;
    // A parent turned file makes stat fail (ENOTDIR) for any user, root included.
    let (unreadable, unreadable_shadow) = captured(&scratch, &root, "blocked/project")?;
    let foreign = root.join("not-a-capture");
    std::fs::create_dir_all(&foreign)?;
    let tomb = root.join("deadbeef.gone");
    std::fs::create_dir_all(tomb.join("objects"))?;
    std::fs::remove_dir_all(gone_old)?;
    std::fs::remove_dir_all(gone_young)?;
    std::fs::remove_dir_all(nested.parent().ok_or("no parent")?)?;
    let blocked = unreadable.parent().ok_or("no parent")?;
    std::fs::remove_dir_all(blocked)?;
    std::fs::write(blocked, "")?;
    age_dir(&orphan_old, 7 * DAY + HOUR)?;
    age_dir(&orphan_young, 7 * DAY - HOUR)?;
    for dir in [
        &nested_orphan,
        &behind_mount,
        &unreadable_shadow,
        &idle_live,
        &escaped,
        &foreign,
    ] {
        age_dir(dir, 400 * DAY)?;
    }

    let preview: Vec<String> = yi_runtime::retention::sweep(&home, true)
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(orphan_old.is_dir() && tomb.is_dir(), "a preview deleted");
    let swept: Vec<String> = yi_runtime::retention::sweep(&home, false)
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(preview, swept, "the preview reported a different sweep");
    assert!(
        swept.contains(&"checkpoints: kept 7 of 9, removed 2, trimmed 1".to_owned()),
        "{swept:?}"
    );
    assert!(!orphan_old.exists(), "an orphan past seven days was kept");
    assert!(
        !nested_orphan.exists(),
        "an orphan whose parent went too was kept"
    );
    assert!(!tomb.exists(), "a delete cut short was never finished");
    for kept in [
        &orphan_young,
        &behind_mount,
        &unreadable_shadow,
        &idle_live,
        &active,
        &escaped,
        &foreign,
    ] {
        assert!(kept.is_dir(), "{} was swept", kept.display());
    }
    Ok(())
}

#[test]
fn a_trim_keeps_every_capture_inside_the_window() -> Result<(), Box<dyn Error>> {
    let scratch = Scratch::new("yi-retention-trim")?;
    let home = scratch.join("home");
    let root = yi_runtime::checkpoint::checkpoint_root(&home);
    let (project, shadow) = captured(&scratch, &root, "project")?;
    std::fs::write(project.join("gone.rs"), "// removed before the window\n")?;
    // Files older than the shadow index, as a real project's are, take git's cached-tree path.
    for file in ["main.rs", "gone.rs"] {
        std::fs::File::open(project.join(file))?.set_modified(ago(50 * DAY))?;
    }
    let checkpoints = Checkpoints::open(&root, &project)?;
    let old = checkpoints.capture()?;
    std::fs::remove_file(project.join("gone.rs"))?;
    checkpoints.capture()?;
    age_objects(&shadow, HOUR, 40 * DAY)?;
    let unchanged = checkpoints.capture()?;
    age_objects(&shadow, HOUR, DAY)?;
    std::fs::write(project.join("main.rs"), "fn main() { todo() }\n")?;
    // The shadow index roots the newest capture, so only an older one tests the window.
    checkpoints.capture()?;
    age_dir(&shadow, 2 * HOUR)?;

    yi_runtime::retention::sweep(&home, false);

    assert!(
        checkpoints.restore(&old, None).is_err(),
        "a capture past the window survived"
    );
    checkpoints.restore(&unchanged, None)?;
    assert_eq!(
        std::fs::read_to_string(project.join("main.rs"))?,
        "fn main() {}\n",
        "a capture of an unchanged project, a day old, was pruned"
    );
    Ok(())
}

#[test]
fn a_session_start_sweeps_a_home_with_no_stamp() -> Result<(), Box<dyn Error>> {
    let scratch = Scratch::new("yi-retention-hourly")?;
    let home = scratch.join("home");
    let root = yi_runtime::checkpoint::checkpoint_root(&home);
    let (gone, orphan) = captured(&scratch, &root, "gone")?;
    std::fs::remove_dir_all(gone)?;
    age_dir(&orphan, 8 * DAY)?;
    yi_runtime::retention::sweep_home_hourly(&home)
        .ok_or("the sweep was skipped")?
        .join()
        .map_err(|_| "the sweep panicked")?;
    assert!(
        !orphan.exists(),
        "the first session of the hour swept nothing"
    );
    Ok(())
}

#[test]
fn a_fresh_stamp_from_a_killed_sweep_does_not_hold_the_hour() -> Result<(), Box<dyn Error>> {
    let scratch = Scratch::new("yi-retention-killed")?;
    let home = scratch.join("home");
    let root = yi_runtime::checkpoint::checkpoint_root(&home);
    let (gone, orphan) = captured(&scratch, &root, "gone")?;
    std::fs::remove_dir_all(gone)?;
    age_dir(&orphan, 8 * DAY)?;
    std::fs::write(home.join(".yi/retention.stamp"), b"started")?;
    yi_runtime::retention::sweep_home_hourly(&home)
        .ok_or("the sweep was skipped")?
        .join()
        .map_err(|_| "the sweep panicked")?;
    assert!(
        !orphan.exists(),
        "a stamp a killed sweep left held the hour"
    );
    Ok(())
}

#[test]
fn a_sweep_in_flight_holds_off_a_second_session() -> Result<(), Box<dyn Error>> {
    let scratch = Scratch::new("yi-retention-in-flight")?;
    let home = scratch.join("home");
    let root = yi_runtime::checkpoint::checkpoint_root(&home);
    let (gone, orphan) = captured(&scratch, &root, "gone")?;
    std::fs::remove_dir_all(gone)?;
    age_dir(&orphan, 8 * DAY)?;
    let held = std::fs::File::create(home.join(".yi/retention.flock"))?;
    held.try_lock()?;
    assert!(
        yi_runtime::retention::sweep_home_hourly(&home).is_none(),
        "a second session swept beside one in flight"
    );
    drop(held);
    yi_runtime::retention::sweep_home_hourly(&home)
        .ok_or("a released lock still held the sweep off")?
        .join()
        .map_err(|_| "the sweep panicked")?;
    assert!(
        !orphan.exists(),
        "the sweep after the release swept nothing"
    );
    Ok(())
}

#[test]
fn a_leftover_mount_dir_reads_as_a_deleted_project() -> Result<(), Box<dyn Error>> {
    let scratch = Scratch::new("yi-retention-mounts")?;
    let home = scratch.join("home");
    let root = yi_runtime::checkpoint::checkpoint_root(&home);
    let pid = std::process::id();
    // /Volumes/Macintosh HD on macOS; CI runs as root, so there a dir made under /mnt.
    let made = Path::new("/mnt").join(format!("yi-leftover-{pid}"));
    let leftover = match std::fs::read_dir("/Volumes")
        .ok()
        .and_then(|dir| dir.flatten().map(|e| e.path()).find(|path| path.is_dir()))
    {
        Some(dir) => dir,
        // A non-root Linux host can make neither dir, so it has no shape to pose here.
        None if std::fs::create_dir_all(&made).is_err() => return Ok(()),
        None => made.clone(),
    };
    let (_left, behind_leftover) = captured(&scratch, &root, "left")?;
    repoint(
        &behind_leftover,
        &format!("{}/yi-absent-{pid}/project", leftover.display()),
    )?;
    age_dir(&behind_leftover, 400 * DAY)?;
    // A user dir under /media survives its drive's unmount; only root can make one, so CI checks it.
    let user = Path::new("/media").join(format!("yi-user-{pid}"));
    let behind_user = match std::fs::create_dir_all(&user) {
        Ok(()) => {
            let (_drive, shadow) = captured(&scratch, &root, "drive")?;
            repoint(&shadow, &format!("{}/usb/project", user.display()))?;
            age_dir(&shadow, 400 * DAY)?;
            Some(shadow)
        }
        Err(_) => None,
    };
    drop(yi_runtime::retention::sweep(&home, false));
    let _cleaned = (std::fs::remove_dir(&made), std::fs::remove_dir(&user));
    assert!(
        !behind_leftover.exists(),
        "a repo behind a leftover mount dir was kept"
    );
    if let Some(shadow) = behind_user {
        assert!(
            shadow.is_dir(),
            "a repo behind an unplugged /media drive was removed"
        );
    }
    Ok(())
}

/// Dies when what Yis tell each other of git's settings is kept for good, or goes while a Yi that
/// was away for some weeks may still need it.
#[test]
fn a_note_on_gits_settings_goes_after_a_month_of_no_use() -> Result<(), Box<dyn Error>> {
    let scratch = Scratch::new("yi-retention-notes")?;
    let (home, common) = (scratch.join("home"), scratch.join(".git"));
    std::fs::create_dir_all(&common)?;
    let mut noted = Vec::new();
    for (tree, idle) in [("jüng", 29 * DAY), ("ält", 31 * DAY)] {
        yi_tools::host_adds(&home, &common, &scratch.join(tree))?;
        let notes = std::fs::read_dir(home.join(yi_tools::HOST_NOTES))?;
        let mut dirs = notes.flatten().map(|one| one.path());
        let new = dirs.find(|dir| !noted.contains(dir)).ok_or("no note")?;
        age_dir(&new, idle)?;
        noted.push(new);
    }
    drop(yi_runtime::retention::sweep(&home, false));
    let there: Vec<bool> = noted.iter().map(|dir| dir.exists()).collect();
    assert_eq!(there, [true, false]);
    Ok(())
}

/// Ages `path` and all in it, its own time last, since a write under it moves that.
pub(crate) fn age_all(path: &Path, age: Duration) -> std::io::Result<()> {
    if path.is_dir() {
        for entry in std::fs::read_dir(path)?.flatten() {
            age_all(&entry.path(), age)?;
        }
    }
    age_dir(path, age)
}

/// A folder, or a file where `name` ends in one's extension, last used `age` ago.
fn made(home: &Path, name: &str, age: Duration) -> Result<PathBuf, Box<dyn Error>> {
    let path = home.join(name);
    std::fs::create_dir_all(path.parent().ok_or("no parent")?)?;
    match path.extension().is_some_and(|ext| ext.len() > 2) {
        true => std::fs::write(&path, "x")?,
        false => {
            std::fs::create_dir_all(&path)?;
            std::fs::write(path.join("kept"), "x")?;
        }
    }
    age_all(&path, age)?;
    Ok(path)
}

/// Sweeps, then says which of `cases` did not end as its second half says.
pub(crate) fn swept_wrong(home: &Path, cases: &[(PathBuf, bool)]) -> Vec<String> {
    let said = yi_runtime::retention::sweep(home, false);
    let failed: String = said.iter().map(|row| format!("{row}\n")).collect();
    let wrong = cases.iter().filter(|(path, stays)| path.exists() != *stays);
    wrong
        .map(|(path, stays)| format!("{} should stay: {stays}\n{failed}", path.display()))
        .collect()
}

pub(crate) fn none_wrong(home: &Path, cases: &[(PathBuf, bool)]) -> Result<(), Box<dyn Error>> {
    let wrong = swept_wrong(home, cases);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

fn dead_pid() -> Result<u32, Box<dyn Error>> {
    let mut child = yi_tools::keyless_command("true").spawn()?;
    let pid = child.id();
    child.wait()?;
    Ok(pid)
}

/// Dies with a store that can be made again kept for good, or taken from one still using it.
#[test]
fn what_can_be_made_again_goes_after_its_days_unless_it_is_in_use() -> Result<(), Box<dyn Error>> {
    let scratch = Scratch::new("yi-retention-rebuilt")?;
    let home = scratch.join("home");
    let mut cases = Vec::new();
    for (name, days) in [
        (".yi/visuals/00", 30),
        (".yi/cache/lsp/ty-00", 30),
        (".yi/exports/a.html", 7),
        (".yi/traces/17", 30),
        (".yi/debug/built/00", 30),
    ] {
        cases.push((made(&home, name, days * DAY + HOUR)?, false));
        let young = name.replacen("00", "11", 1).replacen("/a.", "/b.", 1);
        let young = young.replacen("/17", "/18", 1);
        cases.push((made(&home, &young, days * DAY - HOUR)?, true));
    }
    cases.push((made(&home, ".yi/debug/js-debug", 400 * DAY)?, true));
    // Two could hold a lock whose file was removed under the first.
    cases.push((made(&home, ".yi/merges/00.lock", 400 * DAY)?, true));
    let used = made(&home, ".yi/cache/lsp/ty-22", 400 * DAY)?;
    let held = std::fs::File::open(&used)?;
    held.try_lock_shared()?;
    cases.push((used, true));
    // A trace's folder is as old as it was made, and its file as old as its last line.
    let written = made(&home, ".yi/traces/19", 400 * DAY)?;
    std::fs::File::open(written.join("kept"))?.set_modified(ago(DAY))?;
    cases.push((written, true));
    none_wrong(&home, &cases)
}

/// Dies with a killed install left for good, or one taken from a process that still works in it,
/// or the only copy of a program taken with the swap it was moved aside for never done.
#[test]
fn what_a_dead_process_was_making_goes_and_nothing_else() -> Result<(), Box<dyn Error>> {
    let scratch = Scratch::new("yi-retention-litter")?;
    let home = scratch.join("home");
    let (dead, live) = (dead_pid()?, std::process::id());
    let mut cases = Vec::new();
    for name in [
        ".local/bin/.yi-new-PID",
        ".yi/.verify-PID-0",
        ".yi/.skills-new-PID",
        ".yi/.install.json.PID",
        ".yi/python.tmp-PID",
        ".yi/uv/.staging-PID-1",
        ".yi/plugins/stt/.staging-PID-1",
        ".yi/lsp/typescript-language-server/4.3.3-stage-PID-2",
        ".yi/debug/PID-7-1.sock",
        ".yi/visuals/page-PID-00aa.html",
    ] {
        let of = |pid: u32| name.replace("PID", &pid.to_string());
        cases.push((made(&home, &of(dead), 2 * HOUR)?, false));
        cases.push((made(&home, &of(live), 400 * DAY)?, true));
    }
    cases.push((
        made(&home, &format!(".yi/.verify-{dead}-9"), HOUR / 2)?,
        true,
    ));
    let check = std::env::temp_dir().join(format!("yi-verify-{dead}-{live}"));
    made(Path::new("/"), &check.to_string_lossy(), 2 * HOUR)?;
    cases.push((check, false));
    cases.push((made(&home, &format!(".yi/python.old-{dead}"), DAY)?, true));
    cases.push((made(&home, &format!(".yi/skills.old-{dead}"), DAY)?, true));
    made(&home, ".yi/skills", DAY)?;
    for person in [
        ".local/bin/tool.old-DEAD",
        ".local/bin/.staging-DEAD",
        ".yi/debug/DEADx",
    ] {
        let name = person.replace("DEAD", &dead.to_string());
        cases.push((made(&home, &name, 400 * DAY)?, true));
    }
    none_wrong(&home, &cases)
}

/// Dies with every version ever installed kept, or one taken that this Yi or a program still runs.
#[test]
fn an_old_version_goes_once_a_later_one_is_here_and_nothing_runs_it() -> Result<(), Box<dyn Error>>
{
    let scratch = Scratch::new("yi-retention-versions")?;
    let home = scratch.join("home");
    let pinned = yi_kernel::uv_install::UV_VERSION;
    let mut cases = Vec::new();
    for (name, stays) in [
        (".yi/uv/0.1.9", false),
        (".yi/uv/0.1.10", true),
        (".yi/uv/99.0.0", true),
        (&format!(".yi/uv/{pinned}"), true),
        (".yi/uv/mine", true),
        (".yi/lsp/some-server/1.2.3", true),
        (".yi/lsp/new-server/1.2.3", true),
    ] {
        cases.push((made(&home, name, 400 * DAY)?, stays));
    }
    // An older Yi here may still start the one a later version came beside this month.
    cases.push((made(&home, ".yi/lsp/new-server/2.0.0", 29 * DAY)?, true));
    for cut_short in [".yi/uv/0.1.8.gone", ".yi/lsp/some-server/9.0.0.gone"] {
        made(&home, &format!("{cut_short}/bin"), HOUR)?;
        cases.push((home.join(cut_short), false));
    }
    // It reads until its input closes, so it ends with this test however that ends.
    let program = home.join(".yi/uv/0.1.10/uv");
    let mut running = yi_tools::keyless_command("/bin/sh")
        .args(["-c", "read line; :"])
        .arg(&program)
        .stdin(std::process::Stdio::piped())
        .spawn()?;
    let wrong = swept_wrong(&home, &cases);
    drop(running.stdin.take());
    running.wait()?;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A session's transcript where `cwd` keeps its own.
fn transcript(sessions: &Path, name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let path = sessions.join(format!("--project--/{name}.jsonl"));
    std::fs::create_dir_all(path.parent().ok_or("no parent")?)?;
    std::fs::write(&path, "{}\n")?;
    Ok(path)
}

const SIDES: [&str; 5] = [
    "family/ID",
    "kernels/ID",
    "schedules/ID",
    "channels/mail-ID.json",
    "channels/mail-ID.jsonl",
];

fn sides(sessions: &Path, id: &str, age: Duration) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let named = SIDES.iter().map(|side| side.replace("ID", id));
    named.map(|name| made(sessions, &name, age)).collect()
}

/// Dies with a deleted session's folders kept for good, or a living one's, a child's or a running
/// process's taken.
#[test]
fn a_sessions_folders_go_only_once_the_session_is_gone() -> Result<(), Box<dyn Error>> {
    let scratch = Scratch::new("yi-retention-sides")?;
    let home = scratch.join("home");
    let sessions = home.join(".yi/sessions");
    let mut cases = Vec::new();
    let mut of = |id: &str, age: Duration, stays: bool| -> Result<(), Box<dyn Error>> {
        cases.extend(
            sides(&sessions, id, age)?
                .into_iter()
                .map(|path| (path, stays)),
        );
        Ok(())
    };
    for id in ["gone", "busy", "open", "child", "deep"] {
        of(id, 8 * DAY, id != "gone")?;
    }
    of("young", 7 * DAY - HOUR, true)?;
    transcript(&sessions, "2026_open")?;
    transcript(&sessions, "2026_open/2026_child")?;
    transcript(&sessions, "2026_open/2026_child/2026_deep")?;
    // One line read today keeps every folder of its session.
    std::fs::write(sessions.join("channels/mail-busy.jsonl"), "{}\n")?;
    cases.push((made(&home, ".yi/spills/gone", 400 * DAY)?, true));
    let flat = made(&home, ".yi/tool-output/old", 400 * DAY)?;
    cases.push((flat, true));
    let held_by = sides(&sessions, "held", 8 * DAY)?;
    let board = std::fs::File::open(&held_by[0])?;
    board.try_lock_shared()?;
    cases.extend(held_by.into_iter().map(|path| (path, true)));
    none_wrong(&home, &cases)?;

    drop(board);
    none_wrong(&home, &[(sessions.join("family/held"), false)])?;

    // A transcript named some other way may be anyone's.
    sides(&sessions, "gone", 8 * DAY)?;
    let odd = sessions.join("--project--/renamed.jsonl");
    std::fs::write(&odd, "{}\n")?;
    none_wrong(&home, &[(sessions.join("family/gone"), true)])?;
    std::fs::remove_file(odd)?;

    // A project's folder on a disk that is not there.
    sides(&sessions, "gone", 8 * DAY)?;
    let away = sessions.join("--away--");
    std::os::unix::fs::symlink(scratch.join("not-there"), &away)?;
    none_wrong(&home, &[(sessions.join("family/gone"), true)])?;
    std::fs::remove_file(away)?;

    // A mail file that names no session, or the folder above, is no reason to take every one's.
    for name in ["channels/mail-...jsonl", "channels/mail-.jsonl"] {
        let odd = made(&sessions, name, 8 * DAY)?;
        age_all(&sessions, 8 * DAY)?;
        none_wrong(&home, &[(odd, true), (sessions.join("family/open"), true)])?;
    }

    // With no transcript to read, no one can be told from the dead.
    sides(&sessions, "gone", 8 * DAY)?;
    std::fs::remove_dir_all(sessions.join("--project--"))?;
    none_wrong(&home, &[(sessions.join("family/gone"), true)])
}

/// Dies with the folder of a process long dead kept, or a transcript taken with it.
#[test]
fn a_dead_process_folder_goes_after_a_month_and_never_with_a_transcript()
-> Result<(), Box<dyn Error>> {
    let scratch = Scratch::new("yi-retention-rlm")?;
    let home = scratch.join("home");
    let sessions = home.join(".yi/sessions");
    let (old, live) = (31 * DAY, std::process::id());
    let held = made(&sessions, &format!("rlm-{}", dead_pid()?), old)?;
    std::fs::create_dir_all(held.join("sub-a"))?;
    std::fs::write(held.join("sub-a/2026_kept.jsonl"), "{}\n")?;
    age_all(&held, old)?;
    let cut_short = sessions.join(format!("rlm-{}.gone", dead_pid()?));
    made(&cut_short, "kept-too", HOUR)?;
    made(&sessions.join("mine.gone"), "kept-too", old)?;
    none_wrong(
        &home,
        &[
            (
                made(&sessions, &format!("rlm-{}", dead_pid()?), old)?,
                false,
            ),
            (
                made(&sessions, &format!("rlm-{}", dead_pid()?), 29 * DAY)?,
                true,
            ),
            (made(&sessions, &format!("rlm-{live}"), old)?, true),
            (held, true),
            (cut_short, false),
            (sessions.join("mine.gone"), true),
        ],
    )
}

/// Dies with a delete that leaves the channel a session listened to waiting for it for ever, one
/// that reaches another session, or one that takes the board a running Yi still writes.
#[test]
fn a_delete_takes_all_a_session_left_and_its_children() -> Result<(), Box<dyn Error>> {
    use yi_runtime::retention::{Board, delete_session};
    use yi_runtime::schedule::channel::Channel;
    let scratch = Scratch::new("yi-delete")?;
    let (home, sessions) = (scratch.join("home"), scratch.join("sessions"));
    let file = transcript(&sessions, "2026_gone")?;
    std::fs::write(file.with_extension("telemetry.jsonl"), "{}\n")?;
    transcript(&sessions, "2026_gone/2026_child")?;
    // Its name says the folder above, which holds every session's.
    transcript(&sessions, "2026_gone/2026_..")?;
    let other = transcript(&sessions, "2026_other")?;
    let mut left = sides(&sessions, "gone", HOUR)?;
    left.extend(sides(&sessions, "child", HOUR)?);
    for id in ["gone", "child"] {
        left.push(made(&home, &format!(".yi/spills/{id}"), HOUR)?);
    }
    left.extend([
        file.with_extension("telemetry.jsonl"),
        file.with_extension(""),
    ]);
    let kept = sides(&sessions, "other", HOUR)?;
    let news = Channel::at(sessions.join("channels/news.jsonl"));
    news.open("test", None)?;
    news.subscribe("job-1", true)?;
    news.subscribe("job-2", true)?;
    let job = serde_json::json!({
        "id": "job-1", "status": "active", "sessionId": "gone", "cwd": "/", "prompt": "",
        "schedule": {"kind": "interval", "expression": "1m"}, "createdAt": 0, "updatedAt": 0, "runCount": 0,
        "channel": {"address": "channel://news", "path": news.path()},
    });
    let jobs = serde_json::json!({ "jobs": [job] });
    std::fs::write(
        sessions.join("schedules/gone/scheduled-jobs.json"),
        serde_json::to_vec(&jobs)?,
    )?;

    assert_eq!(delete_session(&sessions, &home, "gone")?, Board::Gone);
    assert!(!file.exists(), "the transcript stayed");
    left.retain(|path| path.exists());
    assert_eq!(left, Vec::<PathBuf>::new(), "left behind");
    assert!(other.exists() && kept.iter().all(|path| path.exists()));
    let readers: Vec<String> = news.meta()?.acks.keys().cloned().collect();
    assert_eq!(
        readers,
        ["job-2"],
        "a deleted session still holds the channel"
    );

    let board = std::fs::File::open(&kept[0])?;
    board.try_lock_shared()?;
    assert_eq!(delete_session(&sessions, &home, "other")?, Board::InUse);
    assert!(kept[0].join("kept").exists() && !other.exists());
    assert!(delete_session(&sessions, &home, "../sessions").is_err());
    Ok(())
}

/// Dies with what no sweep takes left by a delete that failed, or one failure keeping the rest.
#[test]
fn a_delete_that_fails_can_be_done_again_and_takes_the_rest() -> Result<(), Box<dyn Error>> {
    use yi_runtime::retention::{Board, delete_session};
    let scratch = Scratch::new("yi-delete-again")?;
    let (home, sessions) = (scratch.join("home"), scratch.join("sessions"));
    let file = transcript(&sessions, "2026_gone")?;
    transcript(&sessions, "2026_gone/2026_child")?;
    let of_child = sides(&sessions, "child", HOUR)?;
    let spill = made(&home, ".yi/spills/child", HOUR)?;
    // A file where a folder belongs cannot be removed as one.
    std::fs::write(home.join(".yi/spills/gone"), "x")?;
    assert!(delete_session(&sessions, &home, "gone").is_err());
    assert!(file.exists(), "nothing is left to delete it by");
    assert!(!spill.exists(), "one failure kept the next one's");

    std::fs::remove_file(home.join(".yi/spills/gone"))?;
    let schedule = made(&sessions, "schedules/gone", HOUR)?;
    std::fs::write(schedule.join("scheduled-jobs.json"), "not json")?;
    let said = delete_session(&sessions, &home, "gone").err();
    assert!(
        said.is_some_and(|why| why.contains("schedules/gone")),
        "the failure is not said"
    );
    let left: Vec<_> = of_child.iter().filter(|path| path.exists()).collect();
    assert!(left.is_empty(), "one failure kept a child's: {left:?}");
    std::fs::remove_file(schedule.join("scheduled-jobs.json"))?;
    assert_eq!(delete_session(&sessions, &home, "gone")?, Board::Gone);
    assert!(!schedule.exists());
    Ok(())
}

/// Dies with an unchanged store trimmed by git every hour for ever, or a changed one never again.
#[test]
fn a_store_no_capture_changed_is_not_trimmed_again() -> Result<(), Box<dyn Error>> {
    let scratch = Scratch::new("yi-retention-unchanged")?;
    let home = scratch.join("home");
    let root = yi_runtime::checkpoint::checkpoint_root(&home);
    let (project, shadow) = captured(&scratch, &root, "project")?;
    let line = || {
        let all = yi_runtime::retention::sweep(&home, false);
        let all: Vec<String> = all.iter().map(ToString::to_string).collect();
        all.into_iter().find(|line| line.starts_with("checkpoints"))
    };
    let says = |n: u8| Some(format!("checkpoints: kept 1 of 1, removed 0, trimmed {n}"));
    age_dir(&shadow, 2 * HOUR)?;
    assert_eq!(line(), says(1));
    age_dir(&shadow, 2 * HOUR)?;
    assert_eq!(line(), says(0), "nothing was captured since");
    std::fs::write(project.join("main.rs"), "fn main() { todo() }\n")?;
    Checkpoints::open(&root, &project)?.capture()?;
    age_dir(&shadow.join("yi-trimmed"), 3 * HOUR)?;
    age_dir(&shadow, 2 * HOUR)?;
    assert_eq!(line(), says(1), "a capture came since");
    Ok(())
}
