use std::io::{BufReader, Write};
use std::sync::{Arc, Mutex};

use crate::loopback::{read_request, reply};

pub type Seen = Arc<Mutex<Vec<String>>>;

const ANSWER: &str = concat!(
    "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"m1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"pong\"},\"finish_reason\":null}]}\n\n",
    "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"m1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    "data: [DONE]\n\n",
);

/// A server on loopback that keeps every request whole and answers each with `answer`'s
/// content type and body for its request line.
pub fn serve(
    answer: impl Fn(&str) -> (&'static str, String) + Send + 'static,
) -> std::io::Result<(u16, Seen)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let seen: Seen = Arc::default();
    let kept = Arc::clone(&seen);
    crate::threads::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let request = read_request(&mut reader);
            let (content_type, body) = answer(request.lines().next().unwrap_or_default());
            let answer = reply("200 OK", content_type, &body);
            let _ = reader.get_mut().write_all(answer.as_bytes());
            if let Ok(mut all) = kept.lock() {
                all.push(request);
            }
        }
    });
    Ok((port, seen))
}

/// A chat-completions server on loopback that answers `pong` and keeps every request whole.
pub fn chat_gateway() -> std::io::Result<(u16, Seen)> {
    serve(|_| ("text/event-stream", ANSWER.to_owned()))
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
