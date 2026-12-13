//! Child agents, one level deep, as the server reports them.

use yi_types::subagent::{
    ChildActivity, ChildExit, ChildFlag, ChildId, ChildStatus, ChildTrail, ChildUpdate,
};

use yi_types::agent_row::Run;
pub use yi_types::agent_row::{Facts, ROWS, Standing, sentence, split};
use yi_types::message::{AgentMessage, Attribution, HostSource};
use yi_types::status_mark::StatusMark;

use crate::ids::{AgentId, Millis};
use crate::reduce::turns::{CallId, Transcript};
use crate::row::Dot;

/// Child agents one thread keeps; past it a new one is not added.
pub const MAX_AGENTS: usize = 1024;

/// One agent a thread started.
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub id: AgentId,
    /// The agent whose stream reported it; none when the thread itself did.
    pub parent: Option<AgentId>,
    /// Its status, activity, counts, cost, flag, role and task, as the server last said.
    pub update: ChildUpdate,
    /// When this app first and last heard of it.
    pub first_seen: Millis,
    pub last_seen: Millis,
    /// Since when it has waited on the user or been stuck.
    pub flagged: Option<Millis>,
    /// What it said and did, from its own events.
    pub transcript: Transcript,
    /// The parent's step that started it, once the parent's trail names it.
    pub spawned_by: Option<CallId>,
    /// The server said it has no such child when its conversation was asked for.
    pub gone: bool,
}

/// What a live child is doing, as the server last said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doing {
    Waiting,
    Writing,
    Executing,
    /// An activity a newer server named.
    Other,
}

/// Why a child is flagged; `Other` is a state a newer server named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    NeedsYou,
    Stuck,
    Other,
}

/// The dot a standing's mark is drawn as: asking is the hollow ring, stuck the filled need.
pub fn dot(standing: Standing) -> Dot {
    match standing.mark() {
        StatusMark::NeedsYou => Dot::Ask,
        StatusMark::Stuck => Dot::Need,
        StatusMark::Failed => Dot::Fail,
        StatusMark::Working => Dot::Work,
        StatusMark::DoneUnseen => Dot::Done,
        StatusMark::Idle | StatusMark::Unknown => Dot::Idle,
    }
}

impl Agent {
    /// What its table row is read from; `last_call` is its latest call as one line.
    pub fn facts<'a>(&'a self, last_call: Option<&'a str>) -> Facts<'a> {
        let said = &self.update;
        let run = match (&said.exit, &said.status) {
            (Some(ChildExit::Completed), _) | (None, ChildStatus::Completed) => Run::Done,
            (None, ChildStatus::Running) if self.gone => Run::Failed,
            (None, ChildStatus::Running) => Run::Running,
            (Some(_), _) | (None, ChildStatus::Error | ChildStatus::Other(_)) => Run::Failed,
        };
        let outcome = match said.exit {
            Some(ChildExit::Interrupted) => Some("stopped"),
            Some(ChildExit::Reaped) => Some("reaped"),
            Some(ChildExit::Repossessed) => Some("revoked"),
            Some(ChildExit::Completed | ChildExit::Failed { .. } | ChildExit::Other) => None,
            None => self.gone.then_some("ended"),
        };
        Facts {
            name: &said.name,
            run,
            flag: said.flag.as_ref(),
            activity: &said.activity,
            begun: said.tool_use_count > 0 || said.token_count > 0,
            last_call,
            answer: said.answer_preview.as_deref(),
            error: said.error.as_deref(),
            outcome,
        }
    }

    pub fn doing(&self) -> Doing {
        match self.update.activity {
            ChildActivity::Waiting => Doing::Waiting,
            ChildActivity::Writing => Doing::Writing,
            ChildActivity::Executing => Doing::Executing,
            ChildActivity::Other(_) => Doing::Other,
        }
    }

    /// How its run ended, in a word; none while it runs.
    pub fn ended(&self) -> Option<&'static str> {
        let exit = match &self.update.exit {
            Some(exit) => exit,
            None if self.update.status == ChildStatus::Running && !self.gone => return None,
            None => return Some("ended"),
        };
        Some(match exit {
            ChildExit::Completed => "finished",
            ChildExit::Failed { .. } => "failed",
            ChildExit::Interrupted => "stopped",
            ChildExit::Reaped => "reaped",
            ChildExit::Repossessed => "taken back",
            ChildExit::Other => "ended",
        })
    }

    /// The question it waits on, as the server notes it (`asks <id>: <words>`): id and words.
    pub fn question(&self) -> Option<(&str, &str)> {
        match &self.update.flag {
            Some(ChildFlag::NeedsYou { note }) => note.strip_prefix("asks ")?.split_once(": "),
            Some(ChildFlag::Stuck { .. } | ChildFlag::Other) | None => None,
        }
    }

    pub fn flag(&self) -> Option<Flag> {
        self.update.flag.as_ref().map(|flag| match flag {
            ChildFlag::NeedsYou { .. } => Flag::NeedsYou,
            ChildFlag::Stuck { .. } => Flag::Stuck,
            ChildFlag::Other => Flag::Other,
        })
    }
}

/// A child's ending as the host tells its parent: `[subagent <name> (<id>) <verb>…]`, the
/// verb as the host's exit reading words it.
pub fn told(message: &AgentMessage) -> Option<(String, AgentId, ChildExit)> {
    let AgentMessage::User {
        attribution: Attribution::Host(HostSource::Lifecycle),
        ..
    } = message
    else {
        return None;
    };
    let text = message.plain_text();
    let head = text.lines().next()?.strip_prefix("[subagent ")?;
    let (name, rest) = head.strip_suffix(']')?.split_once(" (")?;
    let (id, verb) = rest.split_once(") ")?;
    let exit = match verb.split(';').next()? {
        "finished" => ChildExit::Completed,
        "interrupted" => ChildExit::Interrupted,
        "reaped" => ChildExit::Reaped,
        "repossessed" => ChildExit::Repossessed,
        "failed" | "ended" => ChildExit::Other,
        _ => return None,
    };
    Some((name.to_owned(), AgentId::new(id), exit))
}

/// Takes a child's ending from its notice where no update said it.
/// Incident: a child whose update never came read "Starting", its clock running, a day on.
pub(crate) fn ended(agents: &mut [Agent], (name, id, exit): (String, AgentId, ChildExit)) {
    let Some(agent) = agents.iter_mut().find(|agent| agent.id == id) else {
        return;
    };
    if agent.update.exit.is_some() {
        return;
    }
    if agent.update.name == id.as_str() {
        agent.update.name = name;
    }
    agent.update.status = match exit {
        ChildExit::Completed => ChildStatus::Completed,
        _ => ChildStatus::Error,
    };
    agent.update.exit = Some(exit);
}

/// What is known of a child before the server has said anything about it but its name.
fn unreported(id: &AgentId, name: &str) -> ChildUpdate {
    ChildUpdate {
        id: ChildId(id.as_str().to_owned()),
        name: name.to_owned(),
        status: ChildStatus::Running,
        activity: ChildActivity::Waiting,
        tool_use_count: 0,
        token_count: 0,
        cost: None,
        answer_preview: None,
        error: None,
        exit: None,
        flag: None,
        session: None,
        role: None,
        task: None,
        elapsed_ms: None,
    }
}

/// The agent `id` of `agents`, added if there is room and it is new.
pub(crate) fn agent<'a>(
    agents: &'a mut Vec<Agent>,
    id: &AgentId,
    at: Millis,
) -> Option<&'a mut Agent> {
    let found = agents.iter().position(|agent| &agent.id == id);
    let index = match found {
        Some(index) => index,
        None if agents.len() >= MAX_AGENTS => return None,
        None => {
            agents.push(Agent {
                id: id.clone(),
                parent: None,
                update: unreported(id, id.as_str()),
                first_seen: at,
                last_seen: at,
                flagged: None,
                transcript: Transcript::default(),
                spawned_by: None,
                gone: false,
            });
            agents.len().saturating_sub(1)
        }
    };
    agents.get_mut(index)
}

/// Takes the server's latest word on a child; `parent` is the child whose stream said it.
pub(crate) fn report(
    agents: &mut Vec<Agent>,
    update: ChildUpdate,
    parent: Option<AgentId>,
    at: Millis,
) {
    let id = AgentId::new(update.id.as_str());
    let Some(agent) = agent(agents, &id, at) else {
        return;
    };
    agent.flagged = match (&update.flag, agent.flagged) {
        (Some(_), since) => since.or(Some(at)),
        (None, _) => None,
    };
    agent.last_seen = at;
    agent.parent = parent.or(agent.parent.take());
    agent.update = update;
}

/// Takes a line of the trail a thread keeps of its children: what a replay knows of the
/// ones that ended before this app was looking.
pub(crate) fn trail(agents: &mut Vec<Agent>, trail: ChildTrail, at: Millis) {
    match trail {
        ChildTrail::Spawned(spawned) => {
            let id = AgentId::new(spawned.id.as_str());
            let Some(agent) = agent(agents, &id, at) else {
                return;
            };
            if agent.update.name == id.as_str() {
                agent.update.name = spawned.name;
            }
            agent.update.role = agent.update.role.take().or(spawned.role);
            agent.update.task = agent.update.task.take().or(spawned.task);
            agent.update.session = agent.update.session.take().or(Some(spawned.session));
            agent.spawned_by = spawned.spawned_by.map(CallId::new);
        }
        ChildTrail::Ended(ended) => {
            let id = AgentId::new(ended.id.as_str());
            let Some(agent) = agent(agents, &id, at) else {
                return;
            };
            // A child the server still reports on is newer than its trail.
            if agent.update.exit.is_some() {
                return;
            }
            agent.update.status = match ended.exit {
                ChildExit::Completed => ChildStatus::Completed,
                ChildExit::Failed { .. }
                | ChildExit::Interrupted
                | ChildExit::Reaped
                | ChildExit::Repossessed
                | ChildExit::Other => ChildStatus::Error,
            };
            agent.update.exit = Some(ended.exit);
            agent.update.error = ended.error;
            agent.update.token_count = ended.tokens;
            agent.update.elapsed_ms = ended.elapsed_ms;
            agent.update.cost = ended.cost;
            agent.update.answer_preview = ended.answer_preview;
            agent.last_seen = agent.last_seen.max(at);
        }
        ChildTrail::Other => {}
    }
}
