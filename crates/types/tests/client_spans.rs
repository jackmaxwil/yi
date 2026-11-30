//! The spans a client's screen is judged by, as a reader of the trace file sees them.

use std::cell::RefCell;
use std::error::Error;
use std::time::Duration;

use serde_json::Value;
use yi_types::trace::{self, CLICK_TO_OPEN, FRAME, KEY_TO_SCREEN, Work};

thread_local! {
    static SEEN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct Here;

impl trace::TraceSink for Here {
    fn write(&self, event: &str) {
        SEEN.with(|seen| seen.borrow_mut().push(event.to_owned()));
    }
}

fn named(events: &[Value], name: &str) -> Vec<Value> {
    events
        .iter()
        .filter(|e| e["name"] == name)
        .cloned()
        .collect()
}

#[test]
fn a_burst_of_keys_is_timed_from_its_first_to_the_frame_that_shows_it() -> Result<(), Box<dyn Error>>
{
    trace::install(Box::new(Here), 7, 0);
    trace::key();
    std::thread::sleep(Duration::from_millis(3));
    trace::key();
    trace::opened();
    let mut frame = trace::frame();
    frame.work(Work::LaidOut, 12);
    frame.work(Work::Drawn, 340);
    drop(frame);
    let quiet = trace::frame();
    drop(quiet);
    let lines = SEEN.with(|seen| seen.borrow_mut().split_off(0));
    let events: Vec<Value> = lines
        .iter()
        .map(|l| serde_json::from_str(l))
        .collect::<Result<_, _>>()?;
    let frames = named(&events, FRAME);
    assert_eq!(frames.len(), 2, "{lines:?}");
    let first = frames.first().ok_or("no frame")?;
    assert_eq!(first["args"]["laid_out"], 12, "{first}");
    assert_eq!(first["args"]["drawn"], 340, "{first}");
    let keys = named(&events, KEY_TO_SCREEN);
    assert_eq!(
        keys.len(),
        1,
        "the second frame showed no new key: {lines:?}"
    );
    let dur = keys
        .first()
        .and_then(|k| k["dur"].as_u64())
        .ok_or("no dur")?;
    assert!(
        dur >= 3_000,
        "timed from the first key, 3 ms before the frame: {dur} us"
    );
    assert_eq!(named(&events, CLICK_TO_OPEN).len(), 1, "{lines:?}");
    Ok(())
}
