//! Logs, Containers and Daemons of the host: `log://worker`, `docker://containers` and
//! `service://yi`, read with `_yi/read` only while a pane of the feed is on screen.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::json;
use yd_core::feed::{FeedEvent, FeedStatus, SourceCmd};
use yd_core::inbox::{Closed, FeedTx};
use yd_core::row::{Dot, Row, Value};
use yd_core::wire::frame::Refusal;
use yd_core::wire::request::READ;
use yd_panes::far::NOTE;
use yd_sources::docker;
use yd_sources::launchd::exit_words;
use yd_sources::logs::line_row;

use super::{Host, failed, paged};

/// Bytes of the worker's log asked for in one page.
pub const PAGE: u64 = 64 * 1024;
/// Pages one look reads; a log further behind than that is caught up on the next look.
const PAGES: usize = 16;
/// Bytes of an unfinished line held back; past it the line is taken as it stands.
const HELD: usize = 64 * 1024;
const LOG: &str = "log://worker";
/// What a pane says when no session is shown, to be followed by what it would read.
const NO_SESSION: &str = "no session is shown: open one to read";
const LOG_POLL: Duration = Duration::from_secs(2);
const DOCKER_POLL: Duration = Duration::from_secs(5);
const SERVICE_POLL: Duration = Duration::from_secs(10);

/// Waits for the next look: a `Seen` that turns the pane on, a `Refresh` while it is on, or the
/// poll running out while it is on. False once the app drops the channel.
fn wait(cmds: &Receiver<SourceCmd>, poll: Duration, seen: &mut bool) -> bool {
    let end = Instant::now().checked_add(poll);
    loop {
        let left = end.map_or(poll, |end| end.saturating_duration_since(Instant::now()));
        let got = if *seen {
            cmds.recv_timeout(left)
        } else {
            cmds.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match got {
            Ok(SourceCmd::Seen(on)) => {
                if on && !std::mem::replace(seen, on) {
                    return true;
                }
                *seen = on;
            }
            Ok(SourceCmd::Refresh) if *seen => return true,
            Err(RecvTimeoutError::Timeout) => return true,
            Err(RecvTimeoutError::Disconnected) => return false,
            Ok(_) => {}
        }
    }
}

fn notice(row: &str) -> bool {
    row.starts_with("[…")
}

/// A `[…]` row of the host's text as the sentence it says.
fn said(row: &str) -> &str {
    let row = row.strip_prefix("[…").unwrap_or(row);
    row.strip_suffix(']').unwrap_or(row).trim()
}

/// A feed a failed read left in error, made live again by the next good read. Only a `Reset` or
/// an `Upsert` does that, and a good read that changes nothing sends neither.
#[derive(Default)]
struct Recover(bool);

impl Recover {
    fn failed(&mut self, out: &FeedTx, why: &Refusal) -> Result<(), Closed> {
        self.0 = true;
        failed(out, &why.to_string())
    }

    fn good(&mut self, out: &FeedTx) -> Result<(), Closed> {
        match std::mem::take(&mut self.0) {
            true => out.send(FeedEvent::Status(FeedStatus::Live)),
            false => Ok(()),
        }
    }
}

/// The rows a list feed sent last, so only a reading that differs is sent again.
#[derive(Default)]
struct Sent(Option<Vec<Row>>, Recover);

impl Sent {
    /// `rows` and, when the host or this client left something out or had nothing, the one
    /// `far:note` row that says so. With no rows the note leads with "Nothing to show yet".
    fn publish(&mut self, out: &FeedTx, mut rows: Vec<Row>, said: &[&str]) -> Result<(), Closed> {
        if !said.is_empty() {
            let lead = if rows.is_empty() {
                "Nothing to show yet: "
            } else {
                ""
            };
            rows.push(Row::new(NOTE).text("say", format!("{lead}{}", said.join(" · "))));
        }
        self.1.good(out)?;
        if self.0.as_ref() != Some(&rows) {
            out.send(FeedEvent::Reset(rows.clone()))?;
            self.0 = Some(rows);
        }
        Ok(())
    }
}

/// The text of the host's answer split into its rows and the sentences of its `[…]` rows.
fn split(answer: &serde_json::Value) -> (Vec<&str>, Vec<&str>) {
    let text = answer.get("text").and_then(|t| t.as_str()).unwrap_or("");
    let (notices, rows): (Vec<&str>, Vec<&str>) = text.lines().partition(|line| notice(line));
    (rows, notices.into_iter().map(said).collect())
}

/// The host's containers as `docker` makes them, every five seconds while the pane is shown.
pub fn containers(host: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    let (mut seen, mut sent) = (false, Sent::default());
    while wait(&cmds, DOCKER_POLL, &mut seen) {
        let Some(session) = host.session() else {
            sent.publish(
                &out,
                Vec::new(),
                &[&format!("{NO_SESSION} the host's containers")],
            )?;
            continue;
        };
        match host.call(&session, READ, json!({"address": "docker://containers"})) {
            Ok(answer) => {
                let (lines, mut said) = split(&answer);
                let read = docker::read(lines.join("\n").as_bytes(), None);
                said.extend(read.note.iter().map(String::as_str));
                // A far client only reads: the buttons that act on a container are not drawn.
                let rows = read.rows.into_iter().map(|mut row| {
                    row.cells.remove("actions");
                    row
                });
                sent.publish(&out, rows.collect(), &said)?;
            }
            Err(why) => {
                sent.1.failed(&out, &why)?;
            }
        }
    }
    Ok(())
}

/// The host's Yi services from `launchctl list`: running, stopped, or failed with its exit.
pub fn daemons(host: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    let (mut seen, mut sent) = (false, Sent::default());
    while wait(&cmds, SERVICE_POLL, &mut seen) {
        let Some(session) = host.session() else {
            sent.publish(
                &out,
                Vec::new(),
                &[&format!("{NO_SESSION} the host's services")],
            )?;
            continue;
        };
        match host.call(&session, READ, json!({"address": "service://yi"})) {
            Ok(answer) => {
                let (lines, said) = split(&answer);
                sent.publish(&out, services(&lines), &said)?;
            }
            Err(why) => {
                sent.1.failed(&out, &why)?;
            }
        }
    }
    Ok(())
}

/// `launchctl list`'s own columns, `pid`, `status` and `label`, as the rows `launchd` makes.
fn services(lines: &[&str]) -> Vec<Row> {
    let row = |line: &&str| {
        let mut cols = line.splitn(3, '\t');
        let (pid, status, label) = (cols.next()?, cols.next()?, cols.next()?);
        let (pid, status) = (pid.parse::<u32>().ok(), status.parse::<i32>().ok()?);
        let state = match (pid, status) {
            (Some(_), _) => Dot::Run,
            (None, 0) => Dot::Stop,
            (None, _) => Dot::Fail,
        };
        let mut row = Row::new(label)
            .cell("state", Value::Dot(state))
            .text("name", label);
        row.dim = state == Dot::Stop;
        if let Some(pid) = pid {
            row = row.text("pid", pid.to_string());
        }
        Some(match exit_words(status).filter(|_| state == Dot::Fail) {
            Some(said) => row.text("last_line", said),
            None => row,
        })
    };
    let mut rows: Vec<Row> = lines.iter().filter_map(row).collect();
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    rows
}

/// The whole lines of `held` once `text` is added; the unfinished one stays held, unless it is
/// past [`HELD`], and is taken as it stands.
fn whole_lines(held: &mut String, text: &str) -> Vec<String> {
    held.push_str(text);
    let end = held.rfind('\n').map_or(0, |end| end.saturating_add(1));
    let done: String = held.drain(..end).collect();
    let mut lines: Vec<String> = done.lines().map(str::to_owned).collect();
    if held.len() > HELD {
        lines.push(std::mem::take(held));
    }
    lines
}

/// The size a first look's header names and the text under it: `log worker · <file> · <N> bytes`.
fn headed(text: &str) -> Option<(u64, &str)> {
    let (head, body) = text.split_once('\n').unwrap_or((text, ""));
    let size = head.rsplit(" · ").next()?.strip_suffix(" bytes")?;
    Some((size.parse().ok()?, body))
}

/// Where a reader stands in the host's log: the byte it has read to, and the unfinished line it
/// holds for its rest.
#[derive(Default)]
struct Follow {
    at: Option<u64>,
    held: String,
}

/// What one answer of the host's log gave: the lines it held, and whether to ask again at once.
struct Taken {
    lines: Vec<String>,
    more: bool,
}

impl Follow {
    /// The read to make next: the tail on the first look, then a page from where the last ended.
    fn ask(&self) -> serde_json::Value {
        match self.at {
            None => json!({"address": LOG}),
            Some(at) => json!({"address": LOG, "offset": at.saturating_add(1), "limit": PAGE}),
        }
    }

    /// Takes the host's `text` (its cut row already off) and the offset `next` it named. A log
    /// that restarted starts over from its new end, and says so. None when the answer is no log.
    fn take(&mut self, text: &str, next: Option<u64>) -> Option<Taken> {
        if self.at.is_some() && text.starts_with("[… log restarted") {
            self.at = None;
            self.held.clear();
            let said = format!(
                "[…] the host's log is shorter than it was ({}): reading it again from its new end",
                said(text)
            );
            return Some(Taken {
                lines: vec![said],
                more: true,
            });
        }
        let first = self.at.is_none();
        let mut lines = Vec::new();
        let body = if first {
            let (size, body) = headed(text)?;
            self.at = Some(size);
            let (cut, rest) = body.split_once('\n').unwrap_or((body, ""));
            if notice(cut) {
                lines.push(cut.to_owned());
            }
            if notice(cut) { rest } else { body }
        } else {
            text
        };
        lines.extend(whole_lines(&mut self.held, body));
        let more = next.is_some();
        match (next, first) {
            (Some(next), _) => self.at = Some(next.saturating_sub(1)),
            (None, false) => self.at = self.at.map(|at| at.saturating_add(text.len() as u64)),
            (None, true) => {}
        }
        Some(Taken { lines, more })
    }
}

/// The worker's log, a line a row: its last 64 KiB on the first look, then each page from where
/// the last ended, whole lines only. A log that shrinks is read again from its new end.
pub fn logs(host: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    let clock = yd_sources::server::clock();
    let (mut seen, mut reset, mut seq) = (false, true, 0_u64);
    let (mut follow, mut told, mut waiting) = (Follow::default(), None::<String>, false);
    let mut recover = Recover::default();
    while wait(&cmds, LOG_POLL, &mut seen) {
        let mut lines: Vec<String> = Vec::new();
        match host.session() {
            None if !waiting => {
                waiting = true;
                lines.push(format!("[…] {NO_SESSION} the host's worker log"));
            }
            None => continue,
            Some(session) => {
                waiting = false;
                for _ in 0..PAGES {
                    let answer = match host.call(&session, READ, follow.ask()) {
                        Ok(answer) => answer,
                        Err(Refusal::Server { message, .. }) => {
                            if told.replace(message.clone()).as_ref() != Some(&message) {
                                lines.push(format!("[…] the worker log cannot be read: {message}"));
                            }
                            break;
                        }
                        Err(why) => {
                            recover.failed(&out, &why)?;
                            break;
                        }
                    };
                    told = None;
                    recover.good(&out)?;
                    let (text, next) = paged(&answer);
                    let Some(taken) = follow.take(text, next) else {
                        let why = "the host's log answered in a form this client does not read";
                        out.send(FeedEvent::Status(FeedStatus::Error(why.to_owned())))?;
                        break;
                    };
                    lines.extend(taken.lines);
                    if !taken.more {
                        break;
                    }
                }
            }
        }
        let now = clock();
        let rows: Vec<Row> = lines
            .iter()
            .filter_map(|line| {
                seq = seq.saturating_add(1);
                line_row(host.name(), line, now, seq)
            })
            .collect();
        if std::mem::replace(&mut reset, waiting) {
            out.send(FeedEvent::Reset(rows))?;
        } else {
            rows.into_iter()
                .try_for_each(|row| out.send(FeedEvent::Upsert(row)))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
