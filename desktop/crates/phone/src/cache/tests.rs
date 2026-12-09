//! The cache's bounds and a line a crash cut short, on frames a real `yi serve` sent.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use yd_core::model::Model;
use yd_core::wire::replay::play;

use super::*;

type Check = Result<(), Box<dyn Error>>;

/// Two sessions' first replays from `yi serve`: one of `resume.jsonl`, one of `resume-cursor.jsonl`.
const OLDER: (&str, usize) = ("resume.jsonl", 32);
const NEWER: (&str, usize) = ("resume-cursor.jsonl", 30);
/// `resume-cursor.jsonl`'s commit of the second prompt, after its replay.
const COMMIT: (&str, usize) = ("resume-cursor.jsonl", 40);

fn frame((name, row): (&str, usize)) -> Result<String, Box<dyn Error>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/wire")
        .join(name);
    let line = fs::read_to_string(path)?
        .lines()
        .nth(row)
        .ok_or("no row")?
        .to_owned();
    let row: Value = serde_json::from_str(&line)?;
    Ok(row["frame"].to_string())
}

fn folder(label: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("yi-phone-cache-{label}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    Ok(dir)
}

/// A clock that moves a millisecond each read, so the first session written is the oldest.
fn ticking() -> Clock {
    let now = Arc::new(AtomicU64::new(1));
    Arc::new(move || Millis(now.fetch_add(1, Ordering::Relaxed)))
}

fn size(dir: &Path, session: &str) -> u64 {
    fs::metadata(dir.join(format!("{session}.jsonl"))).map_or(0, |meta| meta.len())
}

const OLD: &str = "01a1de97-c28d-7c67-a51d-8d977b7c7930";
const NEW: &str = "01a25c88-55a7-7d41-ad8a-39f33a956b5d";

/// What each session's recording weighs once kept: measured on disk, not computed.
fn weights(label: &str) -> Result<(u64, u64), Box<dyn Error>> {
    let dir = folder(label)?;
    let (mut cache, _) = Cache::open(dir.clone(), (u64::MAX, u64::MAX), ticking());
    cache.take(frame(OLDER)?.as_bytes());
    cache.take(frame(NEWER)?.as_bytes());
    let weights = (size(&dir, OLD), size(&dir, NEW));
    fs::remove_dir_all(dir)?;
    match weights {
        (0, _) | (_, 0) => Err("a session's replay was not kept".into()),
        weights => Ok(weights),
    }
}

#[test]
fn a_session_at_its_bound_is_kept_and_one_byte_over_is_dropped_whole() -> Check {
    let (old, _) = weights("weigh-one")?;
    for (bound, kept) in [(old, true), (old.saturating_sub(1), false)] {
        let dir = folder("one")?;
        let (mut cache, _) = Cache::open(dir.clone(), (bound, u64::MAX), ticking());
        cache.take(frame(OLDER)?.as_bytes());
        assert_eq!(
            dir.join(format!("{OLD}.jsonl")).exists(),
            kept,
            "bound {bound}"
        );
        assert_eq!(
            cache.dropped,
            (u32::from(!kept), if kept { 0 } else { bound })
        );
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

#[test]
fn a_full_cache_drops_its_oldest_session_whole_and_says_so() -> Check {
    let (old, new) = weights("weigh-all")?;
    for (bound, dropped) in [(old + new, false), (old + new - 1, true)] {
        let dir = folder("all")?;
        let (mut cache, _) = Cache::open(dir.clone(), (u64::MAX, bound), ticking());
        cache.take(frame(OLDER)?.as_bytes());
        cache.take(frame(NEWER)?.as_bytes());
        assert_eq!(
            size(&dir, OLD),
            if dropped { 0 } else { old },
            "bound {bound}"
        );
        assert_eq!(size(&dir, NEW), new, "the session just written went");
        let hub = Hub::new(yd_panes::registry::PANES, Vec::new());
        let mut held = hub.try_borrow_mut()?;
        let shared = held.panes.get_mut::<Shared>(None).ok_or("no slot")?;
        shared.0 = Some(Arc::new(Mutex::new(cache)));
        let said = line(&held);
        let want =
            dropped.then(|| "1 saved session dropped whole, past the 0 MiB bound".to_owned());
        assert_eq!(said, want);
        drop(held);
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

#[test]
fn a_line_a_crash_cut_short_is_cut_off_and_the_next_append_plays() -> Check {
    let dir = folder("torn")?;
    let (mut cache, _) = Cache::open(dir.clone(), (u64::MAX, u64::MAX), ticking());
    cache.take(frame(NEWER)?.as_bytes());
    let whole = size(&dir, NEW);
    let path = dir.join(format!("{NEW}.jsonl"));
    let commit = frame(COMMIT)?;
    let half = commit.get(..commit.len() / 2).ok_or("no half")?;
    fs::write(
        &path,
        format!(
            "{}{{\"dir\":\"recv\",\"frame\":{half}",
            fs::read_to_string(&path)?
        ),
    )?;

    let (mut cache, recordings) = Cache::open(dir.clone(), (u64::MAX, u64::MAX), ticking());
    assert_eq!(size(&dir, NEW), whole, "the cut line stayed");
    assert_eq!(recordings.len(), 1);
    cache.take(commit.as_bytes());
    let mut model = Model::default();
    play(&mut model, &fs::read_to_string(&path)?)?;
    let thread = model.wire.threads.values().next().ok_or("nothing played")?;
    assert_eq!(
        thread.transcript.messages.len(),
        3,
        "the replay's two and the commit's one"
    );
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn a_far_host_not_yet_tried_is_connecting_and_one_that_failed_is_unreachable() -> Check {
    let dir = folder("connecting")?;
    let (mut cache, _) = Cache::open(dir.clone(), (u64::MAX, u64::MAX), ticking());
    cache.take(frame(NEWER)?.as_bytes());
    let hub = Hub::new(yd_panes::registry::PANES, Vec::new());
    let mut held = hub.try_borrow_mut()?;
    let shared = held.panes.get_mut::<Shared>(None).ok_or("no slot")?;
    shared.0 = Some(Arc::new(Mutex::new(cache)));
    held.model.wire.far = Some("studio".to_owned());
    let connecting = "connecting to studio · saved just now";
    assert_eq!(line(&held).as_deref(), Some(connecting));
    let why = Down::Closed("no route to host".to_owned());
    held.model.wire.link = state::Link::Down {
        why,
        since: Millis(1),
    };
    let gone = "studio is unreachable · read only, saved just now";
    assert_eq!(line(&held).as_deref(), Some(gone));
    drop(held);
    fs::remove_dir_all(dir)?;
    Ok(())
}
