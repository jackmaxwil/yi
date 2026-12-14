//! The terminal on a client with no shell of its host's: `pty`'s asks, answered by calling the
//! host, whose shell is shared by every client attached to the session.

use std::sync::Arc;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use serde_json::{Value, json};
use yd_core::feed::{FeedEvent, FeedStatus, SourceCmd};
use yd_core::ids::ThreadId;
use yd_core::inbox::{Closed, FeedTx};
use yd_core::row::Row;
use yd_core::wire::frame::Refusal;
use yd_core::wire::request::{PTY, PTY_CLOSE, PTY_ENDED, PTY_INPUT, PTY_OPEN, PTY_RESIZE};
use yd_sources::browser::{decoded, encoded};
use yd_sources::pty::Screen;

use super::{Host, failed};

/// How often a shell's source attaches again: a link that dropped and came back sends a
/// shell's output only to a connection that asked for it.
pub const ATTACH_EVERY: Duration = Duration::from_secs(5);
/// How long a refused start waits before its one more try.
const RETRY: Duration = Duration::from_millis(500);
/// The row drawn when the host no longer runs this tab's shell, and nothing has replaced it.
pub const ENDED_ROW: &str = "\r\n[the shell ended on the host; press a key for a new one]\r\n";
/// The row drawn over a shell started in an ended one's place, on the person's key.
pub const NEW_ROW: &str = "\r\n[the shell ended; this is a new one]\r\n";

/// The row a terminal shows where output was lost, in the words of a cut.
pub fn gap_row(lost: u64) -> String {
    format!(
        "\r\n[… {lost} bytes of output were not kept: the host keeps a terminal's last 256 KiB \
         for a client that is away or slow]\r\n"
    )
}

/// The row a terminal shows where this client itself let output go, in the words of a cut.
pub fn drop_row(lost: u64) -> String {
    format!(
        "\r\n[… {lost} bytes of output were dropped here: this client fell more than 256 frames \
         behind the host, the most it holds unread]\r\n"
    )
}

/// What a far tab knows of its shell on the host.
#[derive(Clone)]
enum Shell {
    /// Never opened here: the first ask opens it, or finds it still running after a relaunch.
    Unopened,
    Open(ThreadId),
    /// It ended. Invariant: only the person's key starts another, never a timer or a redraw.
    Ended(ThreadId),
}

/// The shown session's shell on the host, drawn into `screen` as `pty` draws a local one. `tab`
/// names it there, so the same tab finds its shell again after a drop or a relaunch.
pub fn terminal(
    host: &Host,
    tab: u32,
    screen: &Screen,
    out: FeedTx,
    cmds: Receiver<SourceCmd>,
) -> Result<(), Closed> {
    let id = format!("tab-{tab}");
    let (drawn, done) = (
        Arc::new(AtomicU64::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let ended = Arc::new(AtomicBool::new(false));
    let heard = host.asker.hear(PTY);
    let drawer = {
        let (id, screen, out) = (id.clone(), screen.clone(), out.clone());
        let (drawn, done, ended) = (Arc::clone(&drawn), Arc::clone(&done), Arc::clone(&ended));
        move || {
            while !done.load(Ordering::Relaxed) {
                match heard.recv_timeout(ATTACH_EVERY) {
                    Ok(frame) if draw(&frame, &id, &screen, (&drawn, &ended), &out).is_err() => {
                        return;
                    }
                    Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    };
    if let Err(why) = std::thread::Builder::new().spawn(drawer) {
        return out.send(FeedEvent::Status(FeedStatus::Error(why.to_string())));
    }
    let (mut shell, mut size) = (Shell::Unopened, (80_u16, 24_u16));
    let closed = loop {
        let ask = match cmds.recv_timeout(ATTACH_EVERY) {
            Ok(SourceCmd::Close) => break true,
            Err(RecvTimeoutError::Disconnected) => break false,
            Ok(ask) => Some(ask),
            Err(RecvTimeoutError::Timeout) => None,
        };
        if let Some(SourceCmd::Resize { cols, rows }) = ask {
            size = (cols.max(1), rows.max(1));
            let mut parser = screen.parser.lock().unwrap_or_else(PoisonError::into_inner);
            parser.set_size(size.1, size.0);
        }
        if let (Shell::Open(session), true) = (&shell, ended.load(Ordering::Relaxed)) {
            shell = Shell::Ended(session.clone());
        }
        let key = matches!(ask, Some(SourceCmd::Input(_)));
        let (session, reads_on) = match (&shell, &ask) {
            (Shell::Ended(session), _) if key => (session.clone(), false),
            (Shell::Ended(_), _) | (Shell::Unopened, None) => continue,
            (Shell::Open(session), None) => (session.clone(), true),
            (Shell::Open(session), Some(_)) => {
                send(host, session, &id, ask, size, &out)?;
                continue;
            }
            (Shell::Unopened, Some(_)) => match host.session() {
                Some(session) => (session, false),
                None => {
                    let why = "Open a session first: a terminal runs in its folder on the host.";
                    out.send(FeedEvent::Status(FeedStatus::Error(why.to_owned())))?;
                    continue;
                }
            },
        };
        let after = drawn.load(Ordering::Relaxed);
        // An attach that only reads on names no size: the shell is shared, and its size is
        // whichever client last resized it.
        let asked = match reads_on {
            true => json!({"terminalId": id, "after": after}),
            false => json!({"terminalId": id, "cols": size.0, "rows": size.1}),
        };
        let mut answer = host.call(&session, PTY_OPEN, asked.clone());
        // A start the host refused is tried once more before the person is told, unless the
        // host's Yi has no shells at all.
        let older = |why: &Refusal| matches!(why, Refusal::Server { code, .. } if *code == super::UNKNOWN_METHOD);
        if !reads_on && answer.as_ref().is_err_and(|why| !older(why)) {
            std::thread::sleep(RETRY);
            answer = host.call(&session, PTY_OPEN, asked);
        }
        let seq = |opened: &Value| opened.get("seq").and_then(Value::as_u64).unwrap_or(0);
        // A shell that starts before the bytes drawn is another one under the same name.
        let other = reads_on && answer.as_ref().is_ok_and(|opened| seq(opened) < after);
        match answer {
            Ok(_) if other => {
                screen.take(ENDED_ROW.as_bytes());
                out.send(FeedEvent::Status(FeedStatus::Offline))?;
                shell = Shell::Ended(session);
            }
            Ok(opened) => {
                let replaced = matches!(shell, Shell::Ended(_));
                if replaced {
                    ended.store(false, Ordering::Relaxed);
                    screen.take(NEW_ROW.as_bytes());
                }
                // A shell found running is drawn from the byte the host starts at: what it wrote
                // before that was never this client's to draw, so no row says it was dropped.
                if !reads_on {
                    drawn.store(seq(&opened), Ordering::Relaxed);
                    out.send(FeedEvent::Status(FeedStatus::Live))?;
                }
                let first = matches!(shell, Shell::Unopened);
                shell = Shell::Open(session.clone());
                // The key that asked for a new shell is not typed into it.
                if first {
                    send(host, &session, &id, ask, size, &out)?;
                }
            }
            Err(Refusal::Server { message, .. }) if message.contains(PTY_ENDED) => {
                screen.take(ENDED_ROW.as_bytes());
                out.send(FeedEvent::Status(FeedStatus::Offline))?;
                shell = Shell::Ended(session);
            }
            Err(why) => failed(&out, &super::plain(host, &why))?,
        }
    };
    done.store(true, Ordering::Relaxed);
    // A closed tab hangs its shell up; an app that only went away leaves it to be found again.
    if let (true, Shell::Open(session)) = (closed, shell) {
        host.ask(&session, PTY_CLOSE, json!({"terminalId": id}))
            .ok();
    }
    Ok(())
}

// ponytail: keys and sizes are sent and not waited on, so one refused is seen only at the next
// attach; wait on each when a lost key matters more than a slow one.
fn send(
    host: &Host,
    session: &ThreadId,
    id: &str,
    ask: Option<SourceCmd>,
    size: (u16, u16),
    out: &FeedTx,
) -> Result<(), Closed> {
    let sent = match ask {
        Some(SourceCmd::Input(bytes)) => {
            let typed = json!({"terminalId": id, "data": encoded(&bytes)});
            host.ask(session, PTY_INPUT, typed).map(drop)
        }
        Some(SourceCmd::Resize { .. }) => {
            let sized = json!({"terminalId": id, "cols": size.0, "rows": size.1});
            host.ask(session, PTY_RESIZE, sized).map(drop)
        }
        _ => Ok(()),
    };
    match sent {
        Ok(()) => Ok(()),
        Err(why) => failed(out, &why.to_string()),
    }
}

/// Draws one `_yi/pty` frame of the shell `id`: bytes already drawn are skipped, bytes that
/// never came are said in a row, and a shell that ended leaves its `shell` row as `pty` does.
pub(super) fn draw(
    frame: &Value,
    id: &str,
    screen: &Screen,
    (drawn, ended): (&AtomicU64, &AtomicBool),
    out: &FeedTx,
) -> Result<(), Closed> {
    if frame.get("terminalId").and_then(Value::as_str) != Some(id) {
        return Ok(());
    }
    let (Some(seq), Some(data)) = (
        frame.get("seq").and_then(Value::as_u64),
        frame.get("data").and_then(Value::as_str),
    ) else {
        return Ok(());
    };
    let Ok(bytes) = decoded(data) else {
        return Ok(());
    };
    let had = drawn.load(Ordering::Relaxed);
    // What the host says it no longer keeps is the host's gap; any more missing never reached
    // this client, whose listener holds 256 frames and drops the rest.
    let missing = seq.saturating_sub(had);
    let kept_out = frame
        .get("gap")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(missing);
    if kept_out > 0 {
        screen.take(gap_row(kept_out).as_bytes());
    }
    if missing > kept_out {
        screen.take(drop_row(missing.saturating_sub(kept_out)).as_bytes());
    }
    let skip = usize::try_from(had.saturating_sub(seq)).unwrap_or(usize::MAX);
    screen.take(bytes.get(skip..).unwrap_or_default());
    let end = seq.saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
    drawn.store(end.max(had), Ordering::Relaxed);
    if frame.get("ended").and_then(Value::as_bool) == Some(true) {
        ended.store(true, Ordering::Relaxed);
        screen.take(ENDED_ROW.as_bytes());
        let row = Row::new("shell").text("exit", "unknown");
        out.send(FeedEvent::Upsert(row.text("output", screen.text())))?;
        return out.send(FeedEvent::Status(FeedStatus::Offline));
    }
    out.send(FeedEvent::Status(FeedStatus::Live))
}
