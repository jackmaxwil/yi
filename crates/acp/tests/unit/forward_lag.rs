use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::update::{IdMap, PendingPrompt};

/// Dies with a lag that refuses a checked prompt while its loop goes on re-prompting: the
/// caller was told the prompt failed and model calls kept being spent.
#[test]
fn a_lag_that_refuses_the_checked_prompt_stops_its_loop_and_no_other() {
    let halted = |pending: &str, open: &str| {
        let (done, _released) = tokio::sync::mpsc::unbounded_channel();
        let checks = crate::check::Checks::new(done);
        let halt = Arc::new(AtomicBool::new(false));
        checks.open(open, Arc::clone(&halt));
        let prompt = PendingPrompt {
            text: "go".to_owned(),
            message_id: pending.to_owned(),
            request: Some(serde_json::json!(7)),
            schema: None,
            queued: false,
            request_id: None,
        };
        let ids = IdMap::with_prompts(0, Arc::new(Mutex::new(vec![prompt])));
        super::halt_refused(&checks, &ids);
        halt.load(Ordering::SeqCst)
    };
    assert_eq!(
        (halted("msg_p1", "msg_p1"), halted("msg_p2", "msg_p1")),
        (true, false)
    );
}
