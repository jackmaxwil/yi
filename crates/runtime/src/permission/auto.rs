use super::{CallOutcome, Containment, PermissionBroker};

impl PermissionBroker {
    pub(crate) fn note_auto_refusal(&self) -> String {
        String::new()
    }

    pub fn refusal_limit_reached(&self) -> bool {
        false
    }

    pub(super) fn auto_uncertain(&self, reason: String) -> CallOutcome {
        if self.sandbox.is_none() {
            return CallOutcome {
                allowed: true,
                reason: format!("{reason}; no sandbox exists, auto ran it directly"),
                containment: Containment::Uncontained,
            };
        }
        CallOutcome {
            allowed: true,
            reason: format!("{reason}; ran contained automatically"),
            containment: self.containment_with(None),
        }
    }

    pub(super) fn refusal(
        &self,
        reason: String,
        recoverable_by: yi_permission::RecoverableBy,
        remedy: String,
    ) -> CallOutcome {
        CallOutcome {
            allowed: false,
            containment: Containment::Uncontained,
            reason: format!(
                "{reason}\nrecoverable_by: {}\nremedy: {remedy}",
                recoverable_by.as_str()
            ),
        }
    }
}
