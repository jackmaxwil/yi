//! One server event into the model, and one wire-routed command into a request.

pub mod commands;
pub mod detach;
pub mod recap;
pub mod rewrite;
pub mod suggest;
#[cfg(test)]
pub(crate) mod tests;

use serde::Deserialize;
use serde_json::{Value, json};
use yi_types::search::BUSY;

use crate::command::table::Run as Command;
use crate::feed::{CHANGES, SourceCmd};
use crate::ids::{AgentId, Millis, ThreadId};
use crate::model::Model;
use crate::msg::{Effect, Notice};
use crate::reduce::agents;
use crate::reduce::drafts::UNKNOWN;
use crate::reduce::jobs::watch;
use crate::reduce::pointed;
use crate::reduce::state::{
    Asked, Back, Failure, Given, Held, Later, Link, MAX_FAILURES, Pending, Read, Skills, Watching,
    Wire,
};
use crate::reduce::threads::{Ledger, MAX_THREADS, Run, Thread, Workdir};
use crate::reduce::turns::words_of;
use crate::reduce::usage::Tokens;
use crate::wire::event::{Down, WireEvent};
use crate::wire::frame::{Frame, Kept, Refusal, Update};
use crate::wire::replay::{Sync, Taken};
use crate::wire::request::{self, Request, RequestId};
use crate::wire::shapes::AcpConfigOption;
use yi_types::event::AgentEvent;

/// How long a request may wait for its answer. A prompt is not held to it: the server
/// answers one only when the thread takes it, which may be turns away.
pub const DEADLINE: Millis = Millis(30_000);

/// Folds one event from the wire client into the model.
pub fn step(model: &mut Model, event: WireEvent) -> Vec<Effect> {
    let mut out = Vec::new();
    let now = model.now;
    let wire = &mut model.wire;
    match event {
        WireEvent::Line(line) => {
            let at = wire.clock(now);
            match Frame::decode(line.as_bytes()) {
                Ok(frame) => wire.frame(frame, at, &mut out),
                Err(_) => wire.dropped = wire.dropped.saturating_add(1),
            }
        }
        WireEvent::Frame { at, frame } => {
            let at = wire.clock(at);
            wire.frame(*frame, at, &mut out);
        }
        WireEvent::Up {
            at,
            server,
            latency,
        } => {
            let at = wire.clock(at);
            wire.up(server, at, latency, &mut out);
        }
        WireEvent::Down { at, why } => {
            let at = wire.clock(at);
            wire.down(why, at);
        }
        WireEvent::Unsent { at, id } => {
            let at = wire.clock(at);
            wire.settle(&id, Err(Refusal::Unsent), at, &mut out);
        }
        WireEvent::Poll { at } => {
            let at = wire.clock(at);
            wire.folders = model.settings.projects();
            wire.poll(at, &mut out);
        }
        WireEvent::Bad { at, .. } => {
            wire.clock(at);
            wire.dropped = wire.dropped.saturating_add(1);
        }
    }
    // Incident: nothing ticks the running app's clock, so a 3 minute turn read "0m". The time
    // the wire's events carry moves it.
    model.now = model.now.max(model.wire.seen);
    // Invariant: an act is dated no earlier than it happened, by the next time the wire
    // tells: the person is never found idle sooner than they are.
    if std::mem::take(&mut model.acted) {
        model.touched = model.now;
    }
    let mut effects: Vec<Effect> = out.into_iter().map(Effect::Wire).collect();
    effects.extend(finished(&mut model.wire));
    effects.extend(watch::arrive(model));
    if std::mem::take(&mut model.wire.changed) {
        effects.push(Effect::Source(CHANGES, SourceCmd::Refresh));
    }
    for (id, params) in std::mem::take(&mut model.wire.shows) {
        effects.extend(pointed::answer(model, &id, &params));
    }
    for (id, params) in std::mem::take(&mut model.wire.handing) {
        effects.extend(pointed::handoff::answer(model, &id, &params));
    }
    effects
}

/// A notice for each thread that just answered words sent from here.
fn finished(wire: &mut Wire) -> Vec<Effect> {
    let ended = std::mem::take(&mut wire.finished);
    let notice = |id: ThreadId| {
        let title = wire.threads.get(&id).map(|thread| wire.name(thread));
        Effect::Finished(Notice {
            title: title.unwrap_or_default(),
            body: "Finished".to_owned(),
            thread: Some(id),
        })
    };
    ended.into_iter().map(notice).collect()
}

/// Carries out a command routed to the server: the requests it makes.
pub fn request(model: &mut Model, run: &Command) -> Vec<Effect> {
    let mut out = Vec::new();
    // Invariant: offline nothing is asked, so nothing waits to be sent late. A view still
    // opens and closes a thread: that asks only once the link is up. Language help says so itself.
    let view = matches!(run.command, commands::OPEN | commands::CLOSE);
    if model.wire.offline() && !view && !run.command.0.starts_with("lsp.") {
        return Vec::new();
    }
    let at = model.wire.clock(model.now);
    match run.command.0.starts_with("lsp.") {
        true => model.wire.lang_run(run, at, &mut out),
        false => model.wire.run(run, &model.attached.things, at, &mut out),
    }
    out.into_iter().map(Effect::Wire).collect()
}

/// The options an answer carries. A server still building the session answers with none,
/// and sends them in an update: an empty list says nothing.
fn options(result: &Value) -> Option<Vec<AcpConfigOption>> {
    let options: Vec<AcpConfigOption> = Vec::deserialize(result.get("configOptions")?).ok()?;
    (!options.is_empty()).then_some(options)
}

fn local_engine(row: &Value) -> crate::reduce::state::LocalEngine {
    crate::reduce::state::LocalEngine {
        engine: text(row, "/engine").unwrap_or_default(),
        state: text(row, "/state").unwrap_or_default(),
        model: text(row, "/model"),
    }
}

/// Words the server never took, back in the composer under any already there, a line each.
pub(crate) fn put_back(prefill: &mut Option<String>, text: &str) {
    *prefill = Some(match prefill.take() {
        Some(kept) => format!("{kept}\n{text}"),
        None => text.to_owned(),
    });
}

fn text(result: &Value, at: &str) -> Option<String> {
    result
        .pointer(at)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

impl Wire {
    fn frame(&mut self, frame: Frame, at: Millis, out: &mut Vec<Request>) {
        match frame {
            // `/update` for no thread tells its lines to none.
            Frame::Update {
                thread,
                update: Update::Notice(line),
            } if thread.as_str().is_empty() => self.updating(line, false),
            Frame::Update { thread, update } => self.update(thread, update, at, out),
            Frame::Ask { id, params } => self.ask(id, *params, at, out),
            Frame::Reply { id, result } => self.settle(&id, result, at, out),
            Frame::Show { id, params } => self.shows.push((id, *params)),
            Frame::Handoff { id, params } => self.handing.push((id, *params)),
            Frame::Request { id, method } => out.push(Request::refuse(&id, &method)),
            Frame::Other(said) => {
                let ended = said.get("method").and_then(Value::as_str)
                    == Some(crate::wire::PAIR_CODE_ENDED);
                let asked = said.pointer("/params/id").map(RequestId::of);
                if ended && asked.is_some() && asked == self.square_asked {
                    (self.square, self.square_asked) = (None, None);
                }
            }
        }
        self.release(at, out);
    }

    /// The thread `id`, made if the server speaks of one this app has not heard of.
    fn thread(&mut self, id: &ThreadId) -> &mut Thread {
        self.threads
            .entry(id.clone())
            .or_insert_with(|| Thread::new(id.clone()))
    }

    fn update(&mut self, id: ThreadId, update: Update, at: Millis, out: &mut Vec<Request>) {
        // Invariant: the server names threads at will, so the ones it can add are counted.
        if self.threads.len() >= MAX_THREADS && !self.threads.contains_key(&id) {
            return;
        }
        match update {
            Update::Event { seq, child, event } => {
                if let Kept::Known(event) = event.as_ref() {
                    self.permission(&id, event);
                    if child.is_none() {
                        self.rung(&id, event);
                        self.yi_wrote(&id, event);
                    }
                    if let (AgentEvent::MessageStart { message }, None) = (event, &child)
                        && let Some(words) = words_of(message)
                    {
                        self.unsteered(&id, &words);
                    }
                }
                let ended = matches!(
                    &*event,
                    Kept::Known(yi_types::event::AgentEvent::AgentEnd { .. })
                );
                let ended = ended && child.is_none();
                let moved = watch::backgrounded(&event).filter(|_| child.is_none());
                let thread = self.thread(&id);
                match thread.sync.take(seq) {
                    Taken::Next => {
                        thread.event(child, *event, at);
                        self.backgrounded.extend(moved.map(|job| (id.clone(), job)));
                    }
                    Taken::Hole => self.resume(&id, at, out),
                    Taken::Apart => {}
                }
                if ended {
                    // Its last steps may be one row with its turn until now.
                    self.look_pasts(Some(&id), at, out);
                }
            }
            Update::Drafted(notice) => self.draft_told(&id, &notice, at, out),
            Update::Tested(notice) => self.tests_told(&id, *notice, at, out),
            Update::Debugged(changed) => self.debug_told(&id, *changed),
            Update::Commit(run) => self.commit_told(&id, *run, at, out),
            Update::Lang(notice) => self.lang_told(&id, &notice, at, out),
            Update::Gap | Update::Replaced => {
                if matches!(update, Update::Replaced) {
                    self.lose_merges(&id, at, out);
                    self.look_drafts(Some(&id), at, out);
                    self.look_tests(Some(&id), at, out);
                    self.look_debug(Some(&id), out);
                    self.look_langs(Some(&id), at, out);
                }
                if self.thread(&id).sync.live() {
                    self.resume(&id, at, out);
                }
            }
            Update::Replay(replay) => {
                let own = replay.child.is_none();
                let answered = self.thread(&id).replay(*replay);
                self.answered(&id, &answered);
                self.taken(&id);
                if own {
                    self.relink(&id);
                    self.lose(&id);
                }
            }
            Update::Committed { entries, notice } => {
                let thread = self.thread(&id);
                if let Some(notice) = notice {
                    thread.note(at, notice);
                }
                // Before its branch is replayed a thread has no transcript to add to.
                if thread.sync.live() {
                    let answered = thread.commit(entries);
                    self.answered(&id, &answered);
                    self.taken(&id);
                }
            }
            Update::State(run) => self.state(&id, run, at),
            other => self.thread(&id).set(other, at),
        }
    }

    /// The server's word on what a thread is doing.
    fn state(&mut self, id: &ThreadId, run: Run, at: Millis) {
        let thread = self.thread(id);
        thread.last_activity = thread.last_activity.max(at);
        // The server counts a change nobody watched; this app counts one no view showed.
        if thread.views == 0 {
            thread.unseen_here = thread.unseen_here.saturating_add(1);
        }
        let over = matches!(run, Run::Idle { .. });
        let was = std::mem::replace(&mut thread.state, run);
        if over {
            thread.transcript.forget_cut();
            self.arm(id, &was, at);
            self.quiet(id, &was, at);
            // A run that ended waits on nothing: its asks are moot.
            self.asks.retain(|ask| &ask.thread != id);
        }
    }

    /// Asks for a thread's branch again: a far host only for what this app lacks, beside the
    /// daemon the whole of it. Its events pass by until the replay starts.
    pub(crate) fn resume(&mut self, id: &ThreadId, at: Millis, out: &mut Vec<Request>) {
        let far = self.far.is_some();
        let thread = self.thread(id);
        if thread.sync == Sync::Resuming {
            return;
        }
        let from = if far { thread.cursor } else { 0 };
        let params = request::resume(id, &thread.cwd, from);
        self.call(request::RESUME, params, at, out);
    }

    fn up(&mut self, server: String, at: Millis, latency: Option<Millis>, out: &mut Vec<Request>) {
        self.link = Link::Up {
            server,
            since: at,
            latency,
        };
        // The server may be a newer one, which can give them back.
        self.steered.iter_mut().for_each(|held| held.kept = false);
        self.undetached = false;
        let shown = self.threads.values().filter(|thread| thread.views > 0);
        let shown: Vec<ThreadId> = shown.map(|thread| thread.id.clone()).collect();
        for id in shown {
            self.resume(&id, at, out);
        }
        out.extend(self.answers());
        self.look_drafts(None, at, out);
        self.look_tests(None, at, out);
        self.look_debug(None, out);
        self.commits.again();
        self.look_langs(None, at, out);
    }

    /// The connection is gone, and with it every watch and every answer still owed.
    fn down(&mut self, why: Down, at: Millis) {
        self.link = Link::Down { why, since: at };
        self.drop_langs();
        for thread in self.threads.values_mut() {
            thread.sync = Sync::Apart;
        }
        // A far daemon asks again on attach; an answer or a queued prompt carried across the
        // gap could act on a run that moved meanwhile. The prompt's words go back to the composer.
        if self.far.is_some() {
            self.asks.clear();
            for later in std::mem::take(&mut self.later) {
                put_back(&mut self.thread(&later.thread).prefill, &later.text);
            }
            let lent = self.steered.iter().filter(|held| !held.kept);
            self.stopped = lent.map(|held| held.thread.clone()).collect();
        }
        let owed: Vec<RequestId> = self.pending.keys().cloned().collect();
        for id in owed {
            self.settle(&id, Err(Refusal::Lost), at, &mut Vec::new());
        }
    }

    fn poll(&mut self, at: Millis, out: &mut Vec<Request>) {
        let late = |asked_at: Millis| at.0.saturating_sub(asked_at.0) > DEADLINE.0;
        let silent = self
            .pending
            .iter()
            .filter(|(_, pending)| late(pending.at) && !pending.asked.unhurried());
        let silent: Vec<RequestId> = silent.map(|(id, _)| id.clone()).collect();
        for id in silent {
            self.settle(&id, Err(Refusal::TimedOut), at, out);
        }
        if !matches!(self.link, Link::Up { .. }) {
            return;
        }
        self.let_go(at, out);
        self.suggest_due(at, out);
        self.recap_due(at, out);
        self.send_drafts(at, out);
        self.send_langs(at, out);
        self.send_searches(at, out);
        self.send_tests(at, out);
        self.poll_debug(out);
        if !self.listing() {
            // Without a cwd Yi lists only what its daemon holds live; a folder's own list
            // is what it has stored, so a thread outlives a restart of the server.
            for folder in self.folders.clone() {
                self.call(request::LIST, json!({"cwd": folder}), at, out);
            }
            self.call(request::LIST, json!({}), at, out);
        }
        let shown = |thread: &&Thread| thread.views > 0 && thread.sync == Sync::Broken;
        let broken = self.threads.values().filter(shown);
        let broken: Vec<ThreadId> = broken.map(|thread| thread.id.clone()).collect();
        for id in broken {
            self.resume(&id, at, out);
        }
    }

    /// Reads the answer to a request by what the request asked.
    pub(crate) fn settle(
        &mut self,
        id: &RequestId,
        result: Result<Value, Refusal>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let Some(pending) = self.pending.remove(id) else {
            return;
        };
        let result = match result {
            Ok(result) => result,
            Err(Refusal::Server { code: UNKNOWN, .. })
                if let Asked::Limits(thread, of) = &pending.asked =>
            {
                // An older Yi has the limits as text alone.
                self.limits = None;
                let line = format!("quota {of}");
                let params = request::slash(thread, line.trim());
                self.call(request::SLASH, params, at, out);
                return;
            }
            Err(Refusal::Server { code: UNKNOWN, .. })
                if let Asked::Watch(thread) = &pending.asked =>
            {
                // An older Yi has the watchers as text alone.
                self.watching = None;
                self.call(request::SLASH, request::slash(thread, "watch"), at, out);
                return;
            }
            Err(why) => return self.fail(id, pending, why, at, out),
        };
        let asked = pending.asked;
        match asked {
            Asked::Threads(folder) => {
                self.listed |= !self.listing();
                self.merge(&result, folder.as_deref());
            }
            Asked::Local => {
                if let Some(Value::Array(engines)) = result.get("engines") {
                    self.local = engines.iter().map(local_engine).collect();
                }
                self.local_said = text(&result, "/text").filter(|said| said.lines().count() == 1);
            }
            Asked::Square => {
                let read = serde_json::from_value(result).map_err(|error| error.to_string());
                (self.square, self.square_asked) = (Some(read), Some(id.clone()));
            }
            // Invariant: rows read before a write still on its way would undo it on screen.
            Asked::Settings | Asked::Setting { .. } if self.saving() => {}
            Asked::Settings | Asked::Setting { .. } => {
                if let Some(Value::Array(rows)) = result.get("rows") {
                    self.settings = rows.iter().cloned().map(Kept::read).collect();
                }
            }
            Asked::Manage => {
                if let Some(Value::Array(rows)) = result.get("rows") {
                    self.manage = rows.iter().cloned().map(Kept::read).collect();
                }
            }
            Asked::New {
                cwd,
                first,
                improve,
                set,
                things,
            } => {
                let Some(made) = text(&result, "/sessionId").map(ThreadId::new) else {
                    return;
                };
                self.gave(&made, things);
                let thread = self.thread(&made);
                thread.cwd = cwd;
                thread.born = Some(id.clone());
                thread.sync = Sync::Live(None);
                thread.last_activity = thread.last_activity.max(at);
                if let Some(options) = options(&result) {
                    let start = options
                        .iter()
                        .map(|o| (o.config_id.clone(), o.current_value.clone()));
                    self.defaults = start.collect();
                    self.thread(&made).options = options;
                }
                let thread = self.thread(&made);
                suggest::meta(thread, &result);
                rewrite::meta(thread, &result);
                for (option, value) in set {
                    let params = request::set_option(&made, &option, &value);
                    self.call(request::SET_OPTION, params, at, out);
                }
                let picked = self.improve;
                let thread = self.thread(&made);
                if thread.rewriter.is_some() {
                    match picked {
                        Some(Some(length)) => thread.rewriter = Some(length),
                        Some(None) => thread.rewrite_off = true,
                        None => {}
                    }
                }
                let words = first.first().and_then(|block| text(block, "/text"));
                if let (true, Some(Some(_)), Some(words)) =
                    (improve, thread.rewrite_position(), words)
                {
                    thread.prefill = Some(words);
                    thread.improve = true;
                } else if !first.is_empty() {
                    self.call(request::PROMPT, request::prompt(&made, &first), at, out);
                }
            }
            Asked::Fork(from) => {
                let Some(made) = text(&result, "/sessionId").map(ThreadId::new) else {
                    return;
                };
                let source = self.threads.get(&from);
                let cwd = source.map(|thread| thread.cwd.clone()).unwrap_or_default();
                let title = source.and_then(|thread| thread.title.clone());
                let thread = self.thread(&made);
                thread.cwd = cwd;
                thread.born = Some(id.clone());
                thread.title = text(&result, "/_meta/yi/name").or(title);
                thread.prefill = text(&result, "/_meta/yi/prefill");
                thread.forked_from = Some(from);
                thread.last_activity = thread.last_activity.max(at);
            }
            Asked::Resume(resumed) => {
                let thread = self.thread(&resumed);
                thread.title = text(&result, "/_meta/yi/name").or(thread.title.take());
                if let Some(options) = options(&result) {
                    thread.options = options;
                }
                suggest::meta(thread, &result);
                rewrite::meta(thread, &result);
                // The replay comes before this answer; one that sent no frame is whole.
                if thread.sync == Sync::Resuming {
                    thread.sync = Sync::Live(None);
                }
            }
            Asked::Options(set) => {
                if let Some(options) = options(&result) {
                    self.thread(&set).options = options;
                }
            }
            Asked::Pin(pinned) => {
                let since = result.get("pinnedMs").and_then(Value::as_u64);
                self.thread(&pinned).pinned = since.map(Millis);
            }
            Asked::Rewind(rewound) => {
                let unsent = text(&result, "/unsent").filter(|unsent| !unsent.is_empty());
                self.thread(&rewound).unsent = unsent;
            }
            // The words the rewind left out were written again: these take their place.
            Asked::Again {
                thread,
                text,
                things,
            } => self.prompt(&thread, text, things, at, out),
            // Words the turn had shown by now are in the chat, whatever was asked for them.
            Asked::Unsteer { thread, text, to } if self.unsteered(&thread, &text) => match to {
                Back::Dropped => {}
                Back::Boxed => put_back(&mut self.thread(&thread).prefill, &text),
                Back::Sent => {
                    let things = Vec::new();
                    self.later.insert(
                        0,
                        Later {
                            thread,
                            text,
                            things,
                        },
                    );
                }
            },
            Asked::Unsteer { .. } => {}
            Asked::Slash(told) | Asked::Advise(told) => {
                if let Some(said) = text(&result, "/text") {
                    self.thread(&told).answer(at, said);
                }
            }
            Asked::Update => self.updating(text(&result, "/text").unwrap_or_default(), true),
            Asked::Secret(thread, name) => {
                let said = text(&result, "/text").unwrap_or_default();
                let said = match result.pointer("/ok") {
                    Some(Value::Bool(true)) => Ok(said),
                    _ => Err(Given::Refused(said)),
                };
                self.secret_told(id, &thread, &name, said, at);
            }
            Asked::Skills(cwd) => self.skilled(Skills::of(cwd, result)),
            Asked::Limits(thread, of) => self.limited(&thread, &of, Read::of(result)),
            Asked::Watch(thread) => self.watched(&thread, result, at, out),
            Asked::Plan(read) => {
                self.thread(&read).ledger = Some(match serde_json::from_value(result) {
                    Ok(ledger) => Ledger::Read(Box::new(ledger)),
                    Err(why) => Ledger::Refused(format!("the plan did not read: {why}")),
                });
            }
            Asked::Detach(thread) => self.detached(&thread, at, out),
            Asked::Child { thread, child } => self.gone(&thread, &child, false, at),
            Asked::Suggest(thread) => self.suggested(&thread, &result, at),
            Asked::Recap { thread, auto } => self.recapped(&thread, auto, result, at),
            Asked::Rewrite { thread, draft } => self.rewrote(&thread, draft, Ok(&result)),
            Asked::Job(watched) => {
                let Some(watch) = self.watches.get_mut(&watched) else {
                    return;
                };
                match serde_json::from_value(result) {
                    Ok(output) => watch.read(output, at),
                    Err(error) => watch.lost(&error.to_string()),
                }
            }
            Asked::Draft(file) => self.drafted(&file, Ok(result), at, out),
            Asked::Debug { thread, look } => self.debugged(&thread, look, Ok(result)),
            Asked::Settle(file) => self.settled(&file, Ok(result), at, out),
            Asked::Bring(thread, _) => self.brought(&thread, Ok(result), at, out),
            Asked::Merge(thread, ask) => self.merged(&thread, ask, Ok(result), at, out),
            Asked::Past(file) => self.past_told(&file, Ok(result), at, out),
            Asked::Wrote(file) => self.who_told(&file, Ok(result)),
            Asked::Lang(ticket) => self.lang_said(&ticket, Ok(result), at, out),
            Asked::Change(file) => self.lang_made(&file, Ok(result), at, out),
            Asked::Search { thread, ask } => self.searched(&thread, ask, Ok(result), at, out),
            Asked::Edits(thread) => self.edited(&thread, Ok(result), at, out),
            Asked::Tests { thread, ask } => self.tested(&thread, ask, Ok(result), at, out),
            Asked::Commit(thread, ask) => self.commit_answered(&thread, ask, Ok(result), at, out),
            Asked::Prompt { .. }
            | Asked::Steer { .. }
            | Asked::Seen(_)
            | Asked::Handoff
            | Asked::Other { .. } => {}
        }
    }

    /// Whether the server still holds a thread's child, by how it answered for its replay.
    fn gone(&mut self, thread: &ThreadId, child: &AgentId, gone: bool, at: Millis) {
        let agents = &mut self.thread(thread).agents;
        if let Some(agent) = crate::reduce::agents::agent(agents, child, at) {
            agent.gone = gone;
        }
    }

    /// The skills of the folder still written in; those of one left since are let go.
    fn skilled(&mut self, read: Skills) {
        if self.skills.as_ref().is_some_and(|now| now.cwd == read.cwd) {
            self.skills = Some(read);
        }
    }

    /// An answer to the limits still shown; one closed, or asked of another provider since, is let go.
    fn limited(&mut self, thread: &ThreadId, of: &str, read: Read) {
        let shown = self.limits.as_mut();
        if let Some(shown) = shown.filter(|shown| shown.thread == *thread && shown.of == of) {
            shown.read = read;
        }
    }

    /// The watchers of the thread that shows them. A check or a stop answers for one alone, and
    /// what it changed is read again.
    fn watched(&mut self, thread: &ThreadId, result: Value, at: Millis, out: &mut Vec<Request>) {
        let shown = self.watching.as_mut();
        let Some(shown) = shown.filter(|shown| shown.thread == *thread) else {
            return;
        };
        if result.get("watchers").is_none() {
            self.call(request::HOST, request::watch(thread, "list", None), at, out);
            return;
        }
        match Watching::read(result) {
            Ok(jobs) => shown.jobs = Some(jobs),
            Err(why) => shown.said = Some(why),
        }
    }

    /// What became of the value in request `id`: kept, its card goes and the thread says so; else
    /// the card says why, or the thread does once that card was closed.
    fn secret_told(
        &mut self,
        id: &RequestId,
        thread: &ThreadId,
        name: &str,
        said: Result<String, Given>,
        at: Millis,
    ) {
        let sent = Given::Sent(id.clone());
        let open = self.secret.as_mut().filter(|open| open.state == sent);
        let said = match (open, said) {
            (Some(open), Err(state)) => return open.state = state,
            (None, Err(state)) => format!("{name} · {}", state.said().unwrap_or_default()),
            (open, Ok(said)) => {
                if open.is_some() {
                    self.secret = None;
                }
                said
            }
        };
        self.thread(thread).answer(at, said);
    }

    /// Keeps a request that got no result, and puts back what it would have changed.
    fn fail(
        &mut self,
        id: &RequestId,
        pending: Pending,
        why: Refusal,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let asked = pending.asked;
        match (&asked, &why) {
            (Asked::Draft(file), _) => return self.drafted(file, Err(&why), at, out),
            (Asked::Debug { thread, look }, _) => {
                return self.debugged(thread, *look, Err(&why));
            }
            (Asked::Settle(file), _) => return self.settled(file, Err(&why), at, out),
            (Asked::Bring(thread, _), _) => return self.brought(thread, Err(&why), at, out),
            (Asked::Merge(thread, ask), _) => {
                return self.merged(thread, *ask, Err(&why), at, out);
            }
            (Asked::Past(file), _) => return self.past_told(file, Err(&why), at, out),
            (Asked::Wrote(file), _) => return self.who_told(file, Err(&why)),
            (Asked::Lang(ticket), _) => return self.lang_said(ticket, Err(&why), at, out),
            (Asked::Change(file), _) => return self.lang_made(file, Err(&why), at, out),
            (Asked::Search { thread, ask }, _) => {
                return self.searched(thread, *ask, Err(&why), at, out);
            }
            (Asked::Edits(thread), _) => return self.edited(thread, Err(&why), at, out),
            (Asked::Tests { thread, ask }, _) => {
                return self.tested(thread, *ask, Err(&why), at, out);
            }
            (Asked::Commit(thread, ask), _) => {
                return self.commit_answered(thread, *ask, Err(&why), at, out);
            }
            // Yi takes a prompt as it reads it and answers later: a lost answer is no refusal.
            (Asked::Prompt { thread, text }, Refusal::Lost | Refusal::TimedOut) => {
                let (thread, text, before) = (thread.clone(), text.clone(), pending.before);
                return self.held.push(Held {
                    thread,
                    text,
                    before,
                    gone: false,
                    kept: false,
                });
            }
            (Asked::Prompt { thread, text }, Refusal::Unsent | Refusal::Server { .. }) => {
                // Several prompts may be lost at once; none of the user's words are dropped.
                put_back(&mut self.thread(thread).prefill, text);
            }
            // A server that takes no words into a turn gets them as a prompt once it is over.
            (Asked::Steer { thread, text }, Refusal::Unsent | Refusal::Server { .. }) => {
                if self.unsteered(thread, text) {
                    self.later.push(Later {
                        thread: thread.clone(),
                        text: text.clone(),
                        things: Vec::new(),
                    });
                }
            }
            (Asked::Unsteer { thread, text, to }, Refusal::Server { code, .. }) => {
                let runs = self.runs(thread);
                let mut steered = self.steered.iter_mut();
                let held = steered.find(|held| &held.thread == thread && &held.text == text);
                match held {
                    // A server older than the verb still has the words, and reads them.
                    Some(held) if *code == UNKNOWN => held.kept = true,
                    // The turn read them and is about to show them, or its end asks again.
                    Some(_) if runs => {}
                    Some(_) if *to == Back::Dropped => drop(self.unsteered(thread, text)),
                    // Read as the next turn began, or lost with a server that started over: what
                    // is stored tells, once the next poll has asked for it.
                    Some(held) => {
                        held.gone = true;
                        let thread = self.thread(thread);
                        if thread.sync.live() {
                            thread.sync = Sync::Broken;
                        }
                    }
                    None => {}
                }
            }
            (Asked::Resume(thread), _) => {
                // A refusal stands; anything else, the busy worker's code included, may pass.
                let stands = matches!(&why, Refusal::Server { code, .. } if *code != BUSY);
                let thread = self.thread(thread);
                if thread.sync == Sync::Resuming {
                    thread.sync = if stands { Sync::Apart } else { Sync::Broken };
                }
            }
            // No failure of the person's: the thread stays attached, as with every older Yi.
            (Asked::Detach(id), why) => {
                let refused = match why {
                    Refusal::Server { code, .. } => Some(*code),
                    _ => None,
                };
                self.undetached |= refused == Some(UNKNOWN);
                // A session the server does not know is let go of here alone, and asked for once.
                let left = self.threads.get_mut(id).filter(|thread| thread.views == 0);
                if let (Some(thread), true) = (left, refused.is_some_and(|code| code != UNKNOWN)) {
                    thread.sync = Sync::Apart;
                }
                return;
            }
            (Asked::Child { thread, child }, Refusal::Server { .. }) => {
                self.gone(thread, child, true, at);
            }
            // A typed slash line was the person's own: its refusal is said where they typed it.
            (Asked::Slash(told) | Asked::Advise(told), Refusal::Server { message, .. }) => {
                self.thread(told).answer(at, message.clone());
            }
            // A restart onto the new release takes the line with it: no failure of the update.
            (Asked::Update, Refusal::Lost) => {
                let went = "Yi went away before it said more, as it does to start on a new release. Its version is above once it is back.";
                self.updating(went.to_owned(), true);
            }
            (Asked::Update, why) => self.updating(why.to_string(), true),
            (Asked::Secret(thread, name), why) => {
                let state = match why {
                    why if why.unknown() => Given::Unsure,
                    Refusal::Server { code: UNKNOWN, .. } => {
                        Given::Refused("this Yi is too old to take a secret from an app".to_owned())
                    }
                    Refusal::Server { message, .. } => Given::Refused(message.clone()),
                    why => Given::Refused(why.to_string()),
                };
                self.secret_told(id, thread, name, Err(state), at);
            }
            (Asked::Skills(cwd), Refusal::Server { code: UNKNOWN, .. }) => {
                let old = "this Yi is too old to list its skills".to_owned();
                self.skilled(Skills::none(cwd, old));
            }
            (Asked::Skills(cwd), Refusal::Server { message, .. }) => {
                self.skilled(Skills::none(cwd, message.clone()));
            }
            (Asked::Skills(cwd), other) => self.skilled(Skills::none(cwd, other.to_string())),
            (Asked::Limits(thread, of), Refusal::Server { message, .. }) => {
                self.limited(thread, of, Read::Refused(message.clone()));
            }
            (Asked::Limits(thread, of), other) => {
                self.limited(thread, of, Read::Refused(other.to_string()));
            }
            (Asked::Watch(thread), why) => {
                let shown = self.watching.as_mut();
                if let Some(shown) = shown.filter(|shown| shown.thread == *thread) {
                    shown.said = Some(match why {
                        Refusal::Server { message, .. } => message.clone(),
                        other => other.to_string(),
                    });
                }
            }
            (Asked::Slash(told) | Asked::Advise(told), other) => {
                self.thread(told).answer(at, other.to_string())
            }
            (Asked::Plan(read), Refusal::Server { message, .. }) => {
                self.thread(read).ledger = Some(Ledger::Refused(message.clone()));
            }
            (Asked::Plan(read), other) => {
                self.thread(read).ledger = Some(Ledger::Refused(other.to_string()));
            }
            (Asked::Recap { thread, auto }, _) => self.unrecapped(thread, *auto, &why, at),
            (Asked::Suggest(thread), _) => self.unsuggested(thread, &why, at),
            (Asked::Rewrite { thread, draft }, _) => {
                let why = match &why {
                    Refusal::Server { message, .. } => message.clone(),
                    other => other.to_string(),
                };
                self.rewrote(thread, draft.clone(), Err(why));
            }
            // A job the worker no longer holds ends its watch; a read with no answer is asked again.
            (Asked::Job(watched), _) => {
                if let Some(watch) = self.watches.get_mut(watched) {
                    match &why {
                        Refusal::Server { code, message } if *code != BUSY => watch.lost(message),
                        _ => watch.retry(at),
                    }
                }
                return;
            }
            (Asked::Handoff, _) => return,
            (Asked::Square, Refusal::Server { message, .. }) => {
                self.square = Some(Err(message.clone()));
            }
            (Asked::Square, other) => self.square = Some(Err(other.to_string())),
            // The list goes back to what it was, then to what Yi says it holds now.
            (Asked::Setting { id, was }, why) => {
                if let Some(was) = was {
                    self.exchange(id, was.clone());
                }
                // With no answer the rows tell whether it was saved; a new link reads them itself.
                let silent = *why == Refusal::TimedOut;
                if why.elsewhere() || silent {
                    self.call(request::SETTINGS, json!({}), at, out);
                }
                let said = match why {
                    Refusal::Server { message, .. } => message.clone(),
                    other => other.to_string(),
                };
                self.settings_refused = (!silent).then_some(said);
            }
            (Asked::Settings | Asked::Manage, Refusal::Server { message, .. }) => {
                self.settings_refused = Some(message.clone());
            }
            // A folder the server refuses to list does not hold back the rest of the round.
            (Asked::Threads(_), Refusal::Server { .. }) => self.listed |= !self.listing(),
            (
                Asked::Threads(_)
                | Asked::Settings
                | Asked::Manage
                | Asked::Local
                | Asked::New { .. }
                | Asked::Options(_)
                | Asked::Pin(_)
                | Asked::Seen(_)
                | Asked::Fork(_)
                | Asked::Rewind(_)
                | Asked::Again { .. }
                | Asked::Steer { .. }
                | Asked::Unsteer { .. }
                | Asked::Child { .. }
                | Asked::Other { .. },
                _,
            ) => {}
        }
        if self.failures.len() >= MAX_FAILURES {
            self.failures.remove(0);
        }
        self.failures.push(Failure {
            id: id.clone(),
            at,
            asked,
            why,
        });
    }
}

impl Thread {
    /// The updates that set one fact about a thread.
    fn set(&mut self, update: Update, at: Millis) {
        match update {
            Update::Context { used, size } => {
                self.usage.used = Tokens(used);
                self.usage.window = Tokens(size);
            }
            Update::Config {
                options,
                window,
                rewriter,
                suggester,
            } => {
                self.options = options;
                self.usage.window = window.map_or(self.usage.window, Tokens);
                if self.rewriter != rewriter {
                    self.rewriter = rewriter;
                    self.rewrite_off = false;
                }
                self.suggester = suggester.unwrap_or(self.suggester);
            }
            Update::Name(name) => self.title = Some(name),
            Update::Workdir { cwd, lane } => self.workdir = Some(Workdir { cwd, lane }),
            Update::Todo(todos) => self.work.todos = todos,
            Update::Plan(plan) => self.work.plan = plan,
            Update::Goal(goal) => self.work.goal = goal,
            Update::Claims(claims) => self.work.claims = claims,
            Update::Child(update) => agents::report(&mut self.agents, *update, None, at),
            Update::Notice(text) => self.note(at, text),
            Update::Other { kind, fields } => self.keep(kind, fields),
            Update::Echo
            | Update::Event { .. }
            | Update::Gap
            | Update::Replaced
            | Update::Drafted(_)
            | Update::Tested(_)
            | Update::Debugged(_)
            | Update::Commit(_)
            | Update::Lang(_)
            | Update::Replay(_)
            | Update::Committed { .. }
            | Update::State(_) => {}
        }
    }
}
