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

/// The rows a list feed sent last, so only a reading that differs is sent again.
#[derive(Default)]
struct Sent(Option<Vec<Row>>);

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
            continue;
        };
        match host.call(&session, READ, json!({"address": "docker://containers"})) {
            Ok(answer) => {
                let (lines, mut said) = split(&answer);
                let read = docker::read(lines.join("\n").as_bytes(), None);
                said.extend(read.note.iter().map(String::as_str));
                sent.publish(&out, read.rows, &said)?;
            }
            Err(why) => failed(&out, &why)?,
        }
    }
    Ok(())
}

/// The host's Yi services from `launchctl list`: running, stopped, or failed with its exit.
pub fn daemons(host: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    let (mut seen, mut sent) = (false, Sent::default());
    while wait(&cmds, SERVICE_POLL, &mut seen) {
        let Some(session) = host.session() else {
            continue;
        };
        match host.call(&session, READ, json!({"address": "service://yi"})) {
            Ok(answer) => {
                let (lines, said) = split(&answer);
                sent.publish(&out, services(&lines), &said)?;
            }
            Err(why) => failed(&out, &why)?,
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

/// The worker's log, a line a row, as `logs` makes them: the last 64 KiB on the first look, then
/// each page from where the last one ended, kept to whole lines.
// ponytail: a log that shrank is not noticed (the worker only appends); size it again if one does.
pub fn logs(host: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    let clock = yd_sources::server::clock();
    let (mut seen, mut first, mut seq) = (false, true, 0_u64);
    let (mut at, mut held, mut told) = (None::<u64>, String::new(), None::<String>);
    while wait(&cmds, LOG_POLL, &mut seen) {
        let Some(session) = host.session() else {
            continue;
        };
        let mut lines: Vec<String> = Vec::new();
        for _ in 0..PAGES {
            let asked = match at {
                None => json!({"address": LOG}),
                Some(at) => json!({"address": LOG, "offset": at.saturating_add(1), "limit": PAGE}),
            };
            let answer = match host.call(&session, READ, asked) {
                Ok(answer) => answer,
                Err(Refusal::Server { message, .. }) => {
                    if told.replace(message.clone()).as_ref() != Some(&message) {
                        lines.push(format!("[…] the worker log cannot be read: {message}"));
                    }
                    break;
                }
                Err(why) => {
                    failed(&out, &why)?;
                    break;
                }
            };
            told = None;
            let (text, next) = paged(&answer);
            let looked = at.is_some();
            let body = match at {
                Some(_) => text,
                None => {
                    let Some((size, body)) = headed(text) else {
                        let why = "the host's log answered in a form this client does not read";
                        out.send(FeedEvent::Status(FeedStatus::Error(why.to_owned())))?;
                        break;
                    };
                    at = Some(size);
                    let (cut, rest) = body.split_once('\n').unwrap_or((body, ""));
                    if notice(cut) {
                        lines.push(cut.to_owned());
                    }
                    if notice(cut) { rest } else { body }
                }
            };
            lines.extend(whole_lines(&mut held, body));
            match next {
                Some(next) => at = Some(next.saturating_sub(1)),
                None => {
                    if looked {
                        at = at.map(|at| at.saturating_add(text.len() as u64));
                    }
                    break;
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
        if std::mem::replace(&mut first, false) {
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
