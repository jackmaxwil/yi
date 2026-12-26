//! The project's breakpoints as the running program has them. A line is known three ways: in the
//! text it was set in, in the text this run was launched from, and in the text the apps show.

use std::collections::BTreeSet;
use std::mem;
use std::sync::Arc;

use serde_json::{Value, json};
use yi_types::dap::{self, body};
use yi_types::debug::Breakpoint;

use super::marks::{same, saved, written_since};
use super::session::{Debugger, Goal, Once, Pending, clip};

/// Why a breakpoint is not set, when the text says so before any debugger does.
const GONE: &str = "its line is not found in this file as it is now";
const NEWER: &str = "its file may be newer than the program; build or start it again";

#[derive(Debug, Clone)]
pub(super) struct Mark {
    /// Its own number, the same each time the set is read.
    n: u64,
    /// As it is kept, its line counted in `text`; its hits and why it is not set are this run's.
    pub(super) kept: Breakpoint,
    text: Option<Arc<str>>,
    /// The adapter's number for it on each connection.
    pub(super) ids: Vec<(u32, u64)>,
    /// The launched text's line the adapter bound it to, when it has.
    at: Option<u64>,
    shown: u64,
}

impl Debugger {
    pub(super) fn set_mark(&mut self, mark: Breakpoint) {
        let path = self.marks.whole(&mark.path);
        self.texts.look(&self.place.home);
        let text = self.texts.now(&self.place.home, &path);
        let line = mark.line.max(1);
        let gone = self.taken(&path, line);
        let kept = Breakpoint { path, line, ..mark };
        let done = self.marks.put(&gone, Some((kept, text)));
        self.marked(done);
    }

    pub(super) fn clear_mark(&mut self, path: &str, line: u64) {
        let gone = self.taken(&self.marks.whole(path), line);
        let done = self.marks.put(&gone, None);
        self.marked(done);
    }

    /// The breakpoints shown on `line`, which go; the one of this run goes here, as it is not kept.
    fn taken(&mut self, path: &str, line: u64) -> Vec<Breakpoint> {
        let held = self.held.iter();
        let gone: Vec<Breakpoint> = held
            .filter(|mark| mark.kept.path == path && mark.shown == line)
            .map(|mark| mark.kept.clone())
            .collect();
        if let Some(Goal::Launch(_, once)) = &mut self.goal {
            once.take_if(|once| gone.iter().any(|gone| same(gone, &once.0)));
        }
        gone
    }

    fn marked(&mut self, done: Result<(), String>) {
        if let Err(why) = done {
            self.wrong(&why);
        }
        self.look_at_marks();
    }

    /// The breakpoint of one run, on the line `line` of the saved file, which is what runs.
    pub(super) fn once(&self, (path, line): (String, u64)) -> Once {
        let path = self.marks.whole(&path);
        let text = saved(&path);
        let mark = Breakpoint {
            path,
            line,
            ..Breakpoint::default()
        };
        Box::new((mark, text))
    }

    /// Reads the project's breakpoints and sends the adapter each file whose set changed.
    pub(super) fn look_at_marks(&mut self) {
        self.marks_seen = self.marks.stamp();
        self.texts.look(&self.place.home);
        let stored = match self.marks.load() {
            Ok(stored) => stored,
            Err(why) => return self.wrong(&why),
        };
        let texts = stored.texts;
        let text = |mark: &Breakpoint| {
            let text = texts.get(mark.text.as_ref()?)?;
            Some(Arc::from(text.as_str()))
        };
        let now = stored.breakpoints.into_iter();
        let mut now: Vec<_> = now.map(|mark| (text(&mark), mark)).collect();
        if let Some(Goal::Launch(_, Some(once))) = &self.goal
            && self.state.status.live()
        {
            let (mark, text) = &**once;
            now.push((text.clone(), mark.clone()));
        }
        let was = mem::take(&mut self.held);
        for (text, mark) in now {
            // A breakpoint set since moved this one's line into the text of its own.
            let mut there = |held: &Mark| match (&held.text, &text) {
                (Some(was), Some(now)) if held.kept.path == mark.path => {
                    let line = held.kept.line;
                    self.maps.moved(&mark.path, was, now, line) == (mark.line, true)
                }
                _ => same(&held.kept, &mark),
            };
            let mut held = match was.iter().find(|held| there(held)) {
                Some(held) => held.clone(),
                None => {
                    self.next_mark = self.next_mark.saturating_add(1);
                    Mark {
                        n: self.next_mark,
                        kept: Breakpoint::default(),
                        text: None,
                        ids: Vec::new(),
                        at: None,
                        shown: mark.line,
                    }
                }
            };
            let run = mem::take(&mut held.kept);
            held.kept = Breakpoint {
                hits: run.hits,
                unbound: run.unbound,
                ..mark
            };
            held.text = text;
            self.held.push(held);
        }
        let sent = |held: &[Mark], path: &str| -> Vec<(u64, [Option<String>; 2])> {
            let held = held.iter().filter(|m| m.kept.path == path && !m.kept.off);
            held.map(|m| (m.n, [m.kept.condition.clone(), m.kept.log.clone()]))
                .collect()
        };
        let paths: BTreeSet<&String> = (was.iter().chain(&self.held))
            .map(|mark| &mark.kept.path)
            .collect();
        let changed = paths.into_iter();
        let changed = changed.filter(|path| sent(&was, path) != sent(&self.held, path));
        let changed: Vec<String> = changed.cloned().collect();
        self.show_lines();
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

    /// Shows each breakpoint and each frame on the line where what it stands on is now.
    pub(super) fn show_lines(&mut self) {
        let mut held = mem::take(&mut self.held);
        let mut shown: Vec<Breakpoint> = Vec::new();
        for mark in &mut held {
            let (path, line) = (&mark.kept.path, mark.kept.line);
            let (now, found) = match (self.texts.now(&self.place.home, path), &mark.text) {
                (Some(now), Some(was)) => self.maps.moved(path, was, &now, line),
                _ => (line, true),
            };
            let at = mark.at.and_then(|at| self.shown_line(path, at).ok());
            mark.shown = at.unwrap_or(now);
            let there = |one: &Breakpoint| (&one.path, one.line) == (path, mark.shown);
            if !shown.iter().any(there) {
                let run = mark.kept.unbound.clone().filter(|_| self.live());
                shown.push(Breakpoint {
                    line: mark.shown,
                    text: None,
                    unbound: if found { run } else { Some(GONE.to_owned()) },
                    ..mark.kept.clone()
                });
            }
        }
        self.held = held;
        let mut frames = self.state.frames.clone();
        for (frame, (_, ran)) in frames.iter_mut().zip(self.frame_ids.clone()) {
            let line = (frame.path.as_ref()).map_or(Ok(ran), |path| self.shown_line(path, ran));
            frame.line = line.unwrap_or_default();
            frame.unbound = line.err().map(str::to_owned);
        }
        if (&frames, &shown) != (&self.state.frames, &self.state.breakpoints) {
            let state = self.change();
            (state.frames, state.breakpoints) = (frames, shown);
        }
    }

    /// Whether the file may say more than the program was made from, so no line of it is known.
    fn newer(&self, path: &str) -> bool {
        let plan = self.plan.as_ref();
        plan.is_some_and(|plan| written_since(path, plan.made))
    }

    /// The text this run was launched from. A file nobody had marked is read when it is first met,
    /// and nobody can say what a newer one had in it.
    pub(super) fn launched(&mut self, path: &str) -> Option<Arc<str>> {
        if let Some(text) = self.launched.get(path) {
            return text.clone();
        }
        let text = saved(path).filter(|_| !self.newer(path));
        self.launched.insert(path.to_owned(), text.clone());
        text
    }

    /// The line of what runs that `mark` is on, or why there is none.
    fn runs_at(&mut self, mark: &Mark) -> Result<u64, &'static str> {
        let (path, line) = (&mark.kept.path, mark.kept.line);
        match (self.launched(path), &mark.text) {
            (Some(ran), Some(was)) => match self.maps.moved(path, was, &ran, line) {
                (line, true) => Ok(line),
                _ => Err(NEWER),
            },
            (None, _) if self.newer(path) => Err(NEWER),
            _ => Ok(line),
        }
    }

    /// Where the program's line `ran` is in what the file says now, or why nobody can say.
    fn shown_line(&mut self, path: &str, ran: u64) -> Result<u64, &'static str> {
        let now = self.texts.now(&self.place.home, path);
        match (self.launched(path), now) {
            (Some(was), Some(now)) => match self.maps.moved(path, &was, &now, ran) {
                (line, true) => Ok(line),
                _ => Err(GONE),
            },
            (None, _) if self.newer(path) => Err(NEWER),
            _ => Ok(ran),
        }
    }

    pub(super) fn set_breakpoints(&mut self, conn: u32, path: &str) {
        let mut held = mem::take(&mut self.held);
        let mut marks: Vec<(u64, Mark)> = Vec::new();
        for mark in (held.iter_mut()).filter(|mark| mark.kept.path == path && !mark.kept.off) {
            match self.runs_at(mark) {
                Ok(line) => marks.push((line, mark.clone())),
                Err(why) => mark.kept.unbound = Some(why.to_owned()),
            }
        }
        self.held = held;
        self.show_lines();
        let can = self.sessions.get(&conn);
        let logs = can.is_some_and(|session| session.can.supports_log_points);
        if !logs && marks.iter().any(|(_, mark)| mark.kept.log.is_some()) {
            self.wrong("this debugger has no log points; the program stops at them instead");
        }
        let lines = marks.iter().map(|(line, mark)| {
            let mut line = json!({"line": line});
            for (key, value) in [
                ("condition", &mark.kept.condition),
                ("logMessage", &mark.kept.log),
            ] {
                if let Some(value) = value {
                    line[key] = json!(value);
                }
            }
            line
        });
        let lines: Vec<Value> = lines.collect();
        let args = json!({"source": {"path": path}, "breakpoints": lines});
        let sent = marks.iter().map(|(_, mark)| mark.n).collect();
        self.send(conn, "setBreakpoints", args, Pending::Breakpoints(sent));
    }

    /// The adapter's answer names each breakpoint sent, in order.
    pub(super) fn verified(&mut self, conn: u32, sent: &[u64], reply: &Value) {
        let got: dap::Breakpoints = body(reply);
        for (n, set) in sent.iter().zip(got.breakpoints) {
            if let Some(mark) = self.held.iter_mut().find(|mark| mark.n == *n) {
                mark.ids.retain(|(at, _)| *at != conn);
                mark.ids.extend(set.id.map(|id| (conn, id)));
                mark.bind(&set);
            }
        }
        self.show_lines();
    }

    pub(super) fn bound(&mut self, conn: u32, set: &dap::Breakpoint) {
        let held = self.held.iter_mut();
        for mark in held.filter(|mark| set.id.is_some_and(|id| mark.ids.contains(&(conn, id)))) {
            mark.bind(set);
        }
        self.show_lines();
    }
}

impl Mark {
    fn bind(&mut self, set: &dap::Breakpoint) {
        let why = set.message.as_deref();
        let why = why.filter(|why| !why.contains("provisional"));
        let why = why.unwrap_or("the program has not loaded this line");
        self.kept.unbound = (!set.verified).then(|| clip(why));
        if set.verified {
            self.at = set.line;
        }
    }
}
