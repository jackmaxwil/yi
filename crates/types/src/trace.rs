//! The span API every crate calls, over one [`TraceSink`] the binary installs: Chrome trace
//! events on wall microseconds anchored at install and advanced monotonically.

use std::borrow::Cow;
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use serde_json::{Map, Value, json};

/// Where a process's events go, one JSON object per call.
pub trait TraceSink: Send + Sync {
    fn write(&self, event: &str);
}

struct Sink {
    out: Box<dyn TraceSink>,
    anchor: Instant,
    epoch_us: u64,
    pid: u32,
}

static SINK: OnceLock<Sink> = OnceLock::new();
static NEXT_TID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static TID: u64 = NEXT_TID.fetch_add(1, Ordering::Relaxed);
}

/// Invariant: the first install wins; until one runs every span is inert, so a process that
/// never installs traces nothing.
pub fn install(out: Box<dyn TraceSink>, pid: u32, epoch_us: u64) {
    let _ = SINK.set(Sink {
        out,
        anchor: Instant::now(),
        epoch_us,
        pid,
    });
}

fn sink() -> Option<&'static Sink> {
    SINK.get()
}

pub fn enabled() -> bool {
    sink().is_some()
}

/// Microseconds on the shared timeline; 0 when tracing is off.
pub fn now_us() -> u64 {
    sink().map_or(0, |sink| {
        let since = u64::try_from(sink.anchor.elapsed().as_micros()).unwrap_or(u64::MAX);
        sink.epoch_us.saturating_add(since)
    })
}

fn tid() -> u64 {
    TID.with(|tid| *tid)
}

fn emit(sink: &Sink, mut event: Value) {
    if let Some(map) = event.as_object_mut() {
        map.insert("pid".to_owned(), json!(sink.pid));
        map.entry("tid").or_insert_with(|| json!(tid()));
    }
    sink.out.write(&event.to_string());
}

/// Names this process on the timeline (`console`, `daemon`, `worker <root>`) and records
/// the moment it reached `main`.
pub fn init(process: &str) {
    let Some(sink) = sink() else { return };
    emit(
        sink,
        json!({"ph": "M", "name": "process_name", "args": {"name": format!("{process} [{}]", sink.pid)}}),
    );
    name_thread("main");
    instant("process.main", Map::new());
}

pub fn name_thread(name: &str) {
    let Some(sink) = sink() else { return };
    emit(
        sink,
        json!({"ph": "M", "name": "thread_name", "args": {"name": name}}),
    );
}

pub fn instant(name: &str, args: Map<String, Value>) {
    let Some(sink) = sink() else { return };
    emit(
        sink,
        json!({"ph": "i", "s": "t", "name": name, "ts": now_us(), "args": args}),
    );
}

/// A span measured by the caller, for work that starts in one event and ends in another
/// (a request sent now, answered frames later).
pub fn complete(name: &str, start_us: u64, args: Map<String, Value>) {
    let Some(sink) = sink() else { return };
    let end = now_us();
    emit(
        sink,
        json!({"ph": "X", "name": name, "ts": start_us, "dur": end.saturating_sub(start_us), "args": args}),
    );
}

/// A scoped span: recorded when dropped. Inert and allocation-free when tracing is off.
#[must_use]
pub struct Span {
    name: Cow<'static, str>,
    start: u64,
    args: Option<Map<String, Value>>,
}

pub fn span(name: impl Into<Cow<'static, str>>) -> Span {
    let on = enabled();
    Span {
        name: if on { name.into() } else { Cow::Borrowed("") },
        start: now_us(),
        args: on.then(Map::new),
    }
}

impl Span {
    pub fn arg(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.set(key, value);
        self
    }

    pub fn set(&mut self, key: &str, value: impl Into<Value>) {
        if let Some(args) = &mut self.args {
            args.insert(key.to_owned(), value.into());
        }
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(args) = self.args.take() {
            complete(&self.name, self.start, args);
        }
    }
}

/// The spans a person feels of a client, one name each in the console and the desktop: a
/// frame, a key to the first frame handed over after it, a click or command to its target's.
pub const FRAME: &str = "client.frame";
pub const KEY_TO_SCREEN: &str = "client.key_to_screen";
pub const CLICK_TO_OPEN: &str = "client.click_to_open";

/// A [`FRAME`] span's work counts, its only arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    /// Layout nodes in the frame's tree, or terminal rows painted.
    LaidOut,
    /// Text runs shaped for this frame.
    Shaped,
    /// Glyphs in the frame's picture, or terminal cells written.
    Drawn,
}

impl Work {
    pub const fn name(self) -> &'static str {
        match self {
            Self::LaidOut => "laid_out",
            Self::Shaped => "shaped",
            Self::Drawn => "drawn",
        }
    }
}

thread_local! {
    static AWAITING: Cell<[Option<u64>; 2]> = const { Cell::new([None; 2]) };
}

fn awaits(slot: usize) {
    if !enabled() {
        return;
    }
    AWAITING.with(|cell| {
        let mut waits = cell.get();
        if let Some(wait) = waits.get_mut(slot) {
            // Invariant: a burst before one frame is timed from its first input.
            wait.get_or_insert_with(now_us);
        }
        cell.set(waits);
    });
}

/// A key arrived on this thread; the next [`Frame`] it hands over closes [`KEY_TO_SCREEN`].
pub fn key() {
    awaits(0);
}

/// A click or command asked for something new on screen; the next [`Frame`] closes
/// [`CLICK_TO_OPEN`].
pub fn opened() {
    awaits(1);
}

/// A [`FRAME`] span: open at the start of the draw, dropped once the picture is handed over,
/// which also closes what [`key`] and [`opened`] armed on this thread.
#[must_use]
pub struct Frame(Option<Span>);

pub fn frame() -> Frame {
    frame_since(now_us())
}

/// A frame the caller timed, started at `start_us` on the [`now_us`] timeline.
pub fn frame_since(start_us: u64) -> Frame {
    let mut span = span(FRAME);
    span.start = start_us;
    Frame(Some(span))
}

/// `at` on the [`now_us`] timeline; 0 when tracing is off.
pub fn us_at(at: Instant) -> u64 {
    if !enabled() {
        return 0;
    }
    let ago = u64::try_from(at.elapsed().as_micros()).unwrap_or(u64::MAX);
    now_us().saturating_sub(ago)
}

impl Frame {
    pub fn work(&mut self, work: Work, count: u64) {
        if let Some(span) = &mut self.0 {
            span.set(work.name(), count);
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        drop(self.0.take());
        if !enabled() {
            return;
        }
        let [key, open] = AWAITING.with(|cell| cell.replace([None; 2]));
        if let Some(start) = key {
            complete(KEY_TO_SCREEN, start, Map::new());
        }
        if let Some(start) = open {
            complete(CLICK_TO_OPEN, start, Map::new());
        }
    }
}
