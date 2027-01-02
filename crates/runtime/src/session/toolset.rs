use std::sync::Arc;

use super::AgentSession;

impl AgentSession {
    pub fn set_lsp_tool(&self, tool: Arc<crate::lsp_tool::LspTool>) {
        super::fill(&self.lsp, tool);
    }

    pub fn lsp_tool(&self) -> Option<Arc<crate::lsp_tool::LspTool>> {
        self.lsp.lock().ok().and_then(|slot| slot.clone())
    }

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
        let waits = tools.iter().any(|tool| tool.name() == "wait");
        let (todos, proof) = (self.todos_handle(), crate::ride::Proof::default());
        self.gated(tools, (auto_background, waits), None)
            .map(|tool| crate::ride::Ride::wrap(tool, Arc::clone(&todos), Arc::clone(&proof)))
            .collect()
    }

    /// A cell an ACP client sends: the session's own gate judges it as the model's `ipython`
    /// call, then it runs as a client's cell, stopped by its own flag or the session's.
    pub async fn client_cell(
        &self,
        call_id: &str,
        code: &str,
        cancelled: yi_tools::CancelFlag,
    ) -> yi_loop::ToolOutcome {
        let tool = (self.kernel_service()).map(crate::kernel::client::cell_tool);
        let flag = Some(Arc::clone(&cancelled));
        let Some(gated) = tool.and_then(|tool| self.gated(vec![tool], (None, false), flag).next())
        else {
            let result = yi_loop::tool::error_tool_result("no kernel is attached");
            return yi_loop::ToolOutcome {
                result,
                is_error: true,
            };
        };
        let args = serde_json::Map::from_iter([("code".to_owned(), code.into())]);
        let signal = yi_loop::interrupt::InterruptSignal::default();
        settled(gated.execute(call_id, args, &signal).await, cancelled())
    }

    fn gated(
        &self,
        tools: Vec<Arc<dyn yi_tools::Tool>>,
        (auto_background, waits): (Option<std::time::Duration>, bool),
        cancel: Option<yi_tools::CancelFlag>,
    ) -> impl Iterator<Item = Arc<dyn yi_loop::AgentTool>> {
        let cwd = (self.tool_cwd.lock().ok()).and_then(|slot| slot.clone());
        let (cwd, permission) = (cwd.unwrap_or_default(), self.permission_broker());
        let spills = self.shared.spills.lock().ok().and_then(|dir| dir.clone());
        let selector = self.selector.lock().ok().and_then(|slot| slot.clone());
        let (rules, wall, store) = (self.rules_engine(), self.wall(), self.store_handle());
        let (shared, ext) = (Arc::downgrade(&self.shared), self.ext_hook());
        let owner = self.job_owner();
        let task_sink = self.task_sink();
        let secret = self.secret_broker.clone();
        let handoff = Arc::clone(&self.front.handoff);
        let desk = self.desk.lock().ok().and_then(|desk| desk.clone());
        tools.into_iter().map(move |tool| {
            let cancelled = cancel.clone().unwrap_or_else(|| {
                let shared = std::sync::Weak::clone(&shared);
                // The deadline cancels like Esc, a last word early: bash dies, the cell stops.
                Arc::new(move || {
                    (shared.upgrade())
                        .is_none_or(|shared| shared.signal.is_fired() || shared.last_word_due())
                })
            });
            let adapter =
                crate::tools::ToolAdapter::new(tool, cwd.clone(), cancelled, permission.clone());
            Arc::new(
                adapter
                    .with_auto_background(auto_background)
                    .with_waits(waits)
                    .with_rules(rules.clone())
                    .with_wall(wall.clone())
                    .with_spills(spills.clone())
                    .with_selector(selector.clone())
                    .with_transcript(store.clone())
                    .with_job_owner(owner)
                    .with_task_sink(task_sink.clone())
                    .with_extensions(Some(ext.clone()))
                    .with_secret_broker(secret.clone())
                    .with_nudge(desk.as_ref().map(|desk| Arc::clone(&desk.nudge)))
                    .with_handoff(Arc::clone(&handoff)),
            ) as Arc<dyn yi_loop::AgentTool>
        })
    }
}

/// Invariant: a cancel only names a cell it cut: one that finished, its output whole, keeps it.
fn settled(outcome: yi_loop::ToolOutcome, cancelled: bool) -> yi_loop::ToolOutcome {
    if !(cancelled && outcome.is_error) {
        return outcome;
    }
    let aborted = yi_types::event::ToolErrorKind::Aborted;
    let why = "Operation aborted: the client cancelled the cell";
    yi_loop::ToolOutcome {
        result: yi_loop::tool::error_tool_result_kind(why, aborted),
        is_error: true,
    }
}

#[cfg(test)]
mod tests {
    /// Dies with a cancel landing after a cell finished replacing its real output, or one that
    /// cut a running cell leaving its partial error as the cell's last word.
    #[test]
    fn a_cancel_names_only_a_cell_it_cut() {
        let done = |text: &str, is_error| yi_loop::ToolOutcome {
            result: yi_loop::tool::error_tool_result(text),
            is_error,
        };
        let text = |outcome: yi_loop::ToolOutcome| {
            yi_types::message::join_text(&outcome.result.content, "")
        };
        assert_eq!(text(super::settled(done("42", false), true)), "42");
        assert_eq!(
            text(super::settled(done("[cell aborted]", true), false)),
            "[cell aborted]"
        );
        let cut = text(super::settled(done("[cell aborted]", true), true));
        assert!(cut.contains("cancelled the cell"), "{cut}");
    }
}
