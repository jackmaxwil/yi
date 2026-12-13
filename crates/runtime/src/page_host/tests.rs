use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use yi_browser::Update;
use yi_types::acp_page::{AcpPageInputParams, AcpPageNote, AcpPageOpenParams, PageInput};

use super::{
    Cmd, DEVICE_PAGES, Drive, Flow, Judge, MAX_PAGES, Pages, STALE, Seated, Sent, Tell, UNSTAMPED,
    admitted, body_file, judged, launch, placed, refusal,
};
use crate::wall::Wall;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// How long a test waits on a page's thread before it calls the thread stuck.
const WAIT: Duration = Duration::from_secs(20);

struct Fake {
    updates: Receiver<Update>,
    applied: Sender<PageInput>,
    repaints: Arc<AtomicUsize>,
    refused: Arc<AtomicUsize>,
    /// Held by a test to stop the page's thread where it reads or drives the engine.
    stalled: Arc<std::sync::Mutex<()>>,
    turned: Sender<bool>,
}

impl Drive for Fake {
    fn poll(&mut self) -> Vec<Update> {
        let _stalled = self.stalled.lock();
        self.updates.try_iter().collect()
    }

    fn apply(&mut self, input: &PageInput) -> Result<(), String> {
        let _stalled = self.stalled.lock();
        if *input == PageInput::Other {
            return Err("this host does not know that kind of page input".to_owned());
        }
        self.applied.send(input.clone()).map_err(|e| e.to_string())
    }

    fn repaint(&mut self) {
        self.repaints.fetch_add(1, Ordering::SeqCst);
    }

    fn blocked(&mut self) -> u64 {
        u64::try_from(self.refused.swap(0, Ordering::SeqCst)).unwrap_or(u64::MAX)
    }

    fn lossy(&mut self, on: bool) {
        let _ = self.turned.send(on);
    }
}

fn walled() -> Judge {
    let wall = Wall {
        deny_url: vec!["https://walled.example".to_owned()],
        ..Wall::default()
    };
    Arc::new(move |address: &str| refusal(&wall, address))
}

struct Opened {
    pages: Arc<Pages>,
    updates: Sender<Update>,
    applied: Receiver<PageInput>,
    notes: Receiver<AcpPageNote>,
    repaints: Arc<AtomicUsize>,
    refused: Arc<AtomicUsize>,
    stalled: Arc<std::sync::Mutex<()>>,
    turned: Receiver<bool>,
    ask: AcpPageOpenParams,
}

fn opened(pages: &Arc<Pages>, peer: &str, page: u64) -> Result<Opened, String> {
    let (updates, polled) = channel();
    let (applied_tx, applied) = channel();
    let (told, notes) = channel();
    let (turned_tx, turned) = channel();
    let ask = AcpPageOpenParams {
        session_id: "s1".to_owned(),
        page,
        peer: Some(peer.to_owned()),
        ..AcpPageOpenParams::default()
    };
    let (repaints, refused) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let stalled = Arc::new(std::sync::Mutex::new(()));
    let fake = Fake {
        updates: polled,
        applied: applied_tx,
        repaints: Arc::clone(&repaints),
        refused: Arc::clone(&refused),
        stalled: Arc::clone(&stalled),
        turned: turned_tx,
    };
    let tell: Tell = Arc::new(move |note| drop(told.send(note)));
    let Seated::New(seat) = pages.seat(peer, page, "s1")? else {
        return Err(format!("page {page} of {peer} is open already"));
    };
    Pages::run(fake, seat, &ask, walled(), tell)?;
    Ok(Opened {
        pages: Arc::clone(pages),
        updates,
        applied,
        notes,
        repaints,
        refused,
        stalled,
        turned,
        ask,
    })
}

impl Opened {
    fn input(&self, seen: Option<u64>, input: Option<PageInput>) -> Result<(), String> {
        let ask = AcpPageInputParams {
            session_id: self.ask.session_id.clone(),
            page: self.ask.page,
            peer: self.ask.peer.clone(),
            seen,
            input,
            ..AcpPageInputParams::default()
        };
        self.pages.send(&ask, false)
    }

    /// Waits until the page's thread has read every update sent so far.
    fn settled(&self, mark: &str) -> TestResult {
        self.updates.send(Update::PageError(mark.to_owned()))?;
        let said = self.notes.recv_timeout(WAIT)?.note;
        assert_eq!(said.as_deref(), Some(mark));
        Ok(())
    }
}

fn sent(seq: u64, data: &str, dropped: u64, after: u64) -> Sent {
    Sent {
        seq,
        data: data.to_owned(),
        dropped,
        after,
    }
}

/// Dies with frames queued for a slow watcher: ten unacknowledged frames would be ten sends,
/// and a keep-alive naming an older frame, or one never sent, would put a second on the link.
#[test]
fn a_slow_watcher_gets_the_newest_frame_and_never_a_queue() {
    let (mut flow, now) = (Flow::default(), Instant::now());
    let all: Vec<Sent> = (0..10)
        .filter_map(|n| flow.offer(format!("frame {n}"), n, now))
        .collect();
    assert_eq!(
        all,
        [sent(1, "frame 0", 0, 0)],
        "one flies; nine wait in one slot"
    );
    assert_eq!(
        flow.seen(0, now),
        None,
        "a keep-alive with nothing drawn frees nothing"
    );
    assert_eq!(
        flow.seen(7, now),
        None,
        "nor does a frame that was never sent"
    );
    assert_eq!(flow.seen(1, now), Some(sent(2, "frame 9", 8, 9)));
    assert_eq!(flow.offer("frame 10".to_owned(), 9, now), None);
    assert_eq!(
        flow.seen(1, now),
        None,
        "an older frame's word frees nothing"
    );
    assert_eq!(flow.seen(2, now), Some(sent(3, "frame 10", 0, 9)));
    assert_eq!(
        flow.seen(3, now),
        None,
        "and nothing waits behind the newest"
    );
}

/// Dies with a frame sent to a device whose connection ended, or with the page stuck once
/// the device is back: the frame on its way went with the connection.
#[test]
fn a_device_that_is_away_is_sent_nothing_and_gets_the_newest_when_back() {
    let (mut flow, now) = (Flow::default(), Instant::now());
    assert!(flow.offer("a".to_owned(), 0, now).is_some());
    assert_eq!(flow.hold(true, now), None);
    assert_eq!(flow.offer("b".to_owned(), 0, now), None);
    assert_eq!(flow.offer("c".to_owned(), 0, now), None);
    assert_eq!(
        flow.seen(1, now),
        None,
        "nothing goes while nobody is there"
    );
    assert_eq!(flow.hold(false, now), Some(sent(2, "c", 1, 0)));
}

/// Dies with a page frozen for good by a frame its watcher never got: a watcher that still
/// speaks frees the place once the frame is [`STALE`] old, and not a millisecond before.
#[test]
fn a_frame_its_watcher_never_got_stops_holding_the_next_once_stale() -> TestResult {
    let (mut flow, now) = (Flow::default(), Instant::now());
    assert!(flow.offer("lost".to_owned(), 0, now).is_some());
    assert_eq!(flow.offer("next".to_owned(), 0, now), None);
    let short = now
        .checked_add(STALE - Duration::from_millis(1))
        .ok_or("clock")?;
    assert_eq!(flow.alive(short), None);
    assert_eq!(
        flow.seen(0, short),
        None,
        "a keep-alive naming an older frame, in time"
    );
    let stale = now.checked_add(STALE).ok_or("clock")?;
    assert_eq!(flow.seen(0, stale), Some(sent(2, "next", 0, 0)));
    Ok(())
}

/// The base64 bytes a frame of a flat 390 by 700 page at scale 1 may be: the tier-2 journey
/// `a_tap_on_a_flat_page_is_answered_over_a_held_link` measured 22,008 at most on Moli.
const FRAME: u64 = 28_000;
/// The same for a page that is one photograph, sent as JPEG: the journey measured 27,556.
const PHOTO: u64 = 40_000;
/// What a tap on a photograph must be answered in on the held link: the link's own bound and
/// the engine's time to encode a picture that does not pack.
const PHOTO_TAP: u64 = 2_000;
/// The link the bound is named for: 1 Mbit a second is 125 bytes a millisecond, 150 ms each way.
const RATE: u64 = 125;
const LATENCY: u64 = 150;
/// A page that never rests paints a frame this often: the page engine's screencast interval.
const PAINT: u64 = 100;

/// The bound for frames of `bytes`: the tap going up, a frame already flying and its
/// acknowledgement, then the answering frame coming down.
const fn bound(bytes: u64) -> u64 {
    2 * (bytes / RATE) + 4 * LATENCY + PAINT
}

/// Dies with a tap answered late or frames piling up: a page repainting ten times a second
/// over 1 Mbit and 150 ms, through the real [`Flow`], with flat frames and 7 s photo frames.
#[test]
fn a_tap_is_answered_inside_the_bound_and_one_frame_is_ever_on_the_link() -> TestResult {
    let start = Instant::now();
    let at = |ms: u64| start.checked_add(Duration::from_millis(ms)).ok_or("clock");
    for (bytes, step) in [(FRAME, 1), (PHOTO, 1), (900_000, 97)] {
        let flight = bytes / RATE + LATENCY;
        let (mut worst, mut sent_all, mut painted_all) = (0, 0u64, 0u64);
        for tap in (1_000..1_000 + flight + LATENCY).step_by(step) {
            let mut flow = Flow::default();
            // A frame in flight: when it lands at the watcher, its number, the inputs before it.
            let mut flying: Option<(u64, u64, u64)> = None;
            let mut acks: Vec<(u64, u64)> = Vec::new();
            let mut answered = None;
            for now in 0..tap + 10 * bound(bytes) {
                let mut going = Vec::new();
                if now % PAINT == 0 {
                    painted_all += 1;
                    let after = u64::from(now >= tap + LATENCY);
                    going.extend(flow.offer(String::new(), after, at(now)?));
                }
                if let Some(due) = acks.iter().position(|(due, _)| *due == now) {
                    going.extend(flow.seen(acks.remove(due).1, at(now)?));
                }
                // The watcher's keep-alive names the last frame it drew, every 20 s.
                if now % 20_000 == 0 {
                    let drawn = flying.map_or(0, |(_, seq, _)| seq.saturating_sub(1));
                    going.extend(flow.seen(drawn, at(now)?));
                }
                for frame in going {
                    assert!(flying.is_none(), "two frames on the link at {now} ms");
                    flying = Some((now + flight, frame.seq, frame.after));
                    sent_all += 1;
                }
                if let Some((lands, seq, after)) = flying.filter(|(lands, ..)| *lands == now) {
                    flying = None;
                    acks.push((lands + LATENCY, seq));
                    if after >= 1 {
                        answered = Some(now - tap);
                        break;
                    }
                }
            }
            worst = worst.max(answered.ok_or("the tap was never answered")?);
        }
        let most = bound(bytes);
        assert!(worst <= most, "{bytes}: a tap took {worst} ms of {most}");
        assert!(
            worst > most / 2,
            "{bytes}: the bound is slack at {worst} ms"
        );
        assert!(
            sent_all * 4 < painted_all,
            "{bytes}: frames were sent, not dropped"
        );
    }
    Ok(())
}

/// Dies with a host page opened behind the session's wall, or on a local file: the refusal
/// names the wall's entry, and a spelling in another case is the same address.
#[test]
fn a_page_behind_the_wall_is_refused_by_name() {
    let judge = walled();
    for url in ["https://walled.example/a", "HTTPS://Walled.Example/b?c"] {
        let refused = admitted(&judge, url).err().unwrap_or_default();
        assert!(
            refused.starts_with("Permission denied: Denied by the reviewer wall"),
            "{refused}"
        );
        assert!(refused.contains("https://walled.example"), "{refused}");
        assert!(refused.contains("deny_url"), "{refused}");
    }
    assert_eq!(admitted(&judge, "https://open.example/a"), Ok(()));
    assert_eq!(admitted(&judge, "http://127.0.0.1:3000/"), Ok(()));
    for file in [
        "file:///etc/passwd",
        "view-source:file:///x",
        "chrome://gpu",
    ] {
        let refused = admitted(&judge, file).err().unwrap_or_default();
        assert!(refused.contains("an http or https address"), "{refused}");
    }
}

/// Dies with a link or a redirect carrying an open page behind the wall, where the open
/// itself would have been refused: the page closes and says which entry.
#[test]
fn a_page_that_leaves_for_a_walled_address_closes_by_name() -> TestResult {
    let page = opened(&Arc::default(), "phone", 1)?;
    page.updates
        .send(Update::Url("https://open.example/".to_owned()))?;
    let landed = page.notes.recv_timeout(WAIT)?;
    assert_eq!(landed.url.as_deref(), Some("https://open.example/"));
    page.updates.send(Update::Frame("before".to_owned()))?;
    assert_eq!(
        page.notes.recv_timeout(WAIT)?.data.as_deref(),
        Some("before")
    );
    page.updates
        .send(Update::Url("https://walled.example/secret".to_owned()))?;
    let closed = page.notes.recv_timeout(WAIT)?.closed.unwrap_or_default();
    assert!(closed.contains("https://walled.example"), "{closed}");
    assert!(closed.contains("deny_url"), "{closed}");
    assert!(page.notes.recv_timeout(WAIT).is_err(), "nothing follows");
    let gone = page.input(None, Some(PageInput::Reload));
    assert!(gone.is_err_and(|why| why.starts_with("no open page 1")));
    Ok(())
}

/// Dies with a tap lost, miscounted or sent behind the wall, or a frame claiming a tap it was
/// painted before: one held behind another counts the inputs before its paint, not its send.
#[test]
fn inputs_reach_the_page_in_order_and_a_frame_counts_those_before_its_paint() -> TestResult {
    let page = opened(&Arc::default(), "phone", 1)?;
    page.updates.send(Update::Frame("one".to_owned()))?;
    let first = page.notes.recv_timeout(WAIT)?;
    assert_eq!((first.seq, first.after, first.dropped), (Some(1), 0, 0));
    // The engine's frame is waiting to be read when the tap arrives: it was painted before it.
    page.updates.send(Update::Frame("in the pipe".to_owned()))?;
    let tap = PageInput::Tap { x: 10, y: 20 };
    page.input(Some(1), Some(tap.clone()))?;
    let piped = page.notes.recv_timeout(WAIT)?;
    assert_eq!(piped.data.as_deref(), Some("in the pipe"));
    assert_eq!(
        (piped.seq, piped.after),
        (Some(2), 0),
        "read with the tap, painted before it"
    );
    page.input(None, Some(PageInput::Other))?;
    let walled = PageInput::Go {
        url: "https://walled.example/x".to_owned(),
    };
    page.input(None, Some(walled))?;
    let key = PageInput::Key {
        key: "Enter".to_owned(),
    };
    page.input(None, Some(key.clone()))?;
    assert_eq!(page.applied.recv_timeout(WAIT)?, tap);
    assert_eq!(page.applied.recv_timeout(WAIT)?, key);
    let unknown = page.notes.recv_timeout(WAIT)?.note.unwrap_or_default();
    assert_eq!(unknown, "this host does not know that kind of page input");
    let refused = page.notes.recv_timeout(WAIT)?.note.unwrap_or_default();
    assert!(refused.contains("deny_url"), "{refused}");
    for n in 0..5 {
        page.updates.send(Update::Frame(format!("after {n}")))?;
    }
    page.settled("painted")?;
    page.input(Some(2), None)?;
    let newest = page.notes.recv_timeout(WAIT)?;
    assert_eq!(newest.data.as_deref(), Some("after 4"));
    assert_eq!((newest.seq, newest.after, newest.dropped), (Some(3), 2, 4));
    Ok(())
}

fn ask_of(peer: Option<&str>, session: &str, page: u64) -> AcpPageInputParams {
    AcpPageInputParams {
        session_id: session.to_owned(),
        page,
        peer: peer.map(str::to_owned),
        input: Some(PageInput::Reload),
        ..AcpPageInputParams::default()
    }
}

/// Dies with one device driving another's page, a page reached through another session or an
/// unstamped request, or a cap unsaid: two a device and four a worker, at each and one past.
#[test]
fn a_page_is_its_devices_alone_and_each_cap_is_named() -> TestResult {
    let pages: Arc<Pages> = Arc::default();
    let mine = opened(&pages, "phone", 1)?;
    let gone = Err("no open page 1: open it with _yi/page_open first".to_owned());
    for other in [
        ask_of(Some("tablet"), "s1", 1),
        ask_of(Some("phone"), "s2", 1),
    ] {
        assert_eq!(pages.send(&other, false), gone);
    }
    let unstamped = pages.send(&ask_of(None, "s1", 1), false);
    assert_eq!(unstamped, Err(UNSTAMPED.to_owned()));
    assert!(
        mine.applied.try_recv().is_err(),
        "another's input was applied"
    );
    let second = opened(&pages, "phone", 2)?;
    let third = pages.seat("phone", 3, "s1").err().unwrap_or_default();
    assert_eq!(
        third,
        "this client has 2 host pages open (DEVICE_PAGES 2); close one with _yi/page_close"
    );
    let again = pages.seat("phone", 2, "s1")?;
    assert!(
        matches!(again, Seated::Open(_)),
        "its own open page is reused"
    );
    let others = [opened(&pages, "tablet", 1)?, opened(&pages, "tablet", 2)?];
    let fifth = pages.seat("laptop", 1, "s1").err().unwrap_or_default();
    assert_eq!(
        fifth,
        "4 host pages are open in this worker process (MAX_PAGES 4); close one with _yi/page_close"
    );
    pages.send(&ask_of(Some("phone"), "s1", 2), true)?;
    assert!(
        pages.seat("laptop", 1, "s1").is_ok(),
        "a closed page frees a place"
    );
    drop((second, others));
    Ok(())
}

/// Dies with opens that race each passing the cap before any takes its place: sixteen at
/// once for one device seat exactly two, and a seat let go before its engine starts is free.
#[test]
fn opens_at_once_never_pass_the_cap() -> TestResult {
    let pages: Arc<Pages> = Arc::default();
    let start = Arc::new(std::sync::Barrier::new(16));
    let racing: Vec<_> = (0..16u64)
        .map(|page| {
            let (pages, start) = (Arc::clone(&pages), Arc::clone(&start));
            std::thread::spawn(move || {
                start.wait();
                pages.seat("phone", page, "s1").ok()
            })
        })
        .collect();
    let seats: Vec<Seated> = racing
        .into_iter()
        .filter_map(|thread| thread.join().ok().flatten())
        .collect();
    assert_eq!(seats.len(), DEVICE_PAGES);
    drop(seats);
    assert!(
        pages.seat("phone", 99, "s1").is_ok(),
        "a seat let go is free"
    );
    // Sixteen clients at once, one page each: the worker's own cap is the one that binds.
    let pages: Arc<Pages> = Arc::default();
    let start = Arc::new(std::sync::Barrier::new(16));
    let racing: Vec<_> = (0..16u64)
        .map(|client| {
            let (pages, start) = (Arc::clone(&pages), Arc::clone(&start));
            std::thread::spawn(move || {
                start.wait();
                pages.seat(&format!("client:{client}"), 1, "s1").ok()
            })
        })
        .collect();
    let seats: Vec<Seated> = racing
        .into_iter()
        .filter_map(|thread| thread.join().ok().flatten())
        .collect();
    assert_eq!(seats.len(), MAX_PAGES);
    Ok(())
}

/// Dies with a page that outlives its device or its session: a device that left is sent
/// nothing and its page closes after the wait, unless it speaks first and is painted again.
#[test]
fn a_page_ends_with_its_device_or_its_session_and_a_returning_device_keeps_it() -> TestResult {
    let pages: Arc<Pages> = Arc::default();
    let page = opened(&pages, "phone", 1)?;
    let all = |grace_ms: Option<u64>| AcpPageInputParams {
        peer: Some("phone".to_owned()),
        all: true,
        grace_ms,
        ..AcpPageInputParams::default()
    };
    pages.send(&all(Some(600_000)), true)?;
    page.updates.send(Update::Frame("unseen".to_owned()))?;
    page.settled("away")?;
    page.input(None, None)?;
    let back = page.notes.recv_timeout(WAIT)?;
    assert_eq!(back.data.as_deref(), Some("unseen"), "sent once it is back");
    // The frame is sent a step before the engine is asked to paint: wait out that step.
    page.settled("back")?;
    assert_eq!(page.repaints.load(Ordering::SeqCst), 1, "and painted again");
    let Seated::Open(held) = pages.seat("phone", 1, "s1")? else {
        return Err("an open page was opened afresh".into());
    };
    held.try_send(Cmd::Reopen("http://127.0.0.1:3000/".to_owned()))?;
    let went = page.applied.recv_timeout(WAIT)?;
    assert_eq!(
        went,
        PageInput::Go {
            url: "http://127.0.0.1:3000/".to_owned()
        }
    );
    let empty = |what: &str| -> TestResult {
        let began = Instant::now();
        while !pages.open().is_empty() {
            if began.elapsed() > WAIT {
                return Err(format!("never closed: {what}").into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    };
    pages.send(&all(Some(30)), true)?;
    empty("a device gone past its wait")?;
    let _unpaired = opened(&pages, "phone", 1)?;
    pages.send(&all(None), true)?;
    empty("an unpaired device")?;
    let _session = opened(&pages, "phone", 1)?;
    pages.close_session("s2");
    assert_eq!(pages.open().len(), 1, "another session's close took it");
    pages.close_session("s1");
    empty("a closed session")
}

/// Dies with an open that reaches the engine unjudged, or with a body left on disk: nothing
/// is written until the place is taken, and the body's file goes when the page's seat does.
#[test]
fn an_open_is_judged_first_and_its_body_is_on_disk_only_while_it_is_open() -> TestResult {
    let ask = |url: &str| AcpPageOpenParams {
        url: Some(url.to_owned()),
        ..AcpPageOpenParams::default()
    };
    let refused = judged(&ask("https://walled.example/a"), &walled()).map(drop);
    assert!(refused.is_err_and(|why| why.contains("deny_url")));
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    let dir = target.join(format!("yi-page-bodies-{}", std::process::id()));
    let file = body_file(&dir, &("client:disk".to_owned(), 7));
    let disk = |ask: AcpPageOpenParams| AcpPageOpenParams {
        session_id: "s1".to_owned(),
        page: 7,
        peer: Some("client:disk".to_owned()),
        ..ask
    };
    let pages: Arc<Pages> = Arc::default();
    let refused = placed(
        &pages,
        &dir,
        &disk(ask("https://walled.example/a")),
        &walled(),
    );
    assert!(refused.is_err() && pages.open().is_empty() && !file.exists());
    let neither = judged(&AcpPageOpenParams::default(), &walled()).map(drop);
    assert!(neither.is_err_and(|why| why.contains("\"url\" or \"html\"")));

    let first = placed(
        &pages,
        &dir,
        &disk(ask("http://127.0.0.1:3000/")),
        &walled(),
    )?;
    let (Seated::New(seat), "http://127.0.0.1:3000/") = (first.0, first.1.as_str()) else {
        return Err("an address opened no new page, or went somewhere else".into());
    };
    assert!(!file.exists(), "an address wrote a body");
    let body = disk(AcpPageOpenParams {
        html: Some("<p>a body</p>".to_owned()),
        ..AcpPageOpenParams::default()
    });
    let (Seated::Open(_), again) = placed(&pages, &dir, &body, &walled())? else {
        return Err("the open page was opened as a second one".into());
    };
    assert_eq!(again, format!("file://{}", file.display()));
    assert_eq!(std::fs::read_to_string(&file)?, "<p>a body</p>");
    drop(seat);
    assert!(!file.exists(), "the body outlived its page");

    let (Seated::New(old), _) = placed(&pages, &dir, &body, &walled())? else {
        return Err("a closed page was still open".into());
    };
    pages.close_session("s1");
    let (Seated::New(new), _) = placed(&pages, &dir, &body, &walled())? else {
        return Err("a closed page was still open".into());
    };
    drop(old);
    assert!(
        file.exists(),
        "a page that closed late took the next one's body"
    );
    drop(new);
    assert!(!file.exists(), "the body outlived its page");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// Dies with a page that never hears its device left, because its inputs were full when the
/// word came: the word waits for room, and the page still closes when its wait ends.
#[test]
fn a_page_with_no_room_for_input_still_hears_its_device_left() -> TestResult {
    let pages: Arc<Pages> = Arc::default();
    let page = opened(&pages, "phone", 1)?;
    let stall = page.stalled.lock().map_err(|_| "poisoned")?;
    let mut full = 0;
    while page.input(None, Some(PageInput::Reload)).is_ok() {
        full += 1;
        assert!(full < 1_000, "the page's inputs never filled");
    }
    let leaving = {
        let pages = Arc::clone(&pages);
        std::thread::spawn(move || {
            let all = AcpPageInputParams {
                peer: Some("phone".to_owned()),
                all: true,
                grace_ms: Some(30),
                ..AcpPageInputParams::default()
            };
            pages.send(&all, true)
        })
    };
    // Long enough for the word to have been tried against the full page, were it only tried.
    std::thread::sleep(Duration::from_millis(100));
    drop(stall);
    leaving.join().map_err(|_| "the leave panicked")??;
    let began = Instant::now();
    while !pages.open().is_empty() {
        assert!(
            began.elapsed() < WAIT,
            "the page never heard its device left"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

/// A link held to [`RATE`] and [`LATENCY`]: each message leaves once the ones before it have,
/// takes its bytes' time, and lands a latency later.
fn held<T: Send + 'static>(deliver: impl Fn(T) + Send + 'static) -> Sender<(usize, T)> {
    let (tx, rx) = channel::<(usize, T)>();
    let stamped = {
        let (stamp, stamped) = channel();
        std::thread::spawn(move || {
            let mut free = Instant::now();
            for (bytes, message) in rx {
                let ms = u64::try_from(bytes).unwrap_or(u64::MAX) / RATE;
                free = free.max(Instant::now()) + Duration::from_millis(ms);
                if stamp
                    .send((free + Duration::from_millis(LATENCY), message))
                    .is_err()
                {
                    return;
                }
            }
        });
        stamped
    };
    std::thread::spawn(move || {
        for (lands, message) in stamped {
            std::thread::sleep(lands.saturating_duration_since(Instant::now()));
            deliver(message);
        }
    });
    tx
}

/// A page with a paragraph of text, a picture drawn by the page and a button that repaints it.
const TAPPED: &str = "<!doctype html><meta name=viewport content='width=device-width'>\
<body style='font:16px system-ui;margin:16px'>\
<button id=b style='width:100%;height:60px;font-size:20px'>Tapped 0 times</button><h1>Orders</h1><p>Forty-two orders are open. \
The oldest has waited three days for a part that ships on Tuesday.</p>\
<canvas id=c width=358 height=200></canvas><script>\
let n=0;const c=document.getElementById('c').getContext('2d');\
function draw(){for(let i=0;i<24;i++){c.fillStyle=`hsl(${(i*15+n*40)%360} 70% 50%)`;\
c.fillRect(i*15,200-((i*37+n*53)%190),12,200)}}draw();\
b.onclick=()=>{n++;b.textContent=`Tapped ${n} times`;draw()}</script>";

/// A page that is one photograph: every pixel its own colour, repainted on a tap.
const PICTURE: &str = "<!doctype html><body style='margin:0'>\
<button id=b style='position:absolute;top:16px;left:10px;width:370px;height:60px'>Tapped 0</button>\
<canvas id=c width=390 height=700></canvas><script>\
const c=document.getElementById('c').getContext('2d');let k=0;function draw(){\
const im=c.createImageData(390,700);for(let y=0;y<700;y++)for(let x=0;x<390;x++){\
const i=(y*390+x)*4,n=(Math.random()*24)|0;im.data[i]=(x*0.6+n+k)|0;im.data[i+1]=(y*0.3+n)|0;\
im.data[i+2]=(150+n)|0;im.data[i+3]=255}c.putImageData(im,0,0)}draw();\
b.onclick=()=>{k+=20;b.textContent='Tapped '+k;draw()}</script>";

/// Taps a real page `taps` times over the held link and says what crossed it: the frames'
/// base64 bytes and each tap's answer in milliseconds, both sorted.
fn tapped(html: &str, taps: u64) -> Result<(Vec<usize>, Vec<u128>), Box<dyn std::error::Error>> {
    let home = std::path::PathBuf::from(std::env::var("HOME")?);
    let yi = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/yi");
    let origin = yi_browser::Origin::page(html)?;
    let ask = AcpPageOpenParams {
        session_id: "s1".to_owned(),
        page: 1,
        peer: Some("phone".to_owned()),
        url: Some(origin.url()),
        ..AcpPageOpenParams::default()
    };
    let judge = walled();
    let pages: Arc<Pages> = Arc::default();
    let (landed, notes) = channel::<AcpPageNote>();
    let down = held(move |note| drop(landed.send(note)));
    let tell: Tell = Arc::new(move |note| {
        let bytes = serde_json::to_string(&note).map_or(0, |line| line.len());
        drop(down.send((bytes, note)));
    });
    let Seated::New(seat) = pages.seat("phone", 1, "s1")? else {
        return Err("the page was open already".into());
    };
    let url = judged(&ask, &judge)?.url(Path::new("unused"))?;
    let page = launch(&home, &yi, &ask, &url, &judge)?;
    Pages::run(page, seat, &ask, judge, tell)?;
    let up = {
        let pages = Arc::clone(&pages);
        held(move |ask: AcpPageInputParams| drop(pages.send(&ask, false)))
    };
    let say = |seen: Option<u64>, input: Option<PageInput>| {
        let ask = AcpPageInputParams {
            session_id: "s1".to_owned(),
            page: 1,
            peer: Some("phone".to_owned()),
            seen,
            input,
            ..AcpPageInputParams::default()
        };
        up.send((120, ask)).map_err(|error| error.to_string())
    };
    // Waits for the first frame painted after `inputs` inputs; acknowledges each frame drawn.
    let mut sizes = Vec::new();
    let mut frame_after = |inputs: u64| -> TestResult {
        loop {
            let note = notes.recv_timeout(WAIT * 3)?;
            if let Some(why) = note.closed {
                return Err(why.into());
            }
            let (Some(seq), Some(data)) = (note.seq, &note.data) else {
                continue;
            };
            sizes.push(data.len());
            say(Some(seq), None)?;
            if note.after >= inputs {
                return Ok(());
            }
        }
    };
    frame_after(0)?;
    let mut answers = Vec::new();
    for tap in 1..=taps {
        // A tap lands on a page at rest: the worst case, a page that never rests, is the model's.
        std::thread::sleep(Duration::from_millis(700));
        let sent = Instant::now();
        say(None, Some(PageInput::Tap { x: 195, y: 46 }))?;
        frame_after(tap)?;
        answers.push(sent.elapsed().as_millis());
    }
    sizes.sort_unstable();
    answers.sort_unstable();
    let middle = |of: &[usize]| of.get(of.len() / 2).copied().unwrap_or(0);
    eprintln!(
        "frames {} (base64 bytes: least {}, middle {}, largest {}); a tap answered in ms: {answers:?}",
        sizes.len(),
        sizes.first().copied().unwrap_or(0),
        middle(&sizes),
        sizes.last().copied().unwrap_or(0),
    );
    Ok((sizes, answers))
}

fn inside(run: &(Vec<usize>, Vec<u128>), frame: u64, bound: u64) -> TestResult {
    let largest = u64::try_from(run.0.last().copied().unwrap_or(0))?;
    assert!(largest <= frame, "a frame was {largest} bytes of {frame}");
    let most = run.1.last().copied().unwrap_or(u128::MAX);
    assert!(most <= u128::from(bound), "a tap took {most} ms of {bound}");
    Ok(())
}

/// Dies with a tap on a real flat page answered later than the bound over a link held to
/// 1 Mbit and 150 ms each way, or with a frame larger than the bound was named for.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_tap_on_a_flat_page_is_answered_over_a_held_link() -> TestResult {
    inside(&tapped(TAPPED, 12)?, FRAME, bound(FRAME))
}

/// The same for a page that is one photograph: its frames go as JPEG, and no PNG of it is sent.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_tap_on_a_photo_page_is_answered_over_a_held_link() -> TestResult {
    inside(&tapped(PICTURE, 8)?, PHOTO, PHOTO_TAP)
}

/// Dies with refused requests unsaid, said one by one, or still counted on the next page.
#[test]
fn refused_requests_are_counted_and_said_once_the_page_settles() -> TestResult {
    let page = opened(&Arc::default(), "phone", 1)?;
    page.refused.fetch_add(2, Ordering::SeqCst);
    page.settled("first")?;
    page.refused.fetch_add(1, Ordering::SeqCst);
    let said = page.notes.recv_timeout(WAIT)?.note;
    let three = "blocked 3 requests to addresses this session may not reach";
    assert_eq!(said.as_deref(), Some(three));
    page.updates
        .send(Update::Url("https://open.example/next".to_owned()))?;
    assert!(page.notes.recv_timeout(WAIT)?.url.is_some());
    page.refused.store(1, Ordering::SeqCst);
    let said = page.notes.recv_timeout(WAIT)?.note;
    let one = "blocked 1 request to addresses this session may not reach";
    assert_eq!(said.as_deref(), Some(one), "the next page counts from none");
    Ok(())
}

/// A server on loopback that keeps the path of each request it gets and answers by it.
fn serving(
    answer: impl Fn(&str) -> String + Send + 'static,
) -> std::io::Result<(String, Arc<std::sync::Mutex<Vec<String>>>)> {
    use std::io::{BufRead, Write};
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let origin = format!("http://{}", listener.local_addr()?);
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let paths = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            let _ = std::io::BufReader::new(&stream).read_line(&mut line);
            let path = line.split(' ').nth(1).unwrap_or("/");
            if let Ok(mut paths) = paths.lock() {
                paths.push(path.to_owned());
            }
            let _ = (&stream).write_all(answer(path).as_bytes());
        }
    });
    Ok((origin, seen))
}

fn page_of(body: &str) -> String {
    let length = body.len();
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
    )
}

/// Dies with a walled address loaded inside an allowed page as a frame, a picture, a fetch or
/// the place a redirect leads. A websocket alone reaches it: the engine never pauses one.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_walled_address_inside_an_allowed_page_is_never_asked_for() -> TestResult {
    let (walled, asked) = serving(|_| page_of("WALLED SECRET"))?;
    let (target, socket) = (walled.clone(), walled.replacen("http", "ws", 1));
    let (open, served) = serving(move |path| match path {
        "/hop" => format!(
            "HTTP/1.1 302 Found\r\nLocation: {target}/redirected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
        _ => page_of(&format!(
            "<!doctype html><body><p>open page</p><iframe src='{target}/frame'></iframe>\
             <img src='{target}/picture'><iframe src='/hop'></iframe><script>\
             fetch('{target}/fetch').catch(()=>{{}});try{{new WebSocket('{socket}/socket')}}catch(e){{}}\
             </script>"
        )),
    })?;
    let wall = Wall {
        deny_url: vec![walled.clone()],
        ..Wall::default()
    };
    let judge: Judge = Arc::new(move |address: &str| refusal(&wall, address));
    let home = std::path::PathBuf::from(std::env::var("HOME")?);
    let yi = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/yi");
    let ask = AcpPageOpenParams {
        session_id: "s1".to_owned(),
        page: 1,
        peer: Some("phone".to_owned()),
        url: Some(format!("{open}/")),
        ..AcpPageOpenParams::default()
    };
    let pages: Arc<Pages> = Arc::default();
    let (told, notes) = channel::<AcpPageNote>();
    let tell: Tell = Arc::new(move |note| drop(told.send(note)));
    let Seated::New(seat) = pages.seat("phone", 1, "s1")? else {
        return Err("the page was open already".into());
    };
    let url = judged(&ask, &judge)?.url(Path::new("unused"))?;
    let page = launch(&home, &yi, &ask, &url, &judge)?;
    Pages::run(page, seat, &ask, judge, tell)?;
    let said = loop {
        // No word in time is no refusal said: the counts below then say what got through.
        let Ok(note) = notes.recv_timeout(WAIT) else {
            break String::new();
        };
        if let Some(why) = note.closed {
            return Err(why.into());
        }
        if let Some(seq) = note.seq {
            let seen = AcpPageInputParams {
                session_id: "s1".to_owned(),
                page: 1,
                peer: Some("phone".to_owned()),
                seen: Some(seq),
                ..AcpPageInputParams::default()
            };
            pages.send(&seen, false)?;
        }
        if let Some(said) = note.note.filter(|said| said.starts_with("blocked ")) {
            break said;
        }
    };
    let got = |server: &Arc<std::sync::Mutex<Vec<String>>>| {
        let mut paths = server.lock().map(|paths| paths.clone()).unwrap_or_default();
        paths.sort();
        paths
    };
    eprintln!(
        "{said}; the open server got {:?}, the walled one {:?}",
        got(&served),
        got(&asked)
    );
    assert_eq!(got(&asked), ["/socket"], "the walled server was asked");
    assert_eq!(got(&served), ["/", "/hop"], "the page and its hop loaded");
    let refused = said.split(' ').nth(1).and_then(|n| n.parse::<u64>().ok());
    assert!(refused.is_some_and(|n| n >= 4), "{said}");
    Ok(())
}

/// Dies with a photograph sent as PNG, a page at rest sent the same frame for ever, or a flat
/// page left as JPEG: only a new page view turns a page back, never a small frame.
#[test]
fn a_page_that_does_not_pack_turns_to_jpeg_until_its_next_page_view() -> TestResult {
    use super::BIG;
    let page = opened(&Arc::default(), "phone", 1)?;
    let frame = |head: &str, bytes: usize| -> TestResult {
        let data = format!("{head}{}", "A".repeat(bytes - head.len()));
        page.updates.send(Update::Frame(data))?;
        let got = page.notes.recv_timeout(WAIT)?;
        assert_eq!(got.data.map(|data| data.len()), Some(bytes));
        page.input(got.seq, None)?;
        page.settled("sent")
    };
    frame("iVBOR", BIG)?;
    assert!(
        page.turned.try_recv().is_err(),
        "a PNG at the limit is sent as it is"
    );
    let picture = format!("iVBOR{}", "A".repeat(BIG - 4));
    page.updates.send(Update::Frame(picture))?;
    page.settled("no frame came")?;
    assert_eq!(
        page.turned.try_recv().ok(),
        Some(true),
        "one past it is a picture"
    );
    for bytes in [7_000, 24_000, BIG + 4] {
        frame("/9j/", bytes)?;
        assert!(
            page.turned.try_recv().is_err(),
            "a JPEG of {bytes} bytes turned the page"
        );
    }
    page.settled("at rest")?;
    assert!(
        page.notes.try_recv().is_err(),
        "a page at rest sent a frame"
    );
    page.updates
        .send(Update::Url("https://open.example/next".to_owned()))?;
    assert!(page.notes.recv_timeout(WAIT)?.url.is_some());
    assert_eq!(
        page.turned.try_recv().ok(),
        Some(false),
        "the next page starts as PNG"
    );
    Ok(())
}
