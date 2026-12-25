//! What a paused program shows: its threads, the frames of one, that frame's variables and watches.

use std::mem;
use std::time::Instant;

use serde_json::{Value, json};
use yi_types::dap::{self, body};
use yi_types::debug::{DebugFrame, DebugRole, DebugStatus, DebugThread, DebugWatch, PAGE};

use super::{Asks, Debugger, Pending, clip};

impl Debugger {
    pub(super) fn watch(&mut self, expression: &str, n: Option<u64>) {
        if expression.is_empty() {
            return self.wrong("a watch needs an expression");
        }
        let watch = DebugWatch {
            n: n.unwrap_or_else(|| self.next_watch.saturating_add(1)),
            expression: clip(expression),
            ..DebugWatch::default()
        };
        self.next_watch = self.next_watch.max(watch.n);
        let n = watch.n;
        let watches = &mut self.change().watches;
        match watches.iter_mut().find(|held| held.n == n) {
            Some(held) => *held = watch,
            None => watches.push(watch),
        }
        if self.state.status == DebugStatus::Paused {
            self.evaluate(expression, "watch", Pending::Watch(n));
        }
    }

    fn evaluate(&mut self, expression: &str, context: &str, what: Pending) {
        let frame = self.frame_ids.get(self.state.frame);
        let mut args = json!({"expression": expression, "context": context});
        if let Some(frame) = frame.filter(|_| self.state.status == DebugStatus::Paused) {
            args["frameId"] = json!(frame);
        }
        self.send(self.focus, "evaluate", args, what);
    }

    pub(super) fn eval(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        self.say(DebugRole::Input, text);
        if self.sessions.is_empty() {
            return self.wrong("no program is being debugged");
        }
        self.evaluate(text, "repl", Pending::Eval);
    }

    pub(super) fn thread_shown(&self) -> Option<u64> {
        let (conn, thread) = self.state.thread.as_deref()?.split_once('.')?;
        (conn.parse() == Ok(self.focus)).then(|| thread.parse().ok())?
    }

    pub(super) fn show_thread(&mut self, id: &str) {
        let at = id.split_once('.').and_then(|(conn, thread)| {
            Some((conn.parse::<u32>().ok()?, thread.parse::<u64>().ok()?))
        });
        let held = |conn: &u32| self.sessions.get(conn).is_some_and(|s| s.paused.is_some());
        match at.filter(|(conn, _)| held(conn)) {
            Some((conn, thread)) => {
                self.focus = conn;
                self.variables.forget();
                self.stack_of(thread);
            }
            None => self.wrong("that thread is not paused"),
        }
    }

    pub(super) fn show_frame(&mut self, n: usize) {
        let Some(frame) = self.frame_ids.get(n).copied() else {
            return self.wrong("there is no such frame");
        };
        self.change().frame = n;
        self.variables.forget();
        self.shown = self.shown.wrapping_add(1);
        self.send(
            self.focus,
            "scopes",
            json!({"frameId": frame}),
            Pending::Scopes(n),
        );
    }

    pub(super) fn more_frames(&mut self) {
        let (Some(thread), Some(_)) = (self.thread_shown(), self.state.frames_total) else {
            return;
        };
        let args = json!({"threadId": thread, "startFrame": self.frame_ids.len(), "levels": PAGE});
        self.send(self.focus, "stackTrace", args, Pending::MoreFrames);
    }

    pub(super) fn paused(&mut self, conn: u32, stopped: &dap::Stopped) {
        let hit: Vec<(String, u64)> = (stopped.hit_breakpoint_ids.iter())
            .filter_map(|id| self.bound.get(&(conn, *id)).cloned())
            .collect();
        for (path, sent) in hit {
            if let Some(mark) = self.mark_sent(&path, sent) {
                mark.hits = mark.hits.saturating_add(1);
            }
        }
        let elsewhere = conn != self.focus
            && (self.sessions.get(&self.focus)).is_some_and(|session| session.paused.is_some());
        if let Some(session) = self.sessions.get_mut(&conn) {
            session.paused = Some(stopped.thread_id.unwrap_or_default());
        }
        if !elsewhere {
            self.focus = conn;
            self.stopped_at = Some(Instant::now());
            let why = (stopped.description.as_deref())
                .filter(|_| stopped.reason == "exception")
                .unwrap_or(&stopped.reason);
            let state = self.change();
            (state.status, state.reason) = (DebugStatus::Paused, clip(why));
        }
        self.send(
            conn,
            "threads",
            json!({}),
            Pending::Threads(stopped.thread_id),
        );
    }

    pub(super) fn threads_of(&mut self, conn: u32, want: Option<u64>, reply: &Value) {
        let mut threads = body::<dap::Threads>(reply).threads;
        let Some(session) = self.sessions.get_mut(&conn) else {
            return;
        };
        let thread = want.or_else(|| threads.first().map(|thread| thread.id));
        // Incident: `lldb-dap` names a stop's new thread before its `threads` answer lists it.
        if let Some(id) = want.filter(|id| threads.iter().all(|thread| thread.id != *id)) {
            let name = format!("thread {id}");
            threads.push(dap::Thread { id, name });
        }
        session.threads = threads;
        let paused = session.paused.is_some();
        self.threads();
        if let Some(thread) = thread.filter(|_| paused && conn == self.focus) {
            self.stack_of(thread);
        }
    }

    /// Lists every connection's threads.
    pub(super) fn threads(&mut self) {
        let listed = self.sessions.iter().flat_map(|(conn, session)| {
            session.threads.iter().map(move |thread| DebugThread {
                id: format!("{conn}.{}", thread.id),
                name: clip(&thread.name),
                paused: session.paused.is_some(),
            })
        });
        let listed = listed.collect();
        self.change().threads = listed;
    }

    pub(super) fn stack_of(&mut self, thread: u64) {
        let id = format!("{}.{thread}", self.focus);
        let state = self.change();
        state.thread = Some(id);
        state.status = DebugStatus::Paused;
        let args = json!({"threadId": thread, "startFrame": 0, "levels": PAGE});
        self.send(self.focus, "stackTrace", args, Pending::Stack(thread));
    }

    /// A thread with no stack to read has ended: it leaves the list, and the next one is shown.
    pub(super) fn no_stack(&mut self, conn: u32, thread: u64, why: &str) {
        if conn != self.focus || self.thread_shown() != Some(thread) {
            return;
        }
        let session = self.sessions.get_mut(&conn);
        let Some(session) = session.filter(|session| session.paused.is_some()) else {
            return;
        };
        session.threads.retain(|held| held.id != thread);
        let next = session.threads.first().map(|held| held.id);
        self.wrong(why);
        match next {
            Some(next) => self.stack_of(next),
            None => self.stack(conn, thread, &Value::Null),
        }
        self.threads();
    }

    pub(super) fn stack(&mut self, conn: u32, thread: u64, reply: &Value) {
        if conn != self.focus || self.thread_shown() != Some(thread) {
            return;
        }
        let was = self.state.frames.first().map(|frame| frame.name.clone());
        self.frame_ids.clear();
        let state = self.change();
        state.frames.clear();
        (state.frame, state.frames_total) = (0, None);
        self.frames(reply);
        if self.state.frames.first().map(|frame| &frame.name) != was.as_ref() {
            self.variables.forget();
        }
        self.shown = self.shown.wrapping_add(1);
        match self.frame_ids.first().copied() {
            Some(frame) => self.send(
                conn,
                "scopes",
                json!({"frameId": frame}),
                Pending::Scopes(0),
            ),
            None => self.scopes(&Value::Null),
        }
    }

    pub(super) fn frames(&mut self, reply: &Value) {
        let got: dap::Stack = body(reply);
        let more = got.stack_frames.len() >= PAGE;
        self.frame_ids
            .extend(got.stack_frames.iter().map(|frame| frame.id));
        let held = u64::try_from(self.frame_ids.len()).unwrap_or(u64::MAX);
        // An adapter that does not count them has at least one more after a full page.
        let total = got.total_frames.or(more.then(|| held.saturating_add(1)));
        let any = !got.stack_frames.is_empty();
        let frames: Vec<DebugFrame> = (got.stack_frames.into_iter())
            .map(|frame| {
                let path = frame.source.as_ref().and_then(dap::Source::file);
                let shown = |path: &String| self.marks.as_shown(path, frame.line);
                DebugFrame {
                    name: clip(&frame.name),
                    line: path.as_ref().map_or(frame.line, shown),
                    path,
                }
            })
            .collect();
        let state = self.change();
        state.frames_total = total.filter(|total| *total > held && any);
        state.frames.extend(frames);
    }

    /// The locals and arguments; an adapter that hints neither gives its first scope.
    pub(super) fn scopes(&mut self, reply: &Value) {
        let got: dap::Scopes = body(reply);
        let hinted = |scope: &&dap::Scope| {
            matches!(
                scope.presentation_hint.as_deref(),
                Some("locals" | "arguments")
            )
        };
        let of = |scope: &dap::Scope| scope.variables_reference;
        let mut wanted: Vec<u64> = got.scopes.iter().filter(hinted).map(of).collect();
        if wanted.is_empty() {
            wanted.extend(got.scopes.first().map(of));
        }
        self.variables.begin(wanted.len());
        for reference in &wanted {
            let args = json!({"variablesReference": reference});
            self.send(
                self.focus,
                "variables",
                args,
                Pending::Variables(self.shown, Asks::Scope),
            );
        }
        if wanted.is_empty() {
            self.settled();
        }
    }

    pub(super) fn arrived(&mut self, asks: Asks, reply: Result<Value, String>) {
        let got = match reply {
            Ok(reply) => body::<dap::Variables>(&reply).variables,
            Err(why) => {
                self.wrong(&why);
                Vec::new()
            }
        };
        let scope = asks == Asks::Scope;
        let next = self.variables.take(&asks, got);
        for (asks, args) in next {
            self.send(
                self.focus,
                "variables",
                args,
                Pending::Variables(self.shown, asks),
            );
        }
        self.list();
        if scope && self.variables.gathered() {
            self.settled();
        }
    }

    /// Every variable of this stop is in: the watches are read again.
    fn settled(&mut self) {
        self.list();
        for watch in self.state.watches.clone() {
            self.evaluate(&watch.expression, "watch", Pending::Watch(watch.n));
        }
    }

    pub(super) fn watched(&mut self, n: u64, reply: Result<Value, String>) {
        let (value, kind) = match reply {
            Ok(reply) => {
                let got: dap::Evaluated = body(&reply);
                (got.result, got.kind.unwrap_or_default())
            }
            Err(why) => (why, String::new()),
        };
        let watch = self.change().watches.iter_mut().find(|watch| watch.n == n);
        if let Some(watch) = watch {
            let was = mem::replace(&mut watch.value, clip(&value));
            watch.kind = clip(&kind);
            watch.was = (!was.is_empty() && was != watch.value).then_some(was);
        }
    }
}
