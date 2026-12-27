use super::{
    CACHE_FIELDS, Model, ProxyConfig, QUOTA_STAMP, REFUSED_STAMP, Retry, RetryPolicy, Stripped,
    Wire, agent, announce, at_helper_cap, cache_field, headers_for, host_of, is_retryable_status,
    merge_headers, quota_exhausted, read_timed_out, read_timeout_notice, send_on_pooled,
    server_wait, sleep_in_slices, stream_agent, transport_cause, wait_for,
};

pub type CodexTurnState = std::sync::Arc<std::sync::Mutex<Option<String>>>;

pub fn send_with_retry(
    url: &str,
    headers: &[(String, String)],
    body: &crate::breakpoints::Encoded,
    proxy: Option<&ProxyConfig>,
    retry: &Retry<'_>,
) -> Result<ureq::Response, String> {
    send_stripping_cache(
        url,
        headers,
        body,
        proxy,
        retry,
        &Stripped::default(),
        None,
        false,
    )
}

/// One POST, retried by the policy; a cache-field 400 is asked again without the fields.
#[expect(
    clippy::too_many_arguments,
    reason = "the shared send path carries request, retry, cache and Codex framing state together"
)]
pub fn send_stripping_cache(
    url: &str,
    headers: &[(String, String)],
    body: &crate::breakpoints::Encoded,
    proxy: Option<&ProxyConfig>,
    retry: &Retry<'_>,
    stripped: &Stripped,
    codex_turn_state: Option<&CodexTurnState>,
    codex_compress_body: bool,
) -> Result<ureq::Response, String> {
    let policy = RetryPolicy::default();
    let started = std::time::Instant::now();
    let proxy_config = proxy;
    let proxy = proxy.and_then(|config| config.proxy_for(host_of(url)));
    let (agent, reused) = if yi_oauth::mirror::mirrored(url) {
        (agent(url, proxy_config, retry.deadline), false)
    } else {
        match stream_agent(proxy, retry.deadline, false) {
            (_, true) if at_helper_cap() => (stream_agent(proxy, retry.deadline, true).0, false),
            held => held,
        }
    };
    let mut bare: Option<crate::breakpoints::Encoded> = None;
    let mut serialized = {
        let _span = yi_types::trace::span("ai.serialize");
        body.to_string()
    };
    let mut attempt: u32 = 0;
    loop {
        let carries = |wanted: &str| {
            headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(wanted))
        };
        let mut request = agent.post(url);
        if !carries("accept") {
            request = request.set("accept", "application/json");
        }
        if !carries("content-type") {
            request = request.set("content-type", "application/json");
        }
        for (name, value) in headers {
            request = request.set(name, value);
        }
        let compressed = codex_compress_body.then(|| zstd_raw_frame(serialized.as_bytes()));
        if let Some(bytes) = &compressed {
            request = request.set("host", &header_host(url));
            let length = bytes.len().to_string();
            request = request.set("content-length", &length);
        }
        let sending = yi_types::trace::span("ai.http_send")
            .arg("attempt", attempt)
            .arg("bytes", serialized.len());
        retry.bump();
        let sent = if let Some(bytes) = &compressed {
            Some(request.send_bytes(bytes))
        } else if reused {
            send_on_pooled(request, &serialized, retry.deadline)
        } else {
            Some(request.send_string(&serialized))
        };
        drop(sending);
        let Some(sent) = sent else {
            stream_agent(proxy, retry.deadline, true);
            return Err(read_timeout_notice(retry.deadline, retry.ran()));
        };
        match sent {
            Ok(response) => {
                if let Some(slot) = codex_turn_state
                    && let Some(token) = response.header("x-codex-turn-state")
                    && let Ok(mut held) = slot.lock()
                {
                    *held = Some(token.to_owned());
                }
                return Ok(response);
            }
            Err(ureq::Error::Status(status, response)) => {
                let retry_after_ms = response
                    .header("retry-after-ms")
                    .and_then(|value| value.parse::<f64>().ok());
                let retry_after = response
                    .header("retry-after")
                    .and_then(|value| value.parse::<f64>().ok());
                let asked = match response.header("x-should-retry") {
                    Some(value) if value.eq_ignore_ascii_case("true") => Some(true),
                    Some(value) if value.eq_ignore_ascii_case("false") => Some(false),
                    _ => None,
                };
                let text = response.into_string().unwrap_or_default();
                if status == 400
                    && bare.is_none()
                    && let Some(field) = cache_field(&text)
                {
                    stripped.set(field);
                    bare = Some(body.without(&CACHE_FIELDS));
                    if let Some(bare) = &bare {
                        serialized = {
                            let _span = yi_types::trace::span("ai.serialize");
                            bare.to_string()
                        };
                    }
                    announce(
                        retry.on_wait,
                        attempt.saturating_add(1),
                        &policy,
                        None,
                        format!("HTTP 400 named {field}"),
                    );
                    continue;
                }
                if quota_exhausted(status, &text, url) {
                    return Err(format!("HTTP {status} {QUOTA_STAMP} {text}"));
                }
                let server = server_wait(retry_after_ms, retry_after)
                    .or_else(|| crate::retry::body_wait(&text));
                let budget = server.is_some() && crate::retry::waits_for_budget(status, &text);
                let retryable = asked.unwrap_or_else(|| is_retryable_status(status) || budget)
                    && attempt < policy.max_attempts
                    && started.elapsed() < policy.max_total_wall;
                if asked == Some(false) {
                    return Err(format!(
                        "HTTP {status} {REFUSED_STAMP} x-should-retry: false: {text}"
                    ));
                }
                if !retryable {
                    return Err(format!("HTTP {status}: {text}"));
                }
                let delay = match wait_for(attempt, server, &policy) {
                    Ok(delay) => delay,
                    Err(wait) => {
                        return Err(format!(
                            "HTTP {status} {REFUSED_STAMP} the provider asked to wait {wait:?}, past the {:?} retry cap: {text}",
                            policy.max_delay
                        ));
                    }
                };
                attempt = attempt.saturating_add(1);
                announce(
                    retry.on_wait,
                    attempt,
                    &policy,
                    Some(delay),
                    format!("HTTP {status}"),
                );
                if !sleep_in_slices(delay, || retry.cut()) {
                    return Err(format!(
                        "HTTP {status}: the turn was cut during the {delay:?} retry wait"
                    ));
                }
            }
            Err(error) => {
                // Incident: ureq writes the URL first, so an 80-char cut kept it and lost why.
                let reason = match &error {
                    ureq::Error::Transport(transport) => transport_cause(transport),
                    ureq::Error::Status(..) => error.to_string(),
                };
                if read_timed_out(&reason) {
                    return Err(read_timeout_notice(retry.deadline, retry.ran()));
                }
                if attempt < policy.max_attempts && started.elapsed() < policy.max_total_wall {
                    let delay = crate::retry::retry_delay(attempt);
                    attempt = attempt.saturating_add(1);
                    let cause: String = reason.chars().take(80).collect();
                    announce(retry.on_wait, attempt, &policy, Some(delay), cause);
                    if !sleep_in_slices(delay, || retry.cut()) {
                        return Err(format!("the turn was cut during the {delay:?} retry wait"));
                    }
                    continue;
                }
                return Err(error.to_string());
            }
        }
    }
}

fn zstd_raw_frame(input: &[u8]) -> Vec<u8> {
    let mut out = vec![0x28, 0xb5, 0x2f, 0xfd];
    let size = u32::try_from(input.len()).unwrap_or(u32::MAX);
    if size <= 255 {
        out.push(0x20);
        out.push(size as u8);
    } else if size <= 65_791 {
        out.push(0x60);
        out.extend(((size - 256) as u16).to_le_bytes());
    } else {
        out.push(0xa0);
        out.extend(size.to_le_bytes());
    }
    let chunks: Vec<&[u8]> = input.chunks(131_072).collect();
    if chunks.is_empty() {
        out.extend([1, 0, 0]);
    }
    for (index, chunk) in chunks.iter().enumerate() {
        let last = u32::from(index + 1 == chunks.len());
        let header = last | ((chunk.len() as u32) << 3);
        out.extend(header.to_le_bytes()[..3].iter().copied());
        out.extend_from_slice(chunk);
    }
    out
}

fn header_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest).to_owned()
}

pub fn openai_bearer_post(
    url: &str,
    model: &Model,
    body: &crate::breakpoints::Encoded,
    wire: Wire<'_>,
    retry: &Retry<'_>,
    stripped: &Stripped,
) -> Result<ureq::Response, String> {
    let headers = headers_for(
        model,
        vec![("authorization", format!("Bearer {}", wire.api_key))],
    );
    send_stripping_cache(
        url,
        &merge_headers(headers, wire.extra.to_vec()),
        body,
        wire.proxy,
        retry,
        stripped,
        wire.codex_turn_state,
        wire.codex_compress_body,
    )
}
