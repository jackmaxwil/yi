//! What the Hosts card reads: each live box's own `box.json`, and a probe of every host.

use std::collections::BTreeMap;
use std::path::Path;

use yi_types::place_state::{
    BOX_FILE, BoxState, Egress as EgressState, HostState, PlaceState, PortRow, RuntimeState,
};

use super::hosts::{configured, default_host};
use super::owner::owned;
use super::spec::{Egress, Spec};
use super::{BOXLITE_ON_PATH, PROGRAM, Place, Program, ssh_run};
use crate::node::LOCAL_HOST;

const PROBE: std::time::Duration = std::time::Duration::from_secs(12);
const DEFAULT_MEMORY_MIB: u64 = 1024;
const DEFAULT_CPUS: u64 = 1;

#[expect(
    clippy::disallowed_methods,
    reason = "a box's start time and a snapshot's age are the wall clock's job"
)]
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

pub(super) fn state_of(spec: &Spec, owner: &str) -> BoxState {
    let (egress, allow) = match &spec.egress {
        Egress::Open => (EgressState::Open, Vec::new()),
        Egress::Off => (EgressState::None, Vec::new()),
        Egress::Only(rules) => (EgressState::Allow, rules.clone()),
    };
    BoxState {
        name: spec.name.clone(),
        host: spec.host.clone(),
        image: spec.image.as_str().to_owned(),
        status: "running".to_owned(),
        memory_mib: Some(spec.memory_mib.unwrap_or(DEFAULT_MEMORY_MIB)),
        cpus: Some(spec.cpus.unwrap_or(DEFAULT_CPUS)),
        egress,
        allow,
        ports: spec
            .ports
            .iter()
            .map(|(host, guest)| PortRow {
                host: *host,
                guest: *guest,
            })
            .collect(),
        lane: spec.lane,
        owner: owner.to_owned(),
        started_unix: unix_now(),
    }
}

pub(super) fn write_box(dir: &Path, state: &BoxState) {
    if let Ok(text) = serde_json::to_string(state) {
        let _a_card_that_misses_one_box_is_not_a_failure = std::fs::write(dir.join(BOX_FILE), text);
    }
}

fn read_box(dir: &Path) -> Option<BoxState> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(BOX_FILE)).ok()?).ok()
}

pub(super) fn runs(dir: &Path) -> bool {
    read_box(dir).is_some_and(|state| state.status == "running")
}

pub(super) fn update_box(dir: &Path, change: impl FnOnce(&mut BoxState)) {
    if let Some(mut state) = read_box(dir) {
        change(&mut state);
        write_box(dir, &state);
    }
}

fn boxes_in(root: &Path) -> Vec<BoxState> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let dir = entry.path();
        if owned(&dir)
            && let Some(state) = read_box(&dir)
        {
            found.push(state);
        }
    }
    found.sort_by(|a, b| {
        a.started_unix
            .cmp(&b.started_unix)
            .then(a.name.cmp(&b.name))
    });
    found
}

fn version_of(output: &str) -> Option<String> {
    let first = output.lines().next()?;
    let word = first.split_whitespace().last()?;
    word.chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit())
        .then(|| word.to_owned())
}

fn probe_local(program: &Program) -> (bool, Option<String>, Vec<RuntimeState>) {
    let mut runtimes = Vec::new();
    if let Ok(mut command) = program.command(Path::new("."))
        && let Ok(capture) = yi_tools::run_captured_until(
            {
                command.arg("--version");
                command
            },
            None,
            None,
            PROBE,
            4096,
        )
        && let Some(version) = version_of(&capture.stdout)
    {
        runtimes.push(RuntimeState {
            name: PROGRAM.to_owned(),
            version,
        });
    }
    if let Ok(mut command) = yi_tools::host_command("docker", Path::new("."))
        && let Ok(capture) = yi_tools::run_captured_until(
            {
                command.arg("--version");
                command
            },
            None,
            None,
            PROBE,
            4096,
        )
        && let Some(version) = capture
            .stdout
            .split_whitespace()
            .nth(2)
            .map(|word| word.trim_end_matches(',').to_owned())
    {
        runtimes.push(RuntimeState {
            name: "docker".to_owned(),
            version,
        });
    }
    (true, None, runtimes)
}

fn probe_remote(program: &Program, dest: &str) -> (bool, Option<String>, Vec<RuntimeState>) {
    let script = format!("{BOXLITE_ON_PATH} --version");
    match ssh_run(program, Path::new("."), dest, &script, PROBE) {
        Ok(out) if out.code == Some(0) => {
            let runtimes = version_of(&out.output)
                .map(|version| {
                    vec![RuntimeState {
                        name: PROGRAM.to_owned(),
                        version,
                    }]
                })
                .unwrap_or_default();
            (true, None, runtimes)
        }
        Ok(out) if out.timed_out => (false, Some("timed out".to_owned()), Vec::new()),
        Ok(out) => {
            let why = out.output.trim();
            let why = match why.is_empty() {
                true => format!("exited {:?}", out.code),
                false => why.lines().next().unwrap_or(why).to_owned(),
            };
            (false, Some(why), Vec::new())
        }
        Err(why) => (false, Some(why), Vec::new()),
    }
}

/// Every host the card names, probed side by side, and the live boxes grouped under theirs.
pub fn snapshot(home: &Path, session: &crate::AgentSession) -> PlaceState {
    let program = Program::default();
    let mut by_host: BTreeMap<String, Vec<BoxState>> = BTreeMap::new();
    for state in boxes_in(&home.join(".yi").join("place")) {
        by_host.entry(state.host.clone()).or_default().push(state);
    }
    let mut names: Vec<(String, Option<String>)> = vec![(LOCAL_HOST.to_owned(), None)];
    names.extend(
        configured()
            .into_iter()
            .map(|(name, dest)| (name, Some(dest))),
    );
    let hosts = std::thread::scope(|scope| {
        let probes: Vec<_> = names
            .iter()
            .map(|(_, ssh)| {
                let program = &program;
                scope.spawn(move || match ssh {
                    None => probe_local(program),
                    Some(dest) => probe_remote(program, dest),
                })
            })
            .collect();
        probes
            .into_iter()
            .map(|probe| {
                probe
                    .join()
                    .unwrap_or_else(|_| (false, Some("probe panicked".to_owned()), Vec::new()))
            })
            .collect::<Vec<_>>()
    });
    let state = PlaceState {
        default_host: default_host(session.store().as_ref()),
        taken_unix: unix_now(),
        hosts: names
            .into_iter()
            .zip(hosts)
            .map(|((name, ssh), (reachable, error, runtimes))| HostState {
                boxes: by_host.remove(&name).unwrap_or_default(),
                name,
                ssh,
                reachable,
                error,
                runtimes,
            })
            .collect(),
    };
    cache(home, &state);
    state
}

/// The last probe of every host, for a client that cannot run ssh itself: the desktop pane.
fn cache(home: &Path, state: &PlaceState) {
    let hosts = yi_types::place_state::PROBE_FILE;
    if let Ok(text) = serde_json::to_string(state) {
        let _the_next_snapshot_writes_it_again =
            std::fs::write(home.join(".yi").join("place").join(hosts), text);
    }
}

impl Place {
    pub(super) fn record_status(&self, name: &str, status: &str) {
        let dir = super::lock(&self.boxes)
            .ok()
            .and_then(|boxes| boxes.live.get(name).map(|live| live.dir.clone()));
        if let Some(dir) = dir {
            update_box(&dir, |state| status.clone_into(&mut state.status));
        }
    }

    pub(super) fn record_egress(&self, name: &str, mode: &str, rules: &[String]) {
        let dir = super::lock(&self.boxes)
            .ok()
            .and_then(|boxes| boxes.live.get(name).map(|live| live.dir.clone()));
        if let Some(dir) = dir {
            update_box(&dir, |state| match (mode, rules.is_empty()) {
                ("disabled", _) => {
                    state.egress = EgressState::None;
                    state.allow.clear();
                }
                (_, true) => {
                    state.egress = EgressState::Open;
                    state.allow.clear();
                }
                (_, false) => {
                    state.egress = EgressState::Allow;
                    state.allow = rules.to_vec();
                }
            });
        }
    }
}
