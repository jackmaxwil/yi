//! Three live cache signatures, replayed from real session JSONL (cut to the assistant records'
//! token counts, model changes and prompt rewrites, timestamps rebased to 0), each named as its
//! cause; then one synthetic case per cause and tripwire rule the sessions do not cover.

use std::collections::BTreeMap;
use std::error::Error;

use yi_ai::breakpoints::Ttl;
use yi_runtime::cache_miss::MissTracker;
use yi_types::entry::Entry;
use yi_types::message::AgentMessage;
use yi_types::model::Model;

#[path = "../../types/tests/support/dice.rs"]
mod dice;

type Replay = (BTreeMap<&'static str, usize>, Option<String>);

fn replay(name: &str) -> Result<Replay, Box<dyn Error>> {
    replay_keyed(name, |_| None)
}

/// `key(n)` stamps request `n`'s `cache` diagnostic, as a build after D310 records it.
fn replay_keyed(
    name: &str,
    key: impl Fn(usize) -> Option<&'static str>,
) -> Result<Replay, Box<dyn Error>> {
    let path = format!(
        "{}/tests/fixtures/cache/{name}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut tracker = MissTracker::default();
    let mut causes = BTreeMap::new();
    let mut notice = None;
    let mut requests = 0;
    for line in std::fs::read_to_string(path)?.lines() {
        let mut entry: Entry = serde_json::from_str(line)?;
        if let Entry::Message {
            message: AgentMessage::Assistant { diagnostics, .. },
            ..
        } = &mut entry
        {
            requests += 1;
            if let Some(stable) = key(requests) {
                diagnostics.get_or_insert_with(Vec::new).push(serde_json::from_value(
                    serde_json::json!({"type": "cache", "timestamp": 0, "details": {"stable": stable}}),
                )?);
            }
        }
        if let Some(cause) = tracker.observe_entry(&entry) {
            *causes.entry(cause.label()).or_default() += 1;
        }
        notice = notice.or_else(|| tracker.take_notice());
    }
    Ok((causes, notice))
}

/// The unflagged Opus dogfood session (2026-09-27): OpenRouter got no mark, so no request
/// wrote or read; the orchestrate protocol rewrote the system prompt once in the middle.
#[test]
fn an_unmarked_claude_session_names_nothing_cached_and_raises_the_notice()
-> Result<(), Box<dyn Error>> {
    let (causes, notice) = replay("opus_no_marks")?;
    assert_eq!(
        causes,
        BTreeMap::from([("nothing written or read", 37), ("stable key changed", 1)])
    );
    let notice = notice.ok_or("no notice after two total misses")?;
    assert!(
        notice.contains("anthropic/claude-opus-5.5") && notice.contains("nothing written or read"),
        "{notice}"
    );
    Ok(())
}

/// GPT-sol with the environment tail last: the automatic breakpoint wrote on the tail every
/// request, and each next request read only the system (20,872 tokens) back.
#[test]
fn a_write_no_request_reads_back_names_the_previous_write() -> Result<(), Box<dyn Error>> {
    let (causes, notice) = replay("gpt_sol_tail_write")?;
    assert_eq!(
        causes,
        BTreeMap::from([
            ("previous write not read", 21),
            ("model switch", 1),
            ("unexplained", 1),
        ])
    );
    let notice = notice.ok_or("a route that read back less than it wrote raised nothing")?;
    assert!(
        notice.contains("gpt-sol-latest")
            && notice.contains("over its last 10 requests")
            && !notice.contains("has read 0 cached tokens"),
        "{notice}"
    );
    Ok(())
}

/// Dies with the reuse alarm blaming the catalog for idle gaps: twelve single requests each past
/// the five-minute TTL write the whole prompt and read nothing, a cause the fold already names.
#[test]
fn writes_that_expired_between_requests_raise_no_reuse_notice() -> Result<(), Box<dyn Error>> {
    let entries: Vec<Entry> = (0..12u64)
        .map(|n| {
            request(
                CLAUDE,
                (500, 0, 40_000),
                n * 6 * 60 * 1000,
                "Amazon Bedrock",
            )
        })
        .collect::<Result<_, _>>()?;
    let (causes, notices) = fold(&entries);
    assert_eq!(causes, ["gap exceeded TTL"; 11]);
    assert_eq!(notices, Vec::<String>::new());
    Ok(())
}

/// Dies with the reuse alarm blaming the catalog for host hops: twelve requests alternating
/// between two upstreams each write the prompt to a cache the other host never saw.
#[test]
fn writes_lost_to_an_upstream_switch_raise_no_reuse_notice() -> Result<(), Box<dyn Error>> {
    let entries: Vec<Entry> = (0..12u64)
        .map(|n| {
            let host = if n % 2 == 0 {
                "Amazon Bedrock"
            } else {
                "Google Vertex"
            };
            request(CLAUDE, (500, 0, 40_000), n * 1000, host)
        })
        .collect::<Result<_, _>>()?;
    let (causes, notices) = fold(&entries);
    assert_eq!(causes, ["upstream switch"; 11]);
    assert_eq!(notices, Vec::<String>::new());
    Ok(())
}

/// Dies with the reuse alarm firing on a healthy cache: twelve requests that each read the
/// whole previous prompt back and write only the turn's growth.
#[test]
fn a_cache_that_reads_back_what_it_wrote_raises_no_reuse_notice() -> Result<(), Box<dyn Error>> {
    let entries: Vec<Entry> = (0..12u64)
        .map(|n| {
            let (read, write) = (20_000 + n * 3_000, if n == 0 { 20_000 } else { 3_000 });
            request(
                CLAUDE,
                (500, if n == 0 { 0 } else { read }, write),
                n * 1000,
                "Amazon Bedrock",
            )
        })
        .collect::<Result<_, _>>()?;
    let (_, notices) = fold(&entries);
    assert_eq!(notices, Vec::<String>::new());
    Ok(())
}

/// GLM: the orchestrate attach rewrote the system prompt after request 18, and request 19
/// read nothing of the 41k it had read before.
#[test]
fn a_late_system_rewrite_names_the_stable_key() -> Result<(), Box<dyn Error>> {
    let (causes, _) = replay("glm_orchestrate_attach")?;
    assert_eq!(causes, BTreeMap::from([("stable key changed", 1)]));
    Ok(())
}

/// After D310 the record carries the key: a prompt-state write that left the system alone is no
/// cause, and a key that moved is one.
#[test]
fn a_recorded_key_decides_over_the_prompt_state_write() -> Result<(), Box<dyn Error>> {
    let (causes, _) = replay_keyed("glm_orchestrate_attach", |_| Some("0a"))?;
    assert_eq!(causes, BTreeMap::from([("unexplained", 1)]));
    let (causes, _) = replay_keyed("glm_orchestrate_attach", |n| {
        Some(if n < 6 { "0a" } else { "0b" })
    })?;
    assert_eq!(causes, BTreeMap::from([("stable key changed", 1)]));
    Ok(())
}

const CLAUDE: (&str, &str) = ("openrouter", "anthropic/claude-opus-5.5");
const GLM: (&str, &str) = ("openrouter", "z-ai/glm-5.3-flash");
const ERGO: (&str, &str) = ("openrouter", "amazon/ergo-1.0");

/// One assistant record: `input` uncached, `read` and `write` cached, at `at` ms.
fn request(
    route: (&str, &str),
    (input, read, write): (u64, u64, u64),
    at: u64,
    upstream: &str,
) -> Result<Entry, Box<dyn Error>> {
    Ok(serde_json::from_value(serde_json::json!({
        "type": "message", "id": "e", "parentId": null, "seq": 0, "timestamp": at,
        "message": {"role": "assistant", "content": [], "api": "openai-completions",
            "provider": route.0, "model": route.1, "stopReason": "stop", "timestamp": 0,
            "diagnostics": [{"type": "upstream", "timestamp": 0, "details": {"provider": upstream}}],
            "usage": {"input": input, "output": 10, "cacheRead": read, "cacheWrite": write,
                "totalTokens": input + read + write + 10,
                "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}}},
    }))?)
}

/// Every cause and every notice the fold gives, in order.
fn fold(entries: &[Entry]) -> (Vec<&'static str>, Vec<String>) {
    let mut tracker = MissTracker::default();
    let (mut causes, mut notices) = (Vec::new(), Vec::new());
    for entry in entries {
        causes.extend(tracker.observe_entry(entry).map(|cause| cause.label()));
        notices.extend(tracker.take_notice());
    }
    (causes, notices)
}

#[test]
fn a_gap_past_five_minutes_is_an_expiry_and_a_new_upstream_a_switch() -> Result<(), Box<dyn Error>>
{
    let minute = 60_000;
    let (causes, _) = fold(&[
        request(CLAUDE, (100, 40_000, 0), 0, "Amazon Bedrock")?,
        request(CLAUDE, (40_100, 0, 0), 6 * minute, "Amazon Bedrock")?,
        request(CLAUDE, (100, 40_000, 0), 7 * minute, "Amazon Bedrock")?,
        request(CLAUDE, (40_100, 0, 0), 8 * minute, "Google Vertex")?,
    ]);
    assert_eq!(causes, ["gap exceeded TTL", "upstream switch"]);
    Ok(())
}

/// Two total misses in a row raise one notice for the session, on a write-billed route only.
#[test]
fn the_notice_fires_once_on_a_billed_route_and_never_on_an_implicit_cache()
-> Result<(), Box<dyn Error>> {
    let misses = |route| -> Result<Vec<Entry>, Box<dyn Error>> {
        (0..5)
            .map(|n| request(route, (40_000, 0, 0), n * 1000, "Amazon Bedrock"))
            .collect()
    };
    let (causes, notices) = fold(&misses(CLAUDE)?);
    assert_eq!(causes.len(), 4);
    assert_eq!(notices.len(), 1, "{notices:?}");
    let (causes, notices) = fold(&misses(GLM)?);
    assert_eq!(causes, ["unexplained"; 4]);
    assert_eq!(notices, Vec::<String>::new());
    Ok(())
}

/// The upstream prices writes and the route reads none back, so its engine prior is wrong: still one notice.
#[test]
fn an_implicit_route_that_bills_writes_raises_the_notice() -> Result<(), Box<dyn Error>> {
    let entries: Vec<Entry> = (0..4)
        .map(|n| request(ERGO, (0, 0, 40_000), n * 1000, "Amazon Bedrock"))
        .collect::<Result<_, _>>()?;
    let (causes, notices) = fold(&entries);
    assert_eq!(causes, ["previous write not read"; 3]);
    let notice = notices
        .first()
        .ok_or("no notice after four zero-read writes")?;
    assert!(notice.contains("Amazon Bedrock"), "{notice}");
    Ok(())
}

/// A prompt below the minimum a Claude model caches never reads, so it raises nothing.
#[test]
fn a_prompt_below_the_cacheable_minimum_raises_no_notice() -> Result<(), Box<dyn Error>> {
    let entries: Vec<Entry> = (0..4)
        .map(|n| request(CLAUDE, (3_000, 0, 0), n * 1000, "Amazon Bedrock"))
        .collect::<Result<_, _>>()?;
    let (causes, notices) = fold(&entries);
    assert_eq!(causes.len(), 3);
    assert_eq!(notices, Vec::<String>::new());
    Ok(())
}

/// A compaction rewrote the history: reading only the system after it is no miss.
#[test]
fn a_compaction_owes_no_read() -> Result<(), Box<dyn Error>> {
    let compaction: Entry = serde_json::from_value(serde_json::json!({
        "type": "compaction", "id": "c", "parentId": null, "seq": 0, "timestamp": 1000,
        "summary": "", "retainedTail": [], "tokensBefore": 150_000,
    }))?;
    let (causes, _) = fold(&[
        request(CLAUDE, (1_000, 149_000, 0), 0, "Amazon Bedrock")?,
        compaction,
        request(CLAUDE, (5_000, 20_000, 5_000), 2000, "Amazon Bedrock")?,
    ]);
    assert_eq!(causes, Vec::<&str>::new());
    Ok(())
}

/// Stamps `entry` with the `cache` diagnostic the loop writes: the request took `elapsed` ms and
/// sent its history for `ttl` (a record from before D315 names none).
fn took(mut entry: Entry, elapsed: u64, ttl: Option<Ttl>) -> Result<Entry, Box<dyn Error>> {
    if let Entry::Message {
        message: AgentMessage::Assistant { diagnostics, .. },
        ..
    } = &mut entry
    {
        let mut details = serde_json::json!({"elapsed_ms": elapsed});
        if let Some(ttl) = ttl {
            details["ttl"] = ttl.label().into();
        }
        diagnostics
            .get_or_insert_with(Vec::new)
            .push(serde_json::from_value(
                serde_json::json!({"type": "cache", "timestamp": 0, "details": details}),
            )?);
    }
    Ok(entry)
}

/// A TTL runs from the start of the request that last used the entry (#873): a first reply that
/// streamed for 3 minutes ended 4 minutes before the next one did, and started 6 before it.
#[test]
fn expiry_is_measured_between_request_starts() -> Result<(), Box<dyn Error>> {
    let minute = 60_000;
    let (causes, _) = fold(&[
        took(
            request(CLAUDE, (100, 0, 40_000), 3 * minute, "Amazon Bedrock")?,
            3 * minute,
            None,
        )?,
        took(
            request(CLAUDE, (40_100, 0, 0), 7 * minute, "Amazon Bedrock")?,
            minute,
            None,
        )?,
    ]);
    assert_eq!(causes, ["gap exceeded TTL"]);
    Ok(())
}

/// The fold reads the TTL each request recorded: after an hour-long write a 30-minute gap is
/// no expiry, after a five-minute one (or a record naming none) it is; and a request that first
/// sends an hour and reads nothing is a miss like any other, since a one-hour mark reads a live
/// five-minute entry at its own position (probe F8).
#[test]
fn the_fold_reads_the_ttl_each_request_was_sent_with() -> Result<(), Box<dyn Error>> {
    let minute = 60_000;
    let pair = |first: Option<Ttl>, gap: u64, second: Option<Ttl>| {
        Ok::<_, Box<dyn Error>>(
            fold(&[
                took(
                    request(CLAUDE, (100, 0, 40_000), 0, "Amazon Bedrock")?,
                    0,
                    first,
                )?,
                took(
                    request(CLAUDE, (40_100, 0, 0), gap, "Amazon Bedrock")?,
                    0,
                    second,
                )?,
            ])
            .0,
        )
    };
    let (five, hour) = (Some(Ttl::Min5), Some(Ttl::Hour1));
    assert_eq!(pair(hour, 30 * minute, hour)?, ["previous write not read"]);
    assert_eq!(pair(five, 30 * minute, hour)?, ["gap exceeded TTL"]);
    assert_eq!(pair(None, 30 * minute, None)?, ["gap exceeded TTL"]);
    assert_eq!(pair(five, minute, hour)?, ["previous write not read"]);
    Ok(())
}

/// Claude at `read` times the input price: input 1, a five-minute write 1.25.
fn claude_at(read: f64) -> Result<Model, Box<dyn Error>> {
    let number = |value: f64| serde_json::Number::from_f64(value).ok_or("price");
    let mut model = crate::compaction_faux::faux_model(200_000);
    (model.api, model.provider) = ("openai-completions".to_owned(), CLAUDE.0.to_owned());
    model.id = CLAUDE.1.to_owned();
    model.cost.input = number(1.0)?;
    model.cost.cache_write = number(1.25)?;
    model.cost.cache_read = number(read)?;
    Ok(model)
}

/// Requests `minutes` apart, each adding 500 tokens to a 40k prompt, sent for `ttl`.
fn spaced(minutes: &[u64], ttl: Ttl) -> Result<MissTracker, Box<dyn Error>> {
    let mut tracker = MissTracker::default();
    let mut at = 0;
    for (n, gap) in std::iter::once(&0).chain(minutes).enumerate() {
        at += gap * 60_000;
        let prompt = 40_000 + 500 * u64::try_from(n)?;
        let entry = request(CLAUDE, (0, prompt - 500, 500), at, "Amazon Bedrock")?;
        tracker.observe_entry(&took(entry, 0, Some(ttl))?);
    }
    Ok(tracker)
}

/// The cheapest TTL at Opus 5.5's prices (read 0.05x): a fresh session's second request, whose
/// growth is unknown, and a session that has not paused past five minutes write five minutes; once its own gaps put
/// real weight between five minutes and an hour, an hour; a request that will miss anyway (its
/// last five-minute entry is gone) writes its whole prompt, so it pays five minutes, while one
/// 20 minutes after an hour-long write still reads it and keeps the hour; a route with no hour
/// price never gets one.
#[test]
fn the_cheapest_ttl_prices_the_written_tokens_against_the_expected_rewrite()
-> Result<(), Box<dyn Error>> {
    let opus = claude_at(0.05)?;
    let choose = |tracker: &MissTracker, after_ms: u64, model: &Model| {
        tracker
            .advice()
            .map(|estimate| estimate.cheapest(model, estimate.last_start + after_ms))
    };
    let (five, hour) = (Ttl::Min5, Ttl::Hour1);
    assert_eq!(choose(&spaced(&[], five)?, 10_000, &opus), Some(five));
    // One short gap: the prior alone would price an hour on a 500-token growth.
    assert_eq!(choose(&spaced(&[1], five)?, 10_000, &opus), Some(five));
    let short = spaced(&[1; 9], five)?;
    assert_eq!(choose(&short, 10_000, &opus), Some(five));
    let paused = spaced(&[30, 30], five)?;
    assert_eq!(choose(&paused, 10_000, &opus), Some(hour));
    assert_eq!(choose(&paused, 6 * 60_000, &opus), Some(five));
    let held = spaced(&[30, 30], hour)?;
    assert_eq!(choose(&held, 20 * 60_000, &opus), Some(hour));
    // A pause after which the prompt shrank: no growth has been seen, so the request is priced
    // as writing its whole prompt, not nothing.
    let mut unseen = MissTracker::default();
    for entry in [
        took(
            request(CLAUDE, (0, 39_500, 500), 0, "Amazon Bedrock")?,
            0,
            Some(five),
        )?,
        took(
            request(CLAUDE, (0, 20_000, 500), 30 * 60_000, "Amazon Bedrock")?,
            0,
            Some(five),
        )?,
    ] {
        unseen.observe_entry(&entry);
    }
    assert_eq!(unseen.advice().and_then(|estimate| estimate.growth), None);
    assert_eq!(choose(&unseen, 10_000, &opus), Some(five));
    let mut glm = opus.clone();
    glm.id = GLM.1.to_owned();
    assert_eq!(choose(&paused, 10_000, &glm), Some(Ttl::Min5));
    assert_eq!(MissTracker::default().advice(), None);
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum TtlRule {
    FiveMinutes,
    Hour,
    Cheapest,
}

/// Input-side spend of one TTL rule over one trace of `(start s, prompt)`, at `read` times
/// the input price. Each request marks its tail and reads the previous tail's entry whole while
/// that entry lives, whichever TTL either carries (probe F8); the rest is written at 1.25x (5m)
/// or 2x (1h). The fold sees each request as the loop records it.
fn replay_cost(trace: &[(u64, u32)], rule: TtlRule, read: f64) -> Result<f64, Box<dyn Error>> {
    let model = claude_at(read)?;
    let lives = |ttl| if ttl == Ttl::Hour1 { 3_600 } else { 300 };
    let mut tracker = MissTracker::default();
    let (mut total, mut entry) = (0.0, None::<(u32, u64, Ttl)>);
    for &(start, prompt) in trace {
        let ttl = match rule {
            TtlRule::FiveMinutes => Ttl::Min5,
            TtlRule::Hour => Ttl::Hour1,
            TtlRule::Cheapest => tracker.advice().map_or(Ttl::Min5, |estimate| {
                estimate.cheapest(&model, start * 1000)
            }),
        };
        let cached = match entry {
            Some((written, at, held))
                if written <= prompt && start.saturating_sub(at) <= lives(held) =>
            {
                written
            }
            _ => 0,
        };
        let write = prompt - cached;
        let premium = if ttl == Ttl::Hour1 { 2.0 } else { 1.25 };
        total += f64::from(cached) * read + f64::from(write) * premium;
        let usage = (0, u64::from(cached), u64::from(write));
        let record = request(CLAUDE, usage, start * 1000, "Amazon Bedrock")?;
        tracker.observe_entry(&took(record, 0, Some(ttl))?);
        entry = Some((prompt, start, ttl));
    }
    Ok(total)
}

/// Each policy's spend summed over the traces.
fn spends(traces: &[Vec<(u64, u32)>], read: f64) -> Result<[f64; 3], Box<dyn Error>> {
    let mut sums = [0.0; 3];
    for trace in traces {
        for (sum, rule) in
            sums.iter_mut()
                .zip([TtlRule::FiveMinutes, TtlRule::Hour, TtlRule::Cheapest])
        {
            *sum += replay_cost(trace, rule, read)?;
        }
    }
    Ok(sums)
}

/// Gate (a): yi's own 45 sessions of 2026-09 (645 requests), reduced by
/// `scripts/cache_gap_trace.py` to request starts and prompt sizes. At read prices 0.1 and
/// 0.05 the cost-minimising choice costs at most 1.01x the better of five minutes and an hour
/// throughout, over all the sessions and again without the one it saves most on, so no single
/// session carries the result.
#[test]
fn the_cheapest_ttl_costs_no_more_than_either_static_ttl_on_yis_sessions()
-> Result<(), Box<dyn Error>> {
    let path = format!(
        "{}/tests/fixtures/cache/yi_gaps.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    let traces = std::fs::read_to_string(path)?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<Vec<Vec<(u64, u32)>>, _>>()?;
    for read in [0.1, 0.05] {
        let per_session = traces
            .iter()
            .map(|trace| spends(std::slice::from_ref(trace), read))
            .collect::<Result<Vec<_>, _>>()?;
        let saving = |[five, hour, cheapest]: [f64; 3]| five.min(hour) - cheapest;
        let best = per_session
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| saving(**a).total_cmp(&saving(**b)))
            .map(|(index, _)| index);
        for without in [None, best] {
            let mut sums = [0.0; 3];
            for (index, session) in per_session.iter().enumerate() {
                if Some(index) != without {
                    for (sum, value) in sums.iter_mut().zip(session) {
                        *sum += value;
                    }
                }
            }
            let [five, hour, cheapest] = sums;
            assert!(
                cheapest <= five.min(hour) * 1.01,
                "read {read}, without {without:?}: cheapest {cheapest:.0}, five minutes {five:.0}, an hour {hour:.0}"
            );
        }
    }
    Ok(())
}

/// A seeded trace of 400 requests: a 20k prompt growing 200-4,000 tokens a request and cut to
/// 30k past 150k, with gaps drawn per `kind`.
fn synthetic(kind: &str) -> Vec<(u64, u32)> {
    let mut dice = dice::Dice(7);
    let mut draw = |low: u64, high: u64| {
        let sides = usize::try_from(high - low + 1).unwrap_or(usize::MAX);
        low + u64::try_from(dice.roll(sides)).unwrap_or(0)
    };
    let (mut at, mut prompt, mut trace) = (0, 20_000u64, Vec::new());
    for n in 0..400u64 {
        trace.push((at, u32::try_from(prompt).unwrap_or(u32::MAX)));
        prompt += draw(200, 4_000);
        if prompt > 150_000 {
            prompt = 30_000;
        }
        at += match kind {
            "short" => draw(2, 120),
            "long" => draw(600, 3_000),
            "bursty" if n % 20 == 0 => 7_200,
            "bursty" => draw(2, 30),
            _ if draw(0, 5) > 0 => draw(2, 40),
            _ => match draw(0, 9) {
                0..=5 => draw(30, 280),
                6..=8 => draw(300, 3_500),
                _ => draw(3_700, 20_000),
            },
        };
    }
    trace
}

/// Gate (b): on seeded traces whose gaps are all short, all 10-50 minutes, mixed (tool bursts
/// and think time with real mass past five minutes) or bursty (bursts then two-hour idles), at
/// read prices 0.1 and 0.05, the cost-minimising choice lands within 1.05x of the trace's better
/// static TTL and below its worse one.
#[test]
fn the_cheapest_ttl_tracks_the_better_static_ttl_on_known_gap_mixes() -> Result<(), Box<dyn Error>>
{
    for kind in ["short", "long", "mixed", "bursty"] {
        let trace = synthetic(kind);
        for read in [0.1, 0.05] {
            let [five, hour, cheapest] = spends(std::slice::from_ref(&trace), read)?;
            let why = format!(
                "{kind} at read {read}: {cheapest:.0} against {five:.0} (5m) and {hour:.0} (1h)"
            );
            assert!(cheapest <= five.min(hour) * 1.05, "{why}");
            assert!(cheapest < five.max(hour), "{why}");
        }
    }
    Ok(())
}

/// Dies with no pin until a second switch: one switch miss pins the host that read the entry
/// for an hour, on the route that earned it only.
#[test]
fn one_switch_miss_pins_the_host_that_read_the_entry() -> Result<(), Box<dyn Error>> {
    let minute = 60_000;
    let route = format!("{}/{}", CLAUDE.0, CLAUDE.1);
    let mut tracker = MissTracker::default();
    let mut after = Vec::new();
    for entry in [
        request(CLAUDE, (100, 40_000, 0), 0, "Amazon Bedrock")?,
        request(CLAUDE, (40_100, 0, 0), minute, "Google Vertex")?,
    ] {
        tracker.observe_entry(&entry);
        let advice = tracker.advice().ok_or("no advice after a request")?;
        after.push(advice.pin(2 * minute, &route).map(str::to_owned));
    }
    assert_eq!(after, [None, Some("Amazon Bedrock".to_owned())]);
    let notice = tracker.take_notice().ok_or("a pin took hold unannounced")?;
    assert!(notice.contains("Amazon Bedrock"), "{notice}");
    let advice = tracker.advice().ok_or("no advice after a request")?;
    let glm = format!("{}/{}", GLM.0, GLM.1);
    assert_eq!(advice.pin(2 * minute, &glm), None, "a pin is its route's");
    assert_eq!(
        advice.pin(62 * minute, &route),
        None,
        "a pin holds an hour, no longer"
    );
    tracker.observe_entry(&request(GLM, (40_100, 0, 0), 3 * minute, "Z.AI")?);
    tracker.observe_entry(&request(
        CLAUDE,
        (40_100, 0, 0),
        4 * minute,
        "Google Vertex",
    )?);
    let advice = tracker.advice().ok_or("no advice after a request")?;
    assert_eq!(
        advice.pin(4 * minute, &route),
        None,
        "a route change ends the pin"
    );
    Ok(())
}

const KIMI: (&str, &str) = ("openrouter", "moonshotai/kimi-k3.1-pro");

/// Session 3d5104e7 (2026-12-07): OpenRouter served Kimi K3.1 Pro from Amazon Bedrock, which wrote
/// the whole prompt on all 29 requests and read none back, $37, while the fold stayed silent.
#[test]
fn a_host_that_writes_every_prompt_and_reads_none_back_is_skipped() -> Result<(), Box<dyn Error>> {
    let path = format!(
        "{}/tests/fixtures/cache/kimi_bedrock_whole_prompt.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    let route = format!("{}/{}", KIMI.0, KIMI.1);
    let mut tracker = MissTracker::default();
    let (mut avoided, mut notices) = (Vec::new(), Vec::new());
    for line in std::fs::read_to_string(path)?.lines() {
        let entry: Entry = serde_json::from_str(line)?;
        tracker.observe_entry(&entry);
        notices.extend(tracker.take_notice());
        if let Entry::Message {
            message: AgentMessage::Assistant { model, usage, .. },
            timestamp,
            ..
        } = &entry
            && model == KIMI.1
            && !usage.unknown
        {
            let advice = tracker.advice().ok_or("no advice after a request")?;
            avoided.push(
                advice
                    .avoid(*timestamp, &route)
                    .first()
                    .map(|host| (*host).to_owned()),
            );
        }
    }
    let bedrock = Some("Amazon Bedrock".to_owned());
    assert_eq!(avoided.len(), 29);
    assert_eq!(
        avoided.iter().position(Option::is_some),
        Some(2),
        "the second unread write skips the host, not the first"
    );
    assert_eq!(avoided.last(), Some(&bedrock), "a reclaim keeps the skip");
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices
            .iter()
            .all(|n| n.contains("Amazon Bedrock") && n.contains(&route)),
        "{notices:?}"
    );
    Ok(())
}

/// Dies with every host skipped in turn: a second host that also writes without reading blames
/// the prompt, so the skip is lifted and the tail drill decides.
#[test]
fn a_second_host_that_never_reads_lifts_the_skip() -> Result<(), Box<dyn Error>> {
    let second = 1000;
    let route = format!("{}/{}", KIMI.0, KIMI.1);
    let mut tracker = MissTracker::default();
    let mut avoided = Vec::new();
    for (n, upstream) in ["Amazon Bedrock"; 3]
        .into_iter()
        .chain(["Novita"; 5])
        .enumerate()
    {
        let at = u64::try_from(n)? * second;
        tracker.observe_entry(&request(KIMI, (7, 0, 40_000), at, upstream)?);
        let advice = tracker.advice().ok_or("no advice after a request")?;
        avoided.push(
            advice
                .avoid(at, &route)
                .first()
                .map(|host| (*host).to_owned()),
        );
    }
    let bedrock = Some("Amazon Bedrock".to_owned());
    assert_eq!(
        avoided,
        [
            None,
            None,
            bedrock.clone(),
            bedrock.clone(),
            bedrock,
            None,
            None,
            None
        ]
    );
    let advice = tracker.advice().ok_or("no advice after a request")?;
    assert!(
        !advice.tail(8 * second, &route),
        "the tail drill still runs on the second host"
    );
    Ok(())
}

/// Dies silent: a route whose engine prior caches its own prefix but whose usage reports writes
/// is write-billed, so two unread writes raise the notice even where no host is named.
#[test]
fn reported_writes_make_a_prefix_route_billed() -> Result<(), Box<dyn Error>> {
    let entries = (0..3u64)
        .map(|n| {
            let mut entry = request(KIMI, (7, 0, 40_000), n * 1000, "Amazon Bedrock")?;
            if let Entry::Message {
                message: AgentMessage::Assistant { diagnostics, .. },
                ..
            } = &mut entry
            {
                *diagnostics = None;
            }
            Ok(entry)
        })
        .collect::<Result<Vec<Entry>, Box<dyn Error>>>()?;
    let (_, notices) = fold(&entries);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices.iter().all(|n| n.contains("read 0 cached tokens")),
        "{notices:?}"
    );
    Ok(())
}

/// Dies with the tail written: four zero-read writes rest the mark, which returns after an hour.
#[test]
fn four_zero_read_writes_stop_the_tail_mark_for_an_hour() -> Result<(), Box<dyn Error>> {
    let second = 1000;
    let route = format!("{}/{}", CLAUDE.0, CLAUDE.1);
    let mut tracker = MissTracker::default();
    let mut tails = Vec::new();
    for n in 0..9u64 {
        let at = n * second;
        tracker.observe_entry(&request(CLAUDE, (0, 0, 40_000), at, "Amazon Bedrock")?);
        tails.push(
            tracker
                .advice()
                .ok_or("no advice after a request")?
                .tail(at + second, &route),
        );
    }
    assert_eq!(
        tails,
        [true, true, true, true, false, false, false, false, false],
        "the fourth unexplained zero-read write suspends the mark, not the third"
    );
    let advice = tracker.advice().ok_or("no advice after a request")?;
    assert!(
        advice.tail(4 * second + 3_600_000, &route),
        "requests during the suspension must not push the re-probe later"
    );
    Ok(())
}

#[test]
fn a_suspended_tail_applies_only_to_the_route_that_earned_it() -> Result<(), Box<dyn Error>> {
    let started = yi_session::now_ms();
    let mut tracker = MissTracker::default();
    for n in 0..5u64 {
        tracker.observe_entry(&request(
            CLAUDE,
            (0, 0, 40_000),
            started + n * 1000,
            "Amazon Bedrock",
        )?);
    }
    let provider = yi_runtime::provider::ProviderStream::new(None);
    provider.set_cache_advice(tracker.advice());
    let claude = claude_at(0.05)?;
    let mut glm = claude.clone();
    glm.id = GLM.1.to_owned();
    assert!(!yi_loop::run::StreamFn::cache_tail(&provider, &claude));
    assert!(
        yi_loop::run::StreamFn::cache_tail(&provider, &glm),
        "one route's suspension must not strip another route's tail mark"
    );
    Ok(())
}

/// Dies with the drill never firing: Anthropic's reply overwrites the record's model with the
/// provider's own id, so the fold keyed the suspension on a spelling the next request never asks.
#[test]
fn a_suspension_is_keyed_on_the_requested_route_not_the_models_reply_name()
-> Result<(), Box<dyn Error>> {
    let started = yi_session::now_ms();
    let mut tracker = MissTracker::default();
    for n in 0..5u64 {
        let mut entry = request(CLAUDE, (0, 0, 40_000), started + n * 1000, "Amazon Bedrock")?;
        if let Entry::Message {
            message: AgentMessage::Assistant {
                model, diagnostics, ..
            },
            ..
        } = &mut entry
        {
            *model = "claude-sonnet-4-5-20250929".to_owned();
            diagnostics
                .get_or_insert_with(Vec::new)
                .push(serde_json::from_value(
                    serde_json::json!({"type": "cache", "timestamp": 0,
                    "details": {"route": format!("{}/{}", CLAUDE.0, CLAUDE.1)}}),
                )?);
        }
        tracker.observe_entry(&entry);
    }
    let provider = yi_runtime::provider::ProviderStream::new(None);
    provider.set_cache_advice(tracker.advice());
    assert!(!yi_loop::run::StreamFn::cache_tail(
        &provider,
        &claude_at(0.05)?
    ));
    Ok(())
}

/// Dies with an hour of uncached tails: a route that reads its entry again must get its mark back
/// at once, not when the suspension would have run out.
#[test]
fn a_read_lifts_a_live_suspension_at_once() -> Result<(), Box<dyn Error>> {
    let second = 1000;
    let route = format!("{}/{}", CLAUDE.0, CLAUDE.1);
    let mut tracker = MissTracker::default();
    for n in 0..5u64 {
        tracker.observe_entry(&request(
            CLAUDE,
            (0, 0, 40_000),
            n * second,
            "Amazon Bedrock",
        )?);
    }
    assert!(
        !tracker
            .advice()
            .ok_or("no advice")?
            .tail(5 * second, &route)
    );
    tracker.observe_entry(&request(
        CLAUDE,
        (0, 40_000, 500),
        4 * second,
        "Amazon Bedrock",
    )?);
    assert!(
        tracker
            .advice()
            .ok_or("no advice")?
            .tail(6 * second, &route)
    );
    Ok(())
}

/// A sibling ledger whose three Kimi requests on Amazon Bedrock wrote and never read, at `at`,
/// written to `dir/name` and dated `modified`.
fn convicting_sibling(
    dir: &std::path::Path,
    name: &str,
    at: u64,
    modified: std::time::SystemTime,
) -> Result<(), Box<dyn Error>> {
    let mut lines = String::new();
    for n in 0..3 {
        let entry = request(KIMI, (7, 0, 40_000), at + n * 1000, "Amazon Bedrock")?;
        lines.push_str(&serde_json::to_string(&entry)?);
        lines.push('\n');
    }
    let path = dir.join(name);
    std::fs::write(&path, lines)?;
    std::fs::File::options()
        .write(true)
        .open(&path)?
        .set_modified(modified)?;
    Ok(())
}

/// Dies with a stale or far-down sibling seeding a skip: only ledgers written within the hour
/// count, and only the newest twenty of them.
#[test]
fn only_the_newest_siblings_of_the_hour_seed_skips() -> Result<(), Box<dyn Error>> {
    let hour = 3_600_000;
    let at = 10 * hour;
    let now = at + 3000;
    let epoch = |ms: u64| std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms);
    let route = format!("{}/{}", KIMI.0, KIMI.1);
    let skipped = |dir: &std::path::Path| {
        let book = yi_runtime::cache_miss::seed_hosts(&dir.join("own.jsonl"), now);
        book.skipped(now, &route)
            .iter()
            .map(|host| (*host).to_owned())
            .collect::<Vec<_>>()
    };
    let scratch = crate::scratch::Scratch::new("yi-seed-age")?;
    convicting_sibling(&scratch, "old.jsonl", at, epoch(at - 2 * hour))?;
    assert!(
        skipped(&scratch).is_empty(),
        "a ledger untouched for two hours seeded a skip"
    );
    convicting_sibling(&scratch, "new.jsonl", at, epoch(at))?;
    assert_eq!(skipped(&scratch), ["Amazon Bedrock"]);
    let crowded = crate::scratch::Scratch::new("yi-seed-cap")?;
    convicting_sibling(&crowded, "oldest.jsonl", at, epoch(at - 30 * 60_000))?;
    for n in 0..20u64 {
        let quiet = request(KIMI, (100, 40_000, 0), at, "Modal")?;
        let path = crowded.join(format!("quiet-{n}.jsonl"));
        std::fs::write(&path, serde_json::to_string(&quiet)?)?;
        std::fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(epoch(at - n * 1000))?;
    }
    assert!(
        skipped(&crowded).is_empty(),
        "the twenty-first newest ledger was read"
    );
    Ok(())
}

/// One error reply of `route` from `upstream` carrying `text`, at `at` ms.
fn failed(
    route: (&str, &str),
    upstream: &str,
    text: &str,
    at: u64,
) -> Result<Entry, Box<dyn Error>> {
    let mut entry = request(route, (0, 0, 0), at, upstream)?;
    if let Entry::Message {
        message:
            AgentMessage::Assistant {
                stop_reason,
                error_message,
                ..
            },
        ..
    } = &mut entry
    {
        *stop_reason = yi_types::message::StopReason::Error;
        *error_message = Some(text.to_owned());
    }
    Ok(entry)
}

/// Dies with a host skipped for the request's own fault, or kept after two overloads: a 429 or
/// a 5xx strikes the host that sent it, a 4xx such as a context overflow never does, and a reply
/// that arrives whole starts the count over. The texts are ones live sessions recorded.
#[test]
fn only_overloads_and_gateway_errors_count_against_a_host() -> Result<(), Box<dyn Error>> {
    let minute = 60_000;
    let route = format!("{}/{}", KIMI.0, KIMI.1);
    let overload = r#"HTTP 429: {"error":{"message":"Provider returned error","code":429,"metadata":{"provider_name":"BaseTen"}}}"#;
    let overflow = r#"HTTP 400: {"error":{"message":"Provider returned error","code":400,"metadata":{"raw":"context_length_exceeded","provider_name":"BaseTen"}}}"#;
    let gateway = "Upstream error from Sail Research: no capacity available for this model right now (upstream Sail Research, code 502, provider_unavailable)";
    let skipped = |entries: &[Entry]| -> Result<Vec<String>, Box<dyn Error>> {
        let mut tracker = MissTracker::default();
        entries.iter().for_each(|entry| {
            tracker.observe_entry(entry);
        });
        Ok(tracker.advice().map_or_else(Vec::new, |advice| {
            (advice.avoid(4 * minute, &route).iter())
                .map(|host| (*host).to_owned())
                .collect()
        }))
    };
    assert_eq!(
        skipped(&[
            failed(KIMI, "BaseTen", overflow, 0)?,
            failed(KIMI, "BaseTen", overflow, minute)?
        ])?,
        Vec::<String>::new()
    );
    assert_eq!(
        skipped(&[
            failed(KIMI, "BaseTen", overload, 0)?,
            request(KIMI, (100, 40_000, 0), minute, "BaseTen")?,
            failed(KIMI, "BaseTen", overload, 2 * minute)?
        ])?,
        Vec::<String>::new(),
        "a whole reply between two overloads starts the count over"
    );
    assert_eq!(
        skipped(&[
            failed(KIMI, "BaseTen", overload, 0)?,
            failed(KIMI, "BaseTen", overload, minute)?
        ])?,
        ["BaseTen"]
    );
    assert_eq!(
        skipped(&[
            failed(KIMI, "Sail Research", gateway, 0)?,
            failed(KIMI, "Sail Research", gateway, minute)?
        ])?,
        ["Sail Research"]
    );
    Ok(())
}

/// Session 01a24a96 (2026-12-04): Kimi on InferenceNet sent seven replies in a row whose every
/// tool call failed validation. No other host served Kimi in that session, so the fold names the
/// run and skips nothing: the model may be at fault.
#[test]
fn a_run_of_invalid_tool_calls_on_the_only_host_is_named_not_skipped() -> Result<(), Box<dyn Error>>
{
    let path = format!(
        "{}/tests/fixtures/cache/kimi_inferencenet_bad_calls.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    let route = format!("{}/{}", KIMI.0, KIMI.1);
    let mut tracker = MissTracker::default();
    let mut notices = Vec::new();
    for line in std::fs::read_to_string(path)?.lines() {
        tracker.observe_entry(&serde_json::from_str(line)?);
        notices.extend(tracker.take_notice());
    }
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices
            .iter()
            .all(|n| n.contains("InferenceNet") && n.contains("not skipped")),
        "{notices:?}"
    );
    let advice = tracker.advice().ok_or("no advice")?;
    assert!(advice.avoid(u64::MAX / 2, &route).is_empty() && advice.avoid(0, &route).is_empty());
    Ok(())
}
