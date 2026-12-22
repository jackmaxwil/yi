use std::io::{Read, Write};
use std::net::TcpListener;

use serde_json::json;
use yi_types::model::{LlmContext, Model};

type Res = crate::harness::Res;
use crate::harness::drain;

fn serve_once() -> Result<(u16, std::thread::JoinHandle<String>), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let handle = std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return String::new();
        };
        let mut buf = [0u8; 8192];
        let read = stream.read(&mut buf).unwrap_or(0);
        let request = String::from_utf8_lossy(&buf[..read]).into_owned();
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\r\n");
        request
    });
    Ok((port, handle))
}

fn model(
    api: &str,
    provider: &str,
    port: u16,
    headers: serde_json::Value,
) -> Result<Model, Box<dyn std::error::Error>> {
    Ok(serde_json::from_value(json!({
        "id": "probe",
        "name": "probe",
        "api": api,
        "provider": provider,
        "baseUrl": format!("http://127.0.0.1:{port}"),
        "reasoning": false,
        "input": ["text"],
        "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0},
        "contextWindow": 1000,
        "maxTokens": 16,
        "headers": headers
    }))?)
}

fn context() -> LlmContext {
    crate::harness::empty_context()
}

/// A gateway that wants its own auth header had no way to ask for one: `headers` was
/// in the model schema with no consumer, so a catalog overlay carrying it changed nothing.
#[test]
fn a_catalog_overlay_header_reaches_the_messages_wire() -> Res {
    let (port, handle) = serve_once()?;
    let model = model(
        "anthropic-messages",
        "anthropic",
        port,
        json!({"x-gateway-tenant": "acme", "anthropic-beta": "probe-beta"}),
    )?;
    let options = yi_ai::anthropic::AnthropicOptions::default();
    drain(|| yi_ai::anthropic::stream(&model, &context(), &options, "key-1"))?;
    let request = handle.join().map_err(|_| "server thread")?;
    let lower = request.to_ascii_lowercase();
    assert!(lower.contains("x-gateway-tenant: acme"), "{request}");
    assert!(lower.contains("anthropic-beta: probe-beta"), "{request}");
    assert!(lower.contains("x-api-key: key-1"), "{request}");
    Ok(())
}

/// Without case-insensitive replacement an overlay `Authorization` would be sent beside
/// the adapter's own, and ureq sends both: the gateway then reads whichever it likes.
#[test]
fn an_overlay_name_replaces_the_adapter_header_once() -> Res {
    let (port, handle) = serve_once()?;
    let model = model(
        "anthropic-messages",
        "anthropic",
        port,
        json!({"X-Api-Key": "overlay-key"}),
    )?;
    let options = yi_ai::anthropic::AnthropicOptions::default();
    drain(|| yi_ai::anthropic::stream(&model, &context(), &options, "adapter-key"))?;
    let request = handle.join().map_err(|_| "server thread")?;
    let lower = request.to_ascii_lowercase();
    assert_eq!(lower.matches("x-api-key:").count(), 1, "{request}");
    assert!(lower.contains("overlay-key"), "{request}");
    assert!(!lower.contains("adapter-key"), "{request}");
    Ok(())
}

/// The OpenAI-style adapters build their bearer in a different function; wiring only the
/// Anthropic path would leave every OpenRouter and `openai-codex` gateway header silently dropped.
#[test]
fn the_openai_paths_carry_the_overlay_too() -> Res {
    for (api, path) in [
        ("openai-completions", "chat/completions"),
        ("openai-responses", "responses"),
    ] {
        let (port, handle) = serve_once()?;
        let model = model(api, "openai", port, json!({"x-gateway-tenant": "acme"}))?;
        let options = yi_ai::openai::OpenAiOptions::default();
        drain(|| {
            if api == "openai-completions" {
                yi_ai::openai::stream(&model, &context(), &options, "key-1")
            } else {
                yi_ai::openai_responses::stream(&model, &context(), &options, "key-1")
            }
        })?;
        let request = handle.join().map_err(|_| "server thread")?;
        let lower = request.to_ascii_lowercase();
        assert!(lower.contains(path), "{api} hit the wrong route: {request}");
        assert!(lower.contains("x-gateway-tenant: acme"), "{api}: {request}");
        assert!(
            lower.contains("authorization: bearer key-1"),
            "{api}: {request}"
        );
    }
    Ok(())
}

/// A model with no `headers` must send exactly what it sent before this seam existed.
#[test]
fn a_model_without_headers_is_unchanged() -> Res {
    let (port, handle) = serve_once()?;
    let model = model(
        "anthropic-messages",
        "anthropic",
        port,
        serde_json::Value::Null,
    )?;
    let options = yi_ai::anthropic::AnthropicOptions::default();
    drain(|| yi_ai::anthropic::stream(&model, &context(), &options, "key-1"))?;
    let request = handle.join().map_err(|_| "server thread")?;
    let lower = request.to_ascii_lowercase();
    assert!(lower.contains("x-api-key: key-1"), "{request}");
    assert!(lower.contains("anthropic-version:"), "{request}");
    Ok(())
}

/// An overlay that blanks a header must actually remove it: ureq sets an empty value
/// as `name: `, and a provider reading `x-api-key: ` sees a malformed key, not none.
#[test]
fn an_empty_overlay_value_removes_the_header() -> Res {
    let (port, handle) = serve_once()?;
    let model = model(
        "anthropic-messages",
        "anthropic",
        port,
        json!({"x-api-key": ""}),
    )?;
    let options = yi_ai::anthropic::AnthropicOptions::default();
    drain(|| yi_ai::anthropic::stream(&model, &context(), &options, "adapter-key"))?;
    let request = handle.join().map_err(|_| "server thread")?;
    let lower = request.to_ascii_lowercase();
    assert!(!lower.contains("x-api-key"), "{request}");
    Ok(())
}

#[test]
fn a_response_turn_state_is_captured_and_sent_on_the_next_request() -> Res {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for index in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                return requests;
            };
            // Incident: closing on an unread body reset the link, and the client's retry took the second place.
            let mut request = String::new();
            while !request.ends_with('}') {
                let mut buf = [0u8; 16384];
                match stream.read(&mut buf) {
                    Ok(read) if read > 0 => {
                        request.push_str(&String::from_utf8_lossy(&buf[..read]))
                    }
                    _ => break,
                }
            }
            requests.push(request);
            let token = if index == 0 {
                "x-codex-turn-state: token-reference\r\n"
            } else {
                ""
            };
            let payload = b"data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp-test\",\"status\":\"completed\",\"output\":[]}}\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n{token}\r\n",
                payload.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.write_all(payload);
        }
        requests
    });
    let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
    let options = yi_ai::openai::OpenAiOptions {
        codex_turn_state: Some(std::sync::Arc::clone(&slot)),
        ..Default::default()
    };
    let model = model("openai-responses", "openai", port, serde_json::Value::Null)?;
    for _ in 0..2 {
        let mut next = options.clone();
        if let Ok(held) = slot.lock()
            && let Some(token) = held.as_deref()
        {
            next.extra_headers = vec![("x-codex-turn-state".to_owned(), token.to_owned())];
        }
        drain(|| yi_ai::openai_responses::stream(&model, &context(), &next, "key-test"))?;
    }
    let requests = server.join().map_err(|_| "server thread")?;
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert!(
        requests[1].contains("x-codex-turn-state: token-reference"),
        "{}",
        requests[1]
    );
    Ok(())
}
