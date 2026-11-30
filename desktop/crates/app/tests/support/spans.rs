//! Yi's spans as a test reads them: this thread's events, from a sink each binary installs once.

use std::cell::RefCell;

use yd_core::spans::{self, TraceSink};

thread_local! {
    static EVENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct Here;

impl TraceSink for Here {
    fn write(&self, event: &str) {
        EVENTS.with(|events| events.borrow_mut().push(event.to_owned()));
    }
}

pub fn on() {
    spans::install(Box::new(Here), std::process::id(), 0);
}

/// The events this thread wrote since the last take.
pub fn take() -> Vec<String> {
    EVENTS.with(|events| events.borrow_mut().split_off(0))
}

/// The milliseconds of each `name` span in `events`, read from the event's `dur`.
pub fn durations(events: &[String], name: &str) -> Vec<f64> {
    let named = format!("\"name\":\"{name}\"");
    let timed = events.iter().filter(|event| event.contains(&named));
    let dur = |event: &String| {
        let (_, rest) = event.split_once("\"dur\":")?;
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<f64>().ok().map(|us| us / 1000.0)
    };
    timed.filter_map(dur).collect()
}
