//! A browser page on the host that a paired device watches and drives: frames out one at a
//! time, newest wins, and a tap, a scroll or a key back in. The page is the person's, not a tool.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use yi_browser::{Browser, BrowserEngine, Update};
use yi_types::acp_page::{
    AcpPageInputParams, AcpPageNote, AcpPageOpenParams, MAX_HTML, PageAnswer, PageInput,
};
use yi_types::cdp::{KeyInput, MouseButton, MouseInput, MouseKind};

use crate::fetch::Resolver;

/// Pages one worker process holds open at once; one more is refused, naming the close.
const MAX_PAGES: usize = 4;
/// Pages one paired device holds open in a worker at once.
const DEVICE_PAGES: usize = 2;
/// A frame unseen this long, while its watcher still speaks, no longer holds the next back:
/// longer than the watcher's keep-alive and than any frame takes to cross.
const STALE: Duration = Duration::from_secs(30);
/// How long a page waits for its device after the device's connection ended.
pub const GRACE: Duration = Duration::from_secs(60);
/// An address, a note or typed text is cut to this many characters.
const MAX_TEXT: usize = 2_048;
/// Inputs a page holds unread before one more is refused.
const INPUTS: usize = 64;
/// A page whose device has said nothing for this long is closed; a device keeps one alive.
const IDLE: Duration = Duration::from_secs(600);
/// A packed PNG frame past this many base64 bytes turns the page to JPEG until its next view.
/// Incident: turning back by a JPEG's size sent a page at rest the same frame every 330 ms.
const BIG: usize = 96_000;
/// How long a page view goes without a refused request before the count is said.
const SETTLED: Duration = Duration::from_secs(1);
const ATTACH: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_millis(16);
const SIDES: std::ops::RangeInclusive<u32> = 200..=2_048;
/// Device pixels a CSS pixel may be drawn at; an iPhone has three.
const SHARPEST: u32 = 3;

/// One frame on its way to the watcher.
#[derive(Debug, PartialEq, Eq)]
struct Sent {
    seq: u64,
    data: String,
    /// Frames this one replaced before any of them was sent.
    dropped: u64,
    /// Inputs the page had taken when this frame was painted.
    after: u64,
}

/// Newest wins: one frame is unacknowledged at most, one waits, replaced by each newer.
/// Incident: sending the next after 5 s unseen put seven 800 KB frames on a 1 Mbit link.
#[derive(Debug, Default)]
struct Flow {
    seq: u64,
    flying: Option<(u64, Instant)>,
    waiting: Option<(String, u64)>,
    dropped: u64,
    /// Nobody is there to send to: frames are kept, newest only, and none goes.
    held: bool,
}

impl Flow {
    /// A frame painted after `after` inputs.
    fn offer(&mut self, data: String, after: u64, now: Instant) -> Option<Sent> {
        if self.waiting.replace((data, after)).is_some() {
            self.dropped = self.dropped.saturating_add(1);
        }
        self.next(now)
    }

    /// The watcher drew frame `seq`: if that is the one sent, the one waiting may go.
    fn seen(&mut self, seq: u64, now: Instant) -> Option<Sent> {
        if self.flying.is_some_and(|(flying, _)| flying == seq) {
            self.flying = None;
        }
        self.alive(now)
    }

    /// The watcher spoke, of anything. Incident: a frame the phone's own queue dropped was
    /// never seen, so one unseen for [`STALE`] while the watcher still speaks is taken as lost.
    fn alive(&mut self, now: Instant) -> Option<Sent> {
        let stale = |(_, sent): (u64, Instant)| now.saturating_duration_since(sent) >= STALE;
        if self.flying.is_some_and(stale) {
            self.flying = None;
        }
        self.next(now)
    }

    /// The watcher's connection ended (`held`) or it is back: the frame on its way was lost
    /// with the connection, so nothing is unacknowledged.
    fn hold(&mut self, held: bool, now: Instant) -> Option<Sent> {
        (self.flying, self.held) = (None, held);
        self.next(now)
    }

    fn next(&mut self, now: Instant) -> Option<Sent> {
        if self.flying.is_some() || self.held {
            return None;
        }
        let (data, after) = self.waiting.take()?;
        self.seq = self.seq.saturating_add(1);
        self.flying = Some((self.seq, now));
        let dropped = std::mem::take(&mut self.dropped);
        Some(Sent {
            seq: self.seq,
            data,
            dropped,
            after,
        })
    }
}

/// What the page loop asks of a browser: Yi's own, or a test's stand-in.
trait Drive {
    fn poll(&mut self) -> Vec<Update>;
    /// Carries out `input`; a question gives back the id its answer comes under.
    fn apply(&mut self, input: &PageInput) -> Result<Option<u64>, String>;
    /// Paints a frame of the page as it stands, for a watcher that has none.
    fn repaint(&mut self);
    /// Requests of the page's that the wall refused since the last look.
    fn blocked(&mut self) -> u64;
    /// Asks for frames as JPEG until the next page view, which starts as PNG again.
    fn lossy(&mut self);
}

fn mouse(kind: MouseKind, (x, y): (u32, u32), left: bool, delta: (i32, i32)) -> MouseInput {
    let pressed = left && kind == MouseKind::MousePressed;
    MouseInput {
        kind,
        x,
        y,
        button: if left {
            MouseButton::Left
        } else {
            MouseButton::None
        },
        buttons: u8::from(pressed),
        click_count: u8::from(left),
        delta_x: delta.0,
        delta_y: delta.1,
        modifiers: 0,
    }
}

fn cut(text: &str) -> String {
    text.chars().take(MAX_TEXT).collect()
}

fn side(asked: Option<u32>, unset: u32) -> u32 {
    asked.unwrap_or(unset).clamp(*SIDES.start(), *SIDES.end())
}

impl Drive for Browser {
    fn poll(&mut self) -> Vec<Update> {
        Browser::poll(self)
    }

    fn repaint(&mut self) {
        self.router.thaw();
    }

    fn blocked(&mut self) -> u64 {
        Browser::blocked(self)
    }

    fn lossy(&mut self) {
        self.router.lossy();
    }

    fn apply(&mut self, input: &PageInput) -> Result<Option<u64>, String> {
        match input {
            PageInput::Ask { args, .. } => return Ok(Some(self.router.ask(args))),
            PageInput::Tap { x, y } => {
                let at = (*x, *y);
                self.router
                    .mouse(&mouse(MouseKind::MousePressed, at, true, (0, 0)));
                self.router
                    .mouse(&mouse(MouseKind::MouseReleased, at, true, (0, 0)));
            }
            PageInput::Scroll { x, y, dx, dy } => {
                self.router
                    .mouse(&mouse(MouseKind::MouseWheel, (*x, *y), false, (*dx, *dy)));
            }
            PageInput::Key { key } => {
                let [down, up] = KeyInput::named(key, 0).ok_or_else(|| {
                    format!("no key named {:?}: send its characters as text", cut(key))
                })?;
                self.router.key(&down);
                self.router.key(&up);
            }
            PageInput::Text { text } => self.router.insert_text(&cut(text)),
            PageInput::Go { url } => self.navigate(url),
            PageInput::Back => self.router.go(-1),
            PageInput::Forward => self.router.go(1),
            PageInput::Reload => self.router.reload(),
            PageInput::Size {
                width,
                height,
                scale,
            } => {
                let size = (side(Some(*width), 390), side(Some(*height), 700));
                self.router.resize(size, (*scale).clamp(1, SHARPEST));
            }
            PageInput::Other => {
                return Err("this host does not know that kind of page input".to_owned());
            }
        }
        Ok(None)
    }
}

#[derive(Debug)]
enum Cmd {
    Input(PageInput),
    Seen(u64),
    /// The device says it is still watching.
    Alive,
    /// The device's connection ended: close at the instant unless it speaks first.
    Leave(Instant),
    /// The device opened its page again: go to the address, already judged, and paint.
    Reopen(String),
    Close,
}

/// Why the session's wall refuses a page at `address`, naming the entry; none when it admits it.
type Judge = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;
pub type Tell = Arc<dyn Fn(AcpPageNote) + Send + Sync>;

/// An address a page may be sent to: http or https, and not behind the wall.
fn admitted(judge: &Judge, url: &str) -> Result<(), String> {
    let lower = url.trim_start().to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(format!(
            "a host page opens an http or https address, not {:?}; send a page's own text as html",
            cut(url)
        ));
    }
    judge(url).map_or(Ok(()), |refusal| {
        Err(format!("Permission denied: {refusal}"))
    })
}

/// One page until it closes: inputs in, frames out through [`Flow`], and every address the
/// page lands on judged, since a link can leave for a place the open would have been refused.
fn serve(
    mut page: impl Drive,
    cmds: &Receiver<Cmd>,
    judge: &Judge,
    tell: &Tell,
    blank: &AcpPageNote,
    jpeg: bool,
) {
    let (mut flow, mut after, mut heard) = (Flow::default(), 0u64, Instant::now());
    // Inputs the engine had been sent before the frames now read from it were painted.
    let mut written = 0u64;
    let mut away: Option<Instant> = None;
    // The device's number for each question the engine has not answered, by the engine's own.
    let mut asked = BTreeMap::new();
    // Requests the wall refused in this page view, when the last one was, and whether it was said.
    let (mut blocked, mut blocked_at, mut blocked_said) = (0u64, Instant::now(), false);
    let frame = |sent: Sent| {
        // Only a PNG packs; a JPEG goes as the engine wrote it.
        let png = !yi_types::image::base64_has_magic("image/jpeg", &sent.data);
        let data = if png {
            pack::packed(sent.data)
        } else {
            sent.data
        };
        // Incident: a photograph's first PNG was 800 KB, 6.4 s of a 1 Mbit link: for a client
        // that reads JPEG, a PNG is not sent past the limit, and the JPEG after it is.
        if jpeg && png && data.len() > BIG {
            return Err(());
        }
        tell(AcpPageNote {
            seq: Some(sent.seq),
            data: Some(data),
            dropped: sent.dropped,
            after: sent.after,
            ..blank.clone()
        });
        Ok(())
    };
    let say = |note: String| {
        tell(AcpPageNote {
            note: Some(cut(&note)),
            ..blank.clone()
        });
    };
    let closed = 'open: loop {
        let mut next = match cmds.recv_timeout(TICK) {
            Ok(cmd) => Some(cmd),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break None,
        };
        let now = Instant::now();
        while let Some(cmd) = next {
            match cmd {
                Cmd::Close => break 'open None,
                Cmd::Leave(until) => {
                    away = Some(until);
                    frame_of(flow.hold(true, now), &frame, &mut flow, &mut page, now);
                    next = cmds.try_recv().ok();
                    continue;
                }
                Cmd::Seen(seq) => frame_of(flow.seen(seq, now), &frame, &mut flow, &mut page, now),
                Cmd::Alive => frame_of(flow.alive(now), &frame, &mut flow, &mut page, now),
                Cmd::Reopen(url) => {
                    frame_of(flow.hold(false, now), &frame, &mut flow, &mut page, now);
                    if let Err(why) = page.apply(&PageInput::Go { url }) {
                        say(why);
                    }
                    page.repaint();
                }
                Cmd::Input(input) => {
                    let refused = match &input {
                        PageInput::Go { url } => admitted(judge, url).err(),
                        _ => None,
                    };
                    match refused.map_or_else(|| page.apply(&input), Err) {
                        Ok(raw) => {
                            after = after.saturating_add(1);
                            if let (Some(raw), PageInput::Ask { id, .. }) = (raw, &input) {
                                asked.insert(raw, *id);
                            }
                            if asked.len() > INPUTS {
                                asked.pop_first();
                            }
                        }
                        Err(why) => say(why),
                    }
                }
            }
            heard = now;
            // The device spoke on a new connection: what was on its way is lost, so paint again.
            if away.take().is_some() {
                frame_of(flow.hold(false, now), &frame, &mut flow, &mut page, now);
                page.repaint();
            }
            next = cmds.try_recv().ok();
        }
        // Invariant: a poll reads what the engine painted, then writes the inputs taken above,
        // so a frame it reads was painted before them and counts only the inputs before.
        for update in page.poll() {
            match update {
                Update::Frame(data) => frame_of(
                    flow.offer(data, written, now),
                    &frame,
                    &mut flow,
                    &mut page,
                    now,
                ),
                Update::Url(url) => {
                    if let Some(refusal) = judge(&url) {
                        break 'open Some(format!("Permission denied: {refusal}"));
                    }
                    // A new page view counts from none once the last one's count was said.
                    if std::mem::take(&mut blocked_said) {
                        blocked = 0;
                    }
                    tell(AcpPageNote {
                        url: Some(cut(&url)),
                        ..blank.clone()
                    });
                }
                Update::NavigateFailed(why) | Update::PageError(why) | Update::Skipped(why) => {
                    say(why);
                }
                Update::Failed(why) => break 'open Some(why),
                Update::Answer(raw, answer) => {
                    let Some(id) = asked.remove(&raw) else {
                        continue;
                    };
                    let (result, error) = match answer {
                        Ok(result) => (Some(result), None),
                        Err(why) => (None, Some(cut(&why))),
                    };
                    let answer = PageAnswer {
                        id,
                        result,
                        error,
                        ..PageAnswer::default()
                    };
                    tell(AcpPageNote {
                        answer: Some(answer),
                        ..blank.clone()
                    });
                }
            }
        }
        written = after;
        let refused = page.blocked();
        if refused > 0 {
            (blocked, blocked_at) = (blocked.saturating_add(refused), now);
        }
        // Said once a page view, when the page has gone a second without another refusal.
        if blocked > 0 && !blocked_said && now.saturating_duration_since(blocked_at) >= SETTLED {
            blocked_said = true;
            let requests = if blocked == 1 { "request" } else { "requests" };
            say(format!(
                "blocked {blocked} {requests} to addresses this session may not reach"
            ));
        }
        if away.is_some_and(|until| now >= until) {
            break None;
        }
        if now.saturating_duration_since(heard) >= IDLE {
            let minutes = IDLE.as_secs() / 60;
            break Some(format!(
                "closed after {minutes} minutes with no word from its device (IDLE {minutes} min): open it again"
            ));
        }
    };
    if let Some(why) = closed {
        tell(AcpPageNote {
            closed: Some(cut(&why)),
            ..blank.clone()
        });
    }
}

/// Sends `sent` when there is one. A PNG too large to send is dropped, its place freed and
/// the page turned to JPEG, which it stays until its next page view.
fn frame_of(
    mut sent: Option<Sent>,
    frame: &impl Fn(Sent) -> Result<(), ()>,
    flow: &mut Flow,
    page: &mut impl Drive,
    now: Instant,
) {
    while let Some(next) = sent.take() {
        let seq = next.seq;
        if frame(next).is_err() {
            page.lossy();
            sent = flow.seen(seq, now);
        }
    }
}

/// The paired device that opened a page, by name, and its own number for it.
type Key = (String, u64);
/// A page's session, the mark that tells it from a later page under its number, and its inputs.
type Entry = (String, Arc<()>, SyncSender<Cmd>);

/// What a request whose owner nobody stamped is told: the daemon names each page's client.
const UNSTAMPED: &str = "a host page belongs to a client, and this request names none";

/// The pages a worker holds open, each by the paired device that opened it and that device's
/// number, so a device that reconnects still owns its pages.
#[derive(Default)]
pub struct Pages {
    open: Mutex<BTreeMap<Key, Entry>>,
}

/// A place among the open pages, taken before the engine starts; dropped, the place is free.
struct Seat {
    pages: Arc<Pages>,
    key: Key,
    mark: Arc<()>,
    cmds: Receiver<Cmd>,
    /// The file the page's `html` body was written to, removed with the seat.
    body: Option<PathBuf>,
}

impl Drop for Seat {
    fn drop(&mut self) {
        // A page opened again under this number is another page: its entry and its body stay.
        let mine = |(_, mark, _): &Entry| Arc::ptr_eq(mark, &self.mark);
        {
            let mut open = self.pages.open();
            match open.get(&self.key) {
                Some(entry) if !mine(entry) => return,
                _ => drop(open.remove(&self.key)),
            }
        }
        if let Some(body) = &self.body {
            let _none = std::fs::remove_file(body);
        }
    }
}

/// An open's place: a new one to start an engine in, or the device's own page still open.
enum Seated {
    New(Seat),
    Open(SyncSender<Cmd>),
}

fn busy(page: u64) -> String {
    format!("page {page} is not keeping up with its input")
}

impl Pages {
    fn open(&self) -> std::sync::MutexGuard<'_, BTreeMap<Key, Entry>> {
        // Invariant: an entry is one whole insert or remove, so a poisoned lock holds no half state.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the place of `peer`'s page `page` in one hold of the lock, so opens that race
    /// are counted against the caps one after another and never together.
    fn seat(self: &Arc<Self>, peer: &str, page: u64, session: &str) -> Result<Seated, String> {
        let key = (peer.to_owned(), page);
        let mut open = self.open();
        match open.get(&key) {
            Some((held, _, cmds)) if held == session => return Ok(Seated::Open(cmds.clone())),
            Some((_, _, other)) => drop(other.try_send(Cmd::Close)),
            None => {
                let device = open.keys().filter(|(name, _)| name == peer).count();
                if device >= DEVICE_PAGES {
                    return Err(format!(
                        "this client has {DEVICE_PAGES} host pages open (DEVICE_PAGES {DEVICE_PAGES}); close one with _yi/page_close"
                    ));
                }
                if open.len() >= MAX_PAGES {
                    return Err(format!(
                        "{MAX_PAGES} host pages are open in this worker process (MAX_PAGES {MAX_PAGES}); close one with _yi/page_close"
                    ));
                }
            }
        }
        let ((tx, cmds), mark) = (sync_channel(INPUTS), Arc::new(()));
        open.insert(key.clone(), (session.to_owned(), Arc::clone(&mark), tx));
        Ok(Seated::New(Seat {
            pages: Arc::clone(self),
            key,
            mark,
            cmds,
            body: None,
        }))
    }

    /// Hands one input, acknowledgement, keep-alive or close to the page it names. A page of
    /// another device or another session is no page of the sender's.
    pub fn send(&self, ask: &AcpPageInputParams, close: bool) -> Result<(), String> {
        let peer = ask.peer.clone().ok_or(UNSTAMPED)?;
        if close && ask.all {
            let grace = ask.grace_ms.map(Duration::from_millis);
            self.close_where(|(name, _), _| *name == peer, grace);
            return Ok(());
        }
        let key = (peer, ask.page);
        let page = match self.open().get(&key) {
            Some((session, _, page)) if *session == ask.session_id => page.clone(),
            _ => {
                return Err(format!(
                    "no open page {}: open it with _yi/page_open first",
                    ask.page
                ));
            }
        };
        if close {
            self.open().remove(&key);
            let _gone = page.send(Cmd::Close);
            return Ok(());
        }
        let full = |_| busy(ask.page);
        match (ask.seen, &ask.input) {
            (None, None) => page.try_send(Cmd::Alive).map_err(full)?,
            (seen, input) => {
                if let Some(seq) = seen {
                    page.try_send(Cmd::Seen(seq)).map_err(full)?;
                }
                if let Some(input) = input {
                    page.try_send(Cmd::Input(input.clone())).map_err(full)?;
                }
            }
        }
        Ok(())
    }

    /// Closes the pages `which` names, at once or after `grace`. Invariant: each is told by a
    /// send that waits for room, with the lock let go: one that never hears it lives on.
    fn close_where(&self, which: impl Fn(&Key, &str) -> bool, grace: Option<Duration>) {
        let until = grace.and_then(|grace| Instant::now().checked_add(grace));
        let told: Vec<SyncSender<Cmd>> = {
            let mut open = self.open();
            let named = open
                .iter()
                .filter(|(key, (session, ..))| which(key, session));
            let named: Vec<Key> = named.map(|(key, _)| key.clone()).collect();
            let page = |key: &Key| match until {
                Some(_) => open.get(key).map(|(_, _, page)| page.clone()),
                None => open.remove(key).map(|(_, _, page)| page),
            };
            named.iter().filter_map(page).collect()
        };
        for page in told {
            let _gone = page.send(until.map_or(Cmd::Close, Cmd::Leave));
        }
    }

    /// A session that closed takes its pages with it.
    pub fn close_session(&self, session: &str) {
        self.close_where(|_, held| held == session, None);
    }

    /// Runs `page` in `seat` on a thread of its own until it closes.
    fn run(
        page: impl Drive + Send + 'static,
        seat: Seat,
        ask: &AcpPageOpenParams,
        judge: Judge,
        tell: Tell,
    ) -> Result<(), String> {
        let blank = AcpPageNote {
            session_id: ask.session_id.clone(),
            page: ask.page,
            peer: ask.peer.clone(),
            ..AcpPageNote::default()
        };
        let jpeg = ask.jpeg;
        let thread = std::thread::Builder::new().name(format!("yi-page-{}", ask.page));
        let spawned = thread.spawn(move || serve(page, &seat.cmds, &judge, &tell, &blank, jpeg));
        spawned
            .map(drop)
            .map_err(|error| format!("the page's thread did not start: {error}"))
    }
}

/// The wall of `resolver`'s session as a [`Judge`].
fn wall_of(resolver: &Arc<Resolver>) -> Judge {
    let resolver = Arc::clone(resolver);
    Arc::new(move |address: &str| refusal(&resolver.wall(), address))
}

fn refusal(wall: &crate::wall::Wall, address: &str) -> Option<String> {
    let hit = wall.url_entry(address)?;
    Some(yi_tools::wall_refusal("_yi/page_open", hit, "deny_url"))
}

/// `_yi/page_open`: starts the engine through the `yi` at `shim`, blocking while it starts,
/// or sends a page the device already holds under that number to the address and repaints it.
pub fn open(
    pages: &Arc<Pages>,
    resolver: &Arc<Resolver>,
    shim: &Path,
    ask: &AcpPageOpenParams,
    tell: Tell,
) -> Result<(), String> {
    let judge = wall_of(resolver);
    let dir = resolver.home().join(".yi/visuals");
    match placed(pages, &dir, ask, &judge)? {
        (Seated::Open(page), url) => page.try_send(Cmd::Reopen(url)).map_err(|_| busy(ask.page)),
        (Seated::New(seat), url) => {
            let page = launch(resolver.home(), shim, ask, &url, &judge)?;
            Pages::run(page, seat, ask, judge, tell)
        }
    }
}

/// An open's place and the address it goes to, its `html` body written under `dir`. A new seat
/// owns that file whatever it was opened with, since a later open may write the body there.
fn placed(
    pages: &Arc<Pages>,
    dir: &Path,
    ask: &AcpPageOpenParams,
    judge: &Judge,
) -> Result<(Seated, String), String> {
    let peer = ask.peer.as_deref().ok_or(UNSTAMPED)?;
    let place = judged(ask, judge)?;
    let mut seated = pages.seat(peer, ask.page, &ask.session_id)?;
    let body = body_file(dir, &(peer.to_owned(), ask.page));
    if let Seated::New(seat) = &mut seated {
        seat.body = Some(body.clone());
    }
    // Invariant: nothing is written before the place is taken, so a refused open leaves no file.
    let url = place.url(&body)?;
    Ok((seated, url))
}

/// Where a page's `html` body is kept under `dir` while the page is open: one file a page, by
/// its owner and number, removed when the page's seat goes.
fn body_file(dir: &Path, key: &Key) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    dir.join(format!(
        "page-{}-{:016x}.html",
        std::process::id(),
        hasher.finish()
    ))
}

/// What an open goes to, judged and not yet written anywhere.
enum Place<'a> {
    Url(&'a str),
    Body(&'a str),
}

impl Place<'_> {
    /// The address the engine is sent to; a body is written to `file`, its page's own, first.
    fn url(&self, file: &Path) -> Result<String, String> {
        let failed = |error: std::io::Error| format!("page: {}: {error}", file.display());
        match self {
            Place::Url(url) => Ok((*url).to_owned()),
            Place::Body(html) => {
                std::fs::create_dir_all(file.parent().unwrap_or(file)).map_err(failed)?;
                std::fs::write(file, html).map_err(failed)?;
                Ok(format!("file://{}", file.display()))
            }
        }
    }
}

/// The place an open names: its `url` once the wall admits it, or its `html` within the cap.
fn judged<'a>(ask: &'a AcpPageOpenParams, judge: &Judge) -> Result<Place<'a>, String> {
    match (&ask.url, &ask.html) {
        (Some(url), None) => admitted(judge, url).map(|()| Place::Url(url)),
        (None, Some(html)) if html.len() <= MAX_HTML => Ok(Place::Body(html)),
        (None, Some(html)) => Err(format!(
            "the html is {} bytes and a host page serves {MAX_HTML} at most (MAX_HTML); serve it on the host and open its address",
            html.len()
        )),
        _ => Err("_yi/page_open takes \"url\" or \"html\", one of them".to_owned()),
    }
}

fn launch(
    home: &Path,
    shim: &Path,
    ask: &AcpPageOpenParams,
    url: &str,
    judge: &Judge,
) -> Result<Browser, String> {
    let engine = BrowserEngine::default();
    let program = crate::browser_host::program(engine, home)?;
    let size = (side(ask.width, 390), side(ask.height, 700));
    let scale = ask.scale.unwrap_or(1).clamp(1, SHARPEST);
    let profile = yi_browser::profile_dir();
    let since = yi_tools::runs::now();
    let mut browser = Browser::launch_with(
        shim,
        engine,
        &program,
        None,
        &profile,
        "about:blank",
        size,
        scale,
        &[],
    )
    .map_err(|error| format!("page: {} did not start: {error}", program.display()))?;
    browser.hold_until_exit(|pid| yi_tools::runs::started("page engine", pid, since));
    if ask.phone {
        browser.router.phone();
    }
    // Every request the page makes is judged as its own address was; a local file is never one.
    let wall = Arc::clone(judge);
    browser.gate(Arc::new(move |address: &str| {
        !crate::browser_host::names_file(address) && wall(address).is_none()
    }));
    let deadline = Instant::now() + ATTACH;
    // Invariant: the page goes nowhere until the engine has said it pauses every request.
    while !browser.router.ready() {
        let failed = browser.poll().into_iter().find_map(|update| match update {
            Update::Failed(why) => Some(why),
            _ => None,
        });
        if let Some(why) = failed {
            return Err(format!("page: the page did not open: {why}"));
        }
        if Instant::now() > deadline {
            return Err("page: the page engine did not attach in 30 s".to_owned());
        }
        std::thread::sleep(TICK);
    }
    browser.navigate(url);
    Ok(browser)
}

mod pack;
#[cfg(test)]
mod tests;
