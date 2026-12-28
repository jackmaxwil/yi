use super::{Arc, PathBuf, ToolAdapter};
impl ToolAdapter {
    pub fn with_job_owner(mut self, owner: yi_tools::jobs::JobOwner) -> Self {
        self.job_owner = Some(owner);
        self
    }

    pub fn with_task_sink(mut self, sink: Option<yi_tools::task::TaskSink>) -> Self {
        self.task_sink = sink;
        self
    }

    pub fn with_spills(mut self, dir: Option<PathBuf>) -> Self {
        self.spills = dir;
        self
    }

    pub fn with_selector(mut self, selector: Option<Arc<crate::select::Selector>>) -> Self {
        self.selector = selector;
        self
    }

    pub fn with_transcript(mut self, store: crate::goal::StoreHandle) -> Self {
        self.transcript = Some(store);
        self
    }

    pub fn with_extensions(mut self, ext: Option<crate::session::ExtHook>) -> Self {
        self.ext = ext;
        self
    }

    pub fn with_auto_background(mut self, limit: Option<std::time::Duration>) -> Self {
        self.auto_background = limit;
        self
    }

    pub fn with_waits(mut self, waits: bool) -> Self {
        self.waits = waits;
        self
    }

    pub fn with_wall(mut self, wall: crate::wall::Wall) -> Self {
        self.wall = wall;
        self
    }

    pub fn with_rules(mut self, rules: Option<Arc<crate::rules::RuleEngine>>) -> Self {
        self.rules = rules;
        self
    }

    pub(crate) fn with_handoff(mut self, seat: Arc<crate::handoff::Seat>) -> Self {
        self.handoff = Some(seat);
        self
    }

    pub(crate) fn with_nudge(mut self, nudge: Option<Arc<crate::advise::nudge::Nudge>>) -> Self {
        self.nudge = nudge;
        self
    }

    /// The row that points a reply at `advise`, in a session that has it.
    pub(super) fn second_look(
        &self,
        name: &str,
        args_json: &str,
        output: &yi_tools::ToolOutput,
    ) -> Option<String> {
        use crate::advise::nudge::Ended;
        let nudge = self.nudge.as_ref()?;
        let red = (output.result.details.get("exitCode"))
            .and_then(serde_json::Value::as_i64)
            .is_some_and(|code| code != 0);
        let ended = match (output.is_error, red) {
            (_, true) => Ended::Red,
            (true, false) => Ended::Refused,
            (false, false) => Ended::Ok,
        };
        let args = serde_json::from_str(args_json).ok()?;
        nudge.after(name, &args, &output.result.details, ended)
    }
}
