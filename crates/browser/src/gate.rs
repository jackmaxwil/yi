//! A page whose every request waits for a verdict: the engine pauses each one (CDP `Fetch`) and
//! the pipe's own reader answers it, so a frame, a picture or a redirect never leaves unjudged.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use serde_json::{Value, json};
use yi_types::cdp::{CdpCommand, CdpMessage};

/// Decides one request a gated page makes, by its address; true lets it leave.
pub type Allow = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// The first number an answer is sent under: far above any the router counts up to.
const FIRST: u64 = 1_000_000_000;

#[derive(Default)]
pub(crate) struct Gate {
    allow: OnceLock<Allow>,
    blocked: AtomicU64,
    answered: AtomicU64,
}

impl Gate {
    pub(crate) fn set(&self, allow: Allow) {
        let _first_wins = self.allow.set(allow);
    }

    /// Requests refused since the last look.
    pub(crate) fn blocked(&self) -> u64 {
        self.blocked.swap(0, Ordering::Relaxed)
    }

    /// The answer to `message` when it is a paused request: let it go on, or fail it.
    /// Invariant: fails closed. With no verdict set, or no address to judge, the request fails.
    pub(crate) fn answer(&self, message: &CdpMessage) -> Option<Vec<u8>> {
        if message.method.as_deref() != Some("Fetch.requestPaused") {
            return None;
        }
        let request = message.params.get("requestId").cloned().unwrap_or_default();
        let url = message
            .params
            .pointer("/request/url")
            .and_then(Value::as_str);
        let allowed = (self.allow.get().zip(url)).is_some_and(|(allow, url)| allow(url));
        let (method, params) = if allowed {
            ("Fetch.continueRequest", json!({ "requestId": request }))
        } else {
            self.blocked.fetch_add(1, Ordering::Relaxed);
            let refused = json!({"requestId": request, "errorReason": "BlockedByClient"});
            ("Fetch.failRequest", refused)
        };
        let command = CdpCommand {
            id: FIRST.saturating_add(self.answered.fetch_add(1, Ordering::Relaxed)),
            method: method.to_owned(),
            params,
            session_id: message.session_id.clone(),
        };
        let mut bytes = serde_json::to_vec(&command).ok()?;
        bytes.push(0);
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paused(url: Option<&str>) -> Result<CdpMessage, serde_json::Error> {
        let request = url.map_or(json!({}), |url| json!({ "url": url }));
        serde_json::from_value(json!({
            "method": "Fetch.requestPaused", "sessionId": "S1",
            "params": {"requestId": "interception-7", "request": request},
        }))
    }

    fn said(gate: &Gate, message: &CdpMessage) -> Option<Value> {
        let bytes = gate.answer(message)?;
        serde_json::from_slice(bytes.strip_suffix(&[0])?).ok()
    }

    /// Dies with a request let out unjudged: before any verdict is set, with no address to
    /// judge, or against the verdict; and with a refusal uncounted or sent to the wrong target.
    #[test]
    fn a_paused_request_fails_unless_the_verdict_lets_it_go()
    -> Result<(), Box<dyn std::error::Error>> {
        let gate = Gate::default();
        let open = paused(Some("http://open.example/a"))?;
        let unset = said(&gate, &open).ok_or("no answer")?;
        assert_eq!(unset["method"], "Fetch.failRequest", "no verdict set yet");
        gate.set(Arc::new(|url: &str| url.starts_with("http://open.example")));
        let went = said(&gate, &open).ok_or("no answer")?;
        let expected = json!({"id": FIRST + 1, "method": "Fetch.continueRequest",
            "params": {"requestId": "interception-7"}, "sessionId": "S1"});
        assert_eq!(went, expected);
        let walled = said(&gate, &paused(Some("http://walled.example/a"))?).ok_or("no answer")?;
        assert_eq!(walled["method"], "Fetch.failRequest");
        assert_eq!(walled["params"]["errorReason"], "BlockedByClient");
        let blind = said(&gate, &paused(None)?).ok_or("no answer")?;
        assert_eq!(blind["method"], "Fetch.failRequest", "no address to judge");
        assert_eq!(gate.blocked(), 3);
        assert_eq!(gate.blocked(), 0, "counted once");
        let other: CdpMessage = serde_json::from_value(json!({"method": "Page.frameNavigated"}))?;
        assert_eq!(
            gate.answer(&other),
            None,
            "only a paused request is answered"
        );
        Ok(())
    }
}
