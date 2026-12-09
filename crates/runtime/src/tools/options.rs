use super::{Arc, PathBuf, ToolAdapter};
impl ToolAdapter {
    pub(crate) fn with_claude_hooks(
        mut self,
        hooks: Option<crate::claude_hooks::Attached>,
    ) -> Self {
        self.hooks = hooks;
        self
    }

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
}
