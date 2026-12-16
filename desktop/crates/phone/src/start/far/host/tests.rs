//! The phone joined to recorded far hosts: Logs, Containers and Daemons filled over the wire.
//! Both recordings are `tools/fixtures/far_host.py`'s, from a real `yi serve`.

use std::cell::Cell as Seen;
use std::error::Error;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;

use rune::{Env, Runtime};
use serde_json::Value;
use yd_core::feed::{CONTAINERS, DAEMONS, FeedStatus, SourceCmd, Table};
use yd_core::grid::step::GridMsg;
use yd_core::ids::FeedId;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::row::{Dot, Row, Rows, Value as Cell};
use yd_ui::shown;
use yd_ui::win::{Win, dispatch};

use super::super::tests::{Check, Fault, Host, rows, until, workdir};
use super::{Follow, LOG, wait};
use crate::root::{MAIN, init, poll, view};
use crate::start;
use yd_sources::logs::FEED as LOGS;

/// Written by `tools/fixtures/far_host.py`: PATH holds a `docker` of 501 containers and a
/// `launchctl` of five services, two of them Yi's own and one failed.
const RECORDED: &str = include_str!("../../../../../../fixtures/wire/far-host.jsonl");
/// The same, on a host whose docker says its daemon is down and which has no Yi service.
const BARE: &str = include_str!("../../../../../../fixtures/wire/far-host-bare.jsonl");
const WIDE: (f32, f32) = (1100.0, 800.0);
const TAIL: usize = 64 * 1024;

/// What the recorded host has been asked since the last look.
struct Heard(Host, Seen<usize>);

impl Heard {
    fn new(host: &Host) -> Self {
        Self(host.clone(), Seen::new(0))
    }

    fn new_calls(&self) -> Vec<Value> {
        let all = self.0.heard();
        let from = self.1.replace(all.len());
        all.into_iter().skip(from).collect()
    }
}

/// The recorded host and a view of what it is asked.
fn replay(
    recording: &str,
    work: &std::path::Path,
    far: Option<&str>,
) -> Result<(Host, Heard), Box<dyn Error>> {
    let host = Host::recorded(recording, work, far)?;
    let heard = Heard::new(&host);
    Ok((host, heard))
}

/// The app of `size` joined to `host`, showing the session its recording made.
fn joined_as(host: Host, _session: &str, size: (f32, f32)) -> Result<Runtime<Win>, Box<dyn Error>> {
    let id = host.session().ok_or("the recording made no session")?;
    let mut app = Runtime::new(init(), view, size, Env::new(true, 3.0));
    app.poll = Some(poll);
    app.frame(1.0 / 60.0);
    app.resolve_user_presence(Ok(()))?;
    start::connect(&mut app.state, Box::new(host), Arc::new(|| {}));
    until(&mut app, "the link is up", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    dispatch(&mut app.state, workdir(&id, &std::env::temp_dir()));
    shown::show(&mut app.state, id);
    Ok(app)
}

fn session(recording: &str) -> Result<String, Box<dyn Error>> {
    let made = recording.lines().find_map(|line| {
        let row: Value = serde_json::from_str(line).ok()?;
        Some(row["frame"]["result"]["sessionId"].as_str()?.to_owned())
    });
    Ok(made.ok_or("the recording made no session")?)
}

/// The app showing the recorded session with its folder aimed at, so a pane opened after this
/// starts its source with the session known and no refresh for a newly shown session follows.
fn app(recording: &str) -> Result<(Runtime<Win>, Heard), Box<dyn Error>> {
    let work =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/far-scratch");
    let (host, heard) = replay(recording, &work, Some("studio"))?;
    let mut app = joined_as(host, &session(recording)?, WIDE)?;
    for _ in 0..30 {
        until(&mut app, "a frame", |_| true)?;
    }
    Ok((app, heard))
}

fn open(app: &mut Runtime<Win>, kind: PaneKind) {
    let ask = GridMsg::Open { window: MAIN, kind };
    dispatch(&mut app.state, Msg::Grid(ask));
}

fn table(app: &Runtime<Win>, feed: FeedId) -> Vec<Row> {
    let Ok(hub) = app.state.hub.try_borrow() else {
        return Vec::new();
    };
    rows(hub.model.tables.get(feed))
}

fn status(app: &Runtime<Win>, feed: FeedId) -> Option<FeedStatus> {
    let hub = app.state.hub.try_borrow().ok()?;
    hub.model.tables.get(feed).map(Table::status).cloned()
}

fn texts(app: &Runtime<Win>) -> Vec<String> {
    let shown = app.elements();
    shown
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.text)
        .collect()
}

fn asked(heard: &Heard) -> Vec<Value> {
    heard
        .new_calls()
        .into_iter()
        .filter(|call| call["method"] == "_yi/read")
        .collect()
}

fn addresses(calls: &[Value], scheme: &str) -> Vec<Value> {
    let named = |call: &&Value| {
        call["params"]["address"]
            .as_str()
            .is_some_and(|a| a.starts_with(scheme))
    };
    calls.iter().filter(named).cloned().collect()
}

fn messages(app: &Runtime<Win>) -> Vec<String> {
    let mine = table(app, LOGS);
    mine.iter()
        .filter_map(|row| row.words("message").map(str::to_owned))
        .collect()
}

/// The file `far_host.py` writes: a JSON record every third line, a `warning:` line between.
fn worker_log() -> Vec<(String, String)> {
    (0..1_400)
        .map(|n| match n % 3 {
            0 => (
                format!("{{\"level\":\"info\",\"msg\":\"worker line {n:04}\",\"peer\":\"192.0.2.{}\"}}\n", n % 250),
                format!("worker line {n:04}"),
            ),
            _ => (
                format!("warning: slow upload n={n:04} retry-after=41 é\n"),
                format!("slow upload n={n:04} retry-after=41 é"),
            ),
        })
        .collect()
}

/// Dies with a tail that starts inside a line, a log followed past or short of a byte, or a half
/// line shown before its rest: each page is read from the byte the last ended at.
#[test]
fn the_hosts_log_is_followed_by_bytes_and_a_half_line_waits_for_its_rest() -> Check {
    let (mut app, heard) = app(RECORDED)?;
    until(&mut app, "the session shows", |_| true)?;
    assert_eq!(
        addresses(&asked(&heard), "log:").len(),
        0,
        "no pane is shown, nothing is read"
    );
    open(&mut app, PaneKind::Logs);
    until(&mut app, "the tail arrives", |model| {
        model
            .tables
            .get(LOGS)
            .is_some_and(|table| table.len() > 400)
    })?;

    let lines = worker_log();
    let file: String = lines.iter().map(|(line, _)| line.as_str()).collect();
    let total = file.len();
    // The host reads one byte early and drops through the first newline: whole lines only.
    let early = file.get(total - TAIL - 1..).ok_or("no tail")?;
    let start = total - TAIL - 1 + early.find('\n').ok_or("no newline")? + 1;
    let mut at = 0;
    let kept: Vec<String> = lines
        .iter()
        .filter_map(|(line, said)| {
            at += line.len();
            (at - line.len() >= start).then(|| said.clone())
        })
        .collect();
    let shown = messages(&app);
    let cut = shown.first().ok_or("no rows")?;
    assert!(
        cut.starts_with(&format!(
            "[… last {} of {total} bytes shown · unpaged log cap {TAIL} bytes",
            total - start
        )),
        "{cut}"
    );
    let tail = shown.get(1..=kept.len()).ok_or("the tail is short")?;
    assert_eq!(
        (tail.len(), tail.first(), tail.last()),
        (kept.len(), kept.first(), kept.last()),
        "the tail is the file's last whole lines"
    );
    assert_eq!(tail, kept.as_slice());
    let mine = table(&app, LOGS);
    assert!(
        mine.iter().all(|row| row.words("source") == Some("studio")),
        "the host's name, not this phone's"
    );

    let more =
        |app: &mut Runtime<Win>| dispatch(&mut app.state, Msg::Source(LOGS, SourceCmd::Refresh));
    // The pane's own first refresh may already have read the next page, or the poll will.
    until(&mut app, "the first page of new lines", |model| {
        model
            .tables
            .get(LOGS)
            .is_some_and(|table| table.len() >= kept.len() + 3)
    })?;
    assert_eq!(table(&app, LOGS).len(), kept.len() + 3);
    let now = messages(&app);
    assert_eq!(
        now.get(kept.len() + 1..).ok_or("no new rows")?,
        ["disk almost full: 91% used", "last good line"],
        "the unfinished line is held"
    );
    more(&mut app);
    until(&mut app, "its rest", |model| {
        model
            .tables
            .get(LOGS)
            .is_some_and(|table| table.len() == kept.len() + 4)
    })?;
    assert_eq!(
        messages(&app).last().map(String::as_str),
        Some("half a line, then the rest")
    );
    more(&mut app);
    let mut all = asked(&heard);
    let began = std::time::Instant::now();
    while addresses(&all, "log:").len() < 4 && began.elapsed() < Duration::from_secs(10) {
        until(&mut app, "a frame", |_| true)?;
        all.extend(asked(&heard));
    }
    let reads = addresses(&all, "log:");
    let mut offsets: Vec<Option<u64>> = reads
        .iter()
        .map(|call| call["params"]["offset"].as_u64())
        .collect();
    offsets.dedup();
    let first = total as u64 + 1;
    let half = "error: disk almost full: 91% used\nlast good line\nhalf a li".len() as u64;
    let rest = "ne, then the rest\n".len() as u64;
    assert_eq!(
        offsets,
        [
            None,
            Some(first),
            Some(first + half),
            Some(first + half + rest)
        ],
        "unpaged once, then each page from the byte the last read ended at"
    );
    assert!(addresses(&all, "docker:").is_empty() && addresses(&all, "service:").is_empty());
    assert!(reads.iter().all(|call| call["params"]["address"] == LOG));
    Ok(())
}

#[test]
fn containers_are_the_hosts_and_the_cut_past_five_hundred_is_said_in_the_pane() -> Check {
    let (mut app, heard) = app(RECORDED)?;
    open(&mut app, PaneKind::Containers);
    until(&mut app, "the containers arrive", |model| {
        model
            .tables
            .get(CONTAINERS)
            .is_some_and(|table| table.len() == 501)
    })?;
    let boxes = table(&app, CONTAINERS);
    let named = |name: &str| boxes.iter().find(|row| row.id.as_str() == name);
    let api = named("atlas-api").ok_or("no atlas-api")?;
    assert_eq!(api.get("state"), Some(&Cell::Dot(Dot::Run)));
    assert_eq!(api.words("image"), Some("atlas/api:rate-limit"));
    assert_eq!(
        named("registry").ok_or("no registry")?.get("state"),
        Some(&Cell::Dot(Dot::Fail))
    );
    assert!(
        boxes.iter().all(|row| row.get("actions").is_none()),
        "no Stop, Remove or Start to press on a host this client only reads"
    );
    let note = named("far:note").ok_or("no note")?;
    assert_eq!(
        note.words("say"),
        Some(
            "500 of 501 containers listed · MAX_CONTAINERS 500 · `docker ps -a` in bash lists them all"
        )
    );
    assert_eq!(
        boxes
            .iter()
            .filter(|row| row.id.as_str().starts_with("b-"))
            .count(),
        498
    );
    assert!(
        named("b-498").is_none(),
        "the 501st container is the one the cut left out"
    );

    until(&mut app, "the pane says whose and why", |_| true)?;
    let shown = texts(&app);
    assert!(
        shown.iter().any(|t| t == "studio"),
        "the host's name is on the pane: {shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|t| t.starts_with("500 of 501 containers listed")),
        "{shown:?}"
    );
    assert!(!shown.iter().any(|t| t == "docker"));
    assert_eq!(addresses(&asked(&heard), "docker:").len(), 1);
    Ok(())
}

#[test]
fn the_hosts_yi_services_show_running_stopped_and_failed() -> Check {
    let (mut app, _heard) = app(RECORDED)?;
    open(&mut app, PaneKind::Daemons);
    until(&mut app, "the services arrive", |model| {
        model
            .tables
            .get(DAEMONS)
            .is_some_and(|table| table.len() == 3)
    })?;
    let rows = table(&app, DAEMONS);
    let state = |id: &str| rows.iter().find(|row| row.id.as_str() == id);
    let up = state("com.yi.daemon").ok_or("no daemon")?;
    assert_eq!(
        (up.get("state"), up.words("pid")),
        (Some(&Cell::Dot(Dot::Run)), Some("412"))
    );
    assert_eq!(
        state("yi.backup").ok_or("no backup")?.get("state"),
        Some(&Cell::Dot(Dot::Stop))
    );
    let failed = state("yi.forge-runner").ok_or("no runner")?;
    assert_eq!(failed.get("state"), Some(&Cell::Dot(Dot::Fail)));
    assert_eq!(failed.words("last_line"), Some("exit 78"));
    assert!(state("com.apple.progressd").is_none() && state("com.docker.helper").is_none());
    until(&mut app, "the pane says whose", |_| true)?;
    let shown = texts(&app);
    assert!(shown.iter().any(|t| t == "studio"), "{shown:?}");
    assert!(
        shown.iter().any(|t| t.ends_with("log in to studio")),
        "{shown:?}"
    );
    assert!(
        !shown
            .iter()
            .any(|t| t.contains("this Mac") || t == "This Mac"),
        "{shown:?}"
    );
    Ok(())
}

/// Dies with an empty panel that does not say why, or one that calls a host with no docker an
/// error: the host answers with one `[…]` row, the pane turns it into a note, the feed stays live.
#[test]
fn a_host_with_no_docker_says_nothing_to_show_yet_and_why() -> Check {
    let (mut app, _heard) = app(BARE)?;
    open(&mut app, PaneKind::Containers);
    let why = "Nothing to show yet: docker did not answer on this host: Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?";
    until(&mut app, "the note arrives", |model| {
        model
            .tables
            .get(CONTAINERS)
            .is_some_and(|table| table.len() == 1)
    })?;
    let boxes = table(&app, CONTAINERS);
    assert_eq!(boxes.first().and_then(|row| row.words("say")), Some(why));
    assert_eq!(status(&app, CONTAINERS), Some(FeedStatus::Live), "no error");
    until(&mut app, "the pane shows it", |_| true)?;
    let shown = texts(&app);
    assert!(shown.iter().any(|t| t == why), "{shown:?}");
    assert!(shown.iter().any(|t| t == "studio"));
    let (mut app, _heard) = self::app(BARE)?;
    open(&mut app, PaneKind::Daemons);
    until(&mut app, "no service", |model| {
        model
            .tables
            .get(DAEMONS)
            .is_some_and(|table| table.status() == &FeedStatus::Empty)
    })?;
    assert_eq!(table(&app, DAEMONS).len(), 0);
    Ok(())
}

/// Dies with a source that reads the host on a timer, or on a refresh, for a pane nobody shows.
#[test]
fn a_pane_that_is_closed_asks_the_host_nothing_more() -> Check {
    let (mut app, heard) = app(RECORDED)?;
    open(&mut app, PaneKind::Containers);
    until(&mut app, "the containers arrive", |model| {
        model.tables.get(CONTAINERS).is_some_and(|t| t.len() > 1)
    })?;
    assert_eq!(addresses(&asked(&heard), "docker:").len(), 1);
    let pane = {
        let hub = app.state.hub.try_borrow()?;
        let panes = &hub.model.grid.panes;
        panes
            .iter()
            .find(|pane| pane.kind == PaneKind::Containers)
            .map(|pane| pane.id)
    };
    dispatch(
        &mut app.state,
        Msg::Grid(GridMsg::Close(pane.ok_or("no pane")?)),
    );
    until(&mut app, "the pane is gone", |_| true)?;
    let refresh = |app: &mut Runtime<Win>| {
        dispatch(&mut app.state, Msg::Source(CONTAINERS, SourceCmd::Refresh))
    };
    for _ in 0..3 {
        refresh(&mut app);
        until(&mut app, "a frame", |_| true)?;
    }
    open(&mut app, PaneKind::Containers);
    until(&mut app, "the pane is back", |_| true)?;
    let began = std::time::Instant::now();
    let mut again = 0;
    while again == 0 && began.elapsed() < Duration::from_secs(10) {
        until(&mut app, "a frame", |_| true)?;
        again = addresses(&asked(&heard), "docker:").len();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        again, 1,
        "the pane's return, and nothing before it, read the host"
    );
    Ok(())
}

#[test]
fn a_source_waits_for_its_pane_and_stops_waiting_for_a_timer_once_it_is_gone() {
    let poll = Duration::from_millis(20);
    let (tx, rx) = channel();
    let mut seen = false;
    for ask in [
        SourceCmd::Refresh,
        SourceCmd::Seen(false),
        SourceCmd::Seen(true),
    ] {
        tx.send(ask).ok();
    }
    assert!(
        wait(&rx, poll, &mut seen),
        "the pane coming into view is a look"
    );
    assert!(seen);
    assert!(
        wait(&rx, poll, &mut seen),
        "a shown pane is read again when the poll runs out"
    );
    tx.send(SourceCmd::Seen(false)).ok();
    tx.send(SourceCmd::Refresh).ok();
    drop(tx);
    assert!(
        !wait(&rx, poll, &mut seen),
        "with no pane a refresh is no look, and the app going is the end"
    );
    assert!(!seen);
}

/// Dies with panes that stay blank with no word when no session is shown, as in New chat: the
/// host is asked in a session's name, so each says to open one.
#[test]
fn with_no_session_shown_each_pane_says_to_open_one() -> Check {
    let (host, _heard) = replay(RECORDED, &std::path::PathBuf::from("."), Some("studio"))?;
    let mut app = Runtime::new(init(), view, WIDE, Env::new(true, 3.0));
    app.poll = Some(poll);
    app.frame(1.0 / 60.0);
    app.resolve_user_presence(Ok(()))?;
    start::connect(&mut app.state, Box::new(host), Arc::new(|| {}));
    until(&mut app, "the link is up", |model| {
        matches!(model.wire.link, yd_core::reduce::state::Link::Up { .. })
    })?;
    open(&mut app, PaneKind::Containers);
    let want = "Nothing to show yet: no session is shown: open one to read the host's containers";
    until(&mut app, "the note", |model| {
        let table = model.tables.get(CONTAINERS);
        table.is_some_and(|table| table.len() == 1)
    })?;
    let say = table(&app, CONTAINERS)
        .first()
        .and_then(|row| row.words("say").map(str::to_owned));
    assert_eq!(say.as_deref(), Some(want));
    assert_eq!(status(&app, CONTAINERS), Some(FeedStatus::Live));
    Ok(())
}

/// The restart row the real host answered with when the log it read had been replaced by a
/// shorter one, read from the recording.
fn restarted() -> Result<String, Box<dyn Error>> {
    let found = RECORDED.lines().find_map(|line| {
        let row: Value = serde_json::from_str(line).ok()?;
        let text = row["frame"]["result"]["text"].as_str()?;
        text.starts_with("[… log restarted")
            .then(|| text.to_owned())
    });
    Ok(found.ok_or("the recording has no restart row")?)
}

/// Dies with a follower that keeps asking past the end of a log that was replaced, and says
/// nothing: it starts over from the log's new end, and tells the person the log shrank.
#[test]
fn a_log_that_shrank_is_read_again_from_its_new_end_and_says_so() -> Check {
    let mut follow = Follow::default();
    let tail = "log worker · daemon.worker.log · 71729 bytes\none\n";
    follow.take(tail, None).ok_or("the tail")?;
    assert_eq!(follow.ask()["offset"], 71_730);
    let taken = follow.take(&restarted()?, None).ok_or("the restart")?;
    assert!(taken.more, "it asks again at once, for the new tail");
    assert_eq!(taken.lines.len(), 1);
    assert!(
        taken.lines[0].starts_with("[…] the host's log is shorter than it was (")
            && taken.lines[0].ends_with("reading it again from its new end"),
        "{:?}",
        taken.lines
    );
    assert_eq!(follow.ask(), serde_json::json!({"address": LOG}));
    Ok(())
}

/// A pane after a read fails and the next answers as before. Dies with a pane left in error: no
/// `Reset` or `Upsert` went out, the rows being the same. `drop`: a link that falls.
fn failed_then_good(kind: PaneKind, feed: FeedId, drop: bool, many: usize) -> Check {
    use std::sync::atomic::Ordering::SeqCst;
    let work =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/far-scratch");
    let (host, _heard) = replay(RECORDED, &work, Some("studio"))?;
    let (refusing, faults) = (host.refusing.clone(), host.clone());
    let mut app = joined_as(host, &session(RECORDED)?, WIDE)?;
    for _ in 0..30 {
        until(&mut app, "a frame", |_| true)?;
    }
    open(&mut app, kind);
    until(&mut app, "the rows arrive", |model| {
        model
            .tables
            .get(feed)
            .is_some_and(|table| table.len() >= many)
    })?;
    assert_eq!(status(&app, feed), Some(FeedStatus::Live));
    let refresh =
        |app: &mut Runtime<Win>| dispatch(&mut app.state, Msg::Source(feed, SourceCmd::Refresh));
    match drop {
        true => faults.fail_next("_yi/read", Fault::Drop),
        false => refusing.store(true, SeqCst),
    }
    refresh(&mut app);
    until(&mut app, "the read fails", |model| {
        matches!(
            model.tables.get(feed).map(Table::status),
            Some(FeedStatus::Error(_))
        )
    })?;
    refusing.store(false, SeqCst);
    let began = std::time::Instant::now();
    while status(&app, feed) != Some(FeedStatus::Live) {
        refresh(&mut app);
        until(&mut app, "a frame", |_| true)?;
        assert!(
            began.elapsed() < Duration::from_secs(20),
            "the pane never went live again"
        );
    }
    Ok(())
}

#[test]
fn a_failed_read_then_the_same_good_answer_leaves_containers_live() -> Check {
    failed_then_good(PaneKind::Containers, CONTAINERS, false, 2)
}

#[test]
fn a_failed_read_then_the_same_good_answer_leaves_daemons_live() -> Check {
    failed_then_good(PaneKind::Daemons, DAEMONS, false, 3)
}

#[test]
fn a_link_that_fell_during_a_log_read_leaves_logs_live_when_it_answers_again() -> Check {
    failed_then_good(PaneKind::Logs, LOGS, true, 400)
}

/// Dies with a log left in error by a failed read that no row follows: the recovery every far
/// source shares sends `Live` on the first good read after a failure, and only then.
#[test]
fn a_feed_in_error_is_made_live_by_the_first_good_read_and_only_that_one() -> Check {
    use super::Recover;
    use yd_core::inbox::inbox;
    let (sender, inbox) = inbox(|| {});
    let out = sender.feed(LOGS);
    let mut model = yd_core::model::Model::default();
    let mut back = Recover::default();
    back.good(&out)?;
    inbox.drain(&mut model);
    assert!(
        model.tables.get(LOGS).is_none(),
        "a good read after a good read says nothing"
    );
    back.failed(&out, yd_core::wire::frame::Refusal::TimedOut.to_string())?;
    inbox.drain(&mut model);
    assert!(matches!(
        model.tables.get(LOGS).map(Table::status),
        Some(FeedStatus::Error(_))
    ));
    back.good(&out)?;
    inbox.drain(&mut model);
    assert_eq!(
        model.tables.get(LOGS).map(Table::status),
        Some(&FeedStatus::Live)
    );
    Ok(())
}
