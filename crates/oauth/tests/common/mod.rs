//! A loopback HTTP endpoint answering a scripted (status, body) per request.

use std::io::{BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

#[path = "../../../types/tests/support/loopback.rs"]
mod loopback;
#[path = "../../../types/tests/support/threads.rs"]
pub mod threads;
#[allow(
    unused_imports,
    reason = "not every test binary parses a JSON request body"
)]
pub use loopback::json_body;
use loopback::read_request;

pub type Res<T = ()> = Result<T, Box<dyn std::error::Error>>;

pub type Seen = Arc<Mutex<Vec<String>>>;

/// `scripts/claude_oauth_fixture.py` writes this file and, run by hand, compares it with an
/// installed Claude Code.
#[allow(
    dead_code,
    reason = "only the claude login tests load the claude oauth fixture"
)]
pub fn claude_fixture() -> Res<Value> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/claude_oauth_2.1.336.json"
    );
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

/// Answers each request with the next scripted reply and closes; past the script the port
/// refuses. A request is recorded as raw bytes before the response is sent.
pub fn serve(script: Vec<(u16, Value)>) -> Res<(u16, Seen)> {
    let script = script
        .into_iter()
        .map(|(status, body)| {
            let bytes = match body {
                Value::String(raw) => raw.into_bytes(),
                json => json.to_string().into_bytes(),
            };
            (status, bytes, String::new())
        })
        .collect();
    serve_script(script)
}

#[allow(
    dead_code,
    reason = "not every test binary serves a gzip token response"
)]
pub fn serve_gzip(script: Vec<(u16, Vec<u8>)>) -> Res<(u16, Seen)> {
    let script = script
        .into_iter()
        .map(|(status, bytes)| (status, bytes, "content-encoding: gzip\r\n".to_owned()))
        .collect();
    serve_script(script)
}

fn serve_script(script: Vec<(u16, Vec<u8>, String)>) -> Res<(u16, Seen)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let seen: Seen = Arc::default();
    let log = Arc::clone(&seen);
    threads::spawn(move || {
        for (status, body, encoding) in script {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut reader = BufReader::new(stream);
            let request = read_request(&mut reader);
            let mut stream = reader.into_inner();
            if let Ok(mut log) = log.lock() {
                log.push(request);
            }
            let head = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n{encoding}connection: close\r\ncontent-length: {}\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.shutdown(std::net::Shutdown::Write);
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            while stream
                .read(&mut [0u8; 4096])
                .map(|n| n > 0)
                .unwrap_or(false)
            {}
        }
    });
    Ok((port, seen))
}
