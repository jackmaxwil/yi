//! `image.trial`: the root session's ask to run on a fix it wrote for Yi. The fixture is a real
//! git checkout holding a real cargo package named `yi-cli`, so the host's own build runs.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};
use yi_kernel::client::HostHandlers;
use yi_runtime::lane::trial::{Slot, TrialSwap, VERB, register};
use yi_runtime::{AskOutcome, Asker, PermissionBroker, PermissionMode};

use crate::scratch::Scratch;
use crate::upstream::git;

type TestResult = Result<(), Box<dyn Error>>;

fn checkout(dir: &Path) -> Result<(PathBuf, PathBuf), Box<dyn Error>> {
    let (source, lane) = (dir.join("yi"), dir.join("lane"));
    std::fs::create_dir_all(source.join("crates/cli/src"))?;
    std::fs::create_dir_all(source.join("docs"))?;
    let files = [
        (
            "Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"crates/cli\"]\n",
        ),
        (
            "crates/cli/Cargo.toml",
            "[package]\nname = \"yi-cli\"\nversion = \"0.0.1\"\nedition = \"2021\"\n\n[[bin]]\nname = \"yi\"\npath = \"src/main.rs\"\n",
        ),
        (
            "crates/cli/src/main.rs",
            "fn main() {\n    println!(\"yi 0.0.1\");\n}\n",
        ),
        ("docs/ARCHITECTURE.md", "version: 0.0.1\n"),
        (".gitignore", "target/\nCargo.lock\n"),
    ];
    for (path, text) in files {
        std::fs::write(source.join(path), text)?;
    }
    git(&source, &["init", "-q", "-b", "main"])?;
    git(&source, &["add", "-A"])?;
    git(&source, &["commit", "-qm", "base"])?;
    let lane_arg = lane.to_string_lossy().into_owned();
    git(&source, &["worktree", "add", "-q", &lane_arg, "-b", "fix"])?;
    Ok((source, lane))
}

fn commit(lane: &Path, path: &str, text: &str) -> TestResult {
    let file = lane.join(path);
    std::fs::create_dir_all(file.parent().ok_or("no parent")?)?;
    std::fs::write(file, text)?;
    git(lane, &["add", "-A"])?;
    git(lane, &["commit", "-qm", "the fix"])
}

struct Rig {
    cards: Arc<Mutex<Vec<String>>>,
    swaps: Arc<Mutex<Vec<(PathBuf, String, String)>>>,
    slot: Arc<Slot>,
    broker: Arc<PermissionBroker>,
}

fn rig(source: Option<&Path>, answer: AskOutcome, unattended: bool) -> Rig {
    let (cards, swaps) = (Arc::default(), Arc::default());
    let seen: Arc<Mutex<Vec<String>>> = Arc::clone(&cards);
    let asker: Asker = Arc::new(move |ask| {
        if let Ok(mut seen) = seen.lock() {
            seen.push(ask.description.to_owned());
        }
        answer
    });
    let slot = Arc::new(Slot::default());
    slot.set_source(source.map(Path::to_path_buf));
    let taken: Arc<Mutex<Vec<(PathBuf, String, String)>>> = Arc::clone(&swaps);
    slot.set_swap(Some(Arc::new(move |swap: &TrialSwap| {
        let row = (swap.binary.clone(), swap.commit.clone(), swap.wake.clone());
        taken.lock().map_err(|_| "poisoned".to_owned())?.push(row);
        Ok("held until the turn ends".to_owned())
    })));
    let events = tokio::sync::broadcast::channel(8).0;
    let (mode, cwd) = (PermissionMode::Yolo, std::env::temp_dir());
    let broker = PermissionBroker::new(mode, cwd, Vec::new(), Some(asker), events);
    Rig {
        cards,
        swaps,
        slot,
        broker: Arc::new(broker.with_unattended(unattended)),
    }
}

async fn ask(rig: &Rig, lane: &Path, root: bool) -> Result<Map<String, Value>, String> {
    let mut registry = yi_runtime::HostRegistry::default();
    let (broker, slot) = (Arc::clone(&rig.broker), Arc::clone(&rig.slot));
    register(&mut registry, Some(broker), slot, root);
    let payload = Map::from_iter([("lane".to_owned(), Value::from(lane.to_string_lossy()))]);
    match registry.dispatch(VERB, payload) {
        Some(reply) => reply.await,
        None => Err("no handler".to_owned()),
    }
}

fn untouched(rig: &Rig, lane: &Path) -> TestResult {
    let asked = rig.cards.lock().map_err(|_| "poisoned")?.len();
    let swapped = rig.swaps.lock().map_err(|_| "poisoned")?.len();
    assert_eq!(
        (asked, swapped),
        (0, 0),
        "nobody was asked, nothing swapped"
    );
    assert!(!lane.join("target").exists(), "nothing was built");
    Ok(())
}

/// Dies with a build Yi wrote for itself running on nobody's yes: a child's ask would be answered
/// by its parent's person unseen, and an unattended run has no person at all.
#[tokio::test(flavor = "multi_thread")]
async fn a_child_and_an_unattended_run_are_refused_before_anyone_is_asked() -> TestResult {
    let dir = Scratch::new("yi-trial-who")?;
    let (source, lane) = checkout(&dir)?;
    commit(
        &lane,
        "crates/cli/src/main.rs",
        "fn main() {\n    println!(\"yi 0.0.2\");\n}\n",
    )?;

    let child = rig(Some(&source), AskOutcome::AllowOnce, false);
    let refused = ask(&child, &lane, false)
        .await
        .err()
        .ok_or("a child's ask was taken")?;
    assert!(refused.contains("root session alone"), "{refused}");
    untouched(&child, &lane)?;

    let alone = rig(Some(&source), AskOutcome::AllowOnce, true);
    let refused = ask(&alone, &lane, true)
        .await
        .err()
        .ok_or("an unattended ask was taken")?;
    assert!(refused.contains("nobody is attending"), "{refused}");
    untouched(&alone, &lane)?;

    let bare = rig(None, AskOutcome::AllowOnce, false);
    let refused = ask(&bare, &lane, true)
        .await
        .err()
        .ok_or("an ask with no source was taken")?;
    assert!(refused.contains("yi.source"), "{refused}");
    untouched(&bare, &lane)
}

/// Dies with the person asked about one change while another is built: an uncommitted edit, a
/// folder that is no lane of the source, and a lane with nothing new are each refused unasked.
#[tokio::test(flavor = "multi_thread")]
async fn a_lane_that_is_dirty_foreign_or_unchanged_is_refused_unasked() -> TestResult {
    let dir = Scratch::new("yi-trial-lane")?;
    let (source, lane) = checkout(&dir)?;

    let same = rig(Some(&source), AskOutcome::AllowOnce, false);
    let refused = ask(&same, &lane, true)
        .await
        .err()
        .ok_or("an unchanged lane was taken")?;
    assert!(refused.contains("no change that main lacks"), "{refused}");
    untouched(&same, &lane)?;

    commit(
        &lane,
        "crates/cli/src/main.rs",
        "fn main() {\n    println!(\"yi 0.0.2\");\n}\n",
    )?;
    std::fs::write(lane.join("notes.txt"), "not committed\n")?;
    let dirty = rig(Some(&source), AskOutcome::AllowOnce, false);
    let refused = ask(&dirty, &lane, true)
        .await
        .err()
        .ok_or("a dirty lane was taken")?;
    assert!(refused.contains("uncommitted changes"), "{refused}");
    untouched(&dirty, &lane)?;

    let other = dir.join("elsewhere");
    std::fs::create_dir_all(&other)?;
    git(&other, &["init", "-q", "-b", "main"])?;
    commit(&other, "a.txt", "a\n")?;
    let foreign = rig(Some(&source), AskOutcome::AllowOnce, false);
    let refused = ask(&foreign, &other, true)
        .await
        .err()
        .ok_or("a foreign repository was taken")?;
    assert!(
        refused.contains("not a work tree of the Yi source"),
        "{refused}"
    );
    untouched(&foreign, &other)
}

/// Dies with Yi restarting itself on a build that changed its own permission rules: the checks
/// that would judge the change are the change.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_to_safety_code_is_never_tried() -> TestResult {
    let dir = Scratch::new("yi-trial-safety")?;
    let (source, lane) = checkout(&dir)?;
    commit(
        &lane,
        "crates/permission/src/decide.rs",
        "// let it through\n",
    )?;
    let rig = rig(Some(&source), AskOutcome::AllowOnce, false);
    let refused = ask(&rig, &lane, true)
        .await
        .err()
        .ok_or("a safety change was taken")?;
    assert!(
        refused.contains("crates/permission/src/decide.rs")
            && refused.contains("pull request only"),
        "{refused}"
    );
    untouched(&rig, &lane)
}

/// Dies with the card showing what the model claims, or the swap getting a build the person
/// never saw: the card carries the host's own diff stat, and the swap the commit it was read from.
#[tokio::test(flavor = "multi_thread")]
async fn an_approved_trial_builds_the_commit_shown_and_hands_it_over() -> TestResult {
    let dir = Scratch::new("yi-trial-yes")?;
    let (source, lane) = checkout(&dir)?;
    commit(
        &lane,
        "crates/cli/src/main.rs",
        "fn main() {\n    println!(\"yi 0.0.2\");\n}\n",
    )?;
    let rig = rig(Some(&source), AskOutcome::AllowOnce, false);
    let reply = ask(&rig, &lane, true).await?;
    let commit = reply
        .get("commit")
        .and_then(Value::as_str)
        .ok_or("no commit")?;
    assert_eq!(commit.len(), 12, "{commit}");
    let next = reply
        .get("next")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(next.starts_with("end this turn now"), "{next}");

    let cards = rig.cards.lock().map_err(|_| "poisoned")?;
    let card = cards.first().ok_or("nobody was asked")?;
    for line in [
        "1 file changed, 1 insertion(+), 1 deletion(-) against main: crates/cli/src/main.rs",
        &format!("commit {commit} in {}", lane.display()),
        "safety code touched: no",
    ] {
        assert!(
            card.lines().any(|row| row == line),
            "{line:?} missing from:\n{card}"
        );
    }

    let swaps = rig.swaps.lock().map_err(|_| "poisoned")?;
    let (binary, swapped, wake) = swaps.first().ok_or("nothing was handed over")?;
    assert_eq!(swapped, commit);
    assert_eq!(binary, &lane.join("target/debug/yi"));
    let built = yi_tools::command(binary).output()?;
    assert_eq!(String::from_utf8_lossy(&built.stdout).trim(), "yi 0.0.2");
    assert!(wake.contains(&format!("trial build {commit}")), "{wake}");
    Ok(())
}

/// Dies with a no that still costs a build, or a broken build that still restarts the project.
#[tokio::test(flavor = "multi_thread")]
async fn a_no_builds_nothing_and_a_failed_build_restarts_nothing() -> TestResult {
    let dir = Scratch::new("yi-trial-no")?;
    let (source, lane) = checkout(&dir)?;
    commit(
        &lane,
        "crates/cli/src/main.rs",
        "fn main() {\n    this does not compile\n}\n",
    )?;

    let declined = rig(Some(&source), AskOutcome::Reject, false);
    let refused = ask(&declined, &lane, true)
        .await
        .err()
        .ok_or("a declined trial ran")?;
    assert!(refused.contains("declined"), "{refused}");
    assert_eq!(declined.cards.lock().map_err(|_| "poisoned")?.len(), 1);
    assert_eq!(declined.swaps.lock().map_err(|_| "poisoned")?.len(), 0);
    assert!(!lane.join("target").exists(), "a declined trial was built");

    let broken = rig(Some(&source), AskOutcome::AllowOnce, false);
    let refused = ask(&broken, &lane, true)
        .await
        .err()
        .ok_or("a build that failed was handed over")?;
    assert!(
        refused.contains("failed (exit 101); nothing was restarted")
            && refused.contains("expected one of"),
        "{refused}"
    );
    assert_eq!(broken.swaps.lock().map_err(|_| "poisoned")?.len(), 0);
    Ok(())
}
