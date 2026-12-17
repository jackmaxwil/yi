use std::sync::atomic::Ordering;

use yi_permission::PermissionMode;
use yi_types::permission::Answerer;

use super::ask::PermissionAsk;
use super::{CallOutcome, Containment, PermissionBroker};

impl PermissionBroker {
    pub(crate) fn note_auto_refusal(&self) -> String {
        if self.mode() != PermissionMode::Auto {
            return String::new();
        }
        let count = self
            .consecutive_refusals
            .fetch_add(1, Ordering::SeqCst)
            .saturating_add(1);
        if count >= 3 {
            "\npermission circuit-breaker: no more tool calls this turn; give the final answer with the outstanding remedy".to_owned()
        } else {
            String::new()
        }
    }

    pub fn refusal_limit_reached(&self) -> bool {
        self.consecutive_refusals.load(Ordering::SeqCst) >= 3
    }

    pub(super) fn auto_uncertain(
        &self,
        reason: String,
        tool_call_id: &str,
        command: Option<&str>,
        display: &str,
        canonical: &str,
        refusal: Option<&yi_tools::SandboxRefusal>,
    ) -> CallOutcome {
        let tool_name = "bash";
        if let Some(refusal) = refusal {
            let failed = match refusal {
                yi_tools::SandboxRefusal::Path(path) => {
                    format!("the previous contained run refused {}", path.display())
                }
                yi_tools::SandboxRefusal::Scopes(scopes) => {
                    format!("the previous contained run refused {}", scopes.join(" "))
                }
            };
            return self.auto_agent(
                format!("{reason}; {failed}"),
                "Move the refused write under the working tree or tmp; auto never widens it.",
            );
        }
        if self.sandbox.is_none() {
            return self.auto_agent(
                format!("{reason}; no sandbox can contain this uncertain call"),
                "Keep the target inside the working tree or use Ask mode in an interactive session.",
            );
        }
        if self.answered(canonical) {
            return self.auto_agent(
                format!("{reason}; this call was already refused"),
                "Do not retry the same call.",
            );
        }
        let Some(approver) = self.approver.get() else {
            self.remember_refusal(canonical, false);
            return CallOutcome {
                allowed: true,
                reason: format!("{reason}; ran contained automatically"),
                containment: self.containment_with(None),
            };
        };
        let ask = PermissionAsk {
            title: "uncertain call",
            description: &reason,
            patch: None,
            changes: &[],
            grants: &[],
            tool_call_id: Some(tool_call_id),
            stop: self.stop.get(),
            agent: self.agent.get().map(String::as_str),
        };
        let cwd = self.cwd.to_string_lossy();
        let call = crate::classifier::Call {
            tool: tool_name,
            display,
            command,
            reason: &reason,
            cwd: &cwd,
        };
        match approver.judge(&call) {
            crate::classifier::Judgement::Allow(safe) => {
                self.remember_refusal(canonical, false);
                self.settle(tool_call_id, &ask, true, Answerer::Classifier);
                CallOutcome {
                    allowed: true,
                    reason: format!(
                        "{reason}; classifier approved this contained run (P(safe) {safe:.2})"
                    ),
                    containment: self.containment_with(None),
                }
            }
            _ => {
                self.remember_refusal(canonical, true);
                self.settle(tool_call_id, &ask, false, Answerer::Classifier);
                self.auto_agent(
                    format!("{reason}; the classifier did not approve contained execution"),
                    "Pick a narrower command or run this in Ask mode in an interactive session.",
                )
            }
        }
    }

    pub(super) fn auto_agent(&self, reason: String, remedy: &str) -> CallOutcome {
        self.refusal(
            reason,
            yi_permission::RecoverableBy::Agent,
            remedy.to_owned(),
        )
    }

    pub(super) fn refusal(
        &self,
        reason: String,
        recoverable_by: yi_permission::RecoverableBy,
        remedy: String,
    ) -> CallOutcome {
        let circuit = self.note_auto_refusal();
        CallOutcome {
            allowed: false,
            containment: Containment::Uncontained,
            reason: format!(
                "{reason}\nrecoverable_by: {}\nremedy: {remedy}{circuit}",
                recoverable_by.as_str()
            ),
        }
    }
}
