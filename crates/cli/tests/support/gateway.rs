use std::io::{BufReader, Write};
use std::sync::{Arc, Mutex};

use crate::loopback::{read_request, reply};

pub type Seen = Arc<Mutex<Vec<String>>>;

const ANSWER: &str = concat!(
    "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"m1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"pong\"},\"finish_reason\":null}]}\n\n",
    "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"m1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    "data: [DONE]\n\n",
);

/// A chat-completions server on loopback that answers `pong` and keeps every request whole.
pub fn chat_gateway() -> std::io::Result<(u16, Seen)> {
    gateway_with(|_| ANSWER.to_owned())
}

/// The `pong` stream [`chat_gateway`] sends.
#[allow(dead_code, reason = "the shared harness serves several test binaries")]
pub fn gateway_pong() -> String {
    ANSWER.to_owned()
}

/// The stream of one `ipython` call running `code`.
#[allow(dead_code, reason = "the shared harness serves several test binaries")]
pub fn ipython_call(code: &str) -> String {
    let arguments = serde_json::json!({"code": code}).to_string();
    let call = serde_json::json!({"index": 0, "id": "call1", "type": "function",
        "function": {"name": "ipython", "arguments": arguments}});
    let chunk = |delta: serde_json::Value, finish: serde_json::Value| {
        let choice = serde_json::json!({"index": 0, "delta": delta, "finish_reason": finish});
        let body = serde_json::json!({"id": "c2", "object": "chat.completion.chunk",
            "model": "m1", "choices": [choice]});
        format!("data: {body}\n\n")
    };
    let opening = chunk(
        serde_json::json!({"role": "assistant", "tool_calls": [call]}),
        serde_json::Value::Null,
    );
    let closing = chunk(serde_json::json!({}), serde_json::json!("tool_calls"));
    format!("{opening}{closing}data: [DONE]\n\n")
}

/// As [`chat_gateway`], streaming what `answer` picks for each request instead of `pong`.
pub fn gateway_with(answer: fn(&str) -> String) -> std::io::Result<(u16, Seen)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let seen: Seen = Arc::default();
    let kept = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let request = read_request(&mut reader);
            let answer = reply("200 OK", "text/event-stream", &answer(&request));
            let _ = reader.get_mut().write_all(answer.as_bytes());
            if let Ok(mut all) = kept.lock() {
                all.push(request);
            }
        }
    });
    Ok((port, seen))
}

/// A `config.json` under `home` naming the gateway on `port` as provider `localgw`, model `m1`.
pub fn use_gateway(home: &std::path::Path, port: u16) -> std::io::Result<()> {
    let provider = serde_json::json!({"localgw": {
        "baseUrl": format!("http://127.0.0.1:{port}/v1"), "apiKey": "sk-placeholder",
        "models": [{"id": "m1", "name": "Model One", "contextWindow": 200000, "maxTokens": 32000}],
    }});
    let config = serde_json::json!({"kernel": {"prewarm": false}, "providers": provider});
    std::fs::create_dir_all(home.join(".yi"))?;
    std::fs::write(home.join(".yi/config.json"), config.to_string())
}

/// Whether some request whose body carries `marker` also carries `text`.
pub fn asked_with(seen: &Seen, marker: &str, text: &str) -> bool {
    let requests = seen.lock().map(|all| all.clone()).unwrap_or_default();
    requests
        .iter()
        .any(|request| request.contains(marker) && request.contains(text))
}
