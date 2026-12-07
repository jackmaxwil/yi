use std::sync::Arc;

use super::AgentSession;

impl AgentSession {
    pub fn use_tools(
        &mut self,
        tools: Vec<Arc<dyn yi_tools::Tool>>,
        cwd: std::path::PathBuf,
        permission: Option<Arc<crate::permission::PermissionBroker>>,
    ) {
        self.use_tools_with_background(tools, cwd, permission, None);
    }

    pub fn use_tools_with_background(
        &mut self,
        tools: Vec<Arc<dyn yi_tools::Tool>>,
        cwd: std::path::PathBuf,
        permission: Option<Arc<crate::permission::PermissionBroker>>,
        auto_background: Option<std::time::Duration>,
    ) {
        if let Ok(mut slot) = self.permission.lock() {
            slot.clone_from(&permission);
        }
        if let Ok(mut slot) = self.tool_cwd.lock() {
            *slot = Some(cwd);
        }
        if let Some(broker) = &permission {
            self.wire_broker(broker);
        }
        self.set_tools(self.adapters(tools, auto_background));
    }

    pub(crate) fn adapters(
        &self,
        tools: Vec<Arc<dyn yi_tools::Tool>>,
        auto_background: Option<std::time::Duration>,
    ) -> Vec<Arc<dyn yi_loop::AgentTool>> {
        let cwd = (self.tool_cwd.lock().ok()).and_then(|slot| slot.clone());
        let (cwd, permission) = (cwd.unwrap_or_default(), self.permission_broker());
        let spills = self.spills.lock().ok().and_then(|dir| dir.clone());
        let selector = self.selector.lock().ok().and_then(|slot| slot.clone());
        let hooks = crate::claude_hooks::Attached::of(self.claude_hooks(&cwd));
        let waits = tools.iter().any(|tool| tool.name() == "wait");
        let (todos, proof) = (self.todos_handle(), crate::ride::Proof::default());
        tools
            .into_iter()
            .map(|tool| {
                let shared = Arc::clone(&self.shared);
                // The deadline cancels like Esc, a last word early: bash dies, the cell stops.
                let cancelled: yi_tools::CancelFlag =
                    Arc::new(move || shared.signal.is_fired() || shared.last_word_due());
                Arc::new(
                    crate::tools::ToolAdapter::new(
                        tool,
                        cwd.clone(),
                        cancelled,
                        permission.clone(),
                    )
                    .with_auto_background(auto_background)
                    .with_waits(waits)
                    .with_rules(self.rules_engine())
                    .with_wall(self.wall())
                    .with_spills(spills.clone())
                    .with_selector(selector.clone())
                    .with_transcript(self.store_handle())
                    .with_job_owner(self.shared.job_owner)
                    .with_task_sink(self.task_sink())
                    .with_extensions(Some(self.ext_hook()))
                    .with_claude_hooks(hooks.clone()),
                ) as Arc<dyn yi_loop::AgentTool>
            })
            .map(|tool| crate::ride::Ride::wrap(tool, Arc::clone(&todos), Arc::clone(&proof)))
            .collect()
    }
}
