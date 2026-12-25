//! What a paused program shows: its threads, the frames of one, that frame's variables and watches.

use std::mem;
use std::time::Instant;

use serde_json::{Value, json};
use yi_types::dap::{self, body};
use yi_types::debug::{
    DebugFrame, DebugRole, DebugState, DebugStatus, DebugThread, DebugWatch, PAGE,
};

use super::{Asks, Debugger, Pending, clip};

impl Debugger {
    pub(super) fn watch(&mut self, expression: &str, n: Option<u64>) {
        let expression = self.variables.evaluates(expression).to_owned();
        if expression.is_empty() {
            return self.wrong("a watch needs an expression");
        }
        let watch = DebugWatch {
            n: n.unwrap_or_else(|| self.next_watch.saturating_add(1)),
            expression: clip(&expression),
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
            self.evaluate(&expression, "watch", Pending::Watch(n));
        }
    }

    fn evaluate(&mut self, expression: &str, context: &str, what: Pending) {
        let frame = self.frame_ids.get(self.state.frame);
        let mut args = json!({"expression": expression, "context": context});
        if let Some((frame, _)) = frame.filter(|_| self.state.status == DebugStatus::Paused) {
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
                self.stack_of(thread);
            }
            None => self.wrong("that thread is not paused"),
        }
    }

    pub(super) fn show_frame(&mut self, n: usize) {
        if n >= self.frame_ids.len() {
            return self.wrong("there is no such frame");
        }
        self.change().frame = n;
        self.elsewhere();
        self.read_frame();
    }

    /// Another frame is shown: what this one's variables and watches were is not theirs before.
    fn elsewhere(&mut self) {
        self.variables.forget();
        for watch in &mut self.state.watches {
            watch.value.clear();
        }
    }

    /// Asks for the shown frame's variables, and with them for the watches.
    pub(super) fn read_frame(&mut self) {
        let paused = self.state.status == DebugStatus::Paused;
        let frame = self.frame_ids.get(self.state.frame).filter(|_| paused);
        if let Some((frame, _)) = frame.copied() {
            self.shown = self.shown.wrapping_add(1);
            self.change().loading = true;
            let args = json!({"frameId": frame});
            self.send(self.focus, "scopes", args, Pending::Scopes(self.shown));
        }
    }

    pub(super) fn more_frames(&mut self) {
        let (Some(thread), Some(_)) = (self.thread_shown(), self.state.frames_total) else {
            return;
        };
        let args = json!({"threadId": thread, "startFrame": self.frame_ids.len(), "levels": PAGE});
        self.send(self.focus, "stackTrace", args, Pending::MoreFrames);
    }

    pub(super) fn paused(&mut self, conn: u32, stopped: &dap::Stopped) {
        for mark in &mut self.held {
            let hit =
                |(at, id): &(u32, u64)| *at == conn && stopped.hit_breakpoint_ids.contains(id);
            if mark.ids.iter().any(hit) {
                mark.kept.hits = mark.kept.hits.saturating_add(1);
            }
        }
        self.show_lines();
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

    pub(super) fn resume(&mut self, command: &'static str) {
        let thread = self.thread_shown();
        let reason = self.state.reason.clone();
        let session = self.sessions.get_mut(&self.focus);
        let paused = session.filter(|session| session.paused.is_some());
        let (Some(session), Some(thread)) = (paused, thread) else {
            return self.wrong("the program is not paused");
        };
        session.paused = None;
        let stood = dap::Stopped {
            reason,
            thread_id: Some(thread),
            ..dap::Stopped::default()
        };
        let args = json!({"threadId": thread});
        self.send(self.focus, command, args, Pending::Resume(stood));
        self.runs_on(self.focus);
    }

    /// A connection's program runs: another that is still paused is shown, else none is.
    pub(super) fn runs_on(&mut self, conn: u32) {
        self.threads();
        if conn != self.focus {
            return;
        }
        let paused = self
            .sessions
            .iter()
            .find_map(|(conn, s)| Some((*conn, s.paused?)));
        if let Some((conn, thread)) = paused {
            self.focus = conn;
            return self.stack_of(thread);
        }
        self.shown = self.shown.wrapping_add(1);
        let state = self.change();
        if state.status.live() {
            state.status = DebugStatus::Running;
            state.reason.clear();
        }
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
        if let Some(thread) = thread.filter(|_| paused && conn == self.focus) {
            self.stack_of(thread);
        }
        self.threads();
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
        let listed: Vec<DebugThread> = listed.collect();
        self.change().threads = listed;
    }

    pub(super) fn stack_of(&mut self, thread: u64) {
        let id = Some(format!("{}.{thread}", self.focus));
        if self.state.thread != id {
            self.elsewhere();
        }
        let state = self.change();
        state.thread = id;
        state.status = DebugStatus::Paused;
        let args = json!({"threadId": thread, "startFrame": 0, "levels": PAGE});
        self.send(self.focus, "stackTrace", args, Pending::Stack(thread));
    }

    /// The program is over: nothing it paused at is shown any more, and its output stays.
    pub(super) fn exited(&mut self, reason: &str) {
        self.shown = self.shown.wrapping_add(1);
        self.frame_ids.clear();
        self.variables.forget();
        self.pending.retain(|_, waiting| !waiting.what.shows());
        let state = self.change();
        *state = DebugState {
            status: DebugStatus::Exited,
            reason: reason.to_owned(),
            threads: Vec::new(),
            thread: None,
            frames: Vec::new(),
            frames_total: None,
            frame: 0,
            variables: Vec::new(),
            variables_total: None,
            ..mem::take(state)
        };
    }

    /// A thread with no stack to read has ended: it leaves the list, and the one that stopped is
    /// shown, or the next one when that is the one that ended.
    pub(super) fn no_stack(&mut self, conn: u32, thread: u64, why: &str) {
        if conn != self.focus || self.thread_shown() != Some(thread) {
            return;
        }
        let session = self.sessions.get_mut(&conn);
        let Some(session) = session.filter(|session| session.paused.is_some()) else {
            return;
        };
        session.threads.retain(|held| held.id != thread);
        let stopped = |held: &&dap::Thread| Some(held.id) == session.paused;
        let next = session.threads.iter().find(stopped);
        let next = next.or(session.threads.first()).map(|held| held.id);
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
        // A frame is the same one as long as it has its name and as many under it.
        let same = |state: &DebugState| {
            let all = state.frames_total.unwrap_or(state.frames.len() as u64);
            let frame = state.frames.get(state.frame)?;
            Some((frame.name.clone(), all.saturating_sub(state.frame as u64)))
        };
        let was = same(&self.state);
        self.frame_ids.clear();
        let state = self.change();
        state.frames.clear();
        (state.frame, state.frames_total) = (0, None);
        self.frames(reply);
        for watch in &mut self.state.watches {
            watch.was = None;
        }
        match same(&self.state) == was {
            true => self.variables.stopped(),
            false => self.elsewhere(),
        }
        match self.frame_ids.is_empty() {
            true => self.scopes(&Value::Null),
            false => self.read_frame(),
        }
    }

    pub(super) fn frames(&mut self, reply: &Value) {
        let got: dap::Stack = body(reply);
        let more = got.stack_frames.len() >= PAGE;
        self.frame_ids
            .extend(got.stack_frames.iter().map(|f| (f.id, f.line)));
        let held = u64::try_from(self.frame_ids.len()).unwrap_or(u64::MAX);
        // An adapter that does not count them has at least one more after a full page.
        let total = got.total_frames.or(more.then(|| held.saturating_add(1)));
        let any = !got.stack_frames.is_empty();
        let frames: Vec<DebugFrame> = (got.stack_frames.into_iter())
            .map(|frame| DebugFrame {
                name: clip(&spelled(&frame.name)),
                line: frame.line,
                path: frame.source.as_ref().and_then(dap::Source::file),
                unbound: None,
            })
            .collect();
        let state = self.change();
        state.frames_total = total.filter(|total| *total > held && any);
        state.frames.extend(frames);
        self.show_lines();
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
            if !was.is_empty() && was != watch.value {
                watch.was.get_or_insert(was);
            }
        }
    }
}

/// A function's name as its source spells it: LLDB gives a Rust one as the compiler wrote it into
/// the program, a hash at its end and the signs a symbol cannot hold spelled out.
fn spelled(name: &str) -> String {
    let hashed = name.rsplit_once("::h").and_then(|(bare, end)| {
        let (hash, tail) = end.split_at_checked(16)?;
        let ends = !tail.starts_with(char::is_alphanumeric);
        (ends && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some((bare, tail))
    });
    if hashed.is_none() && !name.contains('$') {
        return name.to_owned();
    }
    let (bare, tail) = hashed.unwrap_or((name, ""));
    let mut said = String::new();
    let mut parts = bare.split('$').peekable();
    while let Some(words) = parts.next() {
        let sign = parts.next();
        // A name that begins with a sign has a `_` before it.
        let words = match words.strip_suffix('_').filter(|_| sign.is_some()) {
            Some(before) if before.is_empty() && said.is_empty() || before.ends_with("::") => {
                before
            }
            _ => words,
        };
        said.push_str(&words.replace("..", "::"));
        let Some(sign) = sign else { break };
        let written = match sign {
            "LT" => Some('<'),
            "GT" => Some('>'),
            "LP" => Some('('),
            "RP" => Some(')'),
            "RF" => Some('&'),
            "BP" => Some('*'),
            "SP" => Some('@'),
            "C" => Some(','),
            code => (code.strip_prefix('u'))
                .and_then(|code| u32::from_str_radix(code, 16).ok())
                .and_then(char::from_u32),
        };
        // What no compiler wrote, a JavaScript name with two `$`, stays as it is.
        match written.filter(|_| parts.peek().is_some()) {
            Some(written) => said.push(written),
            None => return name.to_owned(),
        }
    }
    said + tail
}

#[cfg(test)]
mod tests {
    use super::spelled;

    /// Dies with a frame named in the compiler's spelling, or a JavaScript name taken for one.
    #[test]
    fn a_frame_is_named_as_its_source_spells_it() {
        // What LLDB 21 says of the frames of a Rust 1.94 test, one compiled with `[opt]` put after.
        for (told, says) in [
            ("shop::Basket::add::h144119b8208f849d", "shop::Basket::add"),
            (
                "shop::adds::_$u7b$$u7b$closure$u7d$$u7d$::h4d6d2df5ec043474",
                "shop::adds::{{closure}}",
            ),
            (
                "_$LT$$LP$T$C$u32$RP$$u20$as$u20$shop..Total$GT$::total::_$u7b$$u7b$closure$u7d$$u7d$::hb6adddb57d8fdb82",
                "<(T,u32) as shop::Total>::total::{{closure}}",
            ),
            (
                "core::ops::function::FnOnce::call_once$u7b$$u7b$vtable.shim$u7d$$u7d$::h3cdfab2e71d5a0b4 [opt]",
                "core::ops::function::FnOnce::call_once{{vtable.shim}} [opt]",
            ),
        ] {
            assert_eq!(spelled(told), says);
        }
        for own in [
            "_pthread_start",
            "print(char const*, ...)",
            "$",
            "_$onClick",
            "a$b$c",
            "é$u110000$",
            "shop::hash",
            "shop::hdeadbeefdeadbeefs",
        ] {
            assert_eq!(spelled(own), own);
        }
    }
}
