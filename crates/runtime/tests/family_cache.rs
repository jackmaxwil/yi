//! A family's requests share one warm prefix (C3): every member sends the root session's id
//! as its affinity key, a reader marks its partition's end when a sibling sent it or a fan-out
//! shares it, and a child's stable prefix is written for five minutes, not the root's hour.
//!
//! | test | tier | claim | mechanism | contrast |
//! |---|---|---|---|---|
//! | `siblings_carry_the_root_id_and_the_second_marks_the_shared_partition` | T1 | Two readers over one partition, spawned by the production wiring on an OpenRouter Claude route, both send `session_id` = the root id; the second one's partition message is the first one's, byte for byte, plus one `cache_control`. | `ProviderStream::for_child` keeps the family key; `Breakpoints` honours `shared_through`. | The key is `None` on every request and `shared_through` is read by no encoder: each sibling may land on another upstream and writes nothing a sibling reads. |
//! | `a_fan_out_marks_the_partition_on_its_first_reader_too` | T1 | Two readers spawned as one fan-out (`readers: 2`, what `rlm.run` sends when gathered calls share a partition) both mark the partition, the first's byte for byte the second's. | `reader::share` gives `Some(0)` to every reader of a fan-out. | Only a repeat got `Some(0)`: nobody wrote the entry, and the second sibling paid the write. |
//! | `a_child_of_an_hour_long_root_writes_five_minute_marks` | T1 | Under a root that holds its stable prefix for an hour, the root's request carries `"ttl":"1h"` and its reader child's carries none. | `for_child` clears the long cache. | The child shares the root's `ProviderStream` and writes its own prompt at the 1h price. |
//! | `one_upstream_switch_puts_the_reading_host_first_in_the_next_request` | T1 | Replies that show OpenRouter moving the conversation to another host once, folded by `cache_miss::attach`, make the root's next request send `provider.order` naming the host that last read the entry. | `attach` hands the pin to `ProviderStream::set_cache_advice`; `stream_raw` reads it into `OpenAiOptions::pin`; `routing_params` writes it. | The pin stops at the fold and the next request leaves host choice to the router, which moves it again. |
//! | `a_host_that_never_reads_is_skipped_in_the_next_request` | T1 | Three replies of a real Kimi session, each writing the whole prompt on Amazon Bedrock and reading none back, folded by `cache_miss::attach`, make the root's next request send `provider.ignore` naming that host. | `attach` hands the skip to `ProviderStream::set_cache_advice`; `stream_raw` reads it into `OpenAiOptions::avoid`; `routing_params` writes it. | The skip stops at the fold and the router keeps the host, which bills a whole-prompt write on every request. |
//! | `a_new_session_skips_a_host_its_sibling_convicted` | T1 | A sibling ledger in the same project whose three Kimi replies wrote the whole prompt on Amazon Bedrock and read none makes a new session's first request send `provider.ignore` naming that host. | `attach`'s ledger fold reads the newest sibling ledgers' tails (`seed_hosts`) and adopts their live skips. | Each new session pays three whole-prompt writes on the host before it learns. |
//! | `a_host_that_fails_twice_is_skipped_in_the_next_request` | T1 | Two in-band 502 replies from Sail Research, the error text a live Kimi session recorded, folded by `cache_miss::attach`, make the root's next request send `provider.ignore` naming that host. | `judge_host` reads the reply's upstream and `host_failure` its status; `HostBook::strike` convicts on the second within ten minutes. | A host out of capacity keeps receiving the route's requests, each one an error. |
//! | `a_root_whose_ledger_shows_long_pauses_holds_its_history_an_hour_and_its_child_none` | T1 | Replies whose starts sit half an hour apart, folded by `cache_miss::attach` as in production, make the root's next OpenRouter request carry `"ttl":"1h"` on every `cache_control`, and its worker child's (a loop) on none. | `attach` hands `TtlEstimate` to `ProviderStream::set_cache_advice`; the loop asks `StreamFn::cache_ttl`; `for_child` has no estimate (D315). | `attach` never feeds the provider and every pause past five minutes rewrites the prompt; or a child inherits the root's estimate and writes its own prompt at the 1h price. |

use crate::compaction_faux::{faux_model, sse_reply};
use crate::scratch::Scratch;
use crate::upstream::{ROOT_ID, body_asking, root_with, stand_in};

use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{Arc, mpsc};

use serde_json::{Map, Value, json};
use yi_runtime::{AgentSession, SubagentHost};
use yi_types::message::AgentMessage;
use yi_types::model::Model;

type TestResult = Result<(), Box<dyn Error>>;

pub(crate) fn route(id: &str, api: &str, provider: &str, base_url: &str) -> Model {
    let mut model = faux_model(200_000);
    (model.id, model.api) = (id.to_owned(), api.to_owned());
    (model.provider, model.base_url) = (provider.to_owned(), base_url.to_owned());
    model
}

/// A root session wired the way `yi` wires one, its requests proxied to the stand-in.
pub(crate) fn root(
    scratch: &Scratch,
    model: Model,
    port: u16,
    long_cache: bool,
) -> Result<(AgentSession, Arc<SubagentHost>), Box<dyn Error>> {
    root_with(
        scratch,
        model,
        port,
        long_cache,
        None,
        false,
        Arc::new(yi_tools::builtin_tools),
    )
}

/// A tool-less reader over `notes.txt`; `readers` is the count `rlm.run` sends for a fan-out.
fn reader(question: &str, readers: Option<u64>) -> (String, Map<String, Value>) {
    reader_over("local://notes.txt", question, readers)
}

fn reader_over(url: &str, question: &str, readers: Option<u64>) -> (String, Map<String, Value>) {
    let mut kwargs = json!({"role": "reader", "tools": [], "partition": [url]});
    if let Some(readers) = readers {
        kwargs["readers"] = json!(readers);
    }
    (
        question.to_owned(),
        kwargs.as_object().cloned().unwrap_or_default(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn siblings_carry_the_root_id_and_the_second_marks_the_shared_partition() -> TestResult {
    let scratch = Scratch::new("yi-family-cache")?;
    let (port, from) = stand_in(sse_reply(&json!({"content": "blue sky"}), "stop"))?;
    let model = route(
        "anthropic/claude-haiku-4.5",
        "openai-completions",
        "openrouter",
        "http://openrouter.ai.invalid/api/v1",
    );
    let (_session, host) = root(&scratch, model, port, false)?;
    let (question, kwargs) = reader("Which line names the sky, first?", None);
    host.spawn(question, kwargs)?;
    let (question, kwargs) = reader("Which line names the sky, second?", None);
    host.spawn(question, kwargs)?;
    let mut bodies = Vec::new();
    let first = body_asking(&mut bodies, &from, "sky, first?").await?;
    let second = body_asking(&mut bodies, &from, "sky, second?").await?;
    for body in [&first, &second] {
        assert_eq!(body["session_id"], ROOT_ID, "{body}");
    }
    // [system, partition, question]: the system end is marked on both.
    assert_eq!(first["messages"][0], second["messages"][0]);
    let mut shared = first["messages"][1].clone();
    let last = shared["content"]
        .as_array_mut()
        .and_then(|parts| parts.last_mut())
        .ok_or("the partition message has no parts")?;
    assert!(
        last.get("cache_control").is_none(),
        "a lone reader wrote its partition: {first}"
    );
    last["cache_control"] = json!({"type": "ephemeral"});
    assert_eq!(
        second["messages"][1].to_string(),
        shared.to_string(),
        "the second sibling marks the partition the first one sent"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_of_an_hour_long_root_writes_five_minute_marks() -> TestResult {
    let scratch = Scratch::new("yi-family-ttl")?;
    let (port, from) = stand_in(String::new())?;
    let model = route(
        "claude-probe",
        "anthropic-messages",
        "anthropic",
        "http://anthropic.invalid",
    );
    let (session, host) = root(&scratch, model, port, true)?;
    session.prompt("root turn")?;
    let (question, kwargs) = reader("Which line names the sky?", None);
    host.spawn(question, kwargs)?;
    let mut bodies = Vec::new();
    let hour = r#""ttl":"1h""#;
    let root = body_asking(&mut bodies, &from, "root turn").await?;
    assert!(root.to_string().contains(hour), "{root}");
    let child = body_asking(&mut bodies, &from, "names the sky?").await?;
    assert!(!child.to_string().contains(hour), "{child}");
    Ok(())
}

/// Every `cache_control` in a body, in order.
fn cache_controls(value: &Value) -> Vec<Value> {
    match value {
        Value::Object(map) => map
            .iter()
            .flat_map(|(key, value)| {
                if key == "cache_control" {
                    vec![value.clone()]
                } else {
                    cache_controls(value)
                }
            })
            .collect(),
        Value::Array(items) => items.iter().flat_map(cache_controls).collect(),
        _ => Vec::new(),
    }
}

/// A reply as the loop records it: `prompt` tokens, the last 500 written, started `elapsed` ms
/// before it ended, its history sent for five minutes.
fn recorded_reply(
    model: &Model,
    prompt: u64,
    elapsed: u64,
) -> Result<AgentMessage, Box<dyn Error>> {
    Ok(serde_json::from_value(json!({
        "role": "assistant", "content": [], "api": model.api, "provider": model.provider,
        "model": model.id, "stopReason": "stop", "timestamp": 0,
        "diagnostics": [{"type": "cache", "timestamp": 0,
            "details": {"elapsed_ms": elapsed, "ttl": "5m"}}],
        "usage": {"input": 0, "output": 10, "cacheRead": prompt - 500, "cacheWrite": 500,
            "totalTokens": prompt + 10,
            "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}},
    }))?)
}

/// An OpenRouter Claude route priced for the TTL choice, and a stand-in whose every reply reads
/// 41k of a 41.5k prompt, so a root's own reply keeps the ledger's estimate pricing an hour.
fn ttl_route() -> Result<(Model, u16, mpsc::Receiver<Value>), Box<dyn Error>> {
    let usage = json!({"prompt_tokens": 41_500, "completion_tokens": 5, "total_tokens": 41_505,
        "prompt_tokens_details": {"cached_tokens": 41_000}});
    let reply_stream = [
        json!({"choices": [{"index": 0, "delta": {"content": "blue sky"}}]}),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": usage}),
    ]
    .iter()
    .map(|chunk| format!("data: {chunk}\n\n"))
    .collect::<String>()
        + "data: [DONE]\n\n";
    let (port, from) = stand_in(reply_stream)?;
    let mut model = openrouter_claude();
    let price = |value: f64| serde_json::Number::from_f64(value).ok_or("price");
    (model.cost.input, model.cost.cache_write) = (price(1.0)?, price(1.25)?);
    model.cost.cache_read = price(0.1)?;
    Ok((model, port, from))
}

/// Through the production wiring (D315): `cache_miss::attach` folds the root's replies, and once
/// they show two half-hour pauses the next OpenRouter request holds every history breakpoint an
/// hour; the root's worker child, a loop whose stream no ledger feeds, stays at five minutes.
#[tokio::test(flavor = "multi_thread")]
async fn a_root_whose_ledger_shows_long_pauses_holds_its_history_an_hour_and_its_child_none()
-> TestResult {
    let scratch = Scratch::new("yi-family-ttl-choice")?;
    let (model, port, from) = ttl_route()?;
    let (session, host) = root(&scratch, model.clone(), port, false)?;
    yi_runtime::cache_miss::attach(&session);
    let minute = 60_000;
    for (prompt, elapsed) in [(40_000, 60 * minute), (40_500, 30 * minute), (41_000, 0)] {
        session
            .events_sender()
            .send(yi_types::event::AgentEvent::MessageEnd {
                message: recorded_reply(&model, prompt, elapsed)?,
            })?;
    }
    let mut folded = false;
    for _ in 0..100 {
        folded = yi_loop::run::StreamFn::cache_ttl(session.provider(), &model)
            == yi_types::model::Ttl::Hour1;
        if folded {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(folded, "the ledger's estimate never reached the provider");
    session.prompt("root turn")?;
    let mut bodies = Vec::new();
    let root = cache_controls(&body_asking(&mut bodies, &from, "root turn").await?);
    let hour = json!({"type": "ephemeral", "ttl": "1h"});
    assert!(
        !root.is_empty() && root.iter().all(|mark| *mark == hour),
        "{root:?}"
    );
    // A worker loops (`Reuse::Loop`), so it asks its own stream, which no ledger feeds.
    let kwargs = json!({"role": "root"})
        .as_object()
        .cloned()
        .unwrap_or_default();
    host.spawn("Which line names the sea?".to_owned(), kwargs)?;
    let child = cache_controls(&body_asking(&mut bodies, &from, "names the sea?").await?);
    assert!(!child.is_empty() && !child.contains(&hour), "{child:?}");
    Ok(())
}

/// Through the production wiring: one upstream-switch miss folded from the root's replies puts
/// the host that last read the entry first in the next OpenRouter request's `provider.order`.
#[tokio::test(flavor = "multi_thread")]
async fn one_upstream_switch_puts_the_reading_host_first_in_the_next_request() -> TestResult {
    let claude = openrouter_claude();
    let replies = vec![
        served(&claude, (100, 40_000, 0), "Amazon Bedrock"),
        served(&claude, (40_100, 0, 0), "Google Vertex"),
    ];
    let provider = provider_after("yi-family-pin", claude, replies).await?;
    assert_eq!(provider, json!({"order": ["amazon-bedrock"]}));
    Ok(())
}

/// Through the production wiring: the replies of session 3d5104e7's first three Kimi requests,
/// each writing the whole prompt on Amazon Bedrock and reading none, make the root's next
/// OpenRouter request ask the router to skip that host.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_never_reads_is_skipped_in_the_next_request() -> TestResult {
    let kimi = route(
        "moonshotai/kimi-k3.1-pro",
        "openai-completions",
        "openrouter",
        "http://openrouter.ai.invalid/api/v1",
    );
    let replies = [99_091, 105_430, 113_711]
        .map(|write| served(&kimi, (7, 0, write), "Amazon Bedrock"))
        .to_vec();
    let provider = provider_after("yi-family-avoid", kimi, replies).await?;
    assert_eq!(provider, json!({"ignore": ["amazon-bedrock"]}));
    Ok(())
}

/// Through the production wiring: a sibling session of the same project that convicted a host
/// within the hour makes a brand-new session's first request skip it, before it pays a write.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_session_skips_a_host_its_sibling_convicted() -> TestResult {
    use yi_runtime::session_store::{CreateOptions, JsonlRepo, SessionRepo, lock_session};
    let scratch = Scratch::new("yi-family-sibling-skip")?;
    let kimi = route(
        "moonshotai/kimi-k3.1-pro",
        "openai-completions",
        "openrouter",
        "http://openrouter.ai.invalid/api/v1",
    );
    let (port, from) = stand_in(sse_reply(&json!({"content": "blue sky"}), "stop"))?;
    let mut repo = JsonlRepo::new(scratch.join("sessions"), "/tmp".to_owned());
    let sibling = repo.create(CreateOptions::default())?;
    for write in [99_091, 105_430, 113_711] {
        let reply = serde_json::from_value(json!({
            "role": "assistant", "content": [], "api": kimi.api, "provider": kimi.provider,
            "model": kimi.id, "stopReason": "toolUse", "timestamp": 0,
            "diagnostics": [{"type": "upstream", "timestamp": 0,
                "details": {"provider": "Amazon Bedrock"}}],
            "usage": {"input": 7, "output": 10, "cacheRead": 0, "cacheWrite": write,
                "totalTokens": write + 17,
                "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}},
        }))?;
        lock_session(&sibling).append_message("main", reply)?;
    }
    let fresh = repo.create(CreateOptions::default())?;
    let (session, _host) = root(&scratch, kimi, port, false)?;
    yi_runtime::cache_miss::attach(&session);
    session.attach_store(fresh)?;
    session.prompt("first turn")?;
    let mut bodies = Vec::new();
    let body = body_asking(&mut bodies, &from, "first turn").await?;
    assert_eq!(
        body["provider"],
        json!({"ignore": ["amazon-bedrock"]}),
        "{body}"
    );
    Ok(())
}

/// Through the production wiring: two OpenRouter 502s from one host inside ten minutes, as
/// Sail Research answered Kimi on 2026-12-03, make the root's next request skip that host.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_fails_twice_is_skipped_in_the_next_request() -> TestResult {
    let kimi = route(
        "moonshotai/kimi-k3.1-pro",
        "openai-completions",
        "openrouter",
        "http://openrouter.ai.invalid/api/v1",
    );
    let failed = |model: &Model| {
        let mut reply = served(model, (45_460, 0, 0), "Sail Research");
        reply["stopReason"] = json!("error");
        reply["errorMessage"] = json!(
            "Upstream error from Sail Research: no capacity available for this model right now (upstream Sail Research, code 502, provider_unavailable)"
        );
        reply
    };
    let replies = vec![failed(&kimi), failed(&kimi)];
    let provider = provider_after("yi-family-failing", kimi, replies).await?;
    assert_eq!(provider, json!({"ignore": ["sail-research"]}));
    Ok(())
}

/// One reply of `model` from `upstream` with (input, read, write) tokens, as the ledger holds it.
fn served(model: &Model, (input, read, write): (u64, u64, u64), upstream: &str) -> Value {
    json!({
        "role": "assistant", "content": [], "api": model.api, "provider": model.provider,
        "model": model.id, "stopReason": "stop", "timestamp": 0,
        "diagnostics": [{"type": "upstream", "timestamp": 0, "details": {"provider": upstream}}],
        "usage": {"input": input, "output": 10, "cacheRead": read, "cacheWrite": write,
            "totalTokens": input + read + write + 10,
            "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}},
    })
}

/// The `provider` object of the root's next request, once `replies` were folded by
/// `cache_miss::attach` and their notice was delivered.
async fn provider_after(
    name: &str,
    model: Model,
    replies: Vec<Value>,
) -> Result<Value, Box<dyn Error>> {
    let scratch = Scratch::new(name)?;
    let (port, from) = stand_in(sse_reply(&json!({"content": "blue sky"}), "stop"))?;
    let (session, _host) = root(&scratch, model, port, false)?;
    yi_runtime::cache_miss::attach(&session);
    for reply in replies {
        session
            .events_sender()
            .send(yi_types::event::AgentEvent::MessageEnd {
                message: serde_json::from_value(reply)?,
            })?;
    }
    // The notice is delivered after the advice reaches the provider.
    let mut announced = false;
    for _ in 0..100 {
        announced = session.pending_count() > 0;
        if announced {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    if !announced {
        return Err("the replies raised no notice".into());
    }
    session.prompt("routed turn")?;
    let mut bodies = Vec::new();
    let body = body_asking(&mut bodies, &from, "routed turn").await?;
    Ok(body["provider"].clone())
}

/// Dies with a resumed session writing five-minute marks where its ledger had learned an hour:
/// the tracker started empty in each new process, so every resume lost the hour tier until the
/// session paused long again. The ledger is folded as the store attaches, before any request,
/// and into the tracker too, so the first live reply refines the ledger's estimate.
#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_root_holds_its_history_an_hour_from_its_first_request() -> TestResult {
    use yi_runtime::session_store::{CreateOptions, JsonlRepo, SessionRepo, lock_session};
    let scratch = Scratch::new("yi-family-ttl-resume")?;
    let (model, port, from) = ttl_route()?;
    let mut repo = JsonlRepo::new(scratch.join("sessions"), "/tmp".to_owned());
    let store = repo.create(CreateOptions::default())?;
    let minute = 60_000;
    for (prompt, elapsed) in [(40_000, 60 * minute), (40_500, 30 * minute), (41_000, 0)] {
        let mut reply = recorded_reply(&model, prompt, elapsed)?;
        if let AgentMessage::Assistant { diagnostics, .. } = &mut reply {
            for note in diagnostics.iter_mut().flatten() {
                note.details = json!({"elapsed_ms": elapsed, "ttl": "1h"})
                    .as_object()
                    .cloned();
            }
        }
        let mut ledger = lock_session(&store);
        ledger.append_message("main", AgentMessage::task("look again", 0))?;
        ledger.append_message("main", reply)?;
    }
    let (session, _host) = root(&scratch, model.clone(), port, false)?;
    yi_runtime::cache_miss::attach(&session);
    session.attach_store(store)?;
    let hour = yi_types::model::Ttl::Hour1;
    let ttl = || yi_loop::run::StreamFn::cache_ttl(session.provider(), &model);
    assert_eq!(
        ttl(),
        hour,
        "the ledger's estimate missed the first request"
    );
    session.prompt("resumed turn")?;
    let mut bodies = Vec::new();
    let marks = cache_controls(&body_asking(&mut bodies, &from, "resumed turn").await?);
    let mark = json!({"type": "ephemeral", "ttl": "1h"});
    assert!(
        !marks.is_empty() && marks.iter().all(|m| *m == mark),
        "{marks:?}"
    );
    // The live reply re-derives the estimate from the tracker alone; an empty one says five.
    session.provider().set_cache_advice(None);
    session
        .events_sender()
        .send(yi_types::event::AgentEvent::MessageEnd {
            message: recorded_reply(&model, 41_500, 0)?,
        })?;
    let mut refined = false;
    for _ in 0..100 {
        refined = ttl() == hour;
        if refined {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        refined,
        "the tracker the live replies feed was never seeded"
    );
    Ok(())
}

/// Dies with a session muted for good: a ledger that once raised the cache tripwire folded its
/// `announced` flag into every later process, so two fresh total misses there said nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_session_raises_the_tripwire_on_its_own_misses() -> TestResult {
    use yi_runtime::session_store::{CreateOptions, JsonlRepo, SessionRepo, lock_session};
    let scratch = Scratch::new("yi-family-tripwire-resume")?;
    let (model, port, _from) = ttl_route()?;
    let miss = || -> Result<AgentMessage, Box<dyn Error>> {
        Ok(serde_json::from_value(json!({
            "role": "assistant", "content": [], "api": model.api, "provider": model.provider,
            "model": model.id, "stopReason": "stop", "timestamp": 0,
            "usage": {"input": 40_000, "output": 10, "cacheRead": 0, "cacheWrite": 0,
                "totalTokens": 40_010,
                "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}},
        }))?)
    };
    let store = JsonlRepo::new(scratch.join("sessions"), "/tmp".to_owned())
        .create(CreateOptions::default())?;
    for _ in 0..3 {
        lock_session(&store).append_message("main", miss()?)?;
    }
    let (session, _host) = root(&scratch, model.clone(), port, false)?;
    yi_runtime::cache_miss::attach(&session);
    session.attach_store(store)?;
    for _ in 0..2 {
        session
            .events_sender()
            .send(yi_types::event::AgentEvent::MessageEnd { message: miss()? })?;
    }
    let mut alerted = false;
    for _ in 0..100 {
        alerted = session.pending_count() > 0;
        if alerted {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(alerted, "two fresh total misses raised no notice");
    Ok(())
}

/// A fan-out's first reader writes the partition entry its siblings read: both mark it, and
/// the second's partition message is the first's, byte for byte.
#[tokio::test(flavor = "multi_thread")]
async fn a_fan_out_marks_the_partition_on_its_first_reader_too() -> TestResult {
    let scratch = Scratch::new("yi-family-fan-out")?;
    let (port, from) = stand_in(sse_reply(&json!({"content": "blue sky"}), "stop"))?;
    let model = route(
        "anthropic/claude-haiku-4.5",
        "openai-completions",
        "openrouter",
        "http://openrouter.ai.invalid/api/v1",
    );
    let (_session, host) = root(&scratch, model, port, false)?;
    for question in [
        "Which line names the sky, first?",
        "Which line names the sky, second?",
    ] {
        let (question, kwargs) = reader(question, Some(2));
        host.spawn(question, kwargs)?;
    }
    let mut bodies = Vec::new();
    let first = body_asking(&mut bodies, &from, "sky, first?").await?;
    let second = body_asking(&mut bodies, &from, "sky, second?").await?;
    let marked = &first["messages"][1]["content"]
        .as_array()
        .and_then(|parts| parts.last())
        .ok_or("the partition message has no parts")?["cache_control"];
    assert_eq!(*marked, json!({"type": "ephemeral"}), "{first}");
    assert_eq!(
        second["messages"][1].to_string(),
        first["messages"][1].to_string()
    );
    Ok(())
}

/// Every request body with the instant it was read. A request asking `lead` is answered after
/// `LEAD_DELAY`: with `status` and an error body, or on 200 with one text delta, then the rest
/// of the stream `HOLD` later, so its first event and its reply's end are apart.
fn timed_stand_in(
    lead: &'static str,
    status: u16,
) -> std::io::Result<(u16, mpsc::Receiver<(std::time::Instant, Value)>)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let (sender, bodies) = mpsc::channel();
    crate::threads::spawn(move || {
        for stream in listener.incoming().flatten() {
            let sender = sender.clone();
            crate::threads::spawn(move || {
                let mut reader = BufReader::new(stream);
                let (mut length, mut line) = (0usize, String::new());
                while reader.read_line(&mut line).unwrap_or(0) > 0 && !line.trim().is_empty() {
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = value.trim().parse().unwrap_or(0);
                    }
                    line.clear();
                }
                let mut body = vec![0u8; length];
                let _ = reader.read_exact(&mut body);
                let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let leading = body.to_string().contains(lead);
                let _ = sender.send((std::time::Instant::now(), body));
                let mut out = reader.into_inner();
                if leading {
                    std::thread::sleep(LEAD_DELAY);
                }
                if leading && status != 200 {
                    let error = r#"{"error":{"message":"bad request","code":400}}"#;
                    let _ = write!(
                        out,
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{error}",
                        error.len()
                    );
                    return;
                }
                let delta = json!({"choices": [{"index": 0, "delta": {"content": "sky"}}]});
                let _ = write!(
                    out,
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: {delta}\n\n"
                );
                let _ = out.flush();
                if leading {
                    std::thread::sleep(HOLD);
                }
                let finish = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}});
                let _ = write!(out, "data: {finish}\n\ndata: [DONE]\n\n");
            });
        }
    });
    Ok((port, bodies))
}

/// The instants the requests asking `first` and `second` were read, waiting up to 30 s.
async fn read_at(
    from: &mpsc::Receiver<(std::time::Instant, Value)>,
    first: &str,
    second: &str,
) -> Result<(std::time::Instant, Value, std::time::Instant, Value), Box<dyn Error>> {
    let mut seen: Vec<(std::time::Instant, Value)> = Vec::new();
    for _ in 0..600 {
        seen.extend(from.try_iter());
        let find = |question: &str| {
            seen.iter()
                .find(|(_, body)| body.to_string().contains(question))
                .cloned()
        };
        if let (Some(a), Some(b)) = (find(first), find(second)) {
            return Ok((a.0, a.1, b.0, b.1));
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Err(format!("the pair never arrived: {seen:?}").into())
}

const LEAD_DELAY: std::time::Duration = std::time::Duration::from_millis(600);
const HOLD: std::time::Duration = std::time::Duration::from_secs(3);
/// A follower released by the lead's first event sends well before the lead's reply ends.
const RELEASED_BY: std::time::Duration = std::time::Duration::from_millis(2_600);

fn openrouter_claude() -> Model {
    route(
        "anthropic/claude-haiku-4.5",
        "openai-completions",
        "openrouter",
        "http://openrouter.ai.invalid/api/v1",
    )
}

async fn spawn_pair(host: &Arc<SubagentHost>, url: &str, first: &str, second: &str) -> TestResult {
    for question in [first, second] {
        let (question, kwargs) = reader_over(url, question, Some(2));
        host.spawn(question, kwargs)?;
    }
    Ok(())
}

async fn fan_out_pair(
    status: u16,
) -> Result<(std::time::Instant, Value, std::time::Instant, Value), Box<dyn Error>> {
    let scratch = Scratch::new("yi-family-stagger")?;
    let (port, from) = timed_stand_in("first?", status)?;
    let (_session, host) = root(&scratch, openrouter_claude(), port, false)?;
    let (first, second) = ("Which line, sky first?", "Which line, sky second?");
    spawn_pair(&host, "local://notes.txt", first, second).await?;
    read_at(&from, "sky first?", "sky second?").await
}

/// A fan-out's second reader sends once the first one's response has begun, at its first
/// streamed event and not its reply's end, since an entry is read only after the response
/// writing it begins (design §9.4, D314).
#[tokio::test(flavor = "multi_thread")]
async fn a_fan_out_follower_sends_after_the_leads_response_begins() -> TestResult {
    let (lead_at, lead, follow_at, follow) = fan_out_pair(200).await?;
    let gap = follow_at.duration_since(lead_at);
    assert!(
        gap >= LEAD_DELAY && gap < RELEASED_BY,
        "the follower sent {gap:?} after the lead"
    );
    assert_eq!(
        follow["messages"][1].to_string(),
        lead["messages"][1].to_string()
    );
    Ok(())
}

/// A lead that fails before it streams releases its follower at once, well inside the bound.
#[tokio::test(flavor = "multi_thread")]
async fn a_lead_that_fails_before_streaming_releases_its_follower() -> TestResult {
    let (lead_at, _, follow_at, _) = fan_out_pair(400).await?;
    let gap = follow_at.duration_since(lead_at);
    assert!(
        gap >= LEAD_DELAY,
        "the follower sent {gap:?} after the lead"
    );
    assert!(
        gap < std::time::Duration::from_secs(8),
        "the follower waited out the bound: {gap:?}"
    );
    Ok(())
}

/// A second fan-out over the same shape, after the first lead's response began, gets a lead of
/// its own that marks the partition, and a follower that waits for it, not for the old lead.
#[tokio::test(flavor = "multi_thread")]
async fn a_later_fan_out_over_the_same_partition_gets_its_own_lead() -> TestResult {
    let scratch = Scratch::new("yi-family-again")?;
    let (port, from) = timed_stand_in("first?", 200)?;
    let (_session, host) = root(&scratch, openrouter_claude(), port, false)?;
    let url = "local://notes.txt";
    spawn_pair(
        &host,
        url,
        "Which line, sky first?",
        "Which line, sky second?",
    )
    .await?;
    read_at(&from, "sky first?", "sky second?").await?;
    tokio::time::sleep(LEAD_DELAY + HOLD).await;
    spawn_pair(&host, url, "Again, sky first?", "Again, sky second?").await?;
    let (lead_at, lead, follow_at, follow) =
        read_at(&from, "Again, sky first?", "Again, sky second?").await?;
    let gap = follow_at.duration_since(lead_at);
    assert!(
        gap >= LEAD_DELAY && gap < RELEASED_BY,
        "the second fan-out's follower sent {gap:?} after its lead"
    );
    let marked = &lead["messages"][1]["content"][0]["cache_control"];
    assert_eq!(*marked, json!({"type": "ephemeral"}), "{lead}");
    assert_eq!(
        follow["messages"][1].to_string(),
        lead["messages"][1].to_string()
    );
    Ok(())
}

/// Fan-outs over two partitions at once each have a lead: neither waits on the other.
#[tokio::test(flavor = "multi_thread")]
async fn fan_outs_over_two_partitions_do_not_wait_on_each_other() -> TestResult {
    let scratch = Scratch::new("yi-family-two")?;
    let (port, from) = timed_stand_in("first?", 200)?;
    let (_session, host) = root(&scratch, openrouter_claude(), port, false)?;
    std::fs::write(scratch.join("ws/trees.txt"), "oak\nash\n")?;
    let (question, kwargs) = reader_over("local://notes.txt", "Which line, sky first?", Some(2));
    host.spawn(question, kwargs)?;
    let (question, kwargs) = reader_over("local://trees.txt", "Which line, tree first?", Some(2));
    host.spawn(question, kwargs)?;
    let (sky_at, _, tree_at, _) = read_at(&from, "sky first?", "tree first?").await?;
    let apart = tree_at.max(sky_at).duration_since(tree_at.min(sky_at));
    assert!(apart < LEAD_DELAY, "one lead waited {apart:?} on the other");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_openrouter_variant_goes_out_whole_on_the_base_models_route() -> TestResult {
    let scratch = Scratch::new("yi-variant")?;
    let (port, from) = stand_in(sse_reply(&json!({"content": "OK"}), "stop"))?;
    let mut model = yi_runtime::resolve_model("openrouter", "z-ai/glm-5.3-flash:exacto")
        .ok_or("the variant is refused")?;
    model.base_url = "http://openrouter.ai.invalid/api/v1".to_owned();
    let (session, _host) = root(&scratch, model, port, false)?;
    session.prompt("variant probe")?;
    let mut bodies = Vec::new();
    let body = body_asking(&mut bodies, &from, "variant probe").await?;
    assert_eq!(body["model"], "z-ai/glm-5.3-flash:exacto", "{body}");
    Ok(())
}
