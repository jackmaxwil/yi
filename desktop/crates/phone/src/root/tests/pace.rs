//! A reply shown at its pace cuts no other message, whatever words they share.

use serde_json::{Value, json};
use yd_core::wire::replay::play_line;

use super::*;

/// Two turns, the second up to its reply's start in the first [`BEGUN`] lines.
const TWO: &str = include_str!("../../../../../fixtures/wire/session-tree.jsonl");
const BEGUN: usize = 37;
const SESSION: &str = "01a25458-a0ab-7797-bfe8-df250b087cf7";
/// Both replies, which an agent that follows a form begins alike.
const WORDS: &str = "Schritt 1: Äpfel wiegen und die Zahl notieren. Schritt 2: Birnen wiegen und die Zahl notieren. Schritt 3: beide vergleichen.";

fn told(runtime: &Runtime<Win>, seq: u64, event: &Value) -> Check {
    let update = json!({"sessionUpdate": "_yi/event", "seq": seq, "event": event});
    let params = json!({"sessionId": SESSION, "update": update});
    let frame = json!({"jsonrpc": "2.0", "method": "session/update", "params": params});
    let line = json!({"dir": "recv", "frame": frame}).to_string();
    play_line(&mut runtime.state.hub.try_borrow_mut()?.model, &line)?;
    Ok(())
}

/// The app with the first reply whole and two bursts of the second in, the newer not yet shown.
fn written() -> Result<Runtime<Win>, Box<dyn Error>> {
    let mut win = init();
    for line in TWO.lines().take(BEGUN) {
        let line = line.replace("faux: ", WORDS);
        play_line(&mut win.hub.try_borrow_mut()?.model, &line)?;
    }
    shown::show(&mut win, ThreadId::new(SESSION));
    let mut runtime = Runtime::new(win, view, SIZE, Env::new(true, 3.0));
    runtime.poll = Some(poll);
    pass(&mut runtime)?;
    let words: Vec<char> = WORDS.chars().collect();
    let (first, second) = words.split_at(words.len() / 3);
    let update = |event: Value| json!({"type": "message_update", "assistantMessageEvent": event});
    let start = json!({"type": "text_start", "contentIndex": 0});
    told(&runtime, 16, &update(start))?;
    for (seq, burst) in [(17, first), (18, second)] {
        let burst: String = burst.iter().collect();
        let delta = json!({"type": "text_delta", "contentIndex": 0, "delta": burst});
        told(&runtime, seq, &update(delta))?;
        frames(&mut runtime, SIZE);
    }
    Ok(runtime)
}

/// The first reply as it is drawn, and the second.
fn drawn(runtime: &Runtime<Win>) -> Result<[String; 2], Box<dyn Error>> {
    let mut replies: Vec<(f32, String)> = Vec::new();
    for shown in runtime.elements().into_iter().filter(|e| !e.exiting) {
        let words = shown.text.as_deref().unwrap_or_default();
        if words.starts_with("Schritt 1") {
            replies.push((shown.rect[1], words.to_owned()));
        }
    }
    replies.sort_by(|a, b| a.0.total_cmp(&b.0));
    let words: Vec<String> = replies.into_iter().map(|(_, words)| words).collect();
    words
        .try_into()
        .map_err(|words| format!("not two replies: {words:?}").into())
}

/// Dies with "Schritt 1: Äpfel" for the whole of an older answer until the turn's end: it was
/// drawn again as the newest, which begins alike, had shown that much.
#[test]
fn an_older_reply_that_begins_as_the_one_being_written_stays_whole() -> Check {
    let mut runtime = written()?;
    // Drawn again: the button that copied the first prompt says so.
    press(&mut runtime, ".message.0.copy")?;
    for _ in 0..20 {
        assert_eq!(drawn(&runtime)?[0], WORDS);
        runtime.update(|_, _| {});
        runtime.frame(1.0 / 60.0);
    }
    assert_ne!(
        drawn(&runtime)?[1],
        WORDS,
        "the newest is still at its pace"
    );
    Ok(())
}

/// Dies with the end of a reply missing for the whole of the next turn: a message sent into the
/// turn opened that one before the reply's last words were shown.
#[test]
fn a_reply_the_next_turn_follows_at_once_is_shown_to_its_end() -> Check {
    let mut runtime = written()?;
    let ends = |message: &Value| json!({"type": "message_end", "message": message});
    let mut reply = {
        let start = TWO.lines().nth(BEGUN - 1).ok_or("no reply")?;
        serde_json::from_str::<Value>(start)?["frame"]["params"]["update"]["event"]["message"]
            .take()
    };
    reply["content"] = json!([{"type": "text", "text": WORDS}]);
    told(&runtime, 19, &ends(&reply))?;
    let next = json!({"role": "user", "content": "weiter", "timestamp": 0, "attribution": "user"});
    told(
        &runtime,
        20,
        &json!({"type": "message_start", "message": next}),
    )?;
    runtime.update(|_, _| {});
    runtime.frame(1.0 / 60.0);
    assert_ne!(
        drawn(&runtime)?[1],
        WORDS,
        "its last words are still coming"
    );
    for _ in 0..20 {
        frames(&mut runtime, SIZE);
    }
    assert_eq!(drawn(&runtime)?[1], WORDS);
    Ok(())
}
