use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::super::Origin;
use super::super::tests::supervisor_with_rows;
use super::{CHUNK, QUEUED, RING, Shared, Watcher, decode, encode, flush, lock};

type Check = Result<(), String>;

/// A shell's shared half with `written` bytes through it and one client watching from `at`.
fn watched(
    written: usize,
    at: u64,
    queue: usize,
) -> (Shared, mpsc::Sender<String>, mpsc::Receiver<String>) {
    let shared = Shared::default();
    let (sink, lines) = mpsc::channel(queue);
    let bytes: Vec<u8> = (0..written).map(|n| b"0123456789"[n % 10]).collect();
    let mut state = lock(&shared.state);
    state.take(&bytes);
    state.watchers.push(Watcher {
        client: 7,
        sink: sink.downgrade(),
        at,
        told_end: false,
    });
    drop(state);
    (shared, sink, lines)
}

fn frames(lines: &mut mpsc::Receiver<String>) -> Result<Vec<Value>, String> {
    let mut seen = Vec::new();
    while let Ok(line) = lines.try_recv() {
        let frame: Value = serde_json::from_str(&line).map_err(|error| error.to_string())?;
        seen.push(frame["params"].clone());
    }
    Ok(seen)
}

/// Dies with bytes a far terminal draws wrong: RFC 4648's own vectors, each way, and text that
/// is not base64 read as nothing instead of as some bytes.
#[test]
fn output_and_input_are_rfc_4648_base64() {
    let vectors = [
        ("", ""),
        ("f", "Zg=="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ];
    for (plain, coded) in vectors {
        assert_eq!(encode(plain.as_bytes()), coded);
        assert_eq!(decode(coded).as_deref(), Some(plain.as_bytes()));
    }
    let raw = [0x1b_u8, 0xff, 0x00, 0x80, 0xe6];
    assert_eq!(decode(&encode(&raw)).as_deref(), Some(&raw[..]));
    for bad in ["Zg=", "Z===", "Zg==Zm9v", "Zm9*", "=m9v", "Zm9vé"] {
        assert_eq!(decode(bad), None, "{bad}");
    }
}

/// Dies with a ring that says a gap it does not have, or hides one it has: at the cap every byte
/// is still there, and one byte past it the first frame says one byte is gone.
#[test]
fn a_ring_at_its_cap_has_no_gap_and_one_byte_past_it_says_one() -> Check {
    let (shared, _sink, mut lines) = watched(RING, 0, 64);
    assert_eq!(flush(&shared, "s", "t1"), (false, false));
    let at_cap = frames(&mut lines)?;
    assert_eq!(at_cap.len(), RING / CHUNK);
    assert_eq!(
        at_cap[0],
        json!({"sessionId": "s", "terminalId": "t1", "seq": 0, "data": at_cap[0]["data"]})
    );
    let (shared, _sink, mut lines) = watched(RING + 1, 0, 64);
    flush(&shared, "s", "t1");
    let past = frames(&mut lines)?;
    assert_eq!((&past[0]["seq"], &past[0]["gap"]), (&json!(1), &json!(1)));
    assert_eq!(
        decode(past[0]["data"].as_str().unwrap_or_default()).map(|d| d.len()),
        Some(CHUNK)
    );
    assert!(
        past.iter().skip(1).all(|frame| frame.get("gap").is_none()),
        "one gap, said once"
    );
    Ok(())
}

/// Dies with a slow client that is either flooded or silently skipped: output is held back past
/// sixteen unread frames, and what the ring dropped meanwhile is said as a gap when it reads on.
#[test]
fn a_client_that_falls_behind_is_held_back_then_told_the_gap() -> Check {
    let (shared, _sink, mut lines) = watched(RING, 0, 64);
    flush(&shared, "s", "t1");
    lock(&shared.state).take(&vec![b'x'; 2 * CHUNK]);
    assert_eq!(
        flush(&shared, "s", "t1"),
        (true, false),
        "sixteen frames wait unread"
    );
    lock(&shared.state).take(&vec![b'y'; RING]);
    let first = frames(&mut lines)?;
    assert_eq!(first.len(), QUEUED, "nothing more was queued behind them");
    flush(&shared, "s", "t1");
    let next = frames(&mut lines)?;
    let lost = u64::try_from(2 * CHUNK).map_err(|error| error.to_string())?;
    let at = u64::try_from(RING).map_err(|error| error.to_string())?;
    assert_eq!(
        (&next[0]["seq"], &next[0]["gap"]),
        (&json!(at + lost), &json!(lost))
    );
    Ok(())
}

/// Dies with an ended shell a client keeps waiting on, or one told twice.
#[test]
fn a_shell_that_ended_says_so_once_after_its_last_byte() -> Check {
    let (shared, _sink, mut lines) = watched(10, 0, 64);
    lock(&shared.state).eof = true;
    flush(&shared, "s", "t1");
    flush(&shared, "s", "t1");
    let seen = frames(&mut lines)?;
    assert_eq!(seen.len(), 1);
    assert_eq!(
        (&seen[0]["seq"], &seen[0]["ended"]),
        (&json!(0), &json!(true))
    );
    Ok(())
}

/// Dies with a client the daemon dropped still being sent a shell's output.
#[test]
fn a_dropped_client_is_no_longer_watched() {
    let (shared, sink, _lines) = watched(10, 0, 64);
    drop(sink);
    flush(&shared, "s", "t1");
    assert!(lock(&shared.state).watchers.is_empty());
}

fn asked(supervisor: &mut super::Supervisor, client: u64, method: &str) -> Result<Value, String> {
    let (sink, mut seen) = mpsc::channel(8);
    supervisor.clients.insert(client, sink);
    let frame = json!({"jsonrpc": "2.0", "id": 1, "method": method,
        "params": {"sessionId": "loose", "terminalId": "t1", "data": "eA=="}});
    assert!(
        supervisor.pty(client, Some(&json!(1)), method, &frame),
        "{method} was not answered"
    );
    let line = seen.try_recv().map_err(|error| error.to_string())?;
    serde_json::from_str(&line).map_err(|error| error.to_string())
}

/// Dies with a shell for a connection the daemon knows nothing of: the default that reads a
/// client with no record as local must not reach a terminal, attached or not.
#[tokio::test]
async fn a_client_with_no_origin_record_is_refused_even_when_attached() -> Check {
    let mut supervisor = supervisor_with_rows();
    for method in [
        "_yi/pty_open",
        "_yi/pty_input",
        "_yi/pty_resize",
        "_yi/pty_close",
    ] {
        let answer = asked(&mut supervisor, 7, method)?;
        assert_eq!(answer["error"]["code"], -32002, "{method}: {answer}");
    }
    assert!(supervisor.terminals.open.is_empty());
    Ok(())
}

/// Dies with a paired device that reaches a session's shell without joining the session, or
/// one that joined and is still refused: attached, it gets past the gate to "no terminal t1".
#[tokio::test]
async fn a_paired_device_reaches_a_terminal_only_on_a_session_it_is_attached_to() -> Check {
    let mut supervisor = supervisor_with_rows();
    supervisor
        .origins
        .insert(7, Origin::Peer("phone".to_owned()));
    supervisor
        .origins
        .insert(8, Origin::Peer("tablet".to_owned()));
    let stranger = asked(&mut supervisor, 8, "_yi/pty_input")?;
    assert_eq!(stranger["error"]["code"], -32002, "{stranger}");
    let why = stranger["error"]["message"].as_str().unwrap_or_default();
    assert!(why.contains("it is not attached to \"loose\""), "{why}");
    assert!(
        !supervisor.sessions["loose"].attached.contains(&8),
        "asking attached it"
    );
    let joined = asked(&mut supervisor, 7, "_yi/pty_input")?;
    assert_eq!(joined["error"]["code"], -32602, "{joined}");
    let why = joined["error"]["message"].as_str().unwrap_or_default();
    assert_eq!(
        why,
        "session loose holds no terminal \"t1\"; open one first"
    );
    Ok(())
}
