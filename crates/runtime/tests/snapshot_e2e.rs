use crate::scratch;
use scratch::Scratch;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::faux_model::faux_model;
use yi_runtime::{
    AgentSession, HostRegistry, KernelService, KernelServiceOptions, ProviderStream, RuntimeWiring,
    SessionConfig, Wall, attach_runtime,
};
use yi_tools::{CancelFlag, KernelBridge};

type TestResult = Result<(), Box<dyn Error>>;

/// One `yi` process resuming session `id`: the root wired as `main.rs` wires it, with
/// its per-pid `rlm-<pid>` directory under the shared sessions directory.
fn process(
    root: &Path,
    pid: u32,
    id: &str,
) -> Result<(AgentSession, Arc<KernelService>), Box<dyn Error>> {
    let provider = Arc::new(ProviderStream::new(None));
    let mut session = AgentSession::new(
        SessionConfig {
            system_prompt: String::new(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        },
        Arc::clone(&provider),
    );
    let sessions = root.join("sessions");
    attach_runtime(
        &mut session,
        RuntimeWiring {
            lsp: None,
            compact: Default::default(),
            provider,
            system_prompt: String::new(),
            tool_execution: yi_loop::ExecutionMode::Sequential,
            cwd: root.to_path_buf(),
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default(),
            lane_slots: 1,
            broker: None,
            tools: Arc::new(yi_tools::builtin_tools),
            depth: 0,
            max_depth: 1,
            rlm_dir: sessions.join(format!("rlm-{pid}")),
            family_dir: None,
            summarizer: None,
            exits_idle: false,
            advisor: None,
            plan_stale_turns: None,
            plans_dir: Some(root.join("plans")),
            parent_link: None,
            wall: Wall::default(),
            auto_background: None,
            deadline: None,
            kernel_prewarm: false,
            mcp_read: None,
            sessions_dir: Some(sessions),
            kernels: yi_runtime::fetch::KernelServiceMap::new(),
        },
    );
    session.attach_store(store(id))?;
    let kernel = session
        .kernel_service()
        .ok_or("the wiring installs a kernel")?;
    Ok((session, kernel))
}

fn store(id: &str) -> yi_session::SharedSession {
    Arc::new(Mutex::new(yi_session::SessionStore::in_memory(
        yi_session::SessionMetadata {
            id: id.to_owned(),
            created_at: 0,
            parent_session_id: None,
            name: None,
        },
    )))
}

async fn cell(
    service: &Arc<KernelService>,
    code: &str,
) -> Result<yi_tools::KernelCellOutcome, String> {
    let service = Arc::clone(service);
    let code = code.to_owned();
    tokio::task::spawn_blocking(move || {
        let cancelled: CancelFlag = Arc::new(|| false);
        KernelBridge::execute_cell(service.as_ref(), &code, "", &cancelled, None)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn service(session_dir: &std::path::Path, notices: &Arc<Mutex<Vec<String>>>) -> Arc<KernelService> {
    let registry = HostRegistry::default();
    let notices = Arc::clone(notices);
    Arc::new(KernelService::new(KernelServiceOptions {
        cwd: std::env::temp_dir(),
        home: std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default(),
        session_dir: Some(session_dir.to_path_buf()),
        family_dir: None,
        host: Arc::new(registry),
        on_restore: Some(Arc::new(move |notice| {
            if let Ok(mut queue) = notices.lock() {
                queue.push(notice.to_owned());
            }
        })),
        on_boot: None,
        sandbox: None,
        snapshot_key: None,
        per_session_state: false,
        cell_ceiling: None,
    }))
}

#[tokio::test]
async fn session_dir_snapshot_revives_through_the_service() -> TestResult {
    let dir = Scratch::new("yi-snap-svc")?;
    let notices = Arc::new(Mutex::new(Vec::new()));

    let first = service(&dir, &notices);
    let outcome = cell(&first, "answer = 42")
        .await
        .map_err(|e| e.to_string())?;
    assert_eq!(outcome.result.status, yi_types::kernel::ExecuteStatus::Ok);
    first.dispose().await;
    assert!(
        notices
            .lock()
            .map(|queue| queue.is_empty())
            .unwrap_or(false),
        "no snapshot existed, so the first boot must not announce a restore"
    );
    assert!(
        dir.join("kernel-state.dill").is_file(),
        "dispose must flush a final snapshot to the session dir"
    );

    let second = service(&dir, &notices);
    let outcome = cell(&second, "print(answer)")
        .await
        .map_err(|e| e.to_string())?;
    assert!(
        outcome.result.stdout.contains("42"),
        "a fresh kernel must revive the prior namespace: {} {}",
        outcome.result.stdout,
        outcome.result.stderr
    );
    let announced = notices
        .lock()
        .map(|queue| queue.join("\n"))
        .unwrap_or_default();
    assert!(
        announced.contains("<ipython_state_restored>") && announced.contains("answer"),
        "the model must be told which names were revived, only after bootstrap: {announced}"
    );
    second.dispose().await;
    Ok(())
}

async fn appears(path: &Path) -> TestResult {
    for _ in 0..1_200 {
        if path.exists() {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Err(format!("{} never appeared", path.display()).into())
}

/// Dies with a save that never finishes loading holding every later cell, Esc, and the end of the
/// session: the restore had no way to be stopped and kept the kernel's lock.
#[tokio::test]
async fn a_restore_that_hangs_stops_on_esc_and_at_the_sessions_end() -> TestResult {
    let dir = Scratch::new("yi-snap-hang")?;
    let notices = Arc::new(Mutex::new(Vec::new()));
    let begun = dir.join("begun");
    let first = service(&dir, &notices);
    let hangs = format!(
        "class Slow:\n    def __reduce__(self):\n        return exec, ('import pathlib, time\\npathlib.Path({:?}).touch()\\ntime.sleep(600)',)\nslow = Slow()",
        begun.display().to_string()
    );
    cell(&first, &hangs).await?;
    first.dispose().await;

    let second = service(&dir, &notices);
    let esc = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let waits = |cancelled: CancelFlag| {
        let service = Arc::clone(&second);
        tokio::task::spawn_blocking(move || {
            KernelBridge::execute_cell(service.as_ref(), "print(1)", "", &cancelled, None)
        })
    };
    let pressed = Arc::clone(&esc);
    let stopped = waits(Arc::new(move || {
        pressed.load(std::sync::atomic::Ordering::SeqCst)
    }));
    appears(&begun).await?;
    esc.store(true, std::sync::atomic::Ordering::SeqCst);
    let soon = std::time::Duration::from_secs(10);
    let stopped = tokio::time::timeout(soon, stopped).await;
    let stopped = stopped.map_err(|_| "Esc left the cell waiting for the restore")??;
    assert!(stopped.is_err(), "a stopped boot ran its cell");

    std::fs::remove_file(&begun)?;
    let ended = waits(Arc::new(|| false));
    appears(&begun).await?;
    let end = tokio::time::timeout(soon, second.dispose()).await;
    end.map_err(|_| "the session's end waits for the restore")?;
    let ended = tokio::time::timeout(soon, ended).await??;
    assert!(ended.is_err(), "a disposed service ran a cell");
    assert!(
        dir.join("kernel-state.dill").is_file(),
        "a restore Yi stopped is no fault of the save"
    );
    Ok(())
}

/// Dies with a kernel the system killed replaced without a word: neither that it died, nor that
/// its names come from a save, nor how old that save is.
#[tokio::test]
async fn a_killed_kernels_successor_says_so() -> TestResult {
    let dir = Scratch::new("yi-snap-killed")?;
    let notices = Arc::new(Mutex::new(Vec::new()));
    let service = service(&dir, &notices);
    cell(&service, "answer = 42").await?;
    appears(&dir.join("kernel-state.dill")).await?;
    let killed = cell(&service, "import os\nos.kill(os.getpid(), 9)").await;
    let killed = killed.err().ok_or("the killed cell succeeded")?;
    assert!(
        killed.contains("killed, most likely for memory"),
        "{killed}"
    );
    let next = cell(&service, "print(answer)").await?;
    assert!(next.result.stdout.contains("42"), "{:?}", next.result);
    let told = notices.lock().map_err(|_| "poisoned")?.join("\n");
    for said in ["killed, most likely for memory", "saved just now"] {
        assert!(told.contains(said), "`{said}` is missing: {told}");
    }
    service.dispose().await;
    Ok(())
}

/// Dies with a save that fails known to nobody until the names it should have held are gone.
#[tokio::test]
async fn a_save_that_fails_is_said_by_the_next_cell_once() -> TestResult {
    let dir = Scratch::new("yi-snap-fails")?;
    let notices = Arc::new(Mutex::new(Vec::new()));
    let service = service(&dir, &notices);
    std::fs::write(dir.join("kernel-state.blobs"), "not a folder")?;
    cell(&service, "answer = 42").await?;
    let said = |outcome: &yi_tools::KernelCellOutcome| {
        outcome
            .notes
            .join("\n")
            .contains("state is not being saved")
    };
    let mut told = 0;
    for _ in 0..10 {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        told += usize::from(said(&cell(&service, "pass").await?));
        if told > 0 {
            break;
        }
    }
    assert_eq!(told, 1, "no cell said that the save fails");
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert!(!said(&cell(&service, "pass").await?), "said twice");
    service.dispose().await;
    Ok(())
}

/// Dies with a last save cut at five seconds whatever time there was, and with one that was cut
/// never mentioned to the session that comes back, as when a cell had heard before that saves fail.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn a_slow_last_save_is_kept_and_one_too_slow_is_told() -> TestResult {
    for (secs, kept, heard) in [(7, true, false), (60, false, false), (60, false, true)] {
        let dir = Scratch::new("yi-snap-slow")?;
        let notices = Arc::new(Mutex::new(Vec::new()));
        let first = service(&dir, &notices);
        let slow = format!(
            "import time\nclass Slow:\n    def __reduce__(self):\n        time.sleep({secs})\n        return int, ()\nslow = Slow()\nanswer = 42"
        );
        cell(&first, &slow).await?;
        if heard {
            tokio::time::sleep(std::time::Duration::from_secs(8)).await;
            let notes = cell(&first, "pass").await?.notes.join("\n");
            assert!(notes.contains("state is not being saved"), "{notes}");
        }
        first.dispose().await;
        let second = service(&dir, &notices);
        let next = cell(&second, "print('answer' in globals())").await?;
        let (held, notes) = (next.result.stdout, next.notes.join("\n"));
        assert_eq!(held.contains("True"), kept, "{secs} s: {held} {notes}");
        let told = notes.contains("ended without its last save");
        assert_eq!(told, !kept, "{secs} s: {notes}");
        second.dispose().await;
    }
    Ok(())
}

/// Dies with a model told to write everything to files, as its state was not saved, because the
/// save had only waited for the cell that ran.
#[tokio::test]
#[ignore = "tier-2 journey: `just journeys`"]
async fn a_save_that_waits_for_a_long_cell_is_no_failed_save() -> TestResult {
    let dir = Scratch::new("yi-snap-waits")?;
    let notices = Arc::new(Mutex::new(Vec::new()));
    let service = service(&dir, &notices);
    cell(&service, "answer = 42").await?;
    let long = cell(&service, "import time\ntime.sleep(8)").await?;
    let next = cell(&service, "pass").await?;
    let notes = [long.notes, next.notes].concat().join("\n");
    assert!(!notes.contains("not being saved"), "{notes}");
    appears(&dir.join("kernel-state.dill")).await?;
    service.dispose().await;
    Ok(())
}

/// Incident: the root kernel's directory was the process's `rlm-<pid>`, so `--continue`
/// looked for the snapshot where the new process had never written one, and the replayed
/// transcript's names raised NameError.
#[tokio::test]
async fn the_snapshot_dir_is_the_sessions_dir_not_the_process_dir() -> TestResult {
    const ID: &str = "snap-continue";
    let root = Scratch::new("yi-snap-dir")?;

    let (_first, kernel) = process(&root, 4711, ID)?;
    let outcome = cell(&kernel, "answer = 42").await?;
    assert_eq!(outcome.result.status, yi_types::kernel::ExecuteStatus::Ok);
    kernel.dispose().await;
    let state = root.join("sessions").join("kernels").join(ID);
    let snapshot = yi_runtime::kernel::snapshot_path(&state, Some(ID));
    assert!(
        snapshot.is_file(),
        "the root's snapshot sits in its own kernels/<id> under the sessions dir, not under \
         rlm-<pid> and not flat in the corpus (#580): {}",
        snapshot.display()
    );

    let (_second, kernel) = process(&root, 4890, ID)?;
    let outcome = cell(&kernel, "print(answer)").await?;
    assert!(
        outcome.result.stdout.contains("42"),
        "the next process must revive the namespace: {} {}",
        outcome.result.stdout,
        outcome.result.stderr
    );
    kernel.dispose().await;
    Ok(())
}

/// Incident: `/new`, `switch_session` and `fork` swap the store under a live kernel, which
/// kept snapshotting under the first session's id, so the second session's names overwrote
/// the first's file in the shared sessions dir and the second had none.
#[tokio::test]
async fn a_store_switch_rekeys_the_live_kernel() -> TestResult {
    let root = Scratch::new("yi-snap-switch")?;

    let (session, kernel) = process(&root, 4711, "snap-a")?;
    cell(&kernel, "answer = 42").await?;
    session.reset();
    session.attach_store(store("snap-b"))?;
    let outcome = cell(&kernel, "other = 'answer' in dir()\nprint(other)").await?;
    assert!(
        outcome.result.stdout.contains("False"),
        "the new session's kernel starts from its own namespace: {} {}",
        outcome.result.stdout,
        outcome.result.stderr
    );
    kernel.dispose().await;
    let state = root.join("sessions").join("kernels").join("snap-b");
    let snapshot = yi_runtime::kernel::snapshot_path(&state, Some("snap-b"));
    assert!(
        snapshot.is_file(),
        "keyed by the new id: {}",
        snapshot.display()
    );

    let (_next, kernel) = process(&root, 4890, "snap-a")?;
    let outcome = cell(&kernel, "print(answer, 'other' in dir())").await?;
    assert!(
        outcome.result.stdout.contains("42 False"),
        "the first session's snapshot holds only its own names: {} {}",
        outcome.result.stdout,
        outcome.result.stderr
    );
    kernel.dispose().await;
    Ok(())
}

#[tokio::test]
async fn post_compaction_sync_reports_only_the_models_names() -> TestResult {
    let dir = Scratch::new("yi-sync-svc")?;
    let notices = Arc::new(Mutex::new(Vec::new()));
    let service = service(&dir, &notices);

    assert!(
        service.sync_after_compaction().await.is_none(),
        "sync must be a peek, never a boot: no kernel, no notice"
    );

    cell(&service, "pass").await?;
    let fresh = service
        .sync_after_compaction()
        .await
        .ok_or("fresh notice")?;
    assert!(
        fresh.contains("You have not defined any names yet."),
        "a fresh kernel lists only the model's names: {fresh}"
    );

    let outcome = cell(&service, "kept = 1\nbig = b'x' * (20 << 20)")
        .await
        .map_err(|e| e.to_string())?;
    assert_eq!(outcome.result.status, yi_types::kernel::ExecuteStatus::Ok);

    let notice = service.sync_after_compaction().await.ok_or("sync notice")?;
    // A listing that times out or errors says so in the kernel's stderr tail,
    // which reaches a caller only through the next cell. Without it a failure
    // here reports that the names are missing and never why.
    let diagnostics = cell(&service, "pass")
        .await
        .map(|probe| probe.result.stderr)
        .unwrap_or_default();
    assert!(
        notice.contains("These names are still defined: big, kept."),
        "the notice must list surviving names: {notice}\nkernel diagnostics: {diagnostics}"
    );
    service.dispose().await;
    Ok(())
}

/// Incident: two processes continuing one session each wrote its snapshot, so the second
/// revived the first's names and its flush replaced the first's file.
#[tokio::test]
async fn a_second_process_on_one_session_leaves_its_snapshot_alone() -> TestResult {
    let dir = Scratch::new("yi-snap-owner")?;
    let notices = Arc::new(Mutex::new(Vec::new()));
    let owner = service(&dir, &notices);
    cell(&owner, "owner = 1").await?;
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    let held = index_text(&dir)?;
    assert!(
        held.contains("owner"),
        "the owner's snapshot index never named it: {held}"
    );

    let second = service(&dir, &notices);
    let outcome = cell(&second, "intruder = 2\nprint('owner' in globals())").await?;
    let notes = outcome.notes.join("\n");
    assert!(
        notes.contains("nothing in it is saved"),
        "the second process was not told its kernel is not saved: {notes}"
    );
    second.kill("the test ended it").await;
    let after = index_text(&dir)?;
    assert!(
        after.contains("owner"),
        "the second process rewrote the owner's snapshot, index now: {after}"
    );
    assert!(
        !after.contains("intruder"),
        "the second process wrote its own name into the owner's snapshot: {after}"
    );
    assert!(
        outcome.result.stdout.contains("False"),
        "the second process revived state it does not own: {}",
        outcome.result.stdout
    );
    owner.dispose().await;
    let revived = cell(&second, "print('owner' in globals())").await?;
    second.dispose().await;
    assert!(
        revived.result.stdout.contains("True"),
        "a refused process never took over after the owner exited: {}",
        revived.result.stdout
    );
    Ok(())
}

/// Incident: a prewarm took no lock, its bootstrap cell still wrote the snapshot, a later
/// process then claimed it, and the prewarmed process's first cell flushed over that file.
#[tokio::test]
async fn a_prewarmed_kernel_owns_the_snapshot_its_bootstrap_writes() -> TestResult {
    let dir = Scratch::new("yi-snap-prewarm")?;
    let notices = Arc::new(Mutex::new(Vec::new()));
    let first = service(&dir, &notices);
    first.prewarm().await;
    let dill = dir.join("kernel-state.dill");
    for _ in 0..300 {
        if dill.is_file() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(
        dill.is_file(),
        "the prewarm's bootstrap cell wrote no snapshot"
    );

    let second = service(&dir, &notices);
    cell(&second, "intruder = 2").await?;
    cell(&first, "owner = 1").await?;
    first.dispose().await;
    second.dispose().await;
    let saved = index_text(&dir)?;
    assert!(
        saved.contains("owner"),
        "the prewarmed process lost its snapshot to a later one, index now: {saved}"
    );
    assert!(
        !saved.contains("intruder"),
        "a later process wrote its name into the prewarmed snapshot: {saved}"
    );
    Ok(())
}

/// The snapshot index with every non-printable byte shown as `.`. The index is a pickled map of
/// name to blob digest, so a saved name sits in it as plain text.
fn index_text(dir: &Path) -> Result<String, Box<dyn Error>> {
    let index = std::fs::read(dir.join("kernel-state.dill"))?;
    Ok(index
        .iter()
        .map(|&byte| {
            if byte.is_ascii_graphic() {
                char::from(byte)
            } else {
                '.'
            }
        })
        .collect())
}

fn blobs_in(dir: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir.join("kernel-state.blobs"))? {
        found.push(entry?.path());
    }
    Ok(found)
}

type Stamped = (PathBuf, u64, i64, i64);

/// Every file over 8 MB under `dir`, with its inode and modification time.
fn large_files(dir: &Path) -> Result<Vec<Stamped>, Box<dyn Error>> {
    use std::os::unix::fs::MetadataExt;
    let (mut found, mut walk) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(next) = walk.pop() {
        for entry in std::fs::read_dir(next)? {
            let path = entry?.path();
            let meta = std::fs::metadata(&path)?;
            if meta.is_dir() {
                walk.push(path);
            } else if meta.len() > 8_000_000 {
                found.push((path, meta.ino(), meta.mtime(), meta.mtime_nsec()));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Incident: every clean cell re-pickled the whole namespace into one file, so a cell that
/// touched one small name rewrote a 10 MB value beside it.
#[tokio::test]
async fn a_cell_that_changes_one_name_writes_only_that_name() -> TestResult {
    let dir = Scratch::new("yi-snap-blobs")?;
    let notices = Arc::new(Mutex::new(Vec::new()));
    let first = service(&dir, &notices);
    cell(&first, "big = b'x' * 10_000_000\nsmall = 1").await?;
    first.dispose().await;
    let held = large_files(&dir)?;
    assert!(!held.is_empty(), "no file holds the large value");
    let before = blobs_in(&dir).unwrap_or_default();

    let second = service(&dir, &notices);
    cell(&second, "small = 2").await?;
    second.dispose().await;
    assert_eq!(
        large_files(&dir)?,
        held,
        "the unchanged value was rewritten"
    );
    let after = blobs_in(&dir)?;
    let added: Vec<&PathBuf> = after.iter().filter(|path| !before.contains(path)).collect();
    assert_eq!(added.len(), 1, "one changed name wrote one blob: {added:?}");
    assert_eq!(
        after.len(),
        before.len(),
        "the replaced value's blob outlived the commit"
    );

    std::fs::remove_file(added.first().ok_or("no new blob")?)?;
    let third = service(&dir, &notices);
    let outcome = cell(&third, "print(len(big))").await?;
    assert!(
        outcome.result.stdout.contains("10000000"),
        "{}",
        outcome.result.stderr
    );
    let announced = notices
        .lock()
        .map(|queue| queue.join("\n"))
        .unwrap_or_default();
    assert!(
        announced.contains("could not be restored and must be recreated if needed: small"),
        "a missing blob must be named without its reason: {announced}"
    );
    assert!(
        !announced.contains("small (") && !announced.contains("FileNotFoundError"),
        "the restore notice must omit failure reasons: {announced}"
    );
    let print_failures = format!("print({})", yi_kernel::snapshot::RESTORE_FAILURES_VAR);
    let failures = cell(&third, &print_failures).await?;
    assert!(
        failures.result.stdout.contains("small")
            && failures.result.stdout.contains("FileNotFoundError"),
        "the continuation list must hold the omitted failure and its reason: {}",
        failures.result.stdout
    );
    third.dispose().await;
    Ok(())
}

/// A snapshot written before blobs, one pickled dict of name to bytes, still restores.
#[tokio::test]
async fn a_single_file_snapshot_from_before_blobs_restores() -> TestResult {
    let dir = Scratch::new("yi-snap-legacy")?;
    let notices = Arc::new(Mutex::new(Vec::new()));
    let writer = service(&Scratch::new("yi-snap-legacy-writer")?, &notices);
    let target = dir.join("kernel-state.dill");
    let code = format!(
        "import dill\nopen({:?}, 'wb').write(dill.dumps({{'legacy': dill.dumps(7)}}))",
        target.display().to_string()
    );
    cell(&writer, code.leak()).await?;
    writer.dispose().await;
    let reader = service(&dir, &notices);
    let outcome = cell(&reader, "print(legacy * 6)").await?;
    reader.dispose().await;
    assert!(
        outcome.result.stdout.contains("42"),
        "{}",
        outcome.result.stderr
    );
    Ok(())
}
