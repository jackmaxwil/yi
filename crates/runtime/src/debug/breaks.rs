//! The project's breakpoints as the running program has them: what is sent, what the adapter
//! bound, and where a mark went when its file was edited since.

use std::collections::BTreeSet;
use std::mem;

use serde_json::{Value, json};
use yi_types::dap::{self, body};
use yi_types::debug::Breakpoint;

use super::session::{Debugger, Goal, Pending, clip};

impl Debugger {
    pub(super) fn marked(&mut self, kept: Result<(), String>) {
        if let Err(why) = kept {
            self.wrong(&why);
        }
        self.look_at_marks();
    }

    /// Reads the project's breakpoints and sends the adapter each file whose set changed. A mark
    /// that only moved with its text stays where the running program has it.
    pub(super) fn look_at_marks(&mut self) {
        self.marks_seen = self.marks.stamp();
        let mut now = match self.marks.load() {
            Ok(now) => now,
            Err(why) => return self.wrong(&why),
        };
        if let Some(Goal::Launch(_, Some((path, line)))) = &self.goal {
            let (path, line) = (self.marks.whole(path), *line);
            if self.state.status.live() && !now.iter().any(|m| m.path == path && m.line == line) {
                now.push(Breakpoint {
                    path,
                    line,
                    ..Breakpoint::default()
                });
            }
        }
        let was = mem::take(&mut self.change().breakpoints);
        let paths: BTreeSet<String> = was.iter().chain(&now).map(|m| m.path.clone()).collect();
        let mut changed = Vec::new();
        for path in paths {
            let here = |marks: &[Breakpoint]| -> Vec<Breakpoint> {
                marks.iter().filter(|m| m.path == path).cloned().collect()
            };
            let (old, new) = (here(&was), here(&now));
            let same = |a: &Breakpoint, b: &Breakpoint| {
                (&a.condition, &a.log, a.off) == (&b.condition, &b.log, b.off)
            };
            let moved = old.len() == new.len() && old.iter().zip(&new).all(|(a, b)| same(a, b));
            for mark in now.iter_mut().filter(|m| m.path == path) {
                let at = new.iter().position(|m| m.line == mark.line);
                let before = match moved {
                    true => at.and_then(|at| old.get(at)),
                    false => old.iter().find(|m| m.line == mark.line),
                };
                let Some(before) = before else { continue };
                (mark.hits, mark.unbound) = (before.hits, before.unbound.clone());
                if let Some(line) = self.sent.remove(&(path.clone(), before.line)) {
                    self.sent.insert((path.clone(), mark.line), line);
                }
            }
            if !moved {
                changed.push(path);
            }
        }
        self.state.breakpoints = now;
        let ready: Vec<u32> = (self.sessions.iter())
            .filter(|(_, session)| session.configured)
            .map(|(conn, _)| *conn)
            .collect();
        for conn in ready {
            for path in &changed {
                self.set_breakpoints(conn, path);
            }
        }
    }

    pub(super) fn set_breakpoints(&mut self, conn: u32, path: &str) {
        let marks: Vec<Breakpoint> = (self.state.breakpoints.iter())
            .filter(|mark| mark.path == path && !mark.off)
            .cloned()
            .collect();
        let can = self.sessions.get(&conn);
        let logs = can.is_some_and(|session| session.can.supports_log_points);
        if !logs && marks.iter().any(|mark| mark.log.is_some()) {
            self.wrong("this debugger has no log points; the program stops at them instead");
        }
        let mut lines = Vec::new();
        for mark in &marks {
            let key = (path.to_owned(), mark.line);
            let at = (self.sent.entry(key)).or_insert_with(|| self.marks.on_disk(path, mark.line));
            let mut line = json!({"line": *at});
            for (key, value) in [("condition", &mark.condition), ("logMessage", &mark.log)] {
                if let Some(value) = value {
                    line[key] = json!(value);
                }
            }
            lines.push(line);
        }
        let args = json!({"source": {"path": path}, "breakpoints": lines});
        self.send(
            conn,
            "setBreakpoints",
            args,
            Pending::Breakpoints(path.to_owned()),
        );
    }

    /// The adapter's answer names each breakpoint sent, in order.
    pub(super) fn verified(&mut self, conn: u32, path: &str, reply: &Value) {
        let got: dap::Breakpoints = body(reply);
        self.bound
            .retain(|(at, _), (file, _)| *at != conn || file != path);
        let lines: Vec<u64> = (self.state.breakpoints.iter())
            .filter(|mark| mark.path == path && !mark.off)
            .map(|mark| mark.line)
            .collect();
        for (line, set) in lines.into_iter().zip(got.breakpoints) {
            let sent = self
                .sent
                .get(&(path.to_owned(), line))
                .copied()
                .unwrap_or(line);
            if let Some(id) = set.id {
                self.bound.insert((conn, id), (path.to_owned(), sent));
            }
            self.bind(path, sent, &set);
        }
    }

    pub(super) fn bind(&mut self, path: &str, sent: u64, set: &dap::Breakpoint) {
        let unbound = (!set.verified).then(|| {
            let why = set
                .message
                .as_deref()
                .filter(|why| !why.contains("provisional"));
            clip(why.unwrap_or("the program has not loaded this line"))
        });
        if let Some(mark) = self.mark_sent(path, sent) {
            mark.unbound = unbound;
        }
    }

    pub(super) fn mark_sent(&mut self, path: &str, sent: u64) -> Option<&mut Breakpoint> {
        let line = (self.sent.iter())
            .find(|((file, _), at)| file == path && **at == sent)
            .map(|((_, line), _)| *line)?;
        let marks = &mut self.change().breakpoints;
        marks.iter_mut().find(|m| m.path == path && m.line == line)
    }
}
