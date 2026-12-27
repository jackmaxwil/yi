//! What an ending means to the parent: its typed cause, and the one call that carries on from it.

use yi_types::graph;
use yi_types::message::StopReason;
use yi_types::subagent::{ChildExit, FailClass};
use yi_types::telemetry::ErrorClass;

use super::{ChildRecord, INTERRUPTED};
use crate::session::AgentSession;

pub(super) fn failed(
    class: FailClass,
    error: impl std::fmt::Display,
) -> (ChildExit, Option<String>) {
    (ChildExit::Failed { class }, Some(error.to_string()))
}

/// Incident: a woken child whose save failed ended with no reply, and was reported with the ending
/// of the run before it: this reads only the last settled run's own reply.
pub(super) fn exit_of(session: &AgentSession) -> (ChildExit, Option<String>) {
    let died = (session.kernel_service()).is_some_and(|kernel| kernel.take_death());
    if died {
        return failed(FailClass::KernelDeath, "its kernel died under a cell");
    }
    let out_of_clock = session.deadline().is_some_and(|clock| clock.winding_down());
    let stopped = |unstopped| match (session.cancelled(), out_of_clock) {
        (true, _) => (ChildExit::Interrupted, Some("cancelled".to_owned())),
        (_, true) => failed(
            FailClass::Deadline,
            "the deadline ended the run before its task did",
        ),
        _ => unstopped,
    };
    let last = session.last_reply();
    let stopped_short =
        |stop: &StopReason| matches!(stop, StopReason::Aborted | StopReason::ToolUse);
    let whole = (last.as_ref()).is_some_and(|last| !stopped_short(&last.stop));
    if let Some(said) = session.save_failure().filter(|_| !whole) {
        return failed(FailClass::Unsaved, said);
    }
    let Some(last) = last else {
        return stopped(failed(
            FailClass::Provider,
            "the run ended before the model replied",
        ));
    };
    match last.stop {
        StopReason::Error => {
            let said = last.error;
            let said = said.unwrap_or_else(|| "child run ended with an error".to_owned());
            failed(FailClass::Provider, said)
        }
        StopReason::Aborted => (ChildExit::Interrupted, Some(INTERRUPTED.to_owned())),
        _ if last.cut => failed(
            FailClass::OutputLimit,
            "its replies kept reaching the output limit, so the run was given up",
        ),
        StopReason::ToolUse => stopped((ChildExit::Completed, None)),
        _ => (ChildExit::Completed, None),
    }
}

fn provider(error: &str) -> &'static str {
    let class = ErrorClass::from_provider_text(error);
    match class {
        ErrorClass::ProviderQuota | ErrorClass::RefusalNoKey => graph::CHILD_UNROUTED,
        ErrorClass::TransportHttp(401..=404) => graph::CHILD_UNROUTED,
        ErrorClass::TransportHttp(_) if !class.is_transport() => graph::CHILD_REFUSED,
        ErrorClass::Provider(kind) if kind == "refusal" => graph::CHILD_REFUSED,
        _ => graph::CHILD_OPEN,
    }
}

fn fact(exit: ChildExit, error: &str) -> Option<&'static str> {
    Some(match exit {
        ChildExit::Interrupted => graph::CHILD_STEER,
        ChildExit::Failed { class } => match class {
            FailClass::Provider => provider(error),
            FailClass::KernelDeath => graph::CHILD_KERNEL,
            FailClass::OutputLimit => graph::CHILD_CUT,
            FailClass::Unsaved => graph::CHILD_OPEN,
            FailClass::RefusedSpawn => graph::CHILD_CLOSED,
            FailClass::Deadline | FailClass::LeaseSpent => graph::CHILD_SPENT,
            // A child's own verdict on its work, or its check's: it needs an answer, not a nudge.
            FailClass::RedCheck | FailClass::Other => graph::CHILD_STEER,
        },
        ChildExit::Completed | ChildExit::Reaped | ChildExit::Repossessed | ChildExit::Other => {
            return None;
        }
    })
}

/// Whether the wire or the provider's server failed, rather than the request, its route or a
/// limit on it: asking again is then the whole remedy.
pub(super) fn dropped(error: &str) -> bool {
    let class = ErrorClass::from_provider_text(error);
    // Longer than the restart window, so a run carried on from one would end in the next for ever.
    let silent = error.contains(yi_types::telemetry::READ_DEADLINE_SPENT);
    !silent && class.is_transport() && !matches!(class, ErrorClass::TransportHttp(409 | 429))
}

/// Whether the same transcript would only be refused again.
pub(super) fn refuses(exit: ChildExit, error: Option<&str>) -> bool {
    let fact = fact(exit, error.unwrap_or_default());
    matches!(fact, Some(graph::CHILD_REFUSED | graph::CHILD_CLOSED))
}

impl ChildRecord {
    pub(crate) fn next_call(&self) -> Option<String> {
        // A revoked child is admitted no new work, so no call to it is named.
        let exit = self.exit.filter(|_| self.lease.revoked.is_none())?;
        let fact = fact(exit, self.error.as_deref().unwrap_or_default())?;
        let fact = if self.remote {
            graph::CHILD_CLOSED
        } else {
            fact
        };
        Some(crate::affordance::next(
            "rlm.wait",
            &[fact],
            &self.session_name,
        ))
    }
}
