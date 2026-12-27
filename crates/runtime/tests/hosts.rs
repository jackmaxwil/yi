//! The host book's invariants: what convicts a host, what lifts a skip, and the caps that keep
//! the router with hosts to choose from.

use std::error::Error;

use yi_runtime::hosts::{Fault, HostBook};

const ROUTE: &str = "openrouter/moonshotai/kimi-k3.1-pro";
const MINUTE: u64 = 60_000;

/// Dies with the router left one host: a third fault on a third host must not join the skips.
#[test]
fn a_route_never_skips_more_than_two_hosts() -> Result<(), Box<dyn Error>> {
    let mut book = HostBook::default();
    book.clean(Fault::BadToolCalls, ROUTE, "Modal");
    for (fault, host, strikes) in [
        (Fault::CacheCold, "Amazon Bedrock", 2),
        (Fault::Failing, "Sail Research", 2),
        (Fault::BadToolCalls, "InferenceNet", 3),
    ] {
        for _ in 0..strikes {
            book.strike(fault, ROUTE, host, MINUTE);
        }
    }
    assert_eq!(
        book.skipped(MINUTE, ROUTE),
        ["Amazon Bedrock", "Sail Research"]
    );
    Ok(())
}

/// Dies with the pin naming a host the router was told to skip.
#[test]
fn a_convicted_host_loses_its_preference_and_cannot_regain_it() -> Result<(), Box<dyn Error>> {
    let mut book = HostBook::default();
    book.prefer(ROUTE, "Amazon Bedrock", 0, 60 * MINUTE, "read the entry")
        .ok_or("the first preference raised no notice")?;
    book.strike(Fault::CacheCold, ROUTE, "Amazon Bedrock", MINUTE);
    book.strike(Fault::CacheCold, ROUTE, "Amazon Bedrock", 2 * MINUTE)
        .ok_or("two cold writes convicted nothing")?;
    assert_eq!(book.preferred(3 * MINUTE, ROUTE), None);
    assert_eq!(
        book.prefer(
            ROUTE,
            "Amazon Bedrock",
            3 * MINUTE,
            60 * MINUTE,
            "read the entry"
        ),
        None
    );
    assert_eq!(book.preferred(3 * MINUTE, ROUTE), None);
    Ok(())
}

/// Dies with two errors an hour apart convicting a host the window says recovered.
#[test]
fn failures_outside_the_window_start_over() -> Result<(), Box<dyn Error>> {
    let mut book = HostBook::default();
    assert_eq!(book.strike(Fault::Failing, ROUTE, "Sail Research", 0), None);
    assert_eq!(
        book.strike(Fault::Failing, ROUTE, "Sail Research", 11 * MINUTE),
        None
    );
    assert!(book.skipped(11 * MINUTE, ROUTE).is_empty());
    let notice = book
        .strike(Fault::Failing, ROUTE, "Sail Research", 12 * MINUTE)
        .ok_or("two failures inside ten minutes convicted nothing")?;
    assert!(notice.contains("30 minutes"), "{notice}");
    assert_eq!(book.skipped(12 * MINUTE, ROUTE), ["Sail Research"]);
    assert!(
        book.skipped(42 * MINUTE, ROUTE).is_empty(),
        "a failing skip holds 30 minutes"
    );
    Ok(())
}

/// Dies with a host skipped for the model's own mistakes: tool calls convict only beside a host
/// that served the route cleanly, and without one the notice says why nothing was skipped.
#[test]
fn bad_tool_calls_convict_only_beside_a_clean_host() -> Result<(), Box<dyn Error>> {
    let mut book = HostBook::default();
    let notices: Vec<String> = (0..3)
        .filter_map(|n| book.strike(Fault::BadToolCalls, ROUTE, "InferenceNet", n * MINUTE))
        .collect();
    assert!(book.skipped(3 * MINUTE, ROUTE).is_empty());
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices.iter().all(|n| n.contains("not skipped")),
        "{notices:?}"
    );
    book.clean(Fault::BadToolCalls, ROUTE, "Modal");
    for n in 3..6 {
        book.strike(Fault::BadToolCalls, ROUTE, "InferenceNet", n * MINUTE);
    }
    assert_eq!(book.skipped(6 * MINUTE, ROUTE), ["InferenceNet"]);
    Ok(())
}

/// Dies with a recovered host convicted on stale strikes: a clean outcome starts them over.
#[test]
fn a_clean_outcome_starts_the_strikes_over() -> Result<(), Box<dyn Error>> {
    let mut book = HostBook::default();
    book.strike(Fault::CacheCold, ROUTE, "Amazon Bedrock", 0);
    book.clean(Fault::CacheCold, ROUTE, "Amazon Bedrock");
    assert_eq!(
        book.strike(Fault::CacheCold, ROUTE, "Amazon Bedrock", MINUTE),
        None
    );
    assert!(book.skipped(MINUTE, ROUTE).is_empty());
    Ok(())
}

/// Serves `n` replies of 100k prompt tokens from `host`, reading `read` of them for `cost` each.
fn serve(book: &mut HostBook, host: &str, n: u64, read: u64, cost: f64) -> Vec<String> {
    (0..n)
        .filter_map(|at| book.served(ROUTE, host, (100_000, read), cost, at * MINUTE))
        .collect()
}

/// Dies with Kimi left on its dearest reading host: at the 30-day prices (Wafer $0.198 per
/// million prompt tokens at 96% read, Nebius $0.656 at 78%), three Nebius replies beside three
/// Wafer ones ask for Wafer first, and the notice names both prices.
#[test]
fn a_cheaper_host_that_reads_is_asked_for_first() -> Result<(), Box<dyn Error>> {
    let mut book = HostBook::default();
    assert!(serve(&mut book, "Wafer", 3, 96_000, 0.0198).is_empty());
    let notices = serve(&mut book, "Nebius", 3, 78_000, 0.0656);
    assert_eq!(book.preferred(3 * MINUTE, ROUTE), Some("Wafer"));
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices
            .iter()
            .all(|n| n.contains("$0.656") && n.contains("$0.198")),
        "{notices:?}"
    );
    Ok(())
}

/// Dies with a preference that costs more than it saves: a host that does not read its cache,
/// or one that is under a quarter cheaper, is not preferred.
#[test]
fn price_alone_or_a_small_saving_prefers_nothing() -> Result<(), Box<dyn Error>> {
    let mut cold = HostBook::default();
    serve(&mut cold, "Amazon Bedrock", 3, 0, 0.01);
    serve(&mut cold, "Modal", 3, 98_000, 0.0229);
    assert_eq!(
        cold.preferred(3 * MINUTE, ROUTE),
        None,
        "a host that reads nothing"
    );
    let mut close = HostBook::default();
    serve(&mut close, "Wafer", 3, 96_000, 0.0198);
    serve(&mut close, "Modal", 3, 98_000, 0.0229);
    assert_eq!(close.preferred(3 * MINUTE, ROUTE), None, "a 14% saving");
    let mut under = HostBook::default();
    serve(&mut under, "Wafer", 2, 96_000, 0.0198);
    serve(&mut under, "Nebius", 3, 78_000, 0.0656);
    assert_eq!(
        under.preferred(3 * MINUTE, ROUTE),
        None,
        "two replies are no price"
    );
    Ok(())
}

/// Dies with every new session probing hosts afresh: prices a sibling measured are adopted.
#[test]
fn a_siblings_prices_steer_a_new_session() -> Result<(), Box<dyn Error>> {
    let mut sibling = HostBook::default();
    serve(&mut sibling, "Wafer", 3, 96_000, 0.0198);
    let mut book = HostBook::default();
    book.adopt(&sibling, MINUTE);
    serve(&mut book, "Nebius", 3, 78_000, 0.0656);
    assert_eq!(book.preferred(3 * MINUTE, ROUTE), Some("Wafer"));
    Ok(())
}

/// Dies with a mangling host kept because this session saw no other: a sibling session's clean
/// replies on the route are the contrast, so three bad replies here skip the host.
#[test]
fn a_siblings_clean_host_is_the_contrast_for_bad_tool_calls() -> Result<(), Box<dyn Error>> {
    let mut sibling = HostBook::default();
    sibling.clean(Fault::BadToolCalls, ROUTE, "Modal");
    let mut book = HostBook::default();
    book.adopt(&sibling, 0);
    for n in 0..3 {
        book.strike(Fault::BadToolCalls, ROUTE, "InferenceNet", n * MINUTE);
    }
    assert_eq!(book.skipped(3 * MINUTE, ROUTE), ["InferenceNet"]);
    Ok(())
}
