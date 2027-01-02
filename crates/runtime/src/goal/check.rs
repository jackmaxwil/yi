/// A check's command, its proxy lease, and what kills what a killed `docker exec` left running.
pub(crate) struct CheckShell {
    pub(crate) command: std::process::Command,
    pub(super) lease: Option<crate::egress::Lease>,
    pub(super) sweep: Option<String>,
    /// A one-shot container is removed after every run, a green one too, not only a killed one.
    pub(super) removes: bool,
    pub(super) noted: Option<yi_tools::runs::Run>,
}

/// Runs a check to its capture, holding its lease until then. Invariant: a check past its deadline
/// is swept before it reads as settled, or what it started goes on writing the tree.
pub(crate) fn captured(
    shell: CheckShell,
    stdin: Option<Vec<u8>>,
    cancelled: &yi_tools::CancelFlag,
) -> Result<yi_tools::CommandCapture, String> {
    let cap = yi_tools::OUTPUT_CAP;
    let mut capture = yi_tools::run_captured(shell.command, stdin, cancelled, cap)?;
    capture.rows = shell
        .lease
        .map(crate::egress::Lease::revoke)
        .unwrap_or_default();
    if let (true, Some(sweep)) = (capture.cancelled || shell.removes, &shell.sweep) {
        match yi_tools::jobs::run_sweep_within(sweep, Some(yi_tools::jobs::SWEEP_BOUND)) {
            yi_tools::jobs::SweepOutcome::Completed => {}
            failed => {
                capture.rows.push(match failed {
                    yi_tools::jobs::SweepOutcome::Failed(reason) => format!(
                        "[… the container sweep {reason}; what a killed call left may still write the tree]"
                    ),
                    _ => "[… the container sweep did not finish inside SWEEP_BOUND (5 s); what a killed call left may still write the tree]"
                        .to_owned(),
                });
                if let Some(noted) = shell.noted {
                    noted.give_up();
                }
            }
        }
    }
    Ok(capture)
}

impl super::GoalService {
    /// A client's request runs no command the gate refuses: each is judged before anything is
    /// stored or run, as a `bash` call with that command would be.
    pub(super) fn judged(&self, commands: &[String]) -> Result<(), String> {
        let gate = (self.gate.get()).filter(|_| crate::kernel::client::from_client());
        match gate.and_then(|gate| commands.iter().find_map(|command| gate(command))) {
            Some(refused) => Err(format!(
                "the check is refused before it runs on the host: {refused}"
            )),
            None => Ok(()),
        }
    }

    /// Every command a completion runs: the goal's check and each check a recorded row names.
    pub(super) fn completion_checks(&self, goal: &yi_types::goal::Goal) -> Vec<String> {
        let plan = (!goal.discoveries.is_empty())
            .then(|| self.read_plan().ok())
            .flatten();
        let named = goal.discoveries.iter().filter_map(|row| {
            let id = row.violates_check_of.as_ref()?;
            crate::plan::todo_check(plan.as_ref()?, id.as_str())
        });
        goal.check.iter().cloned().chain(named).collect()
    }
}
