use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct ReloadTool {
    socket: PathBuf,
    home: PathBuf,
}

pub fn wire(wiring: &crate::wiring::RuntimeWiring, tools: &mut Vec<Arc<dyn yi_tools::Tool>>) {
    if wiring.depth == 0 && wiring.parent_link.is_none() {
        tools.push(Arc::new(ReloadTool {
            socket: crate::slash::daemon_socket(),
            home: wiring.home.clone(),
        }));
    }
}

impl ReloadTool {
    fn installed_binary(&self) -> Option<PathBuf> {
        let receipt = self.home.join(".yi/install.json");
        let text = std::fs::read_to_string(receipt).ok()?;
        let receipt: Value = serde_json::from_str(&text).ok()?;
        let prefix = receipt.get("prefix")?.as_str()?;
        let binary = Path::new(prefix).join("yi");
        binary.is_file().then_some(binary)
    }

    fn request(&self, params: Value) -> Result<String, String> {
        let mut stream =
            std::os::unix::net::UnixStream::connect(&self.socket).map_err(|error| {
                format!(
                    "cannot reach the yi daemon at {}: {error}",
                    self.socket.display()
                )
            })?;
        let _timeout = stream.set_read_timeout(Some(TIMEOUT));
        let request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "_yi/worker_replace",
            "params": params,
        });
        writeln!(stream, "{request}").map_err(|error| format!("daemon write failed: {error}"))?;
        let mut reader = BufReader::new(stream);
        loop {
            let mut line = String::new();
            let read = reader
                .read_line(&mut line)
                .map_err(|error| format!("the daemon did not answer: {error}"))?;
            if read == 0 {
                return Err("the daemon closed before it answered".to_owned());
            }
            let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if frame.get("id").and_then(Value::as_u64) != Some(1) {
                continue;
            }
            if let Some(held) = frame.pointer("/error/data/waiting") {
                return Ok(waiting_text(held));
            }
            if let Some(message) = frame.pointer("/error/message").and_then(Value::as_str) {
                return Err(message.to_owned());
            }
            return Ok(result_text(frame.get("result").unwrap_or(&Value::Null)));
        }
    }

    fn reload(&self, cwd: &Path) -> Result<String, String> {
        match self.installed_binary() {
            Some(binary) => {
                let params =
                    json!({"cwd": cwd.to_string_lossy(), "binary": binary.to_string_lossy()});
                self.request(params)
            }
            None => self.request(json!({"acceptKernelLoss": true})),
        }
    }
}

fn waiting_text(held: &Value) -> String {
    let waiting: Vec<&str> = held
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut text =
        "Reload queued: the server moves onto the installed build by itself once these finish:"
            .to_owned();
    for why in waiting {
        text.push_str(&format!("\n  - {why}"));
    }
    text.push_str("\nThis session resumes on the new build; no /reload is needed.");
    text
}

fn result_text(result: &Value) -> String {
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
            "Hot reloaded: server pid {pid} now serves yi {version} from {binary}; {sessions} session(s) resumed."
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
            "Hot reloaded: worker generation {from} -> {to} serving {binary}; {sessions} session(s) resumed from the ledger."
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
            "from": 1, "to": 2, "binary": "/tmp/yi", "sessions": ["s1"]
        }));
        assert!(result.contains("worker generation 1 -> 2"));
        let dir = std::env::temp_dir().join(format!("yi-reload-test-{}", std::process::id()));
        let _gone = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".yi"))?;
        let socket = dir.join("daemon.sock");
        let Ok(listener) = UnixListener::bind(&socket) else {
            let _ = std::fs::remove_dir_all(dir);
            return Ok(());
        };
        const RESPONSE: &str = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"busy","data":{"waiting":["session 1 is running a turn"]}}}"#;
        let _handle = std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut line = String::new();
            {
                let mut reader = BufReader::new(&stream);
                let _ = reader.read_line(&mut line);
            }
            let _ = writeln!(stream, "{RESPONSE}");
        });
        let tool = ReloadTool {
            socket,
            home: dir.clone(),
        };
        let output = <ReloadTool as yi_tools::Tool>::execute(
            &tool,
            serde_json::Map::new(),
            &yi_tools::ToolContext::new(dir.clone()),
        );
        assert!(!output.is_error, "{}", super::load_messages(&output));
        assert!(super::load_messages(&output).contains("Reload queued"));
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }
}
