//! The commands that become requests to Yi's server, and what each is aimed at.

use serde_json::{Value, json};

use crate::address::attach;
use crate::address::thing::Thing;
use crate::address::uri::{Address, AddressError};
use crate::command::table::{Command, Route, Run, Target};
use crate::ids::{AgentId, ApprovalId, CommandId, EntryId, Millis, ThreadId};
use crate::kind::Kind;
use crate::reduce::approvals::{Ask, Choice};
use crate::reduce::state::{
    Asked, Back, Given, Held, Later, Limits, Link, Read, Secret, Skills, Watching, Wire,
};
use crate::reduce::step::put_back;
use crate::reduce::step::rewrite;
use crate::reduce::step::suggest::Suggestion;
use crate::reduce::threads::Thread;
use crate::wire::replay::Sync;
use crate::wire::request::{self, Request, RequestId};

/// A new thread in the folder a `place` address names; the text, if any, is its first prompt.
pub const NEW: CommandId = CommandId("thread.new");
/// [`NEW`] whose words the thread's composer holds and has rewritten before they are sent; a
/// server with no rewriter model is sent them at once.
pub const NEW_IMPROVED: CommandId = CommandId("thread.new-improved");
/// Aimed at a project's `place`: the next new thread there works in the checkout the text
/// names, on its branch and with no checkout of its own; no text drops the pick.
pub const CHECKOUT: CommandId = CommandId("thread.checkout");
/// A view starts showing a thread: it is resumed once, however many views show it.
pub const OPEN: CommandId = CommandId("thread.open");
/// A view stops showing a thread; when the last one does, its asks are answered `cancelled`.
pub const CLOSE: CommandId = CommandId("thread.close");
/// The text and the attached things, sent to a thread.
pub const PROMPT: CommandId = CommandId("thread.prompt");
/// Stops the turn; prompts typed during it wait until [`SEND_QUEUED`].
pub const CANCEL: CommandId = CommandId("thread.cancel");
/// Sends the prompts a Stop held, one at a time as before.
pub const SEND_QUEUED: CommandId = CommandId("thread.send-queued");
/// The text, put to the agent while it runs.
pub const STEER: CommandId = CommandId("thread.steer");
/// The text is a slash command's line, such as `undo`.
pub const SLASH: CommandId = CommandId("thread.slash");
/// Asks for the value of the secret the text names; the view draws the field.
pub const SECRET_ASK: CommandId = CommandId("thread.secret-ask");
/// The text is the value of the secret asked for: it goes to Yi's keychain and is kept nowhere here.
pub const SECRET_KEEP: CommandId = CommandId("thread.secret-keep");
pub const SECRET_DROP: CommandId = CommandId("thread.secret-drop");
/// Reads the skills of the folder it is aimed at.
pub const SKILLS_READ: CommandId = CommandId("skills.read");
/// Shows the usage limits of the provider the text names: none for the thread's own, `all` for
/// every one with a login.
pub const LIMITS_ASK: CommandId = CommandId("thread.limits");
pub const LIMITS_CLOSE: CommandId = CommandId("thread.limits-close");
/// Shows the thread's watchers, read now.
pub const WATCH_LIST: CommandId = CommandId("thread.watchers");
/// The text is the id of the watcher to check now.
pub const WATCH_CHECK: CommandId = CommandId("thread.watcher-check");
/// The text is the id of the watcher to stop, which the second time in a row does.
pub const WATCH_STOP: CommandId = CommandId("thread.watcher-stop");
pub const WATCH_CLOSE: CommandId = CommandId("thread.watchers-close");
/// The text is `<option>=<value>`: `model`, `thought_level` or `mode`.
pub const SET_OPTION: CommandId = CommandId("thread.set-option");
/// The person is writing: takes the next prompt Yi offered away, and calls a due recap off.
pub const SUGGEST_DROP: CommandId = CommandId("thread.suggest-drop");
/// The text is [`rewrite::rewrite_text`]: a length word, a space, then the draft to rewrite.
pub const REWRITE: CommandId = CommandId("thread.rewrite");
/// The text is a length word (`short`, `medium` or `long`) the composer's improve control picked.
pub const REWRITE_LENGTH: CommandId = CommandId("thread.rewrite-length");
/// Pins a thread, or takes its pin off.
pub const PIN: CommandId = CommandId("thread.pin");
pub const SEEN: CommandId = CommandId("thread.seen");
/// A new thread from a message: leaving it out, or keeping it when the text is `at`.
pub const FORK: CommandId = CommandId("thread.fork");
/// Takes the unsent prompt that is the text out of the queue, or back from the turn it was typed
/// into; [`TAKE_BACK`] puts its words in the box.
pub const UNQUEUE: CommandId = CommandId("thread.unqueue");
pub const TAKE_BACK: CommandId = CommandId("thread.take-back");
/// Back to before a message; the text `files` puts the files back too.
pub const REWIND: CommandId = CommandId("thread.rewind");
/// The text and the attached things, sent in place of a message: the thread goes back to before it
/// first, and they are sent only once it has.
pub const PROMPT_AGAIN: CommandId = CommandId("thread.prompt-again");
/// Asks for the thread's plan ledger, which `/plantree` draws.
pub const PLAN_READ: CommandId = CommandId("thread.plan-read");
/// The text is a note this app puts in the thread itself, as it shows a slash line's answer.
pub const SAY: CommandId = CommandId("thread.say");
pub const ALLOW: CommandId = CommandId("approval.allow");
pub const ALWAYS: CommandId = CommandId("approval.always");
pub const DENY: CommandId = CommandId("approval.deny");
/// Answers an ask with the option whose id is the text: any option the server offered.
pub const ANSWER: CommandId = CommandId("approval.answer");
/// Answers every waiting ask `cancelled`: what the app does as it quits.
pub const CANCEL_ASKS: CommandId = CommandId("approval.cancel-all");
/// Puts Yi's newest release in place of the one this app is joined to.
pub const UPDATE_YI: CommandId = CommandId("yi.update");
/// Asks for the Plugins and MCP rows.
pub const MANAGE_READ: CommandId = CommandId("manage.read");
/// The text is the action as JSON: `{kind, id, action, target?}`, as `_yi/ext_act` takes it.
pub const MANAGE_ACT: CommandId = CommandId("manage.act");
pub const LOGIN: CommandId = CommandId("manage.login");
pub const SETTINGS_READ: CommandId = CommandId("settings.read");
/// The setting a `setting` address names takes the text as its value, read as JSON.
pub const SETTINGS_WRITE: CommandId = CommandId("settings.write");
/// Asks the daemon this app is joined to for a square code a phone's camera pairs by.
pub const PAIR_SQUARE: CommandId = CommandId("pair.square");
/// A local engine verb, the text (`status`, `install splash`, `start mlx <model>`, `stop llama-cpp`).
pub const LOCAL_RUN: CommandId = CommandId("local.run");
/// Asks for a child agent's whole conversation, aimed at [`child_address`].
pub const CHILD_REPLAY: CommandId = CommandId("agent.replay");
/// The text answers the question the child waits on.
pub const CHILD_ANSWER: CommandId = CommandId("agent.answer");
pub const CHILD_STOP: CommandId = CommandId("agent.stop");
/// Asks for the thread list now: with the link down, a request the client cannot write makes it
/// try the server at once instead of waiting out its backoff.
pub const RECONNECT: CommandId = CommandId("server.reconnect");

const fn row(
    id: CommandId,
    title: &'static str,
    key: Option<&'static str>,
    kinds: &'static [Kind],
) -> Command {
    Command {
        id,
        title,
        key,
        menu: Some("Thread"),
        kinds,
        route: Route::Wire,
    }
}

/// The wire commands a person picks from a menu, a button or a key. The rest are run by
/// views as they open, close and send.
pub const COMMANDS: &[Command] = &[
    row(NEW, "New Chat", Some("cmd+n"), &[Kind::Place]),
    row(OPEN, "Open Thread", None, &[Kind::Thread]),
    row(CANCEL, "Stop", None, &[Kind::Thread]),
    row(PIN, "Pin Thread", Some("cmd+shift+p"), &[Kind::Thread]),
    row(SEEN, "Mark as Seen", None, &[Kind::Thread]),
    row(FORK, "Fork from Here", None, &[Kind::Message]),
    row(REWIND, "Rewind to Here", None, &[Kind::Message]),
    row(ALLOW, "Allow Once", Some("return"), &[Kind::Approval]),
    row(
        ALWAYS,
        "Always Allow the Narrowest Scope Yi Offers",
        Some("cmd+return"),
        &[Kind::Approval],
    ),
    row(DENY, "Deny", Some("escape"), &[Kind::Approval]),
    Command {
        id: RECONNECT,
        title: "Reconnect",
        key: None,
        menu: None,
        kinds: &[],
        route: Route::Wire,
    },
];

/// The blocks of a prompt: the words, then what each attached thing adds.
pub(crate) fn blocks(text: &str, attached: &[Thing]) -> Vec<Value> {
    let mut blocks = vec![json!({"type": "text", "text": text})];
    blocks.extend(attach::blocks(attached));
    blocks
}

/// The thing a command is aimed at, when it is of `kind`: its id.
fn aimed(target: &Target, kind: Kind) -> Option<&str> {
    match target {
        Target::Thing(address) if address.kind() == kind => Some(address.id()),
        Target::Thing(_) | Target::App | Target::Pane(_) => None,
    }
}

/// The address of a stored message, `yi://message/<thread>/<entry>`: what fork and rewind
/// are aimed at.
pub fn message_address(thread: &ThreadId, entry: &EntryId) -> Result<Address, AddressError> {
    Address::new(Kind::Message, format!("{thread}/{entry}"))
}

/// The address of one child agent of a thread, `yi://agent/<thread>/<agent>`: what the
/// child commands are aimed at.
pub fn child_address(thread: &ThreadId, child: &AgentId) -> Result<Address, AddressError> {
    Address::new(Kind::Agent, format!("{thread}/{child}"))
}

/// The thread and the child a [`child_address`] names.
pub fn child_of(target: &Target) -> Option<(ThreadId, AgentId)> {
    let (thread, child) = aimed(target, Kind::Agent)?.split_once('/')?;
    Some((ThreadId::new(thread), AgentId::new(child)))
}

/// The message a command is aimed at: the thread and the entry of its address.
fn message(target: &Target) -> Option<(ThreadId, EntryId)> {
    let (thread, entry) = aimed(target, Kind::Message)?.split_once('/')?;
    Some((ThreadId::new(thread), EntryId::new(entry)))
}

impl Wire {
    /// Carries out one wire command: the requests it makes go to `out`.
    pub(crate) fn run(
        &mut self,
        run: &Run,
        attached: &[Thing],
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let text = run.text.as_deref();
        match run.command {
            NEW | NEW_IMPROVED => {
                if let Some(cwd) = aimed(&run.target, Kind::Place) {
                    let picked = self.checkout.take().filter(|(project, _)| project == cwd);
                    let params = match picked {
                        Some((_, checkout)) => request::new_here(&checkout),
                        None => request::new_thread(cwd),
                    };
                    let id = self.call(request::NEW, params, at, out);
                    let first = text.map(|text| blocks(text, attached)).unwrap_or_default();
                    let set = std::mem::take(&mut self.starting);
                    self.first_prompt(&id, (first, run.command == NEW_IMPROVED), set, attached);
                }
            }
            CHECKOUT => {
                if let Some(project) = aimed(&run.target, Kind::Place) {
                    let picked = text.map(|path| (project.to_owned(), path.to_owned()));
                    self.checkout = picked;
                }
            }
            SKILLS_READ => {
                if let Some(cwd) = aimed(&run.target, Kind::Place) {
                    if self.skills.as_ref().is_none_or(|read| read.cwd != cwd) {
                        let (cwd, list) = (cwd.to_owned(), Ok(Vec::new()));
                        self.skills = Some(Skills { cwd, list, more: 0 });
                    }
                    self.call(request::SKILLS, request::skills(cwd), at, out);
                }
            }
            RECONNECT => {
                self.call(request::LIST, json!({}), at, out);
            }
            SETTINGS_READ => {
                self.call(request::SETTINGS, json!({}), at, out);
            }
            UPDATE_YI => {
                let none = ThreadId::new("");
                self.call(request::SLASH, request::slash(&none, "update"), at, out);
            }
            MANAGE_READ => {
                self.call(request::EXT_LIST, json!({}), at, out);
            }
            MANAGE_ACT => {
                let params = text.and_then(|text| serde_json::from_str::<Value>(text).ok());
                if let Some(params) = params {
                    self.call(request::EXT_ACT, params, at, out);
                }
            }
            LOGIN => {
                let params = text.and_then(|text| serde_json::from_str::<Value>(text).ok());
                if let Some(params) = params {
                    self.call(request::LOGIN, params, at, out);
                }
            }
            SETTINGS_WRITE => {
                // Invariant: a saved default may change what a new thread starts on; unknown again.
                self.defaults.clear();
                if let (Some(setting), Some(text)) = (aimed(&run.target, Kind::Setting), text) {
                    // A value that is not JSON is the text itself: `high`, not `"high"`.
                    let value = serde_json::from_str(text).unwrap_or_else(|_| Value::from(text));
                    let was = self.exchange(setting, value.clone());
                    let params = request::set_default(setting, value, was);
                    self.call(request::SET_DEFAULT, params, at, out);
                }
            }
            LOCAL_RUN => {
                let args = text.unwrap_or("status");
                self.call(request::LOCAL, json!({"args": args}), at, out);
            }
            PAIR_SQUARE => {
                self.call(request::PAIR_CODE, json!({"square": true}), at, out);
            }
            ALLOW => self.choose(&run.target, Choice::Allow, out),
            ALWAYS => self.choose(&run.target, Choice::Always, out),
            DENY => self.choose(&run.target, Choice::Deny, out),
            ANSWER => {
                let ask = aimed(&run.target, Kind::Approval).map(ApprovalId::new);
                if let (Some(ask), Some(option)) = (ask, text) {
                    self.answer_with(&ask, option, out);
                }
            }
            // With the link down a cancelled answer reaches nobody and the ask would be lost.
            CANCEL_ASKS if matches!(self.link, Link::Up { .. }) => self.cancel(|_| true, out),
            CANCEL_ASKS => {}
            FORK => {
                if let Some((thread, entry)) = message(&run.target) {
                    let params = request::fork(&thread, &entry, text == Some("at"));
                    self.call(request::FORK, params, at, out);
                }
            }
            REWIND => {
                if let Some((thread, entry)) = message(&run.target) {
                    let params = request::rewind(&thread, &entry, text == Some("files"));
                    self.call(request::REWIND, params, at, out);
                }
            }
            PROMPT_AGAIN => {
                if let (Some((thread, entry)), Some(text)) = (message(&run.target), text) {
                    let params = request::rewind(&thread, &entry, false);
                    let id = self.call(request::REWIND, params, at, out);
                    if let Some(pending) = self.pending.get_mut(&id) {
                        pending.asked = Asked::Again {
                            thread,
                            text: text.to_owned(),
                            things: attached.to_vec(),
                        };
                    }
                }
            }
            CHILD_REPLAY | CHILD_STOP => {
                if let Some((thread, child)) = child_of(&run.target) {
                    let method = match run.command {
                        CHILD_STOP => request::CHILD_ABORT,
                        _ => request::CHILD_REPLAY,
                    };
                    self.call(method, request::of_child(&thread, &child), at, out);
                }
            }
            CHILD_ANSWER => self.answer_child(&run.target, text, at, out),
            // Aimed at no thread: New chat's pick, kept for the thread its words make.
            SET_OPTION if run.target == Target::App => {
                if let Some((option, value)) = text.and_then(|text| text.split_once('=')) {
                    self.starting.retain(|(kept, _)| kept != option);
                    self.starting.push((option.to_owned(), value.to_owned()));
                }
            }
            _ => {
                if let Some(thread) = aimed(&run.target, Kind::Thread).map(ThreadId::new) {
                    self.aim(run.command, &thread, text, attached, at, out);
                }
            }
        }
    }

    /// The commands aimed at one thread.
    fn aim(
        &mut self,
        command: CommandId,
        thread: &ThreadId,
        text: Option<&str>,
        attached: &[Thing],
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let (method, params) = match (command, text) {
            (OPEN, _) => return self.open(thread, at, out),
            (CLOSE, _) => return self.close(thread, at, out),
            (PROMPT, Some(text)) => {
                return self.prompt(thread, text.to_owned(), attached.to_vec(), at, out);
            }
            (CANCEL, _) => {
                // Invariant: words lent to a turn stay the server's until it gives them back or
                // shows them, so no refusal loses them. Newest first, as `reclaim` asks.
                let lent = self.steered.iter().filter(|held| !held.kept);
                let lent = lent.filter(|held| &held.thread == thread);
                let lent: Vec<String> = lent.map(|held| held.text.clone()).collect();
                for text in lent.iter().rev() {
                    self.unsteer(thread, text, Back::Sent, at, out);
                }
                if self.waits_unsent(thread) {
                    self.stopped.insert(thread.clone());
                }
                self.call(request::CANCEL, request::of_thread(thread), at, out);
                // ACP: the client answers the stopped turn's asks `cancelled`.
                let open = |ask: &Ask| &ask.thread == thread && ask.answer.is_none();
                return self.cancel(open, out);
            }
            (SEND_QUEUED, _) => {
                self.stopped.remove(thread);
                return self.release(at, out);
            }
            (SEEN, _) => (request::SEEN, request::of_thread(thread)),
            (PLAN_READ, _) => (request::PLAN, request::of_thread(thread)),
            (SAY, Some(text)) => {
                if let Some(told) = self.threads.get_mut(thread) {
                    told.answer(at, text.to_owned());
                }
                return;
            }
            (SUGGEST_DROP, _) => {
                let thread = self.thread(thread);
                (thread.suggestion, thread.recap_due) = (Suggestion::Quiet, None);
                return;
            }
            (REWRITE, Some(text)) => match rewrite::rewrite_params(thread, text) {
                Some(params) => {
                    self.thread(thread).rewritten = None;
                    (request::REWRITE, params)
                }
                None => return,
            },
            (REWRITE_LENGTH, Some(text)) => match rewrite::rewrite_length_params(thread, text) {
                Some(params) => (request::REWRITE_LENGTH, params),
                None => return,
            },
            (STEER, Some(text)) => {
                self.thread(thread).suggestion = Suggestion::Quiet;
                let id = self.call(request::STEER, request::steer(thread, text), at, out);
                let before = self.pending.get(&id).map(|pending| pending.before.clone());
                return self.steered.push(Held {
                    thread: thread.clone(),
                    text: text.to_owned(),
                    before: before.unwrap_or_default(),
                    gone: false,
                    kept: false,
                });
            }
            (UNQUEUE | TAKE_BACK, Some(text)) => {
                let boxed = command == TAKE_BACK;
                let to = if boxed { Back::Boxed } else { Back::Dropped };
                match self.unsent(thread, text) {
                    Some(later) if boxed => {
                        put_back(&mut self.thread(thread).prefill, &later.text);
                    }
                    Some(_) => {}
                    None => self.unsteer(thread, text, to, at, out),
                }
                return;
            }
            (SLASH, Some("recap")) => return self.ask_recap(thread, false, at, out),
            (SLASH, Some(line)) => (request::SLASH, request::slash(thread, line)),
            (SECRET_ASK, Some(name)) => return self.secret_ask(thread, name, at),
            (LIMITS_ASK, Some(of)) => {
                self.shut();
                self.limits = Some(Limits {
                    thread: thread.clone(),
                    of: of.to_owned(),
                    read: Read::Asked,
                });
                (request::QUOTA, request::quota(thread, of))
            }
            (LIMITS_CLOSE, _) => return self.limits = None,
            (WATCH_LIST, _) => {
                let shown = self.watching.take();
                let shown = shown.filter(|shown| shown.thread == *thread);
                self.shut();
                self.watching = Some(Watching {
                    thread: thread.clone(),
                    jobs: shown.and_then(|shown| shown.jobs),
                    sure: None,
                    said: None,
                });
                (request::HOST, request::watch(thread, "list", None))
            }
            (WATCH_CHECK | WATCH_STOP, Some(id)) => {
                let shown = self.watching.as_mut();
                let Some(shown) = shown.filter(|shown| shown.thread == *thread) else {
                    return;
                };
                shown.said = None;
                let sure = shown.sure.take();
                let stop = command == WATCH_STOP;
                if stop && sure.as_deref() != Some(id) {
                    return shown.sure = Some(id.to_owned());
                }
                let verb = if stop { "cancel" } else { "check" };
                (request::HOST, request::watch(thread, verb, Some(id)))
            }
            (WATCH_CLOSE, _) => return self.watching = None,
            (SECRET_DROP, _) => return self.secret = None,
            (SECRET_KEEP, Some(value)) => {
                let ticket = self.ticket();
                let Some(secret) = self.secret.as_mut().filter(|s| s.thread == *thread) else {
                    return;
                };
                if matches!(secret.state, Given::Sent(_)) {
                    return;
                }
                // A key of several lines pasted into the one-line field would lose its breaks.
                let why = match value.trim().lines().count() {
                    0 => Some("a secret needs a value".to_owned()),
                    1 => None,
                    lines => Some(format!("a secret is one line, and this has {lines}")),
                };
                if let Some(why) = why {
                    return secret.state = Given::Refused(why);
                }
                secret.state = Given::Sent(ticket);
                let params = request::secret(thread, secret.name.as_str(), value);
                (request::SECRET, params)
            }
            (SET_OPTION, Some(text)) => match text.split_once('=') {
                Some((option, value)) => {
                    let params = request::set_option(thread, option, value);
                    (request::SET_OPTION, params)
                }
                None => return,
            },
            (PIN, _) => {
                let known = self.threads.get(thread);
                let pinned = known.and_then(|thread| thread.pinned);
                let cwd = known.map_or("", |thread| thread.cwd.as_str());
                (request::PIN, request::pin(thread, pinned.is_none(), cwd))
            }
            // A command this table lacks, or one that needs words and has none.
            _ => return,
        };
        self.call(method, params, at, out);
    }

    /// One card at a time stands over the box: opening one closes whichever is open.
    fn shut(&mut self) {
        (self.secret, self.limits, self.watching) = (None, None, None);
    }

    fn secret_ask(&mut self, thread: &ThreadId, name: &str, at: Millis) {
        if name.is_empty() {
            let usage = "usage: /secret <name>, for example /secret github.token";
            return self.thread(thread).answer(at, usage.to_owned());
        }
        match yi_types::secret::SecretName::parse(name) {
            Ok(name) => {
                self.shut();
                self.secret = Some(Secret {
                    thread: thread.clone(),
                    name,
                    state: Given::Typing,
                });
            }
            Err(why) => self.thread(thread).answer(at, format!("/secret: {why}")),
        }
    }

    pub(crate) fn unsteer(
        &mut self,
        thread: &ThreadId,
        text: &str,
        back: Back,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let id = self.call(request::UNSTEER, request::steer(thread, text), at, out);
        if let Some(pending) = self.pending.get_mut(&id)
            && let Asked::Unsteer { to, .. } = &mut pending.asked
        {
            *to = back;
        }
    }

    /// Sends a prompt, or keeps it until the thread takes one.
    pub(crate) fn prompt(
        &mut self,
        thread: &ThreadId,
        text: String,
        things: Vec<Thing>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        self.thread(thread).suggestion = Suggestion::Quiet;
        let given = things.iter().map(|thing| thing.address.clone());
        self.gave(thread, given);
        if self.busy(thread) {
            let thread = thread.clone();
            return self.later.push(Later {
                thread,
                text,
                things,
            });
        }
        let blocks = blocks(&text, &things);
        self.call(request::PROMPT, request::prompt(thread, &blocks), at, out);
    }

    pub(crate) fn gave(&mut self, thread: &ThreadId, things: impl IntoIterator<Item = Address>) {
        self.sent
            .extend(things.into_iter().map(|thing| (thing, thread.clone())));
    }

    /// A view starts showing a thread. Its branch is asked for only if this app does not
    /// follow it already, so two views of one thread make one resume.
    fn open(&mut self, id: &ThreadId, at: Millis, out: &mut Vec<Request>) {
        let up = matches!(self.link, Link::Up { .. });
        let thread = self
            .threads
            .entry(id.clone())
            .or_insert_with(|| Thread::new(id.clone()));
        thread.views = thread.views.saturating_add(1);
        let apart = matches!(thread.sync, Sync::Apart | Sync::Broken);
        let unseen = thread.unseen() > 0;
        // While the link is down nothing can be asked; coming up resumes what views show.
        if apart && up {
            self.resume(id, at, out);
        }
        if unseen && up {
            self.call(request::SEEN, request::of_thread(id), at, out);
            self.ask_recap(id, true, at, out);
        }
    }

    /// A view stops showing a thread. Once none shows it, its asks are answered `cancelled`;
    /// with the link down they stay, since an answer that cannot be sent would lose them.
    fn close(&mut self, id: &ThreadId, at: Millis, out: &mut Vec<Request>) {
        let up = matches!(self.link, Link::Up { .. });
        let Some(thread) = self.threads.get_mut(id) else {
            return;
        };
        thread.views = thread.views.saturating_sub(1);
        thread.left = at;
        if thread.views == 0 && up {
            self.cancel(|ask| &ask.thread == id, out);
        }
    }

    /// Answers the ask a command is aimed at: one by its address, or the oldest still
    /// waiting, of a thread or of all.
    fn choose(&mut self, target: &Target, choice: Choice, out: &mut Vec<Request>) {
        let ask = match target {
            Target::Thing(address) if address.kind() == Kind::Approval => {
                self.asks.iter().find(|ask| ask.id.as_str() == address.id())
            }
            Target::Thing(address) if address.kind() == Kind::Thread => self
                .waiting()
                .find(|ask| ask.thread.as_str() == address.id()),
            Target::Thing(_) => None,
            Target::App | Target::Pane(_) => self.waiting().next(),
        };
        if let Some(id) = ask.map(|ask| ask.id.clone()) {
            self.answer(&id, choice, out);
        }
    }

    /// Answers the question a child waits on, by the id the server noted it under.
    fn answer_child(
        &mut self,
        target: &Target,
        text: Option<&str>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let (Some((thread, child)), Some(text)) = (child_of(target), text) else {
            return;
        };
        let agents = self.threads.get(&thread).map(|t| t.agents.as_slice());
        let agent = agents.unwrap_or_default().iter().find(|a| a.id == child);
        let Some((question, _)) = agent.and_then(|agent| agent.question()) else {
            return;
        };
        let params = request::answer_child(&thread, &child, question, text);
        self.call(request::CHILD_ANSWER, params, at, out);
    }

    /// Remembers the options and prompt a new thread is given as soon as the server made it.
    fn first_prompt(
        &mut self,
        id: &RequestId,
        first: (Vec<Value>, bool),
        set: Vec<(String, String)>,
        attached: &[Thing],
    ) {
        if let Some(Asked::New {
            first: slot,
            improve,
            set: options,
            things,
            ..
        }) = self.pending.get_mut(id).map(|pending| &mut pending.asked)
        {
            ((*slot, *improve), *options) = (first, set);
            *things = attached.iter().map(|thing| thing.address.clone()).collect();
        }
    }
}
