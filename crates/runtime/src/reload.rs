use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

const TIMEOUT: Duration = Duration::from_secs(30);
pub const QUEUED: &str = "Reload queued. Current activity:";

#[derive(Debug, Clone)]
pub struct ReloadTool {
    socket: PathBuf,
}

pub fn wire(wiring: &crate::wiring::RuntimeWiring, tools: &mut Vec<Arc<dyn yi_tools::Tool>>) {
    if wiring.depth == 0 && wiring.parent_link.is_none() {
        let socket = wired_socket(wiring);
        tools.push(Arc::new(ReloadTool { socket }));
    }
}

pub fn wired_socket(wiring: &crate::wiring::RuntimeWiring) -> PathBuf {
    socket_for_home(&wiring.home)
}

pub fn socket_for_home(home: &Path) -> PathBuf {
    let default = crate::slash::daemon_socket();
    let home = home.join(".yi").join("daemon.sock");
    if default.is_file() || !home.is_file() {
        default
    } else {
        home
    }
}

/// The one `_yi/worker_replace` request loop shared by `yi worker replace` and the reload tool.
pub fn daemon_ask(socket: &Path, line: &str, within: Duration) -> Result<Value, String> {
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

impl ReloadTool {
    fn request(&self, params: Value) -> Result<String, String> {
        let request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "_yi/worker_replace",
            "params": params,
        });
        let answer = match daemon_ask(&self.socket, &request.to_string(), TIMEOUT) {
            Ok(answer) => answer,
            Err(error) if error.contains("already serving") => {
                return Ok(format!("Already serving the installed build: {error}"));
            }
            Err(error) => return Err(error),
        };
        if let Some(waiting) = answer.get("waiting") {
            return Ok(waiting_text(waiting));
        }
        Ok(result_text(&answer))
    }

    fn reload(&self, _cwd: &Path) -> Result<String, String> {
        self.request(json!({"acceptKernelLoss": false}))
    }
}

fn waiting_text(held: &Value) -> String {
    let waiting: Vec<&str> = held
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut text = QUEUED.to_owned();
    for why in waiting {
        text.push_str(&format!("\n  - {why}"));
    }
    if text.contains("snapshot cannot hold") {
        text.push_str("\nSave the values or have the user authorize losing unsaved kernel state with /reload --accept-kernel-loss.");
    }
    text
}

fn result_text(result: &Value) -> String {
    let failed = result
        .get("failed")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let failed_lines = result
        .get("failed")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|why| format!("\n  not loaded: {why}"))
        .collect::<String>();
    if let Some(version) = result.get("version").and_then(Value::as_str) {
        let pid = result
            .get("pid")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        let binary = result
            .get("binary")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let sessions = result
            .get("sessions")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        return format!(
            "Hot reloaded: server pid {pid} now serves yi {version} from {binary}; {sessions} session(s) resumed, {failed} failed.{failed_lines}"
        );
    }
    if let Some(to) = result.get("to").and_then(Value::as_u64) {
        let from = result
            .get("from")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        let binary = result
            .get("binary")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let sessions = result
            .get("sessions")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        return format!(
            "Hot reloaded: worker generation {from} -> {to} serving {binary}; {sessions} session(s) resumed from the ledger, {failed} failed.{failed_lines}"
        );
    }
    if let Some(waiting) = result.get("waiting") {
        return waiting_text(waiting);
    }
    format!("Hot reload completed: {result}")
}

#[cfg(test)]
fn load_messages(output: &yi_tools::ToolOutput) -> String {
    output
        .result
        .content
        .iter()
        .filter_map(|content| match content {
            yi_types::message::Content::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl yi_tools::Tool for ReloadTool {
    fn name(&self) -> &str {
        "reload"
    }

    fn description(&self) -> &str {
        "Hot-reload the running Yi server and this session onto the newly installed yi binary with one call. Call once after installing a new build; the daemon queues the swap and performs it when this turn is idle, then resumes the session automatically. Guide: read(\"yi://skills/reload\")."
    }

    fn schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }

    fn table_schema(&self) -> Value {
        yi_tools::shape_only(&self.schema())
    }

    fn kind(&self) -> yi_tools::ToolKind {
        yi_tools::ToolKind::Write
    }

    fn validate(&self, _input: &Map<String, Value>) -> Result<(), String> {
        Ok(())
    }

    fn execute(
        &self,
        _input: Map<String, Value>,
        context: &yi_tools::ToolContext,
    ) -> yi_tools::ToolOutput {
        match self.reload(&context.cwd) {
            Ok(text) => yi_tools::text_output(text),
            Err(error) => yi_tools::error_output(format!("reload failed: {error}")),
        }
    }
}

#[cfg(unix)]
#[cfg(test)]
mod tests {
    use super::ReloadTool;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::time::Duration;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn reload_queues_waiting_and_reports_result() -> TestResult {
        let waiting = super::waiting_text(&serde_json::json!(["session 1 is running a turn"]));
        assert!(waiting.contains("Reload queued"));
        assert!(waiting.contains("session 1 is running a turn"));
        let result = super::result_text(&serde_json::json!({
            "from": 1, "to": 2, "binary": "/tmp/yi", "sessions": ["s1"], "failed": ["s2"]
        }));
        assert!(result.contains("worker generation 1 -> 2"));
        assert!(result.contains("not loaded: s2"));
        let dir = std::env::temp_dir().join(format!("yi-reload-test-{}", std::process::id()));
        let _gone = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".yi"))?;
        let socket = dir.join("daemon.sock");
        let Ok(listener) = UnixListener::bind(&socket) else {
            let _ = std::fs::remove_dir_all(dir);
            return Ok(());
        };
        const RESPONSE: &str = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"busy","data":{"waiting":["session 1 is running a turn"]}}}"#;
        let handle = crate::threads::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return String::new();
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut line = String::new();
            {
                let mut reader = BufReader::new(&stream);
                let _ = reader.read_line(&mut line);
            }
            let _ = writeln!(stream, "{RESPONSE}");
            line
        });
        let tool = ReloadTool { socket };
        let output = <ReloadTool as yi_tools::Tool>::execute(
            &tool,
            serde_json::Map::new(),
            &yi_tools::ToolContext::new(dir.clone()),
        );
        assert!(!output.is_error, "{}", super::load_messages(&output));
        assert!(super::load_messages(&output).contains("Reload queued"));
        assert!(super::load_messages(&output).contains("session 1 is running a turn"));
        let request = handle.join().unwrap_or_default();
        assert!(request.contains(r#""acceptKernelLoss":false"#), "{request}");
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }
}
