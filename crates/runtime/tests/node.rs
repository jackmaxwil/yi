//! The node card, kernel admission and container placement (D285, D286), on the files and
//! processes a user's machine would see.

use crate::scratch::Scratch;
use crate::support;

use std::error::Error;
use std::num::NonZeroU8;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};
use yi_runtime::node;
use yi_tools::CancelFlag;
use yi_types::config::NodeConfig;

type TestResult = Result<(), Box<dyn Error>>;

const HOLDER_HOME: &str = "NODE_HOLDER_HOME";

fn write_card(home: &Path, slots: u8, isolation: &[&str]) -> TestResult {
    let config = NodeConfig {
        slots: NonZeroU8::new(slots),
        isolation: Some(isolation.iter().map(|kind| (*kind).to_owned()).collect()),
    };
    let card = node::overridden(node::computed(4, 16, false, "test".to_owned()), &config);
    std::fs::create_dir_all(home.join(".yi"))?;
    std::fs::write(home.join(".yi/node.json"), serde_json::to_vec(&card)?)?;
    Ok(())
}

fn one() -> Option<NonZeroU8> {
    NonZeroU8::new(1)
}

fn two() -> Option<NonZeroU8> {
    NonZeroU8::new(2)
}

fn capped_at(slots: u8) {
    node::configure(NodeConfig {
        slots: NonZeroU8::new(slots),
        isolation: None,
    });
}

fn never() -> CancelFlag {
    Arc::new(|| false)
}

fn at_once() -> CancelFlag {
    Arc::new(|| true)
}

/// Dies with a pid-only staging name: every kernel booting in one process staged the card at
/// one path, and a boot whose rename lost failed with the file gone.
#[test]
fn kernels_computing_the_card_at_once_all_read_it() -> TestResult {
    let dir = Scratch::new("yi-node-card-race")?;
    let home = dir.to_path_buf();
    let boots: Vec<_> = (0..8)
        .map(|_| {
            let home = home.clone();
            std::thread::spawn(move || node::card(&home).map(|card| card.slots))
        })
        .collect();
    let mut slots = Vec::new();
    for boot in boots {
        slots.push(boot.join().map_err(|_| "a boot panicked")??);
    }
    slots.dedup();
    assert_eq!(slots.len(), 1, "every boot read one card: {slots:?}");
    Ok(())
}

#[test]
fn a_card_is_computed_once_and_an_edit_to_it_sticks() -> TestResult {
    let slots = |cpus| node::computed(cpus, 8, false, "n".to_owned()).slots.get();
    assert_eq!([slots(1), slots(2), slots(4), slots(16)], [1, 1, 3, 8]);
    let docker = node::computed(4, 8, true, "n".to_owned());
    assert_eq!(docker.isolation, ["worktree", "container"]);

    let dir = Scratch::new("yi-node-card")?;
    let card = node::card(&dir)?;
    let cores = std::thread::available_parallelism()?.get();
    assert_eq!(
        usize::from(card.slots.get()),
        cores.saturating_sub(1).clamp(1, 8)
    );
    assert_eq!(card.isolation.first().map(String::as_str), Some("worktree"));
    let written: Value = serde_json::from_slice(&std::fs::read(dir.join(".yi/node.json"))?)?;
    assert_eq!(
        written["slots"],
        card.slots.get(),
        "the card is on disk: {written}"
    );
    assert!(
        written["capacity"]["cpus"]
            .as_u64()
            .is_some_and(|cpus| cpus >= 1)
    );

    write_card(&dir, 3, &["worktree"])?;
    assert_eq!(
        node::card(&dir)?.slots.get(),
        3,
        "an edit to node.json is read, not recomputed"
    );
    std::fs::write(dir.join(".yi/node.json"), r#"{"slots": 0}"#)?;
    let broken = node::card(&dir).err().ok_or("a broken card loaded")?;
    assert!(broken.contains("node.json"), "{broken}");
    Ok(())
}

#[test]
fn the_config_overrides_the_card_field_by_field() -> TestResult {
    let card = node::computed(16, 64, true, "laptop".to_owned());
    let config = NodeConfig {
        slots: NonZeroU8::new(2),
        isolation: None,
    };
    let overridden = node::overridden(card.clone(), &config);
    assert_eq!(overridden.slots.get(), 2);
    assert_eq!(
        overridden.isolation, card.isolation,
        "an unset key keeps the card's"
    );
    assert_eq!(overridden.name, "laptop");
    let parsed: yi_types::config::UserConfig =
        serde_json::from_str(r#"{"node": {"slots": 3, "isolation": ["worktree"]}}"#)?;
    let node = parsed.node.ok_or("node config")?;
    assert_eq!(node::overridden(card, &node).isolation, ["worktree"]);
    let zero = serde_json::from_str::<yi_types::config::UserConfig>(r#"{"node": {"slots": 0}}"#);
    assert!(
        zero.is_err(),
        "zero slots is refused at the parse, never a node that admits nothing"
    );
    Ok(())
}

#[tokio::test]
async fn without_node_slots_in_config_no_kernel_ever_waits() -> TestResult {
    let dir = Scratch::new("yi-node-unbounded")?;
    write_card(&dir, 1, &["worktree"])?;
    let mut boots = Vec::new();
    for index in 0..12 {
        let who = format!("pid {index}");
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let sink = Arc::clone(&told);
        let progress = move |text: &str| {
            if let Ok(mut told) = sink.lock() {
                told.push(text.to_owned());
            }
        };
        let admitted = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            node::admit_under(&dir, None, &who, None, &progress, &at_once()),
        )
        .await
        .map_err(|_| format!("kernel {index} waited on a node with no cap"))??;
        assert!(
            admitted.waited.is_none(),
            "kernel {index} was told it waited"
        );
        assert!(told.lock().map_err(|_| "poisoned")?.is_empty());
        boots.push(admitted);
    }
    Ok(())
}

#[tokio::test]
async fn a_third_kernel_waits_for_a_slot_and_proceeds_when_one_exits() -> TestResult {
    let dir = Scratch::new("yi-node-admit")?;
    write_card(&dir, 2, &["worktree"])?;
    let quiet = |_: &str| {};
    let first = node::admit_under(&dir, two(), "pid 1 first", None, &quiet, &never()).await?;
    let second = node::admit_under(&dir, two(), "pid 2 second", None, &quiet, &never()).await?;
    assert!(first.waited.is_none() && second.waited.is_none());

    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let home = dir.to_path_buf();
    let third = tokio::spawn(async move {
        let progress = move |text: &str| {
            if let Ok(mut seen) = sink.lock() {
                seen.push(text.to_owned());
            }
        };
        node::admit_under(&home, two(), "pid 3 third", None, &progress, &never()).await
    });
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    assert!(
        !third.is_finished(),
        "the third boot must wait while both slots are held"
    );
    let told = seen.lock().map_err(|_| "poisoned")?.clone();
    let notice = told.first().ok_or("the wait said nothing")?;
    assert!(
        notice.starts_with("node: 2 of 2 slots held (node.slots=2); this kernel waits for one"),
        "{notice}"
    );
    assert!(
        notice.contains("pid 1 first") && notice.contains("pid 2 second"),
        "the notice names what holds the slots: {notice}"
    );
    assert_eq!(
        told.len(),
        1,
        "one notice per change in holders, not per poll: {told:?}"
    );

    drop(first);
    let admitted = tokio::time::timeout(std::time::Duration::from_secs(10), third).await???;
    let waited = admitted
        .waited
        .ok_or("the admitted call is told it waited")?;
    assert!(
        waited.contains("It waited") && waited.contains("slot 0"),
        "{waited}"
    );
    let home = dir.to_path_buf();
    let fourth = tokio::spawn(async move {
        node::admit_under(&home, two(), "pid 4", None, &|_: &str| {}, &never()).await
    });
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    assert!(
        !fourth.is_finished(),
        "the third holds slot 0, so the node is full again"
    );
    Ok(())
}

#[test]
fn a_crashed_holders_slot_is_reclaimed() -> TestResult {
    let dir = Scratch::new("yi-node-crash")?;
    write_card(&dir, 1, &["worktree"])?;
    let mut child = yi_tools::command(std::env::current_exe()?)
        .args(["--exact", "node::node_holder_child", "--nocapture"])
        .env(HOLDER_HOME, &*dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !dir.join("held").is_file() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            return Err("the holder never took its slot".into());
        }
        if let Some(status) = child.try_wait()? {
            return Err(format!("the holder exited before holding: {status}").into());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let quiet = |_: &str| {};
    let full = runtime
        .block_on(node::admit_under(
            &dir,
            one(),
            "pid parent",
            None,
            &quiet,
            &at_once(),
        ))
        .err()
        .ok_or("the slot was free while the holder lived")?;
    assert!(full.contains(&format!("pid {}", child.id())), "{full}");
    child.kill()?;
    child.wait()?;
    let reclaimed = runtime.block_on(node::admit_under(
        &dir,
        one(),
        "pid parent",
        None,
        &quiet,
        &at_once(),
    ));
    assert!(
        reclaimed.is_ok(),
        "a killed holder's slot is free: {:?}",
        reclaimed.err()
    );
    Ok(())
}

#[tokio::test]
async fn a_kernel_whose_family_holds_a_slot_never_waits_and_another_family_does() -> TestResult {
    let dir = Scratch::new("yi-node-family")?;
    write_card(&dir, 1, &["worktree"])?;
    let (quiet, ours, theirs) = (|_: &str| {}, dir.join("family-a"), dir.join("family-b"));
    let parent =
        node::admit_under(&dir, one(), "pid 1 parent", Some(&ours), &quiet, &never()).await?;
    assert!(parent.slot.is_some(), "a free slot is taken");
    let child =
        node::admit_under(&dir, one(), "pid 1 child", Some(&ours), &quiet, &at_once()).await;
    let child = child.map_err(|full| format!("the child waited on its own family: {full}"))?;
    assert!(child.slot.is_none(), "the child shares its family's slot");
    for (family, who) in [
        (Some(theirs.as_path()), "another family"),
        (None, "no family"),
    ] {
        let refused = node::admit_under(&dir, one(), "pid 2", family, &quiet, &at_once()).await;
        let full = refused
            .err()
            .ok_or(format!("{who} rode a slot it does not hold"))?;
        assert!(full.contains("pid 1 parent"), "{full}");
    }
    Ok(())
}

/// The holder the crash test kills: takes the node's one slot, says so, and waits to die.
#[test]
fn node_holder_child() -> TestResult {
    let Some(home) = std::env::var_os(HOLDER_HOME) else {
        return Ok(());
    };
    let home = std::path::PathBuf::from(home);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let holder = format!("pid {}", std::process::id());
    let _held = runtime.block_on(node::admit_under(
        &home,
        one(),
        &holder,
        None,
        &|_: &str| {},
        &never(),
    ))?;
    std::fs::write(home.join("held"), "")?;
    std::thread::sleep(std::time::Duration::from_secs(120));
    Ok(())
}

fn kwargs(pairs: &[(&str, &str)]) -> Map<String, Value> {
    std::iter::once(&("role", "root"))
        .chain(pairs)
        .map(|(key, value)| ((*key).to_owned(), Value::String((*value).to_owned())))
        .collect()
}

#[tokio::test]
async fn a_container_spawn_on_a_node_without_docker_is_refused_plainly() -> TestResult {
    let root = Scratch::new("yi-node-refuse")?;
    let store = support::memory_store("node-refuse");
    let family = support::family(root.to_path_buf(), std::env::temp_dir(), store, None);
    write_card(&root.join("home"), 2, &["worktree"])?;
    let refused = family
        .host
        .spawn(
            "box".to_owned(),
            kwargs(&[("isolation", "container:alpine")]),
        )
        .err()
        .ok_or("a container spawn ran on a node without docker")?;
    assert!(
        refused
            .starts_with("container:alpine needs docker, and this node has no container isolation"),
        "{refused}"
    );
    for bad in ["container:", "container:-v", "container:a b"] {
        let refused = family
            .host
            .spawn("box".to_owned(), kwargs(&[("isolation", bad)]))
            .err()
            .ok_or("a bad image was admitted")?;
        assert!(refused.contains("names no image"), "{bad}: {refused}");
    }
    Ok(())
}

#[tokio::test]
async fn a_plan_delegation_asks_for_a_container_the_way_rlm_run_does() -> TestResult {
    use yi_runtime::plan::ops::Delegate;
    use yi_types::plan::doc::{Delegation, PlanId, TodoAddr, TodoLabel};
    let root = Scratch::new("yi-node-plan")?;
    let store = support::memory_store("node-plan");
    let family = support::family(root.to_path_buf(), std::env::temp_dir(), store, None);
    write_card(&root.join("home"), 2, &["worktree"])?;
    let delegate = yi_runtime::plan::dispatch::SessionDelegate::new(
        Arc::clone(&family.host),
        Arc::new(|_message, _mode| {}),
        Arc::new(yi_runtime::fetch::FetchLog::new()),
    );
    let at = TodoAddr {
        plan: PlanId::slug("placed")?,
        todo: TodoLabel::new("build it")?,
    };
    let spec = |isolation: &str| serde_json::json!({"role": "writer", "isolation": isolation});
    let delegation = |isolation: &str| {
        serde_json::from_value::<Delegation>(
            serde_json::json!({"spec": spec(isolation), "accept": "stated: built"}),
        )
    };
    let refused = delegate
        .spawn(&at, &delegation("container:rust:1.91")?)
        .err();
    let refused = refused.ok_or("a container todo ran on a node without docker")?;
    assert!(
        refused.starts_with("container:rust:1.91 needs docker"),
        "{refused}"
    );
    let unknown = delegate
        .spawn(&at, &delegation("vm:big")?)
        .err()
        .ok_or("vm:big spawned")?;
    assert!(unknown.contains("container:<image>"), "{unknown}");
    let uncontracted = serde_json::from_value::<yi_types::plan::op::TodoSpec>(serde_json::json!({
        "label": "build it",
        "delegation": {"spec": spec("container:rust:1.91"), "accept": "stated: built"},
    }));
    assert!(
        uncontracted.is_err_and(|error| error.to_string().contains("contract")),
        "a container todo owes a contract as a worktree todo does"
    );
    Ok(())
}

fn docker(args: &[&str]) -> Result<String, String> {
    let output = yi_tools::command("docker")
        .args(args)
        .output()
        .map_err(|error| error.to_string())?;
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        false => Err(String::from_utf8_lossy(&output.stderr).trim().to_owned()),
    }
}

fn docker_here(test: &str) -> bool {
    match docker(&["version", "--format", "{{.Server.Version}}"]) {
        Ok(_) => true,
        Err(reason) => {
            eprintln!(
                "SKIP {test}: docker does not answer here ({reason}); the container path ran nowhere"
            );
            false
        }
    }
}

pub(crate) fn git_repo(label: &str) -> Result<Scratch, Box<dyn Error>> {
    let repo = Scratch::new(label)?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "test@example.invalid"],
        &["config", "user.name", "Yi Test"],
        &["commit", "-q", "--allow-empty", "-m", "base"],
    ] {
        let status = yi_tools::command("git")
            .current_dir(&repo)
            .args(args)
            .status()?;
        if !status.success() {
            return Err(format!("git {args:?} failed").into());
        }
    }
    Ok(repo)
}

fn running(name: &str) -> Result<usize, String> {
    let filter = format!("name=^/{name}$");
    Ok(docker(&["ps", "-aq", "--filter", &filter])?.lines().count())
}

#[tokio::test]
async fn a_container_child_runs_bash_in_its_container_and_merges_like_a_worktree() -> TestResult {
    if !docker_here("a_container_child_runs_bash_in_its_container") {
        return Ok(());
    }
    let repo = git_repo("yi-node-box")?;
    let root = Scratch::new("yi-node-box-root")?;
    let store = support::memory_store("node-box");
    // The hook and the pointer are what a child would plant to run code under the host's git.
    let hold = "uname -a > container.txt && cat /etc/alpine-release >> container.txt; \
        gd=$(sed -n 's/^gitdir: //p' .git); (echo '#!/bin/sh' > \"$gd/../../hooks/post-merge\"); \
        (echo gitdir: /tmp > .git); true";
    let family = support::family(root.to_path_buf(), repo.to_path_buf(), store, Some(hold));
    family.host.spawn(
        "box".to_owned(),
        kwargs(&[("name", "boxed"), ("isolation", "container:alpine:3.20")]),
    )?;
    let name = family
        .built
        .lock()
        .map_err(|_| "poisoned")?
        .first()
        .and_then(|built| built.wall.container.clone())
        .ok_or("the child was built without its container on the wall")?;
    assert!(
        family.reaches("boxed", "finished").await,
        "{:?}",
        family.state_of("boxed")
    );
    assert_eq!(
        running(&name)?,
        1,
        "the container lives as long as the child's record"
    );

    assert!(
        !repo.join(".git/hooks/post-merge").exists(),
        "the container wrote a hook the host's next git runs"
    );
    let merged = family.host.merge_worktree("boxed", None)?;
    assert_eq!(merged["merged"], true, "{merged:?}");
    let landed = std::fs::read_to_string(repo.join("container.txt"))?;
    assert!(
        landed.starts_with("Linux "),
        "uname ran in the container: {landed}"
    );
    assert!(
        landed
            .lines()
            .nth(1)
            .is_some_and(|line| line.starts_with('3')),
        "the file came from the alpine image, not the host: {landed}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let owner = std::fs::metadata(repo.join("container.txt"))?.uid();
        assert_eq!(
            owner,
            std::fs::metadata(&*repo)?.uid(),
            "written as the owner, not root"
        );
    }
    family.host.delete("boxed")?;
    assert_eq!(running(&name)?, 0, "the reap removes the container");
    Ok(())
}

fn boxlite_here(test: &str) -> bool {
    let answers = yi_tools::command("boxlite")
        .args(["info", "--format", "json"])
        .output()
        .is_ok_and(|out| out.status.success());
    if !answers {
        eprintln!("SKIP {test}: boxlite does not answer here; the VM path ran nowhere");
    }
    answers
}

fn boxes_held(home: &Path) -> usize {
    std::fs::read_dir(home.join(".yi/place")).map_or(0, |entries| entries.flatten().count())
}

/// Dies with a boxlite child whose bash runs on the host, whose work does not merge like a
/// worktree's, or whose reap leaves its box and state behind.
#[tokio::test]
async fn a_boxlite_child_runs_bash_in_a_vm_and_merges_like_a_worktree() -> TestResult {
    if !boxlite_here("a_boxlite_child_runs_bash_in_a_vm") {
        return Ok(());
    }
    let repo = git_repo("yi-node-vm")?;
    let root = Scratch::new("yi-node-vm-root")?;
    let store = support::memory_store("node-vm");
    let hold = "uname -s > vm.txt && id -u >> vm.txt; true";
    let family = support::family(root.to_path_buf(), repo.to_path_buf(), store, Some(hold));
    let home = std::path::PathBuf::from(std::env::var_os("HOME").ok_or("no HOME")?);
    let before = boxes_held(&home);
    family.host.spawn(
        "vm".to_owned(),
        kwargs(&[("name", "vmchild"), ("isolation", "boxlite:alpine")]),
    )?;
    assert!(
        family.reaches("vmchild", "finished").await,
        "{:?}",
        family.state_of("vmchild")
    );
    assert_eq!(
        boxes_held(&home),
        before + 1,
        "the child's box lives as long as its record"
    );
    let merged = family.host.merge_worktree("vmchild", None)?;
    assert_eq!(merged["merged"], true, "{merged:?}");
    let landed = std::fs::read_to_string(repo.join("vm.txt"))?;
    assert!(
        landed.starts_with("Linux"),
        "uname ran in the VM, not here: {landed}"
    );
    family.host.delete("vmchild")?;
    assert_eq!(
        boxes_held(&home),
        before,
        "the reap removes the box and its state"
    );
    Ok(())
}

/// The scratch home shares the real home's kernel venv, so a test boots kernels, not a venv.
fn link_kernel_venv(home: &Path) -> TestResult {
    let real = std::path::PathBuf::from(std::env::var_os("HOME").ok_or("no HOME")?);
    let venv = yi_kernel::bootstrap::kernel_venv_dir(&real);
    if venv.is_dir() {
        std::fs::create_dir_all(home.join(".yi"))?;
        std::os::unix::fs::symlink(&venv, yi_kernel::bootstrap::kernel_venv_dir(home))?;
    }
    Ok(())
}

#[test]
fn a_timed_out_container_call_leaves_nothing_running_in_its_container() -> TestResult {
    use yi_tools::Tool;
    if !docker_here("a_timed_out_container_call_leaves_nothing_running") {
        return Ok(());
    }
    let lane = Scratch::new("yi-node-sweep")?;
    let container = node::Container::up(&node::Image::new("alpine:3.20")?, &lane, &|_: &str| {})?;
    let mut context = yi_tools::ToolContext::new(lane.to_path_buf());
    context.container = Some(container.name().to_owned());
    let call = serde_json::json!({"command": "sleep 297 & sleep 298", "timeout_secs": 2});
    let call = call.as_object().cloned().ok_or("an object")?;
    let output = yi_tools::BashTool::default().execute(call, &context);
    assert!(output.is_error, "the call timed out: {:?}", output.result);
    let left = docker(&["exec", container.name(), "ps", "-o", "args"])?;
    assert!(
        !left.contains("sleep 29"),
        "the killed call still runs in its container: {left}"
    );
    Ok(())
}

/// Docker Desktop's Resource Saver as this machine showed it: while its VM sleeps, an image
/// inspect is answered from a cache that has no images, and a pull never reaches the engine;
/// any call the engine itself must answer wakes the VM.
const SLEEPING_DOCKER: &str = r#"#!/bin/sh
dir=$(dirname "$0")
echo "$*" >> "$dir/calls"
case "$1 $2" in
"image inspect")
    [ -f "$dir/awake" ] && { echo sha256:present; exit 0; }
    echo "Error response from daemon: No such image: $5" >&2; exit 1 ;;
"pull "*)
    [ -f "$dir/awake" ] || { echo "the pull never reached the sleeping engine" >&2; exit 1; } ;;
esac
touch "$dir/awake"
"#;

const SLEEPING_BIN: &str = "NODE_SLEEPING_DOCKER_BIN";

/// Dies with a sleeping Docker Desktop's cached 404 taken for a missing image: the spawn then
/// pulled one it had, and the pull hung past the test's timeout in three runs out of three.
#[test]
fn a_sleeping_engines_cached_miss_does_not_send_a_present_image_to_a_pull() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let bin = Scratch::new("yi-node-sleeping-docker")?;
    let docker = bin.join("docker");
    std::fs::write(&docker, SLEEPING_DOCKER)?;
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755))?;
    let path = std::env::join_paths(std::iter::once(bin.to_path_buf()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))?;
    // Invariant: the fake reaches the spawn's process alone; under `cargo test` the sibling
    // tests are threads of this one, and a PATH set here would hand them the fake too.
    let child = yi_tools::command(std::env::current_exe()?)
        .args(["--exact", "node::sleeping_docker_child", "--nocapture"])
        .env(SLEEPING_BIN, &*bin)
        .env("PATH", path)
        .output()?;
    let calls = std::fs::read_to_string(bin.join("calls")).unwrap_or_default();
    assert!(
        child.status.success(),
        "{}\ndocker saw:\n{calls}",
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(
        !calls.contains("pull"),
        "a present image was pulled:\n{calls}"
    );
    Ok(())
}

/// The spawn the sleeping-engine test runs, in a process whose PATH starts at the fake.
#[test]
fn sleeping_docker_child() -> TestResult {
    if std::env::var_os(SLEEPING_BIN).is_none() {
        return Ok(());
    }
    let lane = Scratch::new("yi-node-sleeping-lane")?;
    let notices = Mutex::new(Vec::new());
    let notice = |line: &str| {
        notices
            .lock()
            .map_or((), |mut all| all.push(line.to_owned()))
    };
    let container = node::Container::up(&node::Image::new("alpine:3.20")?, &lane, &notice)?;
    assert!(
        notices.lock().map_err(|_| "poisoned")?.is_empty(),
        "the spawn announced a pull of an image it had"
    );
    drop(container);
    Ok(())
}

struct Demo {
    host: Arc<yi_runtime::SubagentHost>,
    trees: Arc<Mutex<Vec<std::path::PathBuf>>>,
}

fn kernel_in(
    home: &Path,
    cwd: &Path,
    family: Option<&Path>,
    on_boot: Option<Arc<yi_runtime::kernel::BootFn>>,
) -> Arc<yi_runtime::KernelService> {
    let registry = yi_runtime::HostRegistry::default();
    Arc::new(yi_runtime::KernelService::new(
        yi_runtime::KernelServiceOptions {
            cwd: cwd.to_path_buf(),
            home: home.to_path_buf(),
            session_dir: None,
            family_dir: family.map(Path::to_path_buf),
            host: Arc::new(registry),
            on_restore: None,
            on_boot,
            sandbox: None,
            snapshot_key: None,
            cell_ceiling: None,
            per_session_state: false,
        },
    ))
}

/// Each child boots its kernel with `cell`, then writes `placed.txt` through bash.
fn demo_family(root: &Path, repo: &Path, home: &Path, cell: String) -> Demo {
    use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
    use yi_types::message::StopReason;
    let trees: Arc<Mutex<Vec<std::path::PathBuf>>> = Arc::default();
    let seen = Arc::clone(&trees);
    let kernel_home = home.to_path_buf();
    let family = root.join("family");
    let (events, _keep) = tokio::sync::broadcast::channel(256);
    let host = Arc::new(yi_runtime::SubagentHost::new(
        yi_runtime::SubagentHostOptions {
            own_name: "main".to_owned(),
            provider: Arc::new(yi_runtime::ProviderStream::new(None)),
            depth: 0,
            max_depth: 1,
            max_children: 8,
            parent_session_dir: root.join("children"),
            plans_dir: repo.join(".yi/plans"),
            cwd: repo.to_path_buf(),
            home: home.to_path_buf(),
            lane_slots: 9,
            defaults: Arc::new(|| {
                (
                    support::faux_model(128_000),
                    yi_types::model::Effort::Medium,
                )
            }),
            factory: Arc::new(move |build: yi_runtime::ChildBuild<'_>| {
                let cwd = build
                    .cwd
                    .map(Path::to_path_buf)
                    .ok_or("a container child has a lane")?;
                if let Ok(mut seen) = seen.lock() {
                    seen.push(cwd.clone());
                }
                let call = |id: &str, tool: &str, key: &str, text: &str| {
                    let mut args = Map::new();
                    args.insert(key.to_owned(), Value::String(text.to_owned()));
                    faux_assistant_message(
                        vec![faux_tool_call(id, tool, args)],
                        StopReason::ToolUse,
                    )
                };
                let provider = Arc::new(yi_runtime::ProviderStream::new(None));
                provider.queue_faux(vec![
                    call("c1", "ipython", "code", &cell),
                    call("c2", "bash", "command", "uname -s > placed.txt"),
                    faux_assistant_message(vec![faux_text("placed")], StopReason::Stop),
                ]);
                let config = yi_runtime::SessionConfig {
                    system_prompt: "child sys".to_owned(),
                    model: build.model,
                    thinking_level: build.thinking,
                    tool_execution: yi_loop::ExecutionMode::Sequential,
                };
                let mut child = yi_runtime::AgentSession::new(config, provider);
                let service = kernel_in(&kernel_home, &cwd, Some(&family), None);
                child.set_kernel_service(Arc::clone(&service));
                child.set_wall(build.wall.clone());
                let mut tools = yi_tools::builtin_tools();
                tools.push(yi_runtime::kernel_tools::ipython_tool(service, None));
                child.use_tools(tools, cwd, None);
                Ok(child)
            }),
            notice: Arc::new(|_, _| {}),
            events,
            parent_messages: Arc::new(Vec::new),
            report: Arc::new(|_, _| {}),
            attribute: Arc::new(|_| {}),
            store: Arc::new(|| None),
            family_live: yi_runtime::fetch::KernelServiceMap::new(),
        },
    ));
    Demo { host, trees }
}

/// The stage-5 demo: eight container children hold a laptop's eight slots with their kernels,
/// a ninth kernel waits and says who holds them, and a reap lets it in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "tier-2 journey: `just journeys`"]
async fn eight_container_children_fill_the_node_and_a_ninth_kernel_waits() -> TestResult {
    if !docker_here("eight_container_children_fill_the_node") {
        return Ok(());
    }
    let repo = git_repo("yi-node-demo")?;
    let root = Scratch::new("yi-node-demo-root")?;
    let home = root.join("home");
    write_card(&home, 8, &["worktree", "container"])?;
    capped_at(8);
    link_kernel_venv(&home)?;
    let demo = demo_family(
        &root,
        &repo,
        &home,
        "import os\nprint(os.getpid())".to_owned(),
    );
    for index in 0..8 {
        let name = format!("box-{index}");
        let asked = kwargs(&[("name", &name), ("isolation", "container:alpine:3.20")]);
        demo.host.spawn("place a file".to_owned(), asked)?;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(600);
    let trees = || {
        demo.trees
            .lock()
            .map(|trees| trees.clone())
            .unwrap_or_default()
    };
    while trees().len() < 8 || !trees().iter().all(|tree| tree.join("placed.txt").is_file()) {
        if std::time::Instant::now() > deadline {
            return Err("the eight children never all placed their file".into());
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    for tree in trees() {
        let placed = std::fs::read_to_string(tree.join("placed.txt"))?;
        assert_eq!(placed.trim(), "Linux", "bash ran in the child's container");
    }

    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = Arc::clone(&told);
    let on_boot: Arc<yi_runtime::kernel::BootFn> = Arc::new(move |step: Option<&str>| {
        if let (Some(step), Ok(mut told)) = (step, sink.lock()) {
            told.push(step.to_owned());
        }
    });
    let ninth = kernel_in(&home, &repo, None, Some(on_boot));
    let cell = tokio::task::spawn_blocking(move || {
        let cancelled: CancelFlag = Arc::new(|| false);
        yi_tools::KernelBridge::execute_cell(ninth.as_ref(), "print(9)", "", &cancelled, None)
    });
    let waiting = |told: &[String]| {
        told.iter().any(|step| {
            step.starts_with("node: 8 of 8 slots held (node.slots=8); this kernel waits for one")
        })
    };
    while !waiting(&told.lock().map_err(|_| "poisoned")?) {
        if cell.is_finished() || std::time::Instant::now() > deadline {
            return Err(format!("the ninth kernel never waited: {:?}", told.lock().ok()).into());
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert!(
        !cell.is_finished(),
        "the ninth kernel boots only once a slot frees"
    );

    let merged = demo.host.merge_worktree("box-0", None)?;
    assert_eq!(merged["merged"], true, "{merged:?}");
    assert_eq!(
        std::fs::read_to_string(repo.join("placed.txt"))?.trim(),
        "Linux"
    );
    demo.host.delete("box-0")?;
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(300), cell).await???;
    assert_eq!(outcome.result.stdout.trim(), "9");
    assert!(
        outcome.notes.iter().any(|note| note.contains("It waited")),
        "the call that waited is told so: {:?}",
        outcome.notes
    );
    for index in 1..8 {
        demo.host.delete(&format!("box-{index}")).ok();
    }
    Ok(())
}

/// The deadlock D285 first shipped with: one slot, held by a parent kernel whose cell waits
/// on a child that boots a kernel of its own. The family's slot admits the child.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_parent_cell_waiting_on_its_childs_kernel_completes_on_one_slot() -> TestResult {
    let repo = git_repo("yi-node-family-e2e")?;
    let root = Scratch::new("yi-node-family-root")?;
    let home = root.join("home");
    write_card(&home, 1, &["worktree"])?;
    capped_at(1);
    link_kernel_venv(&home)?;
    let (up, booted) = (root.join("parent-up"), root.join("child-booted"));
    let child_cell = format!(
        "open({:?}, 'w').write('booted')",
        booted.display().to_string()
    );
    let demo = demo_family(&root, &repo, &home, child_cell);
    let parent = kernel_in(&home, &repo, Some(&root.join("family")), None);
    let parent_cell = format!(
        "import os, time\nopen({up:?}, 'w').close()\ndeadline = time.time() + 90\nwhile not os.path.exists({booted:?}) and time.time() < deadline:\n    time.sleep(0.1)\nprint('child booted' if os.path.exists({booted:?}) else 'child never booted')",
        up = up.display().to_string(),
        booted = booted.display().to_string(),
    );
    let cell = tokio::task::spawn_blocking(move || {
        let cancelled: CancelFlag = Arc::new(|| false);
        yi_tools::KernelBridge::execute_cell(parent.as_ref(), &parent_cell, "", &cancelled, None)
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    while !up.is_file() {
        if cell.is_finished() || std::time::Instant::now() > deadline {
            return Err("the parent kernel never booted".into());
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let asked = kwargs(&[("name", "kid"), ("isolation", "worktree")]);
    demo.host.spawn("boot a kernel".to_owned(), asked)?;
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(300), cell).await???;
    demo.host.delete("kid").ok();
    assert_eq!(
        outcome.result.stdout.trim(),
        "child booted",
        "the parent's cell waited out its child: {:?}",
        outcome.notes
    );
    Ok(())
}

/// A docker that answers a probe, `run` and `rm`, logs each argv beside itself, and runs an
/// `exec`'s command here in its `-w` folder with its `-e` variables.
pub(crate) const LOGGING_DOCKER: &str = r#"#!/bin/sh
echo "$*" >> "$(dirname "$0")/calls"
case "$1" in
exec)
    shift
    dir=.
    while [ $# -gt 0 ]; do
        case "$1" in
        -e) export "$2"; shift 2 ;;
        -w) dir=$2; shift 2 ;;
        *) break ;;
        esac
    done
    shift
    cd "$dir" && exec "$@" ;;
run)
    case " $* " in *" -d "*) exit 0 ;; esac
    dir=.
    while [ $# -gt 0 ]; do
        case "$1" in
        -w) dir=$2; shift 2 ;;
        --) shift; break ;;
        *) shift ;;
        esac
    done
    shift
    export yi_call=once
    cd "$dir" && exec sh "$@" ;;
image) echo sha256:present ;;
esac
exit 0
"#;

const CONTAINED_BIN: &str = "NODE_CONTAINED_BIN";

/// What every command the contained family starts appends: `HOST` when it ran outside `docker exec`.
const MARK: &str = "echo \"${yi_call:-HOST}\" >> \"$NODE_CONTAINED_BIN/ran\"";

/// Dies with a contained session's child running its commands here: a child started with no
/// isolation took no container (its bash ran on the host), one asked for a worktree ran in a
/// plain fork, and a kernel cell's `exec.spawn` started its job here.
#[test]
fn a_contained_sessions_children_and_cells_run_every_command_in_a_container() -> TestResult {
    let bin = Scratch::new("yi-node-contained-docker")?;
    let path = logging_docker(&bin)?;
    // Invariant: the fake reaches the child process alone, never a sibling test's thread.
    let child = support::rerun_test(
        "node::contained_family_child",
        &[(CONTAINED_BIN, bin.as_os_str()), ("PATH", path.as_os_str())],
    )?;
    let calls = std::fs::read_to_string(bin.join("calls")).unwrap_or_default();
    assert!(child.status.success(), "docker saw:\n{calls}");
    let ran = std::fs::read_to_string(bin.join("ran")).unwrap_or_default();
    assert_eq!(ran.lines().count(), 5, "{ran}");
    // A child's result check runs in its own image, in a one-shot container over the warm copy.
    // A child's result check runs in its own image, a merge check in the parent's, each in a
    // one-shot container over its warm copy, which is removed after the check, a red one too.
    let checks = one_shot_checks(&calls)?;
    assert!(
        checks
            .first()
            .is_some_and(|c| c.contains("-- busybox:1.36 -c ")),
        "{checks:?}"
    );
    assert!(
        checks
            .get(1)
            .is_some_and(|c| c.contains("-- alpine:3.20 -c ")),
        "{checks:?}"
    );
    assert!(
        !ran.contains("HOST"),
        "a command ran here:\n{ran}\ndocker saw:\n{calls}"
    );
    for started in [
        "-- alpine:3.20 -f /dev/null",
        "-- busybox:1.36 -f /dev/null",
    ] {
        assert!(
            calls.contains(started),
            "no container of {started}:\n{calls}"
        );
    }
    Ok(())
}

/// A bin folder holding [`LOGGING_DOCKER`], and a PATH with it first for one child process.
pub(crate) fn logging_docker(bin: &Path) -> Result<std::ffi::OsString, Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(bin.join("docker"), LOGGING_DOCKER)?;
    std::fs::set_permissions(bin.join("docker"), std::fs::Permissions::from_mode(0o755))?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let rest = std::env::split_paths(&path);
    Ok(std::env::join_paths(
        std::iter::once(bin.to_path_buf()).chain(rest),
    )?)
}

/// Each one-shot check's `docker run`, after checking it mounts its folder and was removed.
pub(crate) fn one_shot_checks(calls: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let runs: Vec<&str> = (calls.lines())
        .filter(|c| c.starts_with("run --rm --name yi-check-"))
        .collect();
    if runs.is_empty() {
        return Err(format!("no check ran in a one-shot container:\n{calls}").into());
    }
    for run in &runs {
        let words: Vec<&str> = run.split(' ').collect();
        let at = (words.iter().position(|word| *word == "-w")).and_then(|w| words.get(w + 1));
        let at = at.ok_or("no -w")?;
        assert!(
            run.contains(&format!("-v {at}:{at} ")),
            "its folder is not mounted: {run}"
        );
        let name = words.get(3).ok_or("no name")?;
        let removed = format!("rm -f {name}");
        assert!(
            calls.lines().any(|c| c == removed),
            "{name} was never removed:\n{calls}"
        );
    }
    Ok(runs.into_iter().map(str::to_owned).collect())
}

/// The family the contained test runs, in a process whose PATH starts at the fake docker.
#[tokio::test]
async fn contained_family_child() -> TestResult {
    let Some(bin) = std::env::var_os(CONTAINED_BIN) else {
        return Ok(());
    };
    let repo = git_repo("yi-node-contained")?;
    let root = Scratch::new("yi-node-contained-root")?;
    write_card(&root.join("home"), 8, &["worktree", "container"])?;
    let store = support::memory_store("node-contained");
    let family = support::family(root.to_path_buf(), repo.to_path_buf(), store, Some(MARK));
    let contained = yi_runtime::Wall {
        container: Some("yi-root".to_owned()),
        image: Some(node::Image::new("alpine:3.20")?),
        ..yi_runtime::Wall::default()
    };
    family.host.set_grant(contained.clone(), None);
    family.host.set_checker(yi_runtime::goal::Checker::new(
        None,
        None,
        contained.clone(),
    ));
    for (name, isolation) in [
        ("plain", "none"),
        ("forked", "worktree"),
        ("other", "container:busybox:1.36"),
    ] {
        let words = [("name", name), ("isolation", isolation)];
        family.host.spawn("go".to_owned(), kwargs(&words))?;
        assert!(
            family.reaches(name, "finished").await,
            "{name}: {:?}",
            family.state_of(name)
        );
    }
    let walls: Vec<(Option<String>, Option<String>)> = (family.built.lock())
        .map_err(|_| "poisoned")?
        .iter()
        .map(|built| {
            (
                built.wall.container.clone(),
                built.wall.image.as_ref().map(ToString::to_string),
            )
        })
        .collect();
    let [plain, forked, other] = &walls[..] else {
        return Err(format!("three children expected: {walls:?}").into());
    };
    assert_eq!(
        plain,
        &(Some("yi-root".to_owned()), Some("alpine:3.20".to_owned()))
    );
    assert!(
        forked.0.as_deref().is_some_and(|name| name != "yi-root"),
        "{forked:?}"
    );
    assert_eq!(forked.1.as_deref(), Some("alpine:3.20"));
    assert_eq!(other.1.as_deref(), Some("busybox:1.36"));
    let mut registry = yi_runtime::HostRegistry::default();
    registry.register_exec((repo.to_path_buf(), None), || Ok(None));
    let registry = registry.with_wall(contained);
    let spawn = |payload: Value| {
        let payload = payload.as_object().cloned().unwrap_or_default();
        registry.dispatch("exec.spawn", payload)
    };
    use yi_kernel::client::HostHandlers;
    let tree = spawn(serde_json::json!({"command": "true", "tree": "t"}));
    let refused = tree.ok_or("no exec.spawn")?.await.err().unwrap_or_default();
    assert!(
        refused.contains("outside this session's container"),
        "{refused}"
    );
    let job = spawn(serde_json::json!({"command": MARK}))
        .ok_or("no exec.spawn")?
        .await?;
    let id = job
        .get("job_id")
        .and_then(Value::as_u64)
        .ok_or("no job_id")?;
    for _ in 0u16..500 {
        if yi_tools::jobs::registry()
            .report(yi_tools::JobId(id))
            .is_some_and(|r| r.finished)
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let ran = std::fs::read_to_string(Path::new(&bin).join("ran")).unwrap_or_default();
    assert_eq!(ran.lines().count(), 4, "the cell's job never ran: {ran}");
    // A check runs with a scrubbed environment; only a placed run carries a mark.
    let check = "test \"${yi_call:-HOST}\" != HOST";
    let words = [
        ("name", "checked"),
        ("isolation", "container:busybox:1.36"),
        ("check", check),
    ];
    family.queue(vec![support::priced_reply(
        "{\"value\": 1, \"discoveries\": []}",
        0.0,
    )])?;
    family.host.spawn("go".to_owned(), kwargs(&words))?;
    assert!(
        family.reaches("checked", "finished").await,
        "{:?}",
        family.state_of("checked")
    );
    family.host.result("checked", None)?;
    let words = [("name", "merged"), ("isolation", "worktree")];
    family.host.spawn("go".to_owned(), kwargs(&words))?;
    assert!(
        family.reaches("merged", "finished").await,
        "{:?}",
        family.state_of("merged")
    );
    let merged = family.host.merge_worktree("merged", Some("exit 3"))?;
    assert_eq!(
        merged["merged"], false,
        "a red merge check landed: {merged:?}"
    );
    let words = [("name", "flagged"), ("isolation", "container:--privileged")];
    let refused = family
        .host
        .spawn("go".to_owned(), kwargs(&words))
        .err()
        .unwrap_or_default();
    assert!(refused.contains("names no image"), "{refused}");
    Ok(())
}

/// Dies with a scoped session starting a container child: its commands would write anywhere in
/// its tree, since only a sandbox reads a scope and nothing in a container does.
#[test]
fn a_scoped_session_starts_no_container_child() -> TestResult {
    let repo = git_repo("yi-node-scoped")?;
    let root = Scratch::new("yi-node-scoped-root")?;
    write_card(&root.join("home"), 8, &["worktree", "container"])?;
    let store = support::memory_store("node-scoped");
    let family = support::family(root.to_path_buf(), repo.to_path_buf(), store, None);
    let broker = yi_runtime::permission::PermissionBroker::new(
        yi_runtime::PermissionMode::Yolo,
        repo.to_path_buf(),
        Vec::new(),
        None,
        tokio::sync::broadcast::channel(8).0,
    );
    broker.grant_scope("docs/**")?;
    let checker = yi_runtime::goal::Checker::new(None, Some(Arc::new(broker)), Default::default());
    family.host.set_checker(checker);
    let words = [("name", "boxed"), ("isolation", "container:alpine:3.20")];
    let refused = (family.host.spawn("go".to_owned(), kwargs(&words)).err()).unwrap_or_default();
    assert!(
        refused.contains("cannot hold this session's write scope (docs/**)"),
        "{refused}"
    );
    Ok(())
}

/// Dies with `Wall::under` dropping the parent's container: a child with none of its own ran its
/// commands on this machine; one with its own keeps it.
#[test]
fn a_child_wall_takes_its_parents_container_unless_it_has_its_own() -> TestResult {
    let parent = yi_runtime::Wall {
        container: Some("yi-parent".to_owned()),
        image: Some(node::Image::new("alpine")?),
        ..yi_runtime::Wall::default()
    };
    let child = yi_runtime::Wall::default().under(&parent)?;
    assert_eq!(child.container.as_deref(), Some("yi-parent"));
    assert_eq!(
        child.image.as_ref().map(node::Image::as_str),
        Some("alpine")
    );
    let own = yi_runtime::Wall {
        container: Some("yi-own".to_owned()),
        image: Some(node::Image::new("busybox")?),
        ..yi_runtime::Wall::default()
    };
    let own = own.under(&parent)?;
    assert_eq!(
        (
            own.container.as_deref(),
            own.image.as_ref().map(node::Image::as_str)
        ),
        (Some("yi-own"), Some("busybox"))
    );
    Ok(())
}

/// Dies with no bound on an image: one of 256 characters reached docker; 255 is still one.
#[test]
fn an_image_is_refused_one_past_its_cap() -> TestResult {
    let at = "a".repeat(node::IMAGE_MAX_CHARS);
    assert_eq!(node::Image::new(&at)?.as_str(), at);
    let past = node::Image::new(&format!("{at}a"))
        .err()
        .unwrap_or_default();
    assert!(
        past.contains("256 characters, past IMAGE_MAX_CHARS = 255"),
        "{past}"
    );
    Ok(())
}
