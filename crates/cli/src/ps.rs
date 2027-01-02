//! `yi ps` and `yi status`: what yi is running, and the command that stops each row.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use yi_runtime::lane::SlotView;

use crate::Args;

pub(crate) const ANSWER: Duration = Duration::from_secs(5);

pub(crate) fn reachable(socket: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(socket).is_ok()
}

pub(crate) fn ask(
    socket: &Path,
    method: &str,
    params: Value,
    within: Duration,
) -> Result<Value, String> {
    let line = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    crate::worker::ask(socket, &line.to_string(), within)
}

pub(crate) fn query(socket: &Path, within: Duration) -> Option<Value> {
    ask(socket, "_yi/ps", json!({}), within).ok()
}

struct LaneRow {
    slot: String,
    orphan: bool,
    holder: String,
    line: String,
    stop: String,
}

pub(crate) fn run(args: &Args) -> i32 {
    let socket = crate::shells::daemon_socket(args);
    let inventory = query(&socket, ANSWER);
    let sessions: Vec<Value> = inventory
        .as_ref()
        .and_then(|ps| ps.get("sessions"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let lanes = lane_rows(args, &socket);
    let watchers = watcher_rows(args);
    if args.json {
        let daemon = inventory.as_ref().map(|ps| {
            json!({
                "pid": ps.get("pid"),
                "version": ps.get("version"),
                "socket": ps.get("socket"),
                "keeps": ps.get("keeps"),
                "stays": ps.get("stays"),
            })
        });
        let lanes_json: Vec<Value> = lanes
            .iter()
            .map(|row| {
                json!({
                    "slot": row.slot,
                    "orphan": row.orphan,
                    "holder": row.holder,
                    "line": row.line,
                    "stop": row.stop,
                })
            })
            .collect();
        let watchers_json: Vec<Value> = watchers
            .iter()
            .map(|(line, id)| json!({"id": id, "line": line, "stop": format!("yi watch cancel {id}")}))
            .collect();
        let sessions_json: Vec<Value> = sessions
            .iter()
            .map(|row| {
                let mut row = row.clone();
                if let Some(id) = row
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                {
                    row["stop"] = json!(format!("yi kill {id}"));
                }
                row
            })
            .collect();
        let out = json!({
            "daemon": daemon,
            "sessions": sessions_json,
            "lanes": lanes_json,
            "watchers": watchers_json,
        });
        return match serde_json::to_string_pretty(&out) {
            Ok(text) => {
                println!("{text}");
                0
            }
            Err(error) => {
                eprintln!("error: {error}");
                1
            }
        };
    }
    print_rows(&socket, inventory.as_ref(), &sessions, &lanes, &watchers);
    0
}

fn print_rows(
    socket: &Path,
    inventory: Option<&Value>,
    sessions: &[Value],
    lanes: &[LaneRow],
    watchers: &[(String, String)],
) {
    let now = yi_runtime::session_store::now_ms();
    match inventory {
        Some(ps) => {
            let pid = ps
                .get("pid")
                .and_then(Value::as_u64)
                .map_or_else(|| "?".to_owned(), |pid| pid.to_string());
            let version = ps.get("version").and_then(Value::as_str).unwrap_or("");
            println!(
                "daemon    pid {pid}  yi {version}  {}  stop: yi kill",
                yi_runtime::lane::land::tilde(socket)
            );
            let keeps = ps.get("keeps").and_then(Value::as_array);
            let keeps = keeps.into_iter().flatten().chain(ps.get("stays"));
            for why in keeps.filter_map(Value::as_str) {
                println!("kept up   {why}");
            }
        }
        None => println!(
            "daemon    not running  {}",
            yi_runtime::lane::land::tilde(socket)
        ),
    }
    for row in sessions {
        let id = row
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let name = row
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .map_or_else(String::new, |name| format!("  \"{name}\""));
        let cwd = row.get("cwd").and_then(Value::as_str).unwrap_or_default();
        let age = row
            .get("lastEventMs")
            .and_then(Value::as_u64)
            .map_or_else(String::new, |at| {
                format!(
                    "  {}",
                    yi_runtime::session_store::age_label(now.saturating_sub(at))
                )
            });
        println!(
            "session   {id}{name}  {}  {}{age}  stop: yi kill {id}",
            yi_runtime::lane::land::tilde(Path::new(cwd)),
            state_words(row)
        );
    }
    for lane in lanes {
        if lane.stop.is_empty() {
            println!("{}", lane.line);
        } else {
            println!("{}  stop: {}", lane.line, lane.stop);
        }
    }
    for (line, id) in watchers {
        println!("watcher   {line}  stop: yi watch cancel {id}");
    }
    if inventory.is_none() && sessions.is_empty() && lanes.is_empty() && watchers.is_empty() {
        println!("nothing is running under yi");
    }
}

fn state_words(row: &Value) -> String {
    let mut words = Vec::new();
    if row.get("running").and_then(Value::as_bool) == Some(true) {
        words.push("running");
    }
    if row.get("attached").and_then(Value::as_bool) == Some(true) {
        words.push("attached");
    }
    if words.is_empty() {
        words.push("idle");
    }
    words.join(", ")
}

fn lane_rows(args: &Args, socket: &Path) -> Vec<LaneRow> {
    let Ok(pool) = yi_runtime::lane::Pool::open(
        crate::home(),
        &crate::effective_cwd(args),
        crate::lanes::lane_slots(),
    ) else {
        return Vec::new();
    };
    let Ok(views) = pool.list() else {
        return Vec::new();
    };
    let ledger = yi_runtime::slash::read_daemon_ledger(socket);
    views
        .iter()
        .filter_map(|view| match view {
            SlotView::Idle { .. } => None,
            SlotView::Held { slot, holder, .. } => Some(LaneRow {
                slot: slot.to_string(),
                orphan: false,
                holder: holder.session.clone(),
                line: yi_runtime::lane::land::lane_line(view, ledger.as_ref()),
                stop: session_stop(&holder.session),
            }),
            SlotView::Orphan { slot, holder, .. } => Some(LaneRow {
                slot: slot.to_string(),
                orphan: true,
                holder: holder.session.clone(),
                line: yi_runtime::lane::land::lane_line(view, ledger.as_ref()),
                stop: format!("yi lanes reap {slot}"),
            }),
        })
        .collect()
}

fn session_stop(session: &str) -> String {
    if session.is_empty() || session.starts_with("pid-") {
        String::new()
    } else {
        format!("yi kill {session}")
    }
}

fn watcher_rows(args: &Args) -> Vec<(String, String)> {
    let session_dir = crate::default_session_dir(args);
    let now = yi_runtime::session_store::now_ms();
    crate::watch::active_watchers(&session_dir)
        .into_iter()
        .map(|(session, job)| {
            let line = format!(
                "{}  (session {session})",
                yi_runtime::schedule::watcher::render_row(&job, now)
            );
            (line, job.id)
        })
        .collect()
}
