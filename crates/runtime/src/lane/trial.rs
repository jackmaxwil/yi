//! A trial build: the root session asks to run on a fix it wrote for Yi, the host measures the
//! lane, the person answers once, and the host builds the committed lane itself.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value};

use super::hostgit::{git, run};
use crate::kernel::HostRegistry;
use crate::permission::{PermissionAsk, PermissionBroker};

pub const VERB: &str = "image.trial";
const BUILD_MAX: Duration = Duration::from_secs(1800);
const BUILD_CAP: usize = 64 * 1024;
const TAIL_CHARS: usize = 2000;
const NAMES_SHOWN: usize = 5;
/// Invariant: a build that changes one of these is the build its own checks would have to
/// judge, so it never runs on its author's word; a pull request is its only road.
const SAFETY: [&str; 7] = [
    "crates/permission/",
    "crates/runtime/src/permission",
    "crates/runtime/src/wall",
    "crates/runtime/src/egress",
    "crates/runtime/src/classifier",
    "crates/runtime/src/gate.rs",
    "crates/tools/src/sandbox",
];
const CHILD: &str = "a trial build is asked for by the root session alone; a child opens the draft pull request and reports it";
const ALONE: &str = "nobody is attending this run to approve a trial build; open the draft pull request and block the todo on it";
const NO_SOURCE: &str =
    "no Yi source is configured (`yi.source`), so there is no lane a trial build could come from";
const NO_SERVER: &str =
    "this session is not served by `yi serve`, which is what restarts a project on another build";
const DECLINED: &str = "the user declined the trial build; nothing was built or restarted, and the draft pull request stands";

/// What the front end is handed once the person said yes and the host built the lane.
pub struct TrialSwap {
    pub binary: PathBuf,
    pub commit: String,
    /// The host message the session's next turn starts from, on the new build.
    pub wake: String,
}

/// Starts the restart and answers what it waits on; an `Err` is why nothing will restart.
pub type Swapper = Arc<dyn Fn(&TrialSwap) -> Result<String, String> + Send + Sync>;

/// What the front end hands a session for trial builds; read at each call, so either half may
/// arrive after the runtime is attached.
#[derive(Default)]
pub struct Slot {
    swap: Mutex<Option<Swapper>>,
    source: Mutex<Option<PathBuf>>,
}

impl Slot {
    pub fn set_swap(&self, swap: Option<Swapper>) {
        if let Ok(mut slot) = self.swap.lock() {
            *slot = swap;
        }
    }

    pub fn set_source(&self, source: Option<PathBuf>) {
        if let Ok(mut slot) = self.source.lock() {
            *slot = source;
        }
    }
}

impl crate::session::AgentSession {
    pub fn trial_slot(&self) -> Arc<Slot> {
        Arc::clone(&self.front.trial)
    }
}

pub fn register(
    registry: &mut HostRegistry,
    broker: Option<Arc<PermissionBroker>>,
    slot: Arc<Slot>,
    root: bool,
) {
    registry.register(VERB, move |payload| {
        let (broker, slot) = (broker.clone(), Arc::clone(&slot));
        Box::pin(async move {
            if !root {
                return Err(CHILD.to_owned());
            }
            let lane = (payload.get("lane").and_then(Value::as_str))
                .filter(|lane| !lane.trim().is_empty())
                .ok_or_else(|| {
                    format!("{VERB} takes `lane`: the work tree the fix is committed in")
                })?
                .to_owned();
            crate::lease::off_executor(VERB, move || {
                trial(Path::new(&lane), broker.as_deref(), &slot)
            })
            .await
        })
    });
}

fn trial(
    lane: &Path,
    broker: Option<&PermissionBroker>,
    slot: &Slot,
) -> Result<Map<String, Value>, String> {
    let broker = broker
        .filter(|broker| !broker.unattended() && broker.can_ask())
        .ok_or(ALONE)?;
    let source = (slot.source.lock().ok())
        .and_then(|held| held.clone())
        .ok_or(NO_SOURCE)?;
    let swap = (slot.swap.lock().ok())
        .and_then(|held| held.clone())
        .ok_or(NO_SERVER)?;
    let measured = measure(lane, &source)?;
    let description = measured.card(lane);
    let ask = PermissionAsk {
        title: "Restart on a trial build",
        description: &description,
        patch: None,
        changes: &[],
        grants: &[],
        tool_call_id: None,
        stop: None,
        agent: None,
    };
    if !broker.confirm(&ask).allows() {
        return Err(DECLINED.to_owned());
    }
    let commit = measured.commit;
    let binary = build(lane, &commit)?;
    let wake = format!(
        "This project now runs trial build {commit}, the fix committed in {}. Carry on with the step that was blocked. Say in your answer that the session is on a trial build and which pull request makes the fix permanent; /reload project returns to the installed build.",
        lane.display()
    );
    let status = swap(&TrialSwap {
        binary,
        commit: commit.clone(),
        wake,
    })?;
    let next = "end this turn now: the project restarts on the trial build once no turn is running, and this session is woken on it";
    Ok(Map::from_iter([
        ("commit".to_owned(), Value::String(commit)),
        ("status".to_owned(), Value::String(status)),
        ("next".to_owned(), Value::String(next.to_owned())),
    ]))
}

struct Measured {
    commit: String,
    stat: String,
    names: Vec<String>,
}

impl Measured {
    fn card(&self, lane: &Path) -> String {
        let shown: Vec<&str> = (self.names.iter().take(NAMES_SHOWN))
            .map(String::as_str)
            .collect();
        let more = match self.names.len().saturating_sub(NAMES_SHOWN) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        format!(
            "Restart this project on a fix Yi wrote for itself?\n{} against main: {}{more}\ncommit {} in {}\nsafety code touched: no\nThe host builds that commit itself, and the project restarts on it when this turn ends. /reload project puts the installed build back.",
            self.stat,
            shown.join(", "),
            self.commit,
            lane.display()
        )
    }
}

fn head(lane: &Path) -> Result<(String, bool), String> {
    let line = |args: &[&str]| git(lane, args).map_err(|error| error.to_string());
    let commit = line(&["rev-parse", "--short=12", "HEAD"])?;
    let clean = line(&["status", "--porcelain"])?.trim().is_empty();
    Ok((commit.trim().to_owned(), clean))
}

fn measure(lane: &Path, source: &Path) -> Result<Measured, String> {
    let line = |args: &[&str]| {
        git(lane, args)
            .map(|text| text.trim().to_owned())
            .map_err(|error| error.to_string())
    };
    let common = |tree: &Path| {
        let dir = git(
            tree,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .map_err(|error| error.to_string())?;
        std::fs::canonicalize(dir.trim()).map_err(|error| format!("{}: {error}", tree.display()))
    };
    if common(lane)? != common(source)? {
        return Err(format!(
            "{} is not a work tree of the Yi source at {}; nothing was asked or built",
            lane.display(),
            source.display()
        ));
    }
    let (commit, clean) = head(lane)?;
    if !clean {
        return Err(format!(
            "{} has uncommitted changes; a trial build is built from a commit, so commit them first",
            lane.display()
        ));
    }
    let base = line(&["merge-base", "HEAD", "origin/main"])
        .or_else(|_| line(&["merge-base", "HEAD", "main"]))
        .map_err(|_| format!("{} shares no commit with main", lane.display()))?;
    let names: Vec<String> = line(&["diff", "--name-only", &base, "HEAD"])?
        .lines()
        .map(str::to_owned)
        .collect();
    if names.is_empty() {
        return Err(format!(
            "commit {commit} carries no change that main lacks; there is nothing to try"
        ));
    }
    let safety: Vec<&str> = (names.iter().map(String::as_str))
        .filter(|name| SAFETY.iter().any(|prefix| name.starts_with(prefix)))
        .collect();
    if let Some(first) = safety.first() {
        return Err(format!(
            "{} changed file(s) are safety code (first: {first}); a change to the permission rules, the sandbox, the wall or the egress proxy never runs as a trial build. It goes up as a pull request only",
            safety.len()
        ));
    }
    let stat = line(&["diff", "--shortstat", &base, "HEAD"])?;
    Ok(Measured {
        commit,
        stat,
        names,
    })
}

/// Invariant: what runs is what was shown: the host builds the lane itself, into the lane's own
/// target, and refuses the result if the lane moved or was edited while it built.
fn build(lane: &Path, commit: &str) -> Result<PathBuf, String> {
    let target = lane.join("target");
    let target_dir = target.to_string_lossy();
    let args = ["build", "-p", "yi-cli", "--target-dir", &target_dir];
    let ran = run(lane, "cargo", &args, &[], BUILD_MAX, BUILD_CAP)?;
    if ran.exit_code != Some(0) {
        let limit = if ran.cancelled {
            ", stopped at its 30 minute limit"
        } else {
            ""
        };
        let said = format!("{}{}", ran.stdout, ran.stderr);
        let total = said.chars().count();
        let skip = total.saturating_sub(TAIL_CHARS);
        let tail: String = said.chars().skip(skip).collect();
        let cut = match skip {
            0 => String::new(),
            _ => format!(
                "[… kept the last {TAIL_CHARS} of {total} chars (trial.build_tail {TAIL_CHARS}); `cargo build -p yi-cli` in {} prints the rest]\n",
                lane.display()
            ),
        };
        let code = ran
            .exit_code
            .map_or("no exit code".to_owned(), |code| format!("exit {code}"));
        return Err(format!(
            "the build of {commit} failed ({code}{limit}); nothing was restarted:\n{cut}{tail}"
        ));
    }
    if head(lane)? != (commit.to_owned(), true) {
        return Err(format!(
            "{} moved or was edited while {commit} was being built; nothing was restarted",
            lane.display()
        ));
    }
    let binary = target.join("debug/yi");
    if !binary.is_file() {
        return Err(format!("the build left no {}", binary.display()));
    }
    Ok(binary)
}
