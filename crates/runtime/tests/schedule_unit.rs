use std::collections::HashSet;
use std::error::Error;

use crate::scratch::Scratch;

use yi_runtime::schedule::clock::wait_schedule_in;
use yi_runtime::schedule::{
    JobSpec, ONE_MINUTE_MS, RunOutcome, SessionActivity, Zone, claim_due_in_state, new_job,
    parse_local_ms, parse_schedule, parse_schedule_in, record_dispatch_result_in_state,
    should_defer,
};
use yi_types::schedule::{CronSchedule, DeliveryMode, Job, JobStatus, ScheduleKind, ScheduleState};

// 2026-08-24 is a Monday; 00:00:00 UTC epoch ms.
const MONDAY_MIDNIGHT: u64 = 1_787_529_600_000;

#[test]
fn parse_covers_in_every_at_alias_and_cron() -> Result<(), String> {
    let now = MONDAY_MIDNIGHT;
    let (schedule, next) = parse_schedule("in 5m", now)?;
    assert_eq!(schedule.kind, ScheduleKind::Once);
    assert_eq!(next, now + 5 * ONE_MINUTE_MS);

    let (schedule, next) = parse_schedule("every 10m", now)?;
    assert_eq!(schedule.interval_ms, Some(10 * ONE_MINUTE_MS));
    assert_eq!(next, now + 10 * ONE_MINUTE_MS);

    let (schedule, next) = parse_schedule("at 2026-08-24T01:30Z", now)?;
    assert_eq!(schedule.kind, ScheduleKind::Once);
    assert_eq!(next, now + 90 * ONE_MINUTE_MS);

    let (schedule, next) = parse_schedule_in("@hourly", now, &Zone::default())?;
    assert_eq!(schedule.expression, "0 * * * *");
    assert_eq!(next, now + 60 * ONE_MINUTE_MS);

    let (_, next) = parse_schedule_in("30 9 * * 1", now, &Zone::default())?;
    assert_eq!(
        next,
        now + (9 * 60 + 30) * ONE_MINUTE_MS,
        "a Monday cron from Monday midnight fires the same day"
    );

    assert_eq!(
        parse_schedule("", now).err().as_deref(),
        Some("Cron schedule cannot be empty")
    );
    assert_eq!(
        parse_schedule("every 5s", now).err().as_deref(),
        Some("Recurring interval must be at least 10 seconds")
    );
    assert_eq!(
        parse_schedule("at yesterday", now).err().as_deref(),
        Some("Invalid one-shot schedule. Use: at <ISO date>")
    );
    assert!(
        parse_schedule("not a schedule", now)
            .err()
            .is_some_and(|error| error.starts_with("Unsupported cron schedule")),
    );
    Ok(())
}

#[test]
fn cron_steps_ranges_and_sunday_alias_match() -> Result<(), String> {
    let now = MONDAY_MIDNIGHT;
    let (_, next) = parse_schedule_in("*/15 * * * *", now, &Zone::default())?;
    assert_eq!(next, now + 15 * ONE_MINUTE_MS);
    // Weekday 7 must behave as Sunday (weekday 0), six days ahead.
    let (_, next) = parse_schedule_in("0 0 * * 7", now, &Zone::default())?;
    assert_eq!(next, now + 6 * 24 * 60 * ONE_MINUTE_MS);
    Ok(())
}

fn job_with(source: Option<yi_types::schedule::JobSource>, mode: Option<DeliveryMode>) -> Job {
    let mut job = new_job(JobSpec {
        id: "j".to_owned(),
        session_id: "s".to_owned(),
        cwd: "/".to_owned(),
        source: source.unwrap_or(yi_types::schedule::JobSource::Cron),
        delivery_mode: mode,
        label: None,
        prompt: "p".to_owned(),
        schedule: CronSchedule {
            kind: ScheduleKind::Interval,
            expression: "every 10s".to_owned(),
            interval_ms: Some(10_000),
        },
        next_run_at: 0,
        now_ms: 0,
    });
    job.source = source;
    job
}

#[test]
fn defer_table_matches_the_reference_rules() {
    let heartbeat = job_with(Some(yi_types::schedule::JobSource::Heartbeat), None);
    let follow_up = job_with(
        Some(yi_types::schedule::JobSource::Heartbeat),
        Some(DeliveryMode::FollowUp),
    );
    let cron = job_with(Some(yi_types::schedule::JobSource::Cron), None);
    let idle = SessionActivity::default();
    let streaming = SessionActivity {
        is_streaming: true,
        ..SessionActivity::default()
    };
    let compacting = SessionActivity {
        is_compacting: true,
        ..SessionActivity::default()
    };
    let queued_behind_a_turn = SessionActivity {
        is_streaming: true,
        has_pending_session_work: true,
        ..SessionActivity::default()
    };
    assert!(!should_defer(&heartbeat, &idle));
    assert!(
        !should_defer(&heartbeat, &streaming),
        "steer must not defer on plain streaming"
    );
    assert!(
        should_defer(&follow_up, &streaming),
        "follow-up waits for the turn to finish"
    );
    assert!(should_defer(&heartbeat, &compacting));
    assert!(should_defer(&heartbeat, &queued_behind_a_turn));
    assert!(
        !should_defer(&cron, &compacting),
        "non-heartbeat jobs never defer"
    );
    // A bare wait on the clock has no source: its wake waits out a compaction like any other.
    let bare = job_with(None, None);
    assert!(should_defer(&bare, &compacting));
    assert!(should_defer(&bare, &queued_behind_a_turn));
    assert!(!should_defer(&bare, &idle));
}

#[test]
fn claim_advances_and_skips_already_claimed_jobs() {
    let mut state = ScheduleState::default();
    let mut job = job_with(Some(yi_types::schedule::JobSource::Heartbeat), None);
    job.next_run_at = Some(1_000);
    state.jobs.push(job);
    let mut counter = 0;
    let mut new_id = || {
        counter += 1;
        format!("d{counter}")
    };
    let claimed = claim_due_in_state(&mut state, 1_000, 1_000, &mut new_id, &HashSet::new());
    assert_eq!(claimed.len(), 1);
    assert_eq!(state.dispatches.len(), 1);
    assert_eq!(
        state.jobs[0].next_run_at,
        Some(11_000),
        "claim must advance the schedule immediately"
    );

    state.jobs[0].next_run_at = Some(1_500);
    let doubled = claim_due_in_state(&mut state, 2_000, 2_000, &mut new_id, &HashSet::new());
    assert!(
        doubled.is_empty(),
        "a job with an unresolved claim must be skipped, not double-delivered"
    );
    assert_eq!(state.jobs[0].last_skipped_at, Some(2_000));

    let updated = record_dispatch_result_in_state(&mut state, "d1", RunOutcome::Ran, None, 3_000);
    assert!(state.dispatches.is_empty());
    assert_eq!(updated.map(|job| job.run_count), Some(1));
}

#[test]
fn once_jobs_complete_and_clean_skips_do_not_count_runs() {
    let mut state = ScheduleState::default();
    let mut job = job_with(Some(yi_types::schedule::JobSource::Heartbeat), None);
    job.schedule = CronSchedule {
        kind: ScheduleKind::Once,
        expression: "in 1m".to_owned(),
        interval_ms: None,
    };
    job.next_run_at = Some(1_000);
    state.jobs.push(job);
    let mut new_id = || "d1".to_owned();
    let claimed = claim_due_in_state(&mut state, 1_000, 1_000, &mut new_id, &HashSet::new());
    assert_eq!(claimed.len(), 1);
    let updated =
        record_dispatch_result_in_state(&mut state, "d1", RunOutcome::Skipped, None, 2_000);
    let updated = updated.map(|job| (job.status, job.run_count, job.last_skipped_at));
    assert_eq!(
        updated,
        Some((JobStatus::Completed, 0, Some(2_000))),
        "a clean skip re-arms without counting a run; a one-shot completes"
    );
}

#[test]
fn claim_leaves_a_busy_session_due() {
    let mut state = ScheduleState::default();
    let mut job = job_with(Some(yi_types::schedule::JobSource::Heartbeat), None);
    job.session_id = "busy".to_owned();
    job.next_run_at = Some(1_000);
    state.jobs.push(job);
    let mut new_id = || "d1".to_owned();
    let skip = HashSet::from(["busy".to_owned()]);
    let claimed = claim_due_in_state(&mut state, 1_000, 1_000, &mut new_id, &skip);
    assert!(claimed.is_empty());
    assert!(state.dispatches.is_empty());
    assert_eq!(
        state.jobs[0].next_run_at,
        Some(1_000),
        "a busy lane must stay due rather than skip the slot"
    );
}

/// Dies with a `-08:00` refused or read as UTC: GLM wrote one on every timed reminder, and the
/// refusal sent it to a blocker nothing fires, or to a naive time that fired at once.
#[test]
fn an_offset_names_the_instant_and_a_bad_offset_is_refused() {
    let utc = utc_ms("2026-11-02T17:00:00Z");
    assert!(utc.is_some());
    for text in [
        "2026-11-02T09:00:00-08:00",
        "2026-11-02T09:00-08:00",
        "2026-11-02T09:00:00-0800",
        "2026-11-02T09:00:00-08",
        "2026-11-02T22:30:00+05:30",
    ] {
        assert_eq!(utc_ms(text), utc, "{text}");
    }
    for text in [
        "2026-11-02T09:00:00-24:00",
        "2026-11-02T09:00:00-08:60",
        "2026-11-02T09:00:00-8",
        "2026-11-02T09:00:00−08:00",
        "2026-11-02T09:00:00+д",
    ] {
        assert_eq!(utc_ms(text), None, "{text}");
    }
}

/// Dies with a naive time read as UTC: at 19:48 in Los Angeles, "20:18" was already past and the
/// reminder fired at once. Each side of the 2026-11-01 change has its own offset.
#[test]
fn a_time_naming_no_offset_is_wall_time_in_the_local_zone() -> Result<(), String> {
    let zone = los_angeles()?;
    let cases = [
        ("2026-11-02T09:00:00", "2026-11-02T17:00:00Z"),
        ("2026-10-31T09:00:00", "2026-10-31T16:00:00Z"),
        ("2026-11-02", "2026-11-02T08:00:00Z"),
    ];
    for (local, utc) in cases {
        assert_eq!(parse_local_ms(local, &zone), Some(instant(utc)?), "{local}");
    }
    assert_eq!(
        parse_local_ms("2026-11-02T09:00:00Z", &zone),
        Some(instant("2026-11-02T09:00:00Z")?),
        "a named offset is not local"
    );
    let now = instant("2026-11-02T03:48:00Z")?;
    let (_, next) = parse_schedule_in("at 2026-11-01T20:18:00", now, &zone)?;
    assert_eq!(next, instant("2026-11-02T04:18:00Z")?);
    Ok(())
}

/// Dies with `wait_schedule` back on the UTC parser: a reminder the model wrote as a bare time
/// would arm eight hours off in Los Angeles, and every other clock wait in the suite spells `Z`.
#[test]
fn a_reminder_on_a_naive_time_arms_at_its_local_instant() -> Result<(), String> {
    let zone = los_angeles()?;
    let now = instant("2026-11-02T03:48:00Z")?;
    let (schedule, next) = wait_schedule_in("clock://at 2026-11-02T09:00:00", now, &zone)?;
    assert_eq!(schedule.kind, ScheduleKind::Once);
    assert_eq!(next, instant("2026-11-02T17:00:00Z")?);
    let (_, named) = wait_schedule_in("clock://at 2026-11-02T09:00:00Z", now, &zone)?;
    assert_eq!(
        named,
        instant("2026-11-02T09:00:00Z")?,
        "an offset is not local"
    );
    Ok(())
}

#[test]
fn iso_parse_accepts_utc_rejects_nonsense() {
    assert_eq!(utc_ms("1970-01-02"), Some(86_400_000));
    assert_eq!(utc_ms("2026-08-24T00:00:00Z"), Some(MONDAY_MIDNIGHT));
    assert_eq!(
        utc_ms("2026-08-24T01:30Z"),
        Some(MONDAY_MIDNIGHT + 90 * ONE_MINUTE_MS)
    );
    assert_eq!(utc_ms("not a date"), None);
    assert_eq!(utc_ms("2026-13-01"), None);
}

/// A wait on a recurring address (`clock://every 1h`) means the next tick, not every tick.
#[test]
fn a_recurring_wait_completes_after_its_one_firing() {
    let mut job = job_with(None, None);
    job.unblocks = yi_types::plan::doc::TodoLabel::new("ship it").ok();
    let mut state = ScheduleState {
        jobs: vec![job],
        ..ScheduleState::default()
    };
    let claimed = claim_due_in_state(
        &mut state,
        MONDAY_MIDNIGHT,
        MONDAY_MIDNIGHT,
        || "dsp-1".to_owned(),
        &HashSet::new(),
    );
    let id = claimed
        .first()
        .map(|dispatch| dispatch.id.clone())
        .unwrap_or_default();
    let job =
        record_dispatch_result_in_state(&mut state, &id, RunOutcome::Ran, None, MONDAY_MIDNIGHT);
    assert_eq!(
        job.map(|job| job.status),
        Some(JobStatus::Completed),
        "a spent wait stayed armed and would re-fire every interval"
    );
}

#[test]
fn a_deferred_tick_stays_owed_and_retries_before_its_next_tick() {
    let mut state = ScheduleState::default();
    let mut job = job_with(Some(yi_types::schedule::JobSource::Heartbeat), None);
    job.schedule = CronSchedule {
        kind: ScheduleKind::Cron,
        expression: "0 9 * * 1-5".to_owned(),
        interval_ms: None,
    };
    job.next_run_at = Some(1_000);
    state.jobs.push(job);
    let mut new_id = || "d1".to_owned();
    let claimed = claim_due_in_state(&mut state, 1_000, 1_000, &mut new_id, &HashSet::new());
    assert_eq!(claimed.len(), 1);

    let updated =
        record_dispatch_result_in_state(&mut state, "d1", RunOutcome::Deferred, None, 2_000);

    let updated = updated.map(|job| (job.status, job.run_count, job.next_run_at));
    assert_eq!(
        updated,
        Some((
            JobStatus::Active,
            0,
            Some(2_000 + yi_runtime::schedule::DEFER_RETRY_MS)
        )),
        "a deferred weekday tick waited for the next weekday instead of retrying"
    );
}

fn instant(iso: &str) -> Result<u64, String> {
    utc_ms(iso).ok_or_else(|| format!("bad instant {iso}"))
}

/// The parser with the default zone, which is UTC: a test naming an instant means UTC.
fn utc_ms(text: &str) -> Option<u64> {
    parse_local_ms(text, &Zone::default())
}

/// tzdata 2026c's compiled Los Angeles zone, so no case reads the runner's own zone.
fn los_angeles() -> Result<Zone, String> {
    Zone::from_tzif(include_bytes!("fixtures/zoneinfo/America_Los_Angeles"))
        .ok_or_else(|| "the fixture is not a TZif file".to_owned())
}

#[test]
fn a_nine_am_weekday_cron_fires_at_nine_local_on_both_sides_of_a_dst_change() -> Result<(), String>
{
    let zone = los_angeles()?;
    let (_, friday) = parse_schedule_in("0 9 * * 1-5", instant("2026-10-30T12:00Z")?, &zone)?;
    assert_eq!(friday, instant("2026-10-30T16:00Z")?, "09:00 PDT");
    let (_, monday) = parse_schedule_in("0 9 * * 1-5", friday, &zone)?;
    assert_eq!(
        monday,
        instant("2026-11-02T17:00Z")?,
        "09:00 PST after the fall-back"
    );
    let (_, spring) = parse_schedule_in("0 9 * * *", instant("2026-03-07T18:00Z")?, &zone)?;
    assert_eq!(
        spring,
        instant("2026-03-08T16:00Z")?,
        "09:00 PDT the morning DST starts"
    );
    Ok(())
}

#[test]
fn a_wall_time_dst_skips_waits_a_day_and_one_it_repeats_fires_once() -> Result<(), String> {
    let zone = los_angeles()?;
    let (_, gap) = parse_schedule_in("30 2 * * *", instant("2026-03-08T08:00Z")?, &zone)?;
    assert_eq!(
        gap,
        instant("2026-03-09T09:30Z")?,
        "02:30 does not exist on 03-08"
    );
    let (_, first) = parse_schedule_in("30 1 * * *", instant("2026-11-01T07:00Z")?, &zone)?;
    assert_eq!(first, instant("2026-11-01T08:30Z")?, "01:30 PDT");
    let (_, next) = parse_schedule_in("30 1 * * *", first, &zone)?;
    assert_eq!(
        next,
        instant("2026-11-02T09:30Z")?,
        "not again at 01:30 PST"
    );
    Ok(())
}

/// Runs of `expression` in UTC from `from` until `until`, as (day of month, minute of day).
fn runs_until(expression: &str, from: u64, until: u64) -> Result<Vec<(u64, u64)>, String> {
    let (mut runs, mut at) = (Vec::new(), from);
    loop {
        let (_, next) = parse_schedule_in(expression, at, &Zone::default())?;
        if next >= until {
            return Ok(runs);
        }
        let day = (next - from) / (24 * 60 * ONE_MINUTE_MS) + 1;
        runs.push((day, next % (24 * 60 * ONE_MINUTE_MS) / ONE_MINUTE_MS));
        at = next;
    }
}

/// crontab(5)'s own example; the expected days are Python's calendar module over October 2026.
#[test]
fn crontab_five_example_runs_on_the_first_and_fifteenth_and_every_friday() -> Result<(), String> {
    let (october, november) = (instant("2026-10-01T00:00Z")?, instant("2026-11-01T00:00Z")?);
    let either: Vec<(u64, u64)> = [1, 2, 9, 15, 16, 23, 30]
        .into_iter()
        .map(|day| (day, 4 * 60 + 30))
        .collect();
    assert_eq!(runs_until("30 4 1,15 * 5", october, november)?, either);
    let weekdays: Vec<(u64, u64)> = [
        1, 2, 5, 6, 7, 8, 9, 12, 13, 14, 15, 16, 19, 20, 21, 22, 23, 26, 27, 28, 29, 30,
    ]
    .into_iter()
    .map(|day| (day, 9 * 60))
    .collect();
    assert_eq!(runs_until("0 9 * * 1-5", october, november)?, weekdays);
    // A stepped `*/2` opens with `*`, so both fields must match: odd days that are Fridays.
    assert_eq!(
        runs_until("0 0 */2 * 5", october, november)?,
        [(9, 0), (23, 0)]
    );
    Ok(())
}

#[test]
fn a_multibyte_schedule_text_is_refused_not_panicked() {
    let refused = parse_schedule_in("да", MONDAY_MIDNIGHT, &Zone::default());
    assert!(
        refused
            .as_ref()
            .err()
            .is_some_and(|error| error.starts_with("Unsupported cron schedule")),
        "{refused:?}"
    );
}

#[test]
fn the_cached_zone_follows_a_changed_tz_and_a_replaced_file() -> Result<(), Box<dyn Error>> {
    let dir = Scratch::new("yi-zone-cache")?;
    let los_angeles = include_bytes!("fixtures/zoneinfo/America_Los_Angeles");
    let mut renamed = los_angeles.to_vec();
    for at in 0..renamed.len() {
        if renamed.get(at..at + 4) == Some(b"PST\0".as_slice())
            && let Some(byte) = renamed.get_mut(at)
        {
            *byte = b'Q';
        }
    }
    let (first, second) = (
        Zone::from_tzif(los_angeles).ok_or("fixture")?,
        Zone::from_tzif(&renamed).ok_or("renamed fixture")?,
    );
    assert_ne!(first, second);
    let rewrite = |path: &std::path::Path, bytes: &[u8]| -> std::io::Result<()> {
        let modified = std::fs::metadata(path)?.modified()?;
        let mut file = std::fs::File::options().write(true).open(path)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.set_modified(modified)
    };
    let broken = dir.join("broken");
    std::fs::write(&broken, vec![0; los_angeles.len()])?;
    // SAFETY: nextest runs each test in a process of its own, so no other thread reads the env.
    unsafe { std::env::set_var("TZ", format!(":{}", broken.display())) };
    assert_eq!(Zone::local(), Zone::default(), "an unreadable zone is UTC");
    rewrite(&broken, los_angeles)?;
    assert_eq!(Zone::local(), first, "a failed parse was cached");
    rewrite(&broken, &renamed)?;
    assert_eq!(
        Zone::local(),
        first,
        "an unchanged length, inode and mtime is a hit"
    );

    let path = dir.join("zone");
    std::fs::write(&path, los_angeles)?;
    // SAFETY: as above, this process's only thread.
    unsafe { std::env::set_var("TZ", format!(":{}", path.display())) };
    let threads: Vec<_> = (0..8).map(|_| crate::threads::spawn(Zone::local)).collect();
    for thread in threads {
        assert_eq!(thread.join().map_err(|_| "a zone thread panicked")?, first);
    }

    let old = std::fs::metadata(&path)?;
    let staged = dir.join("zone.new");
    std::fs::write(&staged, &renamed)?;
    std::fs::File::options()
        .write(true)
        .open(&staged)?
        .set_modified(old.modified()?)?;
    std::fs::rename(&staged, &path)?;
    let new = std::fs::metadata(&path)?;
    assert_eq!((new.len(), new.modified()?), (old.len(), old.modified()?));
    assert_ne!(
        std::os::unix::fs::MetadataExt::ino(&new),
        std::os::unix::fs::MetadataExt::ino(&old)
    );
    assert_eq!(
        Zone::local(),
        second,
        "a file replaced by rename is read again"
    );

    let other = dir.join("other");
    std::fs::write(&other, los_angeles)?;
    // SAFETY: as above, this process's only thread.
    unsafe { std::env::set_var("TZ", format!(":{}", other.display())) };
    assert_eq!(Zone::local(), first, "a changed $TZ is read again");
    Ok(())
}
