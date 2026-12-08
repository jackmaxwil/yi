//! `yi worker replace`: swap one root's worker for a freshly built binary, or without `--binary`
//! the whole server onto the file now at its own path; sessions resume from the ledger.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::Args;

/// Past the daemon's own worst case: a server handover's probe, inventory, prepare, retire, ready
/// line and rollback restore in a row.
const ANSWER_MAX: Duration = Duration::from_secs(300);

pub(crate) fn run(args: &Args) -> i32 {
    let socket = crate::shells::daemon_socket(args);
    let params = match args.binary.as_deref() {
        Some(_) if args.accept_kernel_loss => {
            eprintln!("error: --accept-kernel-loss applies to the whole server, not with --binary");
            return 2;
        }
        Some(binary) => {
            json!({"cwd": crate::effective_cwd(args).to_string_lossy(), "binary": binary})
        }
        None => json!({"acceptKernelLoss": args.accept_kernel_loss}),
    };
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "_yi/worker_replace",
        "params": params,
    });
    match ask(&socket, &request.to_string(), ANSWER_MAX) {
        Ok(answer) => report(args, &answer),
        Err(why) => {
            if args.if_running && std::os::unix::net::UnixStream::connect(&socket).is_err() {
                println!(
                    "no daemon is running on {}; nothing to replace",
                    socket.display()
                );
                return 0;
            }
            eprintln!("error: {why}");
            1
        }
    }
}

pub(crate) fn ask(socket: &Path, line: &str, within: Duration) -> Result<Value, String> {
    let unreachable = |error: std::io::Error| {
        format!(
            "cannot reach the daemon at {}: {error}; run `yi serve` first",
            socket.display()
        )
    };
    let mut stream = std::os::unix::net::UnixStream::connect(socket).map_err(unreachable)?;
    let _timeout = stream.set_read_timeout(Some(within));
    let mut payload = line.as_bytes().to_vec();
    payload.push(b'\n');
    stream
        .write_all(&payload)
        .map_err(|error| format!("{error}"))?;
    let mut reader = BufReader::new(stream);
    loop {
        let mut answer = String::new();
        let read = reader
            .read_line(&mut answer)
            .map_err(|error| format!("the daemon did not answer: {error}"))?;
        if read == 0 {
            return Err("the daemon closed before it answered".to_owned());
        }
        let Ok(frame) = serde_json::from_str::<Value>(&answer) else {
            continue;
        };
        if frame.get("id").and_then(Value::as_u64) != Some(1) {
            continue;
        }
        if let Some(held) = frame.pointer("/error/data/waiting") {
            return Ok(json!({"waiting": held}));
        }
        if let Some(error) = frame.pointer("/error/message").and_then(Value::as_str) {
            return Err(error.to_owned());
        }
        return Ok(frame.get("result").cloned().unwrap_or(Value::Null));
    }
}

fn report(args: &Args, answer: &Value) -> i32 {
    if args.json {
        println!("{answer}");
        return 0;
    }
    let field = |key: &str| answer.get(key).and_then(Value::as_u64).unwrap_or(0);
    let binary = answer.get("binary").and_then(Value::as_str).unwrap_or("");
    let sessions = answer
        .get("sessions")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let waiting = answer.get("waiting").and_then(Value::as_array);
    if let Some(waiting) = waiting.filter(|waiting| !waiting.is_empty()) {
        println!("the server moves onto the installed build by itself once these finish:");
        for why in waiting.iter().filter_map(Value::as_str) {
            println!("  {why}");
        }
        return 0;
    }
    if let Some(version) = answer.get("version").and_then(Value::as_str) {
        println!(
            "server pid {} now serves yi {version} from {binary}; {sessions} session(s) loaded again",
            field("pid")
        );
        let failed = answer.get("failed").and_then(Value::as_array);
        for why in failed.into_iter().flatten().filter_map(Value::as_str) {
            println!("  not loaded: {why}");
        }
        return 0;
    }
    println!(
        "worker generation {} -> {} serving {binary}; {sessions} session(s) resumed from the ledger",
        field("from"),
        field("to")
    );
    0
}
