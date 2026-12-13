//! The Hosts feed: every machine boxes run on, and the boxes on each, read from the files the Yi
//! host keeps under `~/.yi/place/`. Nothing here starts a process or reaches a network.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use yd_core::feed::{FeedEvent, FeedStatus, SourceCmd};
use yd_core::inbox::{Closed, FeedTx};
use yd_core::row::{Dot, Row, Tone, Value};
use yi_types::place_state::{BOX_FILE, BoxState, Egress, PROBE_FILE, PlaceState};

pub use yd_core::feed::HOSTS as FEED;

/// How often the files are read again while a pane shows the feed.
pub const POLL: Duration = Duration::from_secs(3);
/// Boxes listed in all; the rest are counted in the status.
pub const MAX_BOXES: usize = 500;
const LOCAL: &str = "local";

fn place_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(Path::new(&home).join(".yi").join("place"))
}

fn alive(dir: &Path) -> bool {
    let pid = std::fs::read_to_string(dir.join("owner.pid"))
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok())
        .and_then(rustix::process::Pid::from_raw);
    pid.is_some_and(|pid| rustix::process::test_kill_process(pid).is_ok())
}

fn boxes(dir: &Path) -> Vec<BoxState> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let state = std::fs::read_to_string(path.join(BOX_FILE))
            .ok()
            .and_then(|text| serde_json::from_str::<BoxState>(&text).ok());
        if let Some(state) = state.filter(|_| alive(&path)) {
            found.push(state);
        }
    }
    found.sort_by(|a, b| (a.started_unix, &a.name).cmp(&(b.started_unix, &b.name)));
    found
}

fn probed(dir: &Path) -> PlaceState {
    std::fs::read_to_string(dir.join(PROBE_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn age(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

fn memory(mib: u64) -> String {
    match mib % 1024 {
        0 => format!("{} GB", mib / 1024),
        _ => format!("{mib} MB"),
    }
}

fn network(state: &BoxState) -> Value {
    match state.egress {
        Egress::Open => Value::Badge("open".to_owned(), Tone::Warn),
        Egress::None => Value::Badge("none".to_owned(), Tone::Dim),
        Egress::Allow => Value::Badge(format!("allow {}", state.allow.len()), Tone::Fg),
    }
}

fn address(state: &BoxState) -> String {
    let ports: Vec<String> = state
        .ports
        .iter()
        .map(|port| format!("127.0.0.1:{} → {}", port.host, port.guest))
        .collect();
    match (ports.is_empty(), state.lane) {
        (false, _) => ports.join(", "),
        (true, true) => "lane mounted".to_owned(),
        (true, false) => String::new(),
    }
}

fn box_row(state: &BoxState, host: &str, now: u64) -> Row {
    let running = state.status == "running";
    let mut row = Row::new(format!("box:{host}:{}", state.name))
        .text("name", state.name.clone())
        .cell(
            "state",
            Value::Dot(if running { Dot::Run } else { Dot::Stop }),
        )
        .text("image", state.image.clone())
        .text("memory", state.memory_mib.map(memory).unwrap_or_default())
        .cell("network", network(state))
        .text("address", address(state))
        .text(
            "up",
            if running {
                age(now.saturating_sub(state.started_unix))
            } else {
                state.status.clone()
            },
        )
        .text("owner", state.owner.clone());
    row.parent = Some(yd_core::ids::RowId::new(format!("host:{host}")));
    row.dim = !running;
    if !state.allow.is_empty() {
        row = row.text("egress", state.allow.join(", "));
    }
    if let Some(cpus) = state.cpus {
        row = row.text("cpu", cpus.to_string());
    }
    row
}

/// One row per host and one per box under it: the hosts the last probe named, then any a live
/// box names that no probe has, this machine always first.
pub fn rows(dir: &Path, now: u64) -> Vec<Row> {
    let probe = probed(dir);
    let mut live = boxes(dir);
    live.truncate(MAX_BOXES);
    let mut names: Vec<String> = vec![LOCAL.to_owned()];
    for host in &probe.hosts {
        if !names.contains(&host.name) {
            names.push(host.name.clone());
        }
    }
    for state in &live {
        if !names.contains(&state.host) {
            names.push(state.host.clone());
        }
    }
    let mut out = Vec::new();
    for name in names {
        let known = probe.hosts.iter().find(|host| host.name == name);
        let mine: Vec<&BoxState> = live.iter().filter(|state| state.host == name).collect();
        let reachable = known.is_none_or(|host| host.reachable);
        let runtimes: Vec<String> = known
            .map(|host| {
                host.runtimes
                    .iter()
                    .map(|r| format!("{} {}", r.name, r.version))
                    .collect()
            })
            .unwrap_or_default();
        let place = match known.and_then(|host| host.ssh.as_deref()) {
            Some(dest) => format!("{dest} · over ssh"),
            None if name == LOCAL => "this machine".to_owned(),
            None => "over ssh".to_owned(),
        };
        let place = match probe.default_host == name {
            true => format!("{place} · new boxes start here"),
            false => place,
        };
        let count = mine.len();
        let mut row = Row::new(format!("host:{name}"))
            .text("name", name.clone())
            .cell(
                "state",
                Value::Dot(if reachable { Dot::Run } else { Dot::Fail }),
            )
            .text(
                "image",
                if runtimes.is_empty() {
                    place.clone()
                } else {
                    runtimes.join(" · ")
                },
            )
            .text(
                "memory",
                format!("{count} {}", if count == 1 { "box" } else { "boxes" }),
            )
            .text("place", place);
        if let Some(why) = known
            .and_then(|host| host.error.as_deref())
            .filter(|_| !reachable)
        {
            row = row.text("note", format!("unreachable · {why}"));
        }
        out.push(row);
        out.extend(mine.into_iter().map(|state| box_row(state, &name, now)));
    }
    out
}

#[allow(
    clippy::disallowed_methods,
    reason = "a box's age is the wall clock's job"
)]
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn publish(out: &FeedTx) -> Result<(), Closed> {
    let Some(dir) = place_dir() else {
        return out.send(FeedEvent::Status(FeedStatus::Error(
            "HOME is not set".to_owned(),
        )));
    };
    out.send(FeedEvent::Reset(rows(&dir, now())))?;
    out.send(FeedEvent::Status(FeedStatus::Live))
}

/// Reads the files when a pane comes to show them, every [`POLL`] while one does, and on `Refresh`.
pub fn run(out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    let mut seen = false;
    loop {
        let got = match seen {
            true => cmds.recv_timeout(POLL),
            false => cmds.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match got {
            Ok(SourceCmd::Seen(on)) => {
                if on && !std::mem::replace(&mut seen, on) {
                    publish(&out)?;
                }
                seen = on;
            }
            Ok(SourceCmd::Refresh) | Err(RecvTimeoutError::Timeout) => publish(&out)?,
            Ok(_) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn scratch(label: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("yd-hosts-{label}-{}", std::process::id()));
        let _fresh = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    fn put(dir: &Path, name: &str, host: &str, pid: &str, status: &str) -> TestResult {
        let at = dir.join(name);
        std::fs::create_dir_all(&at)?;
        let state = format!(
            r#"{{"name":"{name}","host":"{host}","image":"kalilinux/kali-rolling","status":"{status}","memoryMib":2048,"cpus":2,"egress":"allow","allow":["kali.download"],"ports":[{{"host":58231,"guest":80}}],"lane":false,"owner":"session 1","startedUnix":1000}}"#
        );
        std::fs::write(at.join(BOX_FILE), state)?;
        std::fs::write(at.join("owner.pid"), pid)?;
        Ok(())
    }

    #[test]
    fn a_live_box_is_a_row_under_its_host_and_a_dead_owners_box_is_not() -> TestResult {
        let dir = scratch("rows")?;
        put(
            &dir,
            "kali-lab",
            LOCAL,
            &std::process::id().to_string(),
            "running",
        )?;
        put(&dir, "ghost", LOCAL, "2147483646", "running")?;
        let rows = rows(&dir, 1360);
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["host:local", "box:local:kali-lab"]);
        let child = &rows[1];
        assert_eq!(
            child.parent.as_ref().map(|p| p.as_str()),
            Some("host:local")
        );
        assert_eq!(child.words("up"), Some("6m"));
        assert_eq!(child.words("address"), Some("127.0.0.1:58231 → 80"));
        assert_eq!(child.words("network"), Some("allow 1"));
        assert_eq!(rows[0].words("memory"), Some("1 box"));
        Ok(())
    }

    #[test]
    fn a_host_the_last_probe_could_not_reach_is_a_failed_row_with_its_error() -> TestResult {
        let dir = scratch("down")?;
        std::fs::write(
            dir.join(PROBE_FILE),
            r#"{"defaultHost":"local","takenUnix":1,"hosts":[{"name":"lab-rack","ssh":"me@192.0.2.9","reachable":false,"error":"timed out","runtimes":[],"boxes":[]}]}"#,
        )?;
        let rows = rows(&dir, 5);
        let rack = rows
            .iter()
            .find(|row| row.id.as_str() == "host:lab-rack")
            .ok_or("no host row")?;
        assert_eq!(rack.get("state"), Some(&Value::Dot(Dot::Fail)));
        assert_eq!(rack.words("note"), Some("unreachable · timed out"));
        assert_eq!(rack.words("place"), Some("me@192.0.2.9 · over ssh"));
        Ok(())
    }

    #[test]
    fn the_host_new_boxes_start_on_says_so() -> TestResult {
        let dir = scratch("default")?;
        std::fs::write(
            dir.join(PROBE_FILE),
            r#"{"defaultHost":"build1","takenUnix":1,"hosts":[{"name":"build1","ssh":"me@build1","reachable":true,"runtimes":[],"boxes":[]}]}"#,
        )?;
        let rows = rows(&dir, 5);
        let place = |id: &str| {
            rows.iter()
                .find(|row| row.id.as_str() == id)
                .and_then(|row| row.words("place"))
        };
        assert_eq!(
            place("host:build1"),
            Some("me@build1 · over ssh · new boxes start here")
        );
        assert_eq!(place("host:local"), Some("this machine"));
        Ok(())
    }

    #[test]
    fn a_stopped_box_is_dim_and_says_stopped_where_the_age_goes() -> TestResult {
        let dir = scratch("stopped")?;
        put(
            &dir,
            "web-lab",
            LOCAL,
            &std::process::id().to_string(),
            "stopped",
        )?;
        let rows = rows(&dir, 9000);
        let row = rows
            .iter()
            .find(|row| row.id.as_str() == "box:local:web-lab")
            .ok_or("no row")?;
        assert!(row.dim);
        assert_eq!(row.words("up"), Some("stopped"));
        Ok(())
    }
}
