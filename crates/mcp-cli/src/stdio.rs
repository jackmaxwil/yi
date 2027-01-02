use std::io::{BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::time::Duration;

use serde_json::{Map, Value};

use crate::http::{SILENCE, capped_line};

// Incident: a server that logs over stdout would otherwise spin this loop
// forever waiting for an id that is never coming.
const MAX_SKIPPED_MESSAGES: u32 = 256;

/// MCP stdio framing: one JSON message per line, no embedded newlines.
pub struct StdioTransport {
    child: Child,
    stdin: ChildStdin,
    /// Each line the server says, read on a thread of its own, since a pipe read has no limit.
    said: Receiver<std::io::Result<Vec<u8>>>,
    silence: Duration,
}

fn say(stdout: ChildStdout, line: &SyncSender<std::io::Result<Vec<u8>>>) {
    let mut stdout = BufReader::new(stdout);
    loop {
        let next = capped_line(&mut stdout);
        let over = !matches!(&next, Ok(line) if !line.is_empty());
        if line.send(next).is_err() || over {
            return;
        }
    }
}

/// Invariant: a server runs from `~/.yi`, the host's own config dir, never the workspace: `npx`
/// and any relative command resolve against cwd, and the workspace is what a cell can write.
fn server_cwd() -> std::path::PathBuf {
    let home = crate::home_dir();
    let yi = home.join(".yi");
    if yi.is_dir() { yi } else { home }
}

impl StdioTransport {
    pub fn spawn(command: &str, args: &[String], env: &Map<String, Value>) -> Result<Self, String> {
        let cwd = server_cwd();
        #[expect(
            clippy::disallowed_methods,
            reason = "an MCP stdio server is a child process by definition (design §7.6)"
        )]
        let mut builder = Command::new(command);
        builder.args(args).current_dir(&cwd);
        for variable in yi_types::HOST_ONLY_VARS {
            builder.env_remove(variable);
        }
        for (key, value) in env {
            if let Some(text) = value.as_str() {
                builder.env(key, text);
            }
        }
        let mut child = builder
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| {
                format!(
                    "could not start `{command}` (MCP servers start in {}; use an absolute path or one on PATH): {error}",
                    cwd.display()
                )
            })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "child stdin was not piped".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "child stdout was not piped".to_owned())?;
        let (line, said) = std::sync::mpsc::sync_channel(0);
        std::thread::Builder::new()
            .spawn(move || say(stdout, &line))
            .map_err(|error| {
                let _ = child.kill();
                let _ = child.wait();
                format!("`{command}` could not be read: {error}")
            })?;
        Ok(Self {
            child,
            stdin,
            said,
            silence: SILENCE,
        })
    }

    pub fn send(&mut self, message: &Value) -> Result<(), String> {
        let line = serde_json::to_string(message).map_err(|error| error.to_string())?;
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|()| self.stdin.write_all(b"\n"))
            .and_then(|()| self.stdin.flush())
            .map_err(|error| format!("write to server failed: {error}"))
    }

    pub fn round_trip(&mut self, message: &Value, id: u64) -> Result<Value, String> {
        self.send(message)?;
        let mut skipped: u32 = 0;
        loop {
            let line = match self.said.recv_timeout(self.silence) {
                Ok(line) => line.map_err(|error| format!("read from server failed: {error}"))?,
                Err(RecvTimeoutError::Timeout) => {
                    let silent = self.silence.as_secs();
                    return Err(format!("server said nothing for {silent} s"));
                }
                Err(RecvTimeoutError::Disconnected) => Vec::new(),
            };
            if line.is_empty() {
                return Err("server closed the stream before replying".to_owned());
            }
            let trimmed = line.trim_ascii();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(parsed) = serde_json::from_slice::<Value>(trimmed) else {
                skipped = skipped.saturating_add(1);
                if skipped > MAX_SKIPPED_MESSAGES {
                    return Err("server sent no reply to the request".to_owned());
                }
                continue;
            };
            if parsed.get("id").and_then(Value::as_u64) == Some(id) {
                return Ok(parsed);
            }
            skipped = skipped.saturating_add(1);
            if skipped > MAX_SKIPPED_MESSAGES {
                return Err("server sent no reply to the request".to_owned());
            }
        }
    }

    pub fn close(mut self) {
        drop(self.stdin);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Dies with `yi mcp` waiting for ever on a server that took the request and says nothing.
    #[test]
    fn a_silent_server_ends_the_call() -> Result<(), String> {
        let args = ["-c", "sleep 20"].map(str::to_owned);
        let mut transport = StdioTransport::spawn("/bin/sh", &args, &Map::new())?;
        transport.silence = Duration::from_secs(1);
        let reply = transport.round_trip(&json!({"jsonrpc": "2.0", "id": 1}), 1);
        transport.close();
        assert_eq!(reply, Err("server said nothing for 1 s".to_owned()));
        Ok(())
    }

    #[test]
    fn a_tool_argument_holding_a_newline_cannot_break_framing()
    -> Result<(), Box<dyn std::error::Error>> {
        let message = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": "write", "arguments": {"text": "one\ntwo\r\nthree"}},
        });
        let line = serde_json::to_string(&message)?;
        assert!(!line.contains('\n'));
        assert!(!line.contains('\r'));
        Ok(())
    }
}
