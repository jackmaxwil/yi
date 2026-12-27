//! `yi kill` and `yi stop`: stop one session, or the daemon on this socket.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::Args;

const EXIT_WAIT: Duration = Duration::from_secs(20);
const TICK: Duration = Duration::from_millis(25);

pub(crate) fn run(args: &Args) -> i32 {
    let socket = crate::shells::daemon_socket(args);
    let said = args.prompt.trim().to_owned();
    let turn = args
        .turn
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    if args.turn.is_some() && turn.is_none() {
        eprintln!("error: --turn needs a session id or name");
        return 2;
    }
    if let Some(id) = &turn
        && !said.is_empty()
    {
        eprintln!("error: `yi kill --turn <session>` takes one session; got {id:?} and {said:?}");
        return 2;
    }
    let target = turn.clone().or_else(|| (!said.is_empty()).then_some(said));
    if args.force && target.is_some() {
        eprintln!("error: --force stops the daemon; stop one session with `yi kill <session>`");
        return 2;
    }
    match target {
        Some(target) => stop_session(&socket, &target, turn.is_some()),
        None => stop_daemon(&socket, args.force),
    }
}

pub(crate) fn stop_daemon(socket: &Path, force: bool) -> i32 {
    if !crate::ps::reachable(socket) {
        println!("no yi daemon is running");
        if socket.exists() {
            println!(
                "a dead socket file is left at {}; `yi doctor --fix` removes it",
                socket.display()
            );
        }
        return engine_note();
    }
    let before = crate::ps::query(socket, crate::ps::ANSWER);
    if let Err(why) = crate::ps::ask(
        socket,
        "_yi/shutdown",
        json!({"force": force}),
        crate::ps::ANSWER,
    ) {
        eprintln!("error: {why}");
        return 1;
    }
    if !wait_gone(socket, EXIT_WAIT) {
        eprintln!(
            "error: the daemon at {} did not stop within 20 s; `yi kill --force` takes its workers out at once",
            socket.display()
        );
        return 1;
    }
    let sessions = count(before.as_ref(), "sessions");
    let workers = count(before.as_ref(), "workers");
    let done = if force { "killed" } else { "stopped" };
    println!(
        "{done} the daemon at {}: {sessions} session(s), {workers} worker(s)",
        socket.display()
    );
    engine_note()
}

fn count(before: Option<&Value>, key: &str) -> usize {
    before
        .and_then(|ps| ps.get(key))
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

fn wait_gone(socket: &Path, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if !crate::ps::reachable(socket) {
            return true;
        }
        std::thread::sleep(TICK);
    }
    !crate::ps::reachable(socket)
}

fn engine_note() -> i32 {
    for engine in yi_runtime::local::ENGINES {
        let status = yi_runtime::local::status(crate::home(), engine);
        if status.pid.is_some() || !status.served.is_empty() {
            println!(
                "note: the local {} engine is still running; `yi local stop` stops it",
                engine.name()
            );
        }
    }
    0
}

fn stop_session(socket: &Path, target: &str, turn_only: bool) -> i32 {
    if !crate::ps::reachable(socket) {
        eprintln!(
            "error: no yi daemon is running, so {target:?} is not live; `yi sessions rm {target}` deletes a stored session"
        );
        return 1;
    }
    let Some(inventory) = crate::ps::query(socket, crate::ps::ANSWER) else {
        eprintln!("error: the daemon at {} did not answer", socket.display());
        return 1;
    };
    let sessions = inventory
        .get("sessions")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    match resolve(sessions, target) {
        Resolved::None => {
            eprintln!(
                "error: no session {target:?} is running; `yi ps` lists what is; to ask the model: yi ask kill {target}"
            );
            1
        }
        Resolved::Many(rows) => {
            eprintln!(
                "error: {target:?} names {} sessions; pass the id:",
                rows.len()
            );
            for row in &rows {
                eprintln!(
                    "  {}  {}",
                    row.get("sessionId")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    row.get("cwd").and_then(Value::as_str).unwrap_or_default()
                );
            }
            1
        }
        Resolved::One(row) => stop_one(socket, &row, turn_only),
    }
}

fn stop_one(socket: &Path, row: &Value, turn_only: bool) -> i32 {
    let id = row
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let label = describe(row);
    if turn_only {
        if row.get("running").and_then(Value::as_bool) != Some(true) {
            println!("no turn is running in {label}");
            return 0;
        }
        return done(
            crate::ps::ask(
                socket,
                "session/cancel",
                json!({"sessionId": id}),
                crate::ps::ANSWER,
            ),
            &format!("cancelled the turn of {label}"),
        );
    }
    let _ = crate::ps::ask(
        socket,
        "session/cancel",
        json!({"sessionId": id}),
        crate::ps::ANSWER,
    );
    done(
        crate::ps::ask(
            socket,
            "session/close",
            json!({"sessionId": id}),
            crate::ps::ANSWER,
        ),
        &format!("stopped {label}; its lane is released and the record is kept"),
    )
}

fn done(asked: Result<Value, String>, said: &str) -> i32 {
    match asked {
        Ok(_) => {
            println!("{said}");
            0
        }
        Err(why) => {
            eprintln!("error: {why}");
            1
        }
    }
}

pub(crate) fn describe(row: &Value) -> String {
    let id = row
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let cwd = row.get("cwd").and_then(Value::as_str).unwrap_or_default();
    match row
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
    {
        Some(name) => format!("session {id} ({name:?}) in {cwd}"),
        None => format!("session {id} in {cwd}"),
    }
}

enum Resolved {
    None,
    One(Value),
    Many(Vec<Value>),
}

fn resolve(sessions: &[Value], target: &str) -> Resolved {
    if let Some(row) = sessions
        .iter()
        .find(|row| row.get("sessionId").and_then(Value::as_str) == Some(target))
    {
        return Resolved::One(row.clone());
    }
    let named: Vec<Value> = sessions
        .iter()
        .filter(|row| row.get("name").and_then(Value::as_str) == Some(target))
        .cloned()
        .collect();
    match named.as_slice() {
        [] => Resolved::None,
        [one] => Resolved::One(one.clone()),
        _ => Resolved::Many(named),
    }
}
