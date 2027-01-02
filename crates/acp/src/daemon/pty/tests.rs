use std::path::Path;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::super::Origin;
use super::super::tests::supervisor_with_rows;
use super::{CHUNK, Key, QUEUED, RING, Shared, Supervisor, Terminal, Watcher, decode, flush, lock};

type Check = Result<(), String>;

fn key(session: &str, id: &str) -> Key {
    Key {
        session: session.to_owned(),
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
    let named = key("s", "t1");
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
    let named = key("s", "t1");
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
    let named = key("s", "t1");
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
    flush(&shared, &key("s", "t1"));
    assert!(lock(&shared.state).watchers.is_empty());
}

/// Dies with clients that stopped reading taxing their shell: every wake copied a frame per
/// held-back client, under the lock the shell's reader takes, and threw it away.
#[test]
fn a_held_back_client_costs_a_wake_no_copy_of_its_output() -> Check {
    let (shared, _first, _lines) = watched(RING, 0, 64);
    let mut sinks = Vec::new();
    for client in 0..64 {
        let (sink, lines) = mpsc::channel(64);
        for _ in 0..QUEUED {
            sink.try_send(String::new())
                .map_err(|error| error.to_string())?;
        }
        lock(&shared.state).watchers.push(Watcher {
            client,
            sink: sink.downgrade(),
            at: 0,
            told_end: false,
        });
        sinks.push((sink, lines));
    }
    let named = key("s", "t1");
    flush(&shared, &named);
    let started = std::time::Instant::now();
    for _ in 0..200 {
        assert!(flush(&shared, &named).0, "the held-back clients are behind");
    }
    let spent = started.elapsed();
    assert!(spent < std::time::Duration::from_millis(250), "{spent:?}");
    Ok(())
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

/// A shell that has already left, held under a session and a name: enough to be found, typed
/// into and counted. `/usr/bin/true` stands for the binary whose shim would start a real one.
fn hold(sup: &mut Supervisor, session: &str, id: &str) -> Check {
    let (stand_in, shell) = (Path::new("/usr/bin/true"), Path::new("/bin/sh"));
    let terminal =
        Terminal::start(stand_in, shell, Path::new("/"), (80, 24)).map_err(|e| e.to_string())?;
    lock(&sup.terminals.open).insert(key(session, id), terminal);
    Ok(())
}

fn held(sup: &Supervisor) -> Vec<String> {
    let open = lock(&sup.terminals.open);
    let mut names: Vec<String> = (open.keys())
        .map(|k| format!("{}/{}", k.session, k.id))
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
        let no_record = "no record of where this connection came from";
        assert!(said.contains(no_record), "{method}: {said}");
    }
    assert!(held(&supervisor).is_empty());
    Ok(())
}

/// Dies with a terminal reached without joining its session, or withheld from one that joined:
/// a paired device and a local client are each refused until attached, then pass the gate.
#[tokio::test]
async fn a_device_or_a_local_client_reaches_a_terminal_only_on_a_session_it_is_attached_to() -> Check
{
    let mut supervisor = supervisor_with_rows();
    for (stranger, origin) in [(8, Origin::Peer("tablet".to_owned())), (9, Origin::Local)] {
        supervisor.origins.insert(stranger, origin);
        let refused = asked(&mut supervisor, stranger, "_yi/pty_input", json!({}))?;
        assert_eq!(refused["error"]["code"], -32002, "{refused}");
        let said = why(&refused);
        assert!(said.contains("it is not attached to \"loose\""), "{said}");
        let attached = &supervisor.sessions["loose"].attached;
        assert!(!attached.contains(&stranger), "asking attached it");
    }
    for origin in [Origin::Peer("phone".to_owned()), Origin::Local] {
        supervisor.origins.insert(7, origin);
        let joined = asked(&mut supervisor, 7, "_yi/pty_input", json!({}))?;
        assert_eq!(joined["error"]["code"], -32602, "{joined}");
        let said = "session loose holds no terminal \"t1\"; open one first";
        assert_eq!(why(&joined), said);
    }
    Ok(())
}

/// Dies with a shell one device cannot pick up from another: a second device and a local client,
/// attached to the same session and naming the same terminal, each type into the one shell.
#[tokio::test]
async fn every_client_attached_to_a_session_shares_its_shell_of_one_name() -> Check {
    let mut supervisor = supervisor_with_rows();
    let origins = [
        (7, Origin::Peer("phone".to_owned())),
        (8, Origin::Peer("tablet".to_owned())),
        (9, Origin::Local),
    ];
    for (client, origin) in origins {
        supervisor.origins.insert(client, origin);
        if let Some(entry) = supervisor.sessions.get_mut("loose") {
            entry.attached.insert(client);
        }
    }
    hold(&mut supervisor, "loose", "t1")?;
    for client in [7, 8, 9] {
        let typed = asked(&mut supervisor, client, "_yi/pty_input", json!({}))?;
        assert_eq!(typed["result"], json!({}), "client {client}: {typed}");
        let found = asked(&mut supervisor, client, "_yi/pty_open", json!({"after": 0}))?;
        assert_eq!(
            found["result"]["terminalId"], "t1",
            "client {client}: {found}"
        );
        assert_eq!(found["result"].get("started"), None, "found, not started");
    }
    assert_eq!(
        held(&supervisor),
        ["loose/t1"],
        "one shell, not one a client"
    );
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
    supervisor.origins.insert(7, Origin::Local);
    let answer = asked(
        &mut supervisor,
        7,
        "_yi/pty_resize",
        json!({"cols": "wide"}),
    )?;
    assert_eq!(answer["error"]["code"], -32602, "{answer}");
    let said = why(&answer);
    let read = "_yi/pty_resize cannot read its params: ";
    assert!(said.starts_with(read), "{said}");
    assert!(
        said.contains("\"wide\"") && !said.contains("attached"),
        "{said}"
    );
    Ok(())
}

/// Dies with shells without bound, the thirty-third refused by the cap's own name and number; or
/// with shells nobody watches and that run nothing holding every place for good.
#[tokio::test]
async fn the_host_runs_thirty_two_shells_and_the_next_is_refused_by_name() -> Check {
    let mut supervisor = supervisor_with_rows();
    supervisor.origins.insert(7, Origin::Local);
    for n in 0..31 {
        hold(&mut supervisor, &format!("other-{n}"), "t1")?;
    }
    assert_eq!(
        supervisor.pty_full(&key("loose", "new")),
        None,
        "31 is under"
    );
    hold(&mut supervisor, "other-31", "t1")?;
    let (sink, _lines) = mpsc::channel(4096);
    for shell in lock(&supervisor.terminals.open).values() {
        shell.watch(7, sink.downgrade(), None);
    }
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

    let left = key("other-5", "t1");
    if let Some(shell) = lock(&supervisor.terminals.open).get(&left) {
        lock(&shell.shared.state).watchers.clear();
    }
    let open = json!({"terminalId": "new"});
    asked(&mut supervisor, 7, "_yi/pty_open", open)?;
    assert_eq!(
        supervisor.pty_full(&key("loose", "new")),
        None,
        "no room made"
    );
    assert!(!held(&supervisor).contains(&"other-5/t1".to_owned()));
    assert_eq!(held(&supervisor).len(), 31);
    Ok(())
}

/// Dies with a shared shell taken from the devices still using it: unpairing one device is not
/// a terminal verb and ends no shell.
#[tokio::test]
async fn unpairing_a_device_leaves_the_sessions_shells_running() -> Check {
    let mut supervisor = supervisor_with_rows();
    supervisor.origins.insert(9, Origin::Local);
    hold(&mut supervisor, "loose", "t1")?;
    hold(&mut supervisor, "pinned", "t2")?;
    let unpair = json!({"jsonrpc": "2.0", "id": 1, "method": "_yi/unpair",
        "params": {"name": "phone"}});
    let answered = supervisor.pty(9, Some(&json!(1)), "_yi/unpair", &unpair);
    assert!(!answered, "the verb is unpair's own");
    assert_eq!(held(&supervisor), ["loose/t1", "pinned/t2"]);
    Ok(())
}

/// Dies with a shared shell resized by a client that only came back to read: after one client
/// sizes it 100 by 30, another's open that reads on, naming its own size, leaves it 100 by 30.
#[tokio::test]
async fn an_open_that_finds_the_shell_leaves_its_size_as_the_last_resize() -> Check {
    let mut supervisor = supervisor_with_rows();
    for (client, origin) in [(7, Origin::Peer("phone".to_owned())), (8, Origin::Local)] {
        supervisor.origins.insert(client, origin);
        if let Some(entry) = supervisor.sessions.get_mut("loose") {
            entry.attached.insert(client);
        }
    }
    hold(&mut supervisor, "loose", "t1")?;
    let sized = asked(
        &mut supervisor,
        8,
        "_yi/pty_resize",
        json!({"cols": 100, "rows": 30}),
    )?;
    assert_eq!(sized["result"], json!({}), "{sized}");
    let back = json!({"after": 0, "cols": 50, "rows": 20});
    let found = asked(&mut supervisor, 7, "_yi/pty_open", back)?;
    assert_eq!(found["result"]["terminalId"], "t1", "{found}");
    let open = lock(&supervisor.terminals.open);
    let terminal = open.get(&key("loose", "t1")).ok_or("no shell")?;
    let size = rustix::termios::tcgetwinsize(&terminal.master).map_err(|e| e.to_string())?;
    assert_eq!((size.ws_col, size.ws_row), (100, 30));
    Ok(())
}

/// Dies with a client reading on into a different shell that took the old one's name: a byte
/// past the shell's end is refused as an ended shell, and its very end is still read on from.
#[tokio::test]
async fn a_read_on_from_past_the_shells_end_is_refused_as_ended() -> Check {
    let mut supervisor = supervisor_with_rows();
    supervisor.origins.insert(7, Origin::Local);
    hold(&mut supervisor, "loose", "t1")?;
    if let Some(terminal) = lock(&supervisor.terminals.open).get(&key("loose", "t1")) {
        lock(&terminal.shared.state).take(b"0123456789");
    }
    let past = asked(&mut supervisor, 7, "_yi/pty_open", json!({"after": 11}))?;
    assert_eq!(past["error"]["code"], -32002, "{past}");
    let said =
        "terminal \"t1\" has ended on the host; open it without `after` to start a new shell";
    assert_eq!(why(&past), said);
    let at_end = asked(&mut supervisor, 7, "_yi/pty_open", json!({"after": 10}))?;
    assert_eq!(at_end["result"], json!({"terminalId": "t1", "seq": 10}));
    Ok(())
}

/// Dies with a shell orphaned on a session the daemon forgot: a row a resume invented goes with
/// its last client, and its shell goes with it, while a kept session's shell stays.
#[tokio::test]
async fn a_session_entry_the_daemon_drops_takes_its_shells() -> Check {
    let mut supervisor = supervisor_with_rows();
    let mut invented = super::super::SessionEntry::provisional("/repo".to_owned());
    invented.attached.insert(7);
    supervisor.sessions.insert("invented".to_owned(), invented);
    hold(&mut supervisor, "invented", "t1")?;
    hold(&mut supervisor, "loose", "t1")?;
    supervisor.handle_client_closed(7).await;
    assert!(!supervisor.sessions.contains_key("invented"));
    assert_eq!(held(&supervisor), ["loose/t1"]);
    Ok(())
}

/// Dies with shells hung up one after another as the daemon ends: each that ignores its hangup
/// takes the whole grace, and a full house outlasted the time a service manager gives.
#[test]
fn shells_are_hung_up_together_as_the_daemon_ends() -> Check {
    let dir = super::super::sole::tests::scratch("hang-up").map_err(|e| e.to_string())?;
    // `sh __pty <shell>` in the scratch folder: a program that ignores its hangup.
    std::fs::write(dir.join("__pty"), "trap '' HUP; exec sleep 20").map_err(|e| e.to_string())?;
    let mut took = Vec::new();
    for shells in [1, 12] {
        let mut sup = supervisor_with_rows();
        for n in 0..shells {
            let sh = Path::new("/bin/sh");
            let shell = Terminal::start(sh, sh, &dir, (80, 24)).map_err(|e| e.to_string())?;
            lock(&sup.terminals.open).insert(key("s", &n.to_string()), shell);
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        let since = std::time::Instant::now();
        for shell in sup.terminals.hang_up() {
            shell.join().map_err(|_| "a hangup panicked")?;
        }
        took.push(since.elapsed());
    }
    std::fs::remove_dir_all(&dir).map_err(|error| error.to_string())?;
    assert!(took[1] < took[0] * 6, "one, then twelve: {took:?}");
    Ok(())
}
