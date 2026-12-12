use std::path::Path;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::super::Origin;
use super::super::tests::supervisor_with_rows;
use super::{CHUNK, Key, QUEUED, RING, Shared, Supervisor, Terminal, Watcher, decode, flush, lock};

type Check = Result<(), String>;

fn key(session: &str, owner: &str, id: &str) -> Key {
    Key {
        session: session.to_owned(),
        owner: owner.to_owned(),
        id: id.to_owned(),
    }
}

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

/// Dies with typed bytes a shell reads wrong: what the shared encoder writes comes back whole,
/// and text that is not base64 is read as nothing instead of as some bytes.
#[test]
fn input_is_rfc_4648_base64_or_nothing() {
    let vectors = [
        ("", ""),
        ("f", "Zg=="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ];
    for (plain, coded) in vectors {
        assert_eq!(decode(coded).as_deref(), Some(plain.as_bytes()));
    }
    let raw = [0x1b_u8, 0xff, 0x00, 0x80, 0xe6];
    let coded = yi_types::encoding::base64(&raw);
    assert_eq!(decode(&coded).as_deref(), Some(&raw[..]));
    for bad in ["Zg=", "Z===", "Zg==Zm9v", "Zm9*", "=m9v", "Zm9vé"] {
        assert_eq!(decode(bad), None, "{bad}");
    }
}

/// Dies with a ring that says a gap it does not have, or hides one it has: at the cap every byte
/// is still there, and one byte past it the first frame says one byte is gone.
#[test]
fn a_ring_at_its_cap_has_no_gap_and_one_byte_past_it_says_one() -> Check {
    let named = key("s", "phone", "t1");
    let (shared, _sink, mut lines) = watched(RING, 0, 64);
    assert_eq!(flush(&shared, &named), (false, false, false));
    let at_cap = frames(&mut lines)?;
    assert_eq!(at_cap.len(), RING / CHUNK);
    let first = json!({"sessionId": "s", "terminalId": "t1", "seq": 0, "data": at_cap[0]["data"]});
    assert_eq!(at_cap[0], first);
    let (shared, _sink, mut lines) = watched(RING + 1, 0, 64);
    flush(&shared, &named);
    let past = frames(&mut lines)?;
    assert_eq!((&past[0]["seq"], &past[0]["gap"]), (&json!(1), &json!(1)));
    let sent = decode(past[0]["data"].as_str().unwrap_or_default());
    assert_eq!(sent.map(|data| data.len()), Some(CHUNK));
    let later = past.iter().skip(1);
    assert!(later.clone().all(|frame| frame.get("gap").is_none()));
    Ok(())
}

/// Dies with a slow client that is either flooded or silently skipped: output is held back past
/// sixteen unread frames, and what the ring dropped meanwhile is said as a gap when it reads on.
#[test]
fn a_client_that_falls_behind_is_held_back_then_told_the_gap() -> Check {
    let named = key("s", "phone", "t1");
    let (shared, _sink, mut lines) = watched(RING, 0, 64);
    flush(&shared, &named);
    lock(&shared.state).take(&vec![b'x'; 2 * CHUNK]);
    assert!(flush(&shared, &named).0, "sixteen frames wait unread");
    lock(&shared.state).take(&vec![b'y'; RING]);
    let first = frames(&mut lines)?;
    assert_eq!(first.len(), QUEUED, "nothing more was queued behind them");
    flush(&shared, &named);
    let next = frames(&mut lines)?;
    let lost = u64::try_from(2 * CHUNK).map_err(|error| error.to_string())?;
    let at = u64::try_from(RING).map_err(|error| error.to_string())?;
    let (seq, gap) = (&next[0]["seq"], &next[0]["gap"]);
    assert_eq!((seq, gap), (&json!(at + lost), &json!(lost)));
    Ok(())
}

/// Dies with an ended shell a client keeps waiting on, or one told twice.
#[test]
fn a_shell_that_ended_says_so_once_after_its_last_byte() -> Check {
    let named = key("s", "phone", "t1");
    let (shared, _sink, mut lines) = watched(10, 0, 64);
    lock(&shared.state).eof = true;
    flush(&shared, &named);
    flush(&shared, &named);
    let seen = frames(&mut lines)?;
    assert_eq!(seen.len(), 1);
    let (seq, ended) = (&seen[0]["seq"], &seen[0]["ended"]);
    assert_eq!((seq, ended), (&json!(0), &json!(true)));
    Ok(())
}

/// Dies with a client the daemon dropped still being sent a shell's output.
#[test]
fn a_dropped_client_is_no_longer_watched() {
    let (shared, sink, _lines) = watched(10, 0, 64);
    drop(sink);
    flush(&shared, &key("s", "phone", "t1"));
    assert!(lock(&shared.state).watchers.is_empty());
}

/// What `client` is answered for one verb on the session `loose`, with `extra` in its params.
fn asked(sup: &mut Supervisor, client: u64, method: &str, extra: Value) -> Result<Value, String> {
    let (sink, mut seen) = mpsc::channel(8);
    sup.clients.insert(client, sink);
    let mut params = json!({"sessionId": "loose", "terminalId": "t1", "data": "eA=="});
    for (name, value) in extra.as_object().into_iter().flatten() {
        params[name] = value.clone();
    }
    let frame = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    assert!(sup.pty(client, Some(&json!(1)), method, &frame), "{method}");
    let line = seen.try_recv().map_err(|error| error.to_string())?;
    serde_json::from_str(&line).map_err(|error| error.to_string())
}

fn why(answer: &Value) -> &str {
    answer["error"]["message"].as_str().unwrap_or_default()
}

const VERBS: [&str; 4] = [
    "_yi/pty_open",
    "_yi/pty_input",
    "_yi/pty_resize",
    "_yi/pty_close",
];

/// A shell that has already left, held under `owner`'s name: enough to be found, typed into
/// and counted. `/usr/bin/true` stands for the binary whose shim would start a real one.
fn hold(sup: &mut Supervisor, session: &str, owner: &str, id: &str) -> Check {
    let (stand_in, shell, root) = (
        Path::new("/usr/bin/true"),
        Path::new("/bin/sh"),
        Path::new("/"),
    );
    let terminal = Terminal::start(stand_in, shell, root, (80, 24)).map_err(|e| e.to_string())?;
    lock(&sup.terminals.open).insert(key(session, owner, id), terminal);
    Ok(())
}

fn held(sup: &Supervisor) -> Vec<String> {
    let open = lock(&sup.terminals.open);
    let mut names: Vec<String> = open
        .keys()
        .map(|k| format!("{}/{}", k.owner, k.id))
        .collect();
    names.sort();
    names
}

/// Dies with a shell for a connection the daemon knows nothing of: the default that reads a
/// client with no record as local must not reach a terminal, attached or not, by any verb.
#[tokio::test]
async fn a_client_with_no_origin_record_is_refused_even_when_attached() -> Check {
    let mut supervisor = supervisor_with_rows();
    for method in VERBS {
        let answer = asked(&mut supervisor, 7, method, json!({}))?;
        assert_eq!(answer["error"]["code"], -32002, "{method}: {answer}");
        let said = why(&answer);
        assert!(
            said.contains("no record of where this connection came from"),
            "{method}: {said}"
        );
    }
    assert!(held(&supervisor).is_empty());
    Ok(())
}

/// Dies with the person's unsandboxed shell handed to whatever can reach the daemon's socket:
/// a client on this machine is refused by name, attached or not, and starts nothing.
#[tokio::test]
async fn a_client_on_this_machines_socket_is_refused_a_terminal() -> Check {
    let mut supervisor = supervisor_with_rows();
    supervisor.origins.insert(7, Origin::Local);
    for method in VERBS {
        let answer = asked(&mut supervisor, 7, method, json!({}))?;
        assert_eq!(answer["error"]["code"], -32002, "{method}: {answer}");
        let said = why(&answer);
        assert!(
            said.contains("refused for a client on this machine's own socket"),
            "{said}"
        );
        assert!(
            said.contains("only a paired device may use a terminal"),
            "{said}"
        );
    }
    assert!(held(&supervisor).is_empty());
    Ok(())
}

/// Dies with a paired device that reaches a session's shell without joining the session, or
/// one that joined and is still refused: attached, it gets past the gate to "holds no terminal".
#[tokio::test]
async fn a_paired_device_reaches_a_terminal_only_on_a_session_it_is_attached_to() -> Check {
    let mut supervisor = supervisor_with_rows();
    supervisor
        .origins
        .insert(7, Origin::Peer("phone".to_owned()));
    supervisor
        .origins
        .insert(8, Origin::Peer("tablet".to_owned()));
    let stranger = asked(&mut supervisor, 8, "_yi/pty_input", json!({}))?;
    assert_eq!(stranger["error"]["code"], -32002, "{stranger}");
    let said = why(&stranger);
    assert!(
        said.contains("tablet is not attached to \"loose\""),
        "{said}"
    );
    assert!(
        !supervisor.sessions["loose"].attached.contains(&8),
        "asking attached it"
    );
    let joined = asked(&mut supervisor, 7, "_yi/pty_input", json!({}))?;
    assert_eq!(joined["error"]["code"], -32602, "{joined}");
    assert_eq!(
        why(&joined),
        "phone holds no terminal \"t1\" on session loose; open one"
    );
    Ok(())
}

/// Dies with one device reading or typing into another's shell: a second device attached to the
/// same session, naming the same terminal, reaches none, and the first device's still takes keys.
#[tokio::test]
async fn a_second_device_never_reaches_the_first_devices_shell() -> Check {
    let mut supervisor = supervisor_with_rows();
    supervisor
        .origins
        .insert(7, Origin::Peer("phone".to_owned()));
    supervisor
        .origins
        .insert(8, Origin::Peer("tablet".to_owned()));
    if let Some(entry) = supervisor.sessions.get_mut("loose") {
        entry.attached.insert(8);
    }
    hold(&mut supervisor, "loose", "phone", "t1")?;
    for method in ["_yi/pty_input", "_yi/pty_resize"] {
        let other = asked(&mut supervisor, 8, method, json!({}))?;
        assert_eq!(
            why(&other),
            "tablet holds no terminal \"t1\" on session loose; open one"
        );
    }
    let reads = asked(&mut supervisor, 8, "_yi/pty_open", json!({"after": 0}))?;
    assert!(
        why(&reads).contains("terminal \"t1\" has ended on the host"),
        "{reads}"
    );
    asked(&mut supervisor, 8, "_yi/pty_close", json!({}))?;
    assert_eq!(
        held(&supervisor),
        ["phone/t1"],
        "the other device closed it"
    );
    let own = asked(&mut supervisor, 7, "_yi/pty_input", json!({}))?;
    assert_eq!(own["result"], json!({}), "{own}");
    Ok(())
}

/// Dies with a shell replaced behind the person: an open that reads on from a byte finds no
/// shell of that name and is refused in words that say how to start one, and starts none.
#[tokio::test]
async fn an_open_that_reads_on_never_starts_a_shell() -> Check {
    let mut supervisor = supervisor_with_rows();
    supervisor
        .origins
        .insert(7, Origin::Peer("phone".to_owned()));
    let again = asked(&mut supervisor, 7, "_yi/pty_open", json!({"after": 40}))?;
    assert_eq!(again["error"]["code"], -32002, "{again}");
    let said =
        "terminal \"t1\" has ended on the host; open it without `after` to start a new shell";
    assert_eq!(why(&again), said);
    assert!(held(&supervisor).is_empty());
    Ok(())
}

/// Dies with a size that cannot be read answered as an unattached client: the refusal says
/// which verb could not read what.
#[tokio::test]
async fn a_window_size_that_is_no_number_is_refused_for_what_it_is() -> Check {
    let mut supervisor = supervisor_with_rows();
    supervisor
        .origins
        .insert(7, Origin::Peer("phone".to_owned()));
    let answer = asked(
        &mut supervisor,
        7,
        "_yi/pty_resize",
        json!({"cols": "wide"}),
    )?;
    assert_eq!(answer["error"]["code"], -32602, "{answer}");
    let said = why(&answer);
    assert!(
        said.starts_with("_yi/pty_resize cannot read its params: "),
        "{said}"
    );
    assert!(
        said.contains("\"wide\"") && !said.contains("attached"),
        "{said}"
    );
    Ok(())
}

/// Dies with shells without bound: the ninth for one device and the thirty-third in all are
/// each refused by the cap's own name and number, with one under it still let through the gate.
#[tokio::test]
async fn a_device_holds_eight_shells_and_the_host_thirty_two() -> Check {
    let mut supervisor = supervisor_with_rows();
    supervisor
        .origins
        .insert(7, Origin::Peer("phone".to_owned()));
    for n in 0..7 {
        hold(&mut supervisor, &format!("other-{n}"), "phone", "t1")?;
    }
    assert_eq!(
        supervisor.pty_full(&key("loose", "phone", "new")),
        None,
        "seven is under"
    );
    hold(&mut supervisor, "other-7", "phone", "t1")?;
    let ninth = asked(
        &mut supervisor,
        7,
        "_yi/pty_open",
        json!({"terminalId": "new"}),
    )?;
    let said = "phone already holds 8 terminals, the most one device may (PER_DEVICE = 8); \
                close one with _yi/pty_close first";
    assert_eq!(why(&ninth), said);
    for n in 0..23 {
        hold(
            &mut supervisor,
            &format!("far-{n}"),
            &format!("device-{n}"),
            "t1",
        )?;
    }
    supervisor
        .origins
        .insert(7, Origin::Peer("laptop".to_owned()));
    assert_eq!(
        supervisor.pty_full(&key("loose", "laptop", "new")),
        None,
        "31 is under"
    );
    hold(&mut supervisor, "far-23", "device-23", "t1")?;
    let last = asked(
        &mut supervisor,
        7,
        "_yi/pty_open",
        json!({"terminalId": "new"}),
    )?;
    let said = "this host already runs 32 terminals, the most it will (IN_ALL = 32); \
                close one with _yi/pty_close first";
    assert_eq!(why(&last), said);
    assert_eq!(held(&supervisor).len(), 32);
    Ok(())
}

/// Dies with an unpaired device's shells left running: the host's own unpair ends that device's
/// and no other's, and a paired device asking to unpair another ends nothing.
#[tokio::test]
async fn unpairing_a_device_ends_its_shells_and_no_other_devices() -> Check {
    let mut supervisor = supervisor_with_rows();
    supervisor
        .origins
        .insert(7, Origin::Peer("tablet".to_owned()));
    supervisor.origins.insert(9, Origin::Local);
    hold(&mut supervisor, "loose", "phone", "t1")?;
    hold(&mut supervisor, "pinned", "phone", "t2")?;
    hold(&mut supervisor, "loose", "tablet", "t1")?;
    let unpair =
        json!({"jsonrpc": "2.0", "id": 1, "method": "_yi/unpair", "params": {"name": "phone"}});
    assert!(
        !supervisor.pty(7, Some(&json!(1)), "_yi/unpair", &unpair),
        "the verb is unpair's"
    );
    assert_eq!(
        held(&supervisor).len(),
        3,
        "a paired device ended another's shells"
    );
    assert!(!supervisor.pty(9, Some(&json!(1)), "_yi/unpair", &unpair));
    assert_eq!(held(&supervisor), ["tablet/t1"]);
    Ok(())
}
