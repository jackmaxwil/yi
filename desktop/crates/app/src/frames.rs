//! Yi's frame, key and click spans for the app's windows, written where `YI_TRACE` names.

use std::cell::Cell;
use std::io::Write;
use std::rc::Rc;
use std::sync::Mutex;

use rune::{App, FrameOutcome, Runtime};
use yd_core::spans::{self, Frame, Work};
use yd_ui::win::Win;

struct FileSink(Mutex<std::fs::File>);

impl spans::TraceSink for FileSink {
    fn write(&self, event: &str) {
        if let Ok(mut file) = self.0.lock() {
            let _ = file.write_all(format!("{event}\n").as_bytes());
        }
    }
}

/// `YI_TRACE=<dir>`: this run appends its events to `<dir>/<pid>.jsonl`, as every yi process
/// does, on the wall clock the wire client reads, so the app and its server share a timeline.
pub fn install() {
    let Some(dir) = std::env::var_os("YI_TRACE").filter(|dir| !dir.is_empty()) else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let pid = std::process::id();
    let opened = std::fs::create_dir_all(&dir).and_then(|()| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(format!("{pid}.jsonl")))
    });
    let Ok(file) = opened else { return };
    let epoch_us = yd_sources::server::clock()().0.saturating_mul(1000);
    spans::install(Box::new(FileSink(Mutex::new(file))), pid, epoch_us);
    spans::init("desktop");
}

/// A frame's work, as Rune counted it for the frame `rt` last built.
pub fn work(frame: &mut Frame, rt: &Runtime<Win>) {
    let count = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
    frame.work(Work::LaidOut, count(rt.stats.layout_nodes));
    frame.work(Work::Shaped, u64::from(rt.stats.shaped));
    frame.work(Work::Drawn, count(rt.stats.glyphs));
}

/// Times each drawn frame of `app`'s window, from its start to its encode.
/// Invariant: with tracing off the window gets no hook, so a frame does no extra work.
pub fn watch(app: App<Win>) -> App<Win> {
    if !spans::enabled() {
        return app;
    }
    let started = Rc::new(Cell::new(None));
    let stamp = Rc::clone(&started);
    app.on_frame_encoded(move |report| {
        if report.outcome() == FrameOutcome::Drawn {
            stamp.set(report.started());
        }
    })
    .on_frame_drawn(move |rt| {
        if let Some(at) = started.take() {
            let mut frame = spans::frame_since(spans::us_at(at));
            work(&mut frame, rt);
        }
    })
}
