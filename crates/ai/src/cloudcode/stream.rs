use tokio::sync::mpsc::Sender;
use yi_types::event::AssistantMessageEvent;
use yi_types::model::Model;

use super::Mapper;
use crate::breakpoints::Encoded;
use crate::json_salvage::parse_json_with_repair;

pub(super) fn run_request(
    model: &Model,
    body: &Encoded,
    wire: crate::request::Wire<'_>,
    sender: &Sender<AssistantMessageEvent>,
) -> Result<(), String> {
    let url = format!(
        "{}/v1internal:streamGenerateContent?alt=sse",
        model.base_url.trim_end_matches('/')
    );
    let mut mapper = Mapper::new(model);
    let _ = sender.blocking_send(mapper.start_event());
    let retried = crate::request::waiting(sender);
    let retry = crate::request::Retry::new(model.read_timeout(), wire.stop, &retried);
    let stripped = crate::request::Stripped::default();
    let headers = crate::request::merge_headers(
        crate::request::headers_for(
            model,
            [
                yi_oauth::clients::antigravity_headers(wire.api_key),
                vec![("accept", "text/event-stream".to_owned())],
            ]
            .concat(),
        ),
        wire.extra.to_vec(),
    );
    let pumped = crate::request::pump_sse_with_resend(
        wire.stop,
        &retry,
        || {
            crate::request::send_stripping_cache(
                &url,
                &headers,
                body,
                wire.proxy,
                &retry,
                &stripped,
                wire.codex_turn_state,
                false,
            )
        },
        |sse| {
            let data = sse.data.trim();
            if data.is_empty() {
                return Ok(true);
            }
            let payload = parse_json_with_repair(data).map_err(|error| {
                format!(
                    "Could not parse generateContent SSE event: {error}: {}",
                    data.chars().take(200).collect::<String>()
                )
            })?;
            for event in mapper.push_frame(&payload) {
                let _ = sender.blocking_send(event);
            }
            Ok(true)
        },
    );
    crate::request::record_stripped(&mut mapper.output, &stripped);
    if let Err(message) = pumped {
        let message = crate::request::auth_hint(&message, wire.oauth, &model.provider);
        let _ = sender.blocking_send(mapper.fail(&hint(message, &model.provider)));
        return Ok(());
    }
    for event in mapper.finish() {
        let _ = sender.blocking_send(event);
    }
    Ok(())
}

/// A model this account does not serve is the one failure with a next step, because the account's
/// list is fetched rather than shipped.
fn hint(message: String, provider: &str) -> String {
    if message.starts_with("HTTP 404") {
        format!("{message} — no such model on this account; run: yi catalog refresh {provider}")
    } else {
        message
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_unknown_model_names_the_refresh_verb() {
        assert_eq!(
            super::hint("HTTP 404: not found".to_owned(), "antigravity"),
            "HTTP 404: not found — no such model on this account; run: yi catalog refresh antigravity"
        );
        assert_eq!(
            super::hint("HTTP 429: slow down".to_owned(), "antigravity"),
            "HTTP 429: slow down"
        );
    }
}
