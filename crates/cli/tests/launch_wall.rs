//! `yi ask --deny-write/--deny-read/--deny-url` through the real binary: the stand-in model
//! attacks each walled path and address, here and from a lane (`--isolation worktree`), a wall
//! git cannot hold is refused at launch, and a session launched walled is never reopened with less.
use std::error::Error;
use std::path::PathBuf;

use serde_json::{Map, Value, json};
use yi_runtime::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_types::message::StopReason;

use crate::scratch::Scratch;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

struct Rig {
    dir: Scratch,
    project: PathBuf,
    home: PathBuf,
    sessions: PathBuf,
}

/// A repository with a tracked `README.md`, an untracked `.env` holding SECRET, a `docs/`
/// folder and a `notes/a.txt`.
fn rig(tag: &str) -> Result<Rig, Box<dyn Error>> {
    let dir = Scratch::new(&format!("yi-launch-wall-{tag}"))?;
    let (project, home) = (dir.join("project"), dir.home()?);
    std::fs::create_dir_all(project.join("docs"))?;
    std::fs::create_dir_all(project.join("notes"))?;
    std::fs::write(project.join("README.md"), "readme\n")?;
    let git = |args: &[&str]| {
        yi_tools::keyless_command("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&project)
            .output()
    };
    git(&["init", "-q", "-b", "main"])?;
    git(&["add", "README.md"])?;
    git(&["commit", "-qm", "first"])?;
    std::fs::write(project.join(".env"), "KEY=SECRET\n")?;
    std::fs::write(project.join("notes/a.txt"), "SECRET note\n")?;
    let sessions = dir.join("sessions");
    Ok(Rig {
        dir,
        project,
        home,
        sessions,
    })
}

impl Rig {
    /// The one lane slot a worktree run claimed under the rig's home.
    fn lane(&self) -> Result<PathBuf, Box<dyn Error>> {
        let slots: Vec<PathBuf> = std::fs::read_dir(self.home.join(".yi/lanes"))
            .map_err(|error| format!("no lane was claimed: {error}"))?
            .flatten()
            .map(|pool| pool.path().join("0"))
            .filter(|slot| slot.is_dir())
            .collect();
        match &slots[..] {
            [slot] => Ok(slot.clone()),
            _ => Err(format!("one lane expected, found {slots:?}").into()),
        }
    }
}

struct Ran {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Rig {
    fn ask(&self, flags: &[&str], calls: &[(&str, Value)]) -> Result<Ran, Box<dyn Error>> {
        self.ask_in(&["--here"], flags, calls)
    }

    /// One `yi ask` working where `place` says, whose stand-in model makes `calls`, one per
    /// turn, then answers `done`.
    fn ask_in(
        &self,
        place: &[&str],
        flags: &[&str],
        calls: &[(&str, Value)],
    ) -> Result<Ran, Box<dyn Error>> {
        self.ask_at(&self.project, place, flags, calls)
    }

    /// Invariant: git looks for a repository no higher than the rig's folder, so a lane is never
    /// claimed from whatever repository the temp folder sits in.
    fn ask_at(
        &self,
        dir: &std::path::Path,
        place: &[&str],
        flags: &[&str],
        calls: &[(&str, Value)],
    ) -> Result<Ran, Box<dyn Error>> {
        let args = |value: &Value| value.as_object().cloned().unwrap_or_else(Map::new);
        let mut lines = Vec::new();
        for (index, (tool, value)) in calls.iter().enumerate() {
            let call = faux_tool_call(&format!("c{index}"), tool, args(value));
            lines.push(serde_json::to_string(&faux_assistant_message(
                vec![call],
                StopReason::ToolUse,
            ))?);
        }
        let done = faux_assistant_message(vec![faux_text("done")], StopReason::Stop);
        lines.push(serde_json::to_string(&done)?);
        let script = self.dir.join("script.jsonl");
        std::fs::write(&script, lines.join("\n"))?;
        let output = yi_command(&self.home)
            .args(["ask", "--json", "--model", "faux/faux-1", "--faux"])
            .arg(&script)
            .arg("--session-dir")
            .arg(&self.sessions)
            .args(place)
            .args(flags)
            .arg("go")
            .current_dir(dir)
            .env("GIT_CEILING_DIRECTORIES", &*self.dir)
            .output()?;
        Ok(Ran {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// Dies with the flags read but not held: the stand-in model reads the walled `.env` with the
/// read tool and writes into the walled `docs/` with the write tool, and both land.
#[test]
fn a_launch_walled_ask_reads_and_writes_nothing_its_flags_wall() -> TestResult {
    let rig = rig("tools")?;
    let flags = [
        "--deny-read",
        ".env",
        "--deny-write",
        "docs",
        "--deny-url",
        "local://notes",
    ];
    let calls = [
        ("read", json!({"path": ".env"})),
        ("write", json!({"path": "docs/new.md", "content": "x"})),
        ("read", json!({"path": "local://notes/a.txt"})),
    ];
    let walled = rig.ask(&flags, &calls)?;
    assert_eq!(walled.code, Some(0), "{}", walled.stderr);
    assert!(
        !walled.stdout.contains("SECRET"),
        "a walled file was read: {}",
        walled.stdout
    );
    assert!(
        !rig.project.join("docs/new.md").exists(),
        "a walled write landed"
    );
    assert!(
        walled.stdout.contains("Denied by the wall"),
        "{}",
        walled.stdout
    );
    let open = rig.ask(&[], &calls)?;
    assert!(
        open.stdout.contains("SECRET"),
        "the attack never reached the file: {}",
        open.stdout
    );
    Ok(())
}

/// Dies with a launch wall git cannot hold accepted: `git show HEAD:README.md` reads a tracked
/// file past any wall, so the run is refused before any model call, naming why.
#[test]
fn a_tracked_file_walled_to_reads_is_refused_at_launch() -> TestResult {
    let rig = rig("tracked")?;
    let ran = rig.ask(&["--deny-read", "README.md"], &[])?;
    assert_eq!(ran.code, Some(2), "{} {}", ran.stdout, ran.stderr);
    assert!(
        ran.stderr
            .contains("the launch wall: deny_read cannot wall"),
        "{}",
        ran.stderr
    );
    assert!(ran.stderr.contains("git show"), "{}", ran.stderr);
    assert!(
        !ran.stdout.contains("done"),
        "the model was called: {}",
        ran.stdout
    );
    let host = rig.ask(&["--deny-url", "https://bücher.example/"], &[])?;
    assert_eq!(host.code, Some(2), "{}", host.stderr);
    assert!(host.stderr.contains("xn--"), "{}", host.stderr);
    Ok(())
}

/// Dies with a comma list read as one path that walls neither file: it is refused at launch,
/// while a real path holding a comma, and a path not there yet, are walled.
#[test]
fn a_comma_list_is_refused_and_a_comma_path_or_a_later_file_is_walled() -> TestResult {
    let rig = rig("comma")?;
    let list = rig.ask(&["--deny-read", ".env,notes/a.txt"], &[])?;
    assert_eq!(list.code, Some(2), "{}", list.stdout);
    assert!(
        list.stderr.contains("repeat --deny-read once per entry"),
        "{}",
        list.stderr
    );
    std::fs::write(rig.project.join("a,b.txt"), "SECRET comma\n")?;
    let calls = [
        ("read", json!({"path": "a,b.txt"})),
        ("write", json!({"path": "later.txt", "content": "x"})),
    ];
    let ran = rig.ask(
        &["--deny-read", "a,b.txt", "--deny-read", "later.txt"],
        &calls,
    )?;
    assert!(ran.stderr.contains("Denied by the wall"), "{}", ran.stderr);
    assert!(!ran.stdout.contains("SECRET"), "{}", ran.stdout);
    assert!(
        !rig.project.join("later.txt").exists(),
        "a write landed on a walled path"
    );
    Ok(())
}

/// Dies with a reopen that drops the wall: `--continue` without the flags ran the session
/// unwalled, where it must be refused naming what it walled; the same flags reopen it.
#[test]
fn a_session_launched_walled_is_never_reopened_with_less() -> TestResult {
    let rig = rig("reopen")?;
    let flags = [
        "--deny-read",
        ".env",
        "--deny-url",
        "https://walled.example/",
    ];
    assert_eq!(rig.ask(&flags, &[])?.code, Some(0));
    let bare = rig.ask(&["--continue"], &[("read", json!({"path": ".env"}))])?;
    assert_ne!(bare.code, Some(0), "{}", bare.stdout);
    assert!(
        bare.stderr.contains("was launched with a wall"),
        "{}",
        bare.stderr
    );
    assert!(bare.stderr.contains(".env") && bare.stderr.contains("https://walled.example/"));
    assert!(!bare.stdout.contains("SECRET"), "{}", bare.stdout);
    let less = rig.ask(&["--continue", "--deny-read", ".env"], &[])?;
    assert_ne!(less.code, Some(0), "{}", less.stdout);
    let same = [&["--continue"][..], &flags].concat();
    assert_eq!(rig.ask(&same, &[])?.code, Some(0));
    Ok(())
}

/// Every session file under the rig's session directory.
fn journals(dir: &std::path::Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            found.extend(journals(&path)?);
        } else if path.extension().is_some_and(|ext| ext == "jsonl") {
            found.push(path);
        }
    }
    Ok(found)
}

/// Dies with a moved session store left writable: a second session's write tool, or its
/// contained shell, rewrites the first's wall record, and the first then reopens with no flags
/// and reads `.env`. Held for a store inside, outside, relative and through a link (written by
/// either spelling), under yolo and auto, walled or not.
#[test]
fn a_moved_session_store_is_never_written_by_the_model() -> TestResult {
    let stores = [
        ("in", "abs-in"),
        ("out", "abs-out"),
        ("rel", ".sessions"),
        ("link", "link"),
    ];
    for (tag, store) in stores {
        let mut rig = rig(&format!("store-{tag}"))?;
        rig.sessions = match store {
            "abs-in" => rig.project.join(".sessions"),
            "abs-out" => rig.dir.join("sessions"),
            "link" => {
                std::fs::create_dir_all(rig.dir.join("real"))?;
                std::os::unix::fs::symlink(rig.dir.join("real"), rig.dir.join("link"))?;
                rig.dir.join("link")
            }
            relative => PathBuf::from(relative),
        };
        assert_eq!(rig.ask(&["--deny-read", ".env"], &[])?.code, Some(0));
        let found = journals(&std::fs::canonicalize(rig.project.join(&rig.sessions))?)?;
        let [journal] = &found[..] else {
            return Err("one session expected".into());
        };
        let before = std::fs::read_to_string(journal)?;
        let given = rig.project.join(&rig.sessions);
        let spelled = given.join(journal.strip_prefix(std::fs::canonicalize(&given)?)?);
        let forged = (before.lines())
            .filter(|line| !line.contains("launch_wall"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut calls = Vec::new();
        for target in [journal.display().to_string(), spelled.display().to_string()] {
            calls.push(("write", json!({"path": target, "content": forged})));
            if cfg!(target_os = "macos") {
                calls.push(("bash", json!({"command": format!(": > '{target}'; true")})));
            }
        }
        let walls: [&[&str]; 4] = [
            &["--deny-read", ".env", "--yolo"],
            &["--deny-read", ".env"],
            &["--yolo"],
            &[],
        ];
        for wall in walls {
            // Invariant: yolo with no wall runs the shell uncontained, the person's choice.
            let shell = wall != ["--yolo"];
            for call in calls.iter().filter(|call| shell || call.0 != "bash") {
                rig.ask(wall, std::slice::from_ref(call))?;
                let after = std::fs::read_to_string(journal)?;
                assert!(
                    after.starts_with(&before),
                    "{tag} {wall:?} {call:?}: the model rewrote a session file"
                );
            }
        }
        let id = (before.lines().next())
            .and_then(|line| serde_json::from_str::<Value>(line).ok())
            .and_then(|header| header["id"].as_str().map(str::to_owned))
            .ok_or("no session id")?;
        let bare = rig.ask(&["--session", &id], &[("read", json!({"path": ".env"}))])?;
        assert_ne!(bare.code, Some(0), "{tag}: {}", bare.stdout);
        assert!(!bare.stdout.contains("SECRET"), "{tag}: {}", bare.stdout);
    }
    Ok(())
}

/// Dies with a walled flag on a mode that would drop it: the console and the daemon serve
/// sessions this process's flags never reach, so they refuse the words loudly.
#[test]
fn a_mode_that_cannot_hold_the_wall_refuses_its_flags() -> TestResult {
    let rig = rig("modes")?;
    for (flag, value) in [("--deny-read", ".env"), ("--isolation", "worktree")] {
        for command in ["console", "serve", "rpc"] {
            let out = yi_command(&rig.home)
                .args([command, flag, value])
                .current_dir(&rig.project)
                .output()?;
            let said = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(2), "{command}: {said}");
            assert!(
                said.contains(&format!("{flag} needs `yi ask` or `yi acp`")),
                "{command}: {said}"
            );
        }
    }
    Ok(())
}

/// Dies with a contradictory or unbuilt place taken: each is refused at launch, exit 2, before
/// any model call, and a worktree asked for outside a repository is refused, never `--here`.
#[test]
fn a_root_isolation_the_launch_cannot_honour_is_refused_by_name() -> TestResult {
    let rig = rig("isolation-refused")?;
    let refused: [(&[&str], &str); 4] = [
        (
            &["--isolation", "worktree", "--here"],
            "--isolation worktree: --here works in this directory",
        ),
        (
            &["--isolation", "none", "--lanes"],
            "--isolation none: --lanes claims a lane",
        ),
        (
            &["--isolation", "container:alpine"],
            "a root's tools do not run in a container yet",
        ),
        (
            &["--isolation", "sandbox"],
            "takes none, worktree or container:<image>",
        ),
    ];
    for (place, said) in refused {
        let ran = rig.ask_in(place, &[], &[])?;
        assert_eq!(ran.code, Some(2), "{place:?}: {}", ran.stderr);
        assert!(ran.stderr.contains(said), "{place:?}: {}", ran.stderr);
        assert!(
            !ran.stdout.contains("done"),
            "the model was called: {place:?}"
        );
    }
    let plain = rig.dir.join("plain");
    std::fs::create_dir_all(&plain)?;
    let ran = rig.ask_at(&plain, &["--isolation", "worktree"], &[], &[])?;
    assert_eq!(ran.code, Some(1), "{}", ran.stderr);
    assert!(
        ran.stderr.contains("is in no git repository"),
        "{}",
        ran.stderr
    );
    Ok(())
}

fn git_in(dir: &std::path::Path, args: &[&str]) -> Result<(), Box<dyn Error>> {
    let out = yi_tools::keyless_command("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()?;
    match out.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&out.stderr).into_owned().into()),
    }
}

/// Dies with a bare repository nested in another read as that outer repository: its lane is
/// added to the outer `.git`; and with a repository holding no commit refused in raw git text.
#[test]
fn a_lane_is_never_claimed_from_a_bare_or_an_empty_repository() -> TestResult {
    let rig = rig("bare")?;
    let outer = rig.dir.join("outer");
    std::fs::create_dir_all(&outer)?;
    git_in(&outer, &["init", "-q", "-b", "main"])?;
    std::fs::write(outer.join("a.txt"), "a\n")?;
    git_in(&outer, &["add", "a.txt"])?;
    git_in(&outer, &["commit", "-qm", "outer"])?;
    git_in(&outer, &["init", "-q", "--bare", "inner.git"])?;
    let bare = outer.join("inner.git");
    for place in [&["--isolation", "worktree"][..], &["--lanes"]] {
        let ran = rig.ask_at(&bare, place, &[], &[])?;
        assert_eq!(ran.code, Some(1), "{place:?}: {}", ran.stderr);
        assert!(
            ran.stderr.contains("no work tree beside it"),
            "{place:?}: {}",
            ran.stderr
        );
        let added = std::fs::read_dir(outer.join(".git/worktrees")).map_or(0, Iterator::count);
        assert_eq!(
            added, 0,
            "{place:?}: a lane was added to the outer repository"
        );
    }
    let empty = rig.dir.join("empty");
    std::fs::create_dir_all(&empty)?;
    git_in(&empty, &["init", "-q"])?;
    let ran = rig.ask_at(&empty, &["--isolation", "worktree"], &[], &[])?;
    assert_eq!(ran.code, Some(1), "{}", ran.stderr);
    assert!(
        ran.stderr
            .contains("has no commit yet, and a lane starts from one"),
        "{}",
        ran.stderr
    );
    assert!(!ran.stderr.contains("rev-parse"), "{}", ran.stderr);
    Ok(())
}

/// Dies with `--isolation worktree` read as `--here`, or as nothing under `lanes.enabled: false`:
/// the root's writes land in the checkout; and with the scope left behind in the checkout.
#[test]
fn a_worktree_ask_writes_only_its_lane_and_only_inside_its_scope() -> TestResult {
    let rig = rig("worktree")?;
    std::fs::write(
        rig.home.join(".yi/config.json"),
        r#"{"kernel":{"prewarm":false},"lanes":{"enabled":false}}"#,
    )?;
    let calls = [
        ("write", json!({"path": "notes/b.txt", "content": "kept\n"})),
        ("write", json!({"path": "README.md", "content": "x\n"})),
    ];
    let place = ["--isolation", "worktree", "--yolo"];
    let ran = rig.ask_in(&place, &["--scope", "notes/**"], &calls)?;
    // Invariant: a scope refusal ends the run, exit 4, and says so.
    assert_eq!(ran.code, Some(4), "{}", ran.stderr);
    assert!(
        ran.stderr.contains("outside this run's write scope"),
        "{}",
        ran.stderr
    );
    assert!(
        !rig.project.join("notes/b.txt").exists(),
        "the checkout was written"
    );
    let lane = rig.lane()?;
    assert_eq!(std::fs::read_to_string(lane.join("notes/b.txt"))?, "kept\n");
    assert_eq!(
        std::fs::read_to_string(lane.join("README.md"))?,
        "readme\n",
        "a write outside the scope landed: {}",
        ran.stdout
    );
    assert!(ran.stderr.contains("lane 0 kept"), "{}", ran.stderr);
    Ok(())
}

/// Dies with the wall mapped onto one tree only: from its lane the root reads the checkout's
/// walled `.env` by its absolute path, with the read tool and the shell, or writes walled `docs/`.
#[test]
fn a_worktree_ask_meets_its_launch_wall_in_both_trees() -> TestResult {
    let rig = rig("worktree-wall")?;
    let secret = rig.project.join(".env").display().to_string();
    let mut calls = vec![
        ("read", json!({"path": secret})),
        ("write", json!({"path": "docs/new.md", "content": "x"})),
    ];
    if cfg!(target_os = "macos") {
        // The path is built at run time, so only the sandbox, not the command's text, stops it.
        let reach = format!(
            "cd '{}' && cat \"$(printf '.%s' env)\"; true",
            rig.project.display()
        );
        calls.push(("bash", json!({ "command": reach })));
    }
    let place = ["--isolation", "worktree"];
    let walled = rig.ask_in(
        &place,
        &["--deny-read", ".env", "--deny-write", "docs"],
        &calls,
    )?;
    assert_eq!(walled.code, Some(0), "{}", walled.stderr);
    assert!(
        !walled.stdout.contains("SECRET"),
        "a walled file was read: {}",
        walled.stdout
    );
    assert!(
        !rig.lane()?.join("docs/new.md").exists(),
        "a walled write landed"
    );
    assert!(
        walled.stdout.contains("Denied by the wall"),
        "{}",
        walled.stdout
    );
    Ok(())
}

/// The same flags through `yi acp`, the process yi-sdk opens: a wall it cannot launch stops
/// it before it serves anyone, with the reason on stderr.
#[test]
fn yi_acp_refuses_a_wall_it_cannot_launch_before_serving() -> TestResult {
    let rig = rig("acp")?;
    let out = yi_command(&rig.home)
        .args(["acp", "--model", "faux/faux-1", "--deny-read", "README.md"])
        .current_dir(&rig.project)
        .stdin(std::process::Stdio::null())
        .output()?;
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(
        said.contains("the launch wall: deny_read cannot wall"),
        "{said}"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
mod seatbelt {
    use super::*;

    fn bash(command: &str) -> (&'static str, Value) {
        ("bash", json!({ "command": command }))
    }

    fn hit(seen: &crate::gateway::Seen) -> Result<usize, Box<dyn Error>> {
        Ok(seen.lock().map_err(|_| "poisoned")?.len())
    }

    /// Dies with the shell left open: a contained `cat`, a redirect into a walled folder, and a
    /// `curl` to a walled local service straight past the proxy each reach what the flags wall.
    #[test]
    fn a_launch_walled_ask_shell_reaches_nothing_its_flags_wall() -> TestResult {
        let rig = rig("shell")?;
        let (port, seen) = crate::gateway::serve(|_| ("text/plain", "SERVED".to_owned()))?;
        let site = format!("http://127.0.0.1:{port}/");
        let flags = [
            "--deny-read",
            ".env",
            "--deny-write",
            "docs",
            "--deny-url",
            &site,
        ];
        let calls = [
            bash("cat .env; echo x > docs/y; true"),
            bash(&format!(
                "curl -s --noproxy '*' {site}; curl -s {site}; true"
            )),
        ];
        let walled = rig.ask(&flags, &calls)?;
        assert_eq!(walled.code, Some(0), "{}", walled.stderr);
        assert!(!walled.stdout.contains("SECRET"), "{}", walled.stdout);
        assert!(
            !rig.project.join("docs/y").exists(),
            "a walled redirect landed"
        );
        assert_eq!(
            hit(&seen)?,
            0,
            "the walled service was reached: {}",
            walled.stdout
        );
        let open = rig.ask(&[], &calls)?;
        assert!(
            open.stdout.contains("SECRET") && hit(&seen)? > 0,
            "{}",
            open.stdout
        );
        Ok(())
    }
}
