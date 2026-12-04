//! A host request an ACP client sends as data (`_yi/host`), run as one its own cell would send.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Map, Value};
use yi_kernel::client::HostFuture;

use super::KernelService;

tokio::task_local! {
    static CLIENT: String;
}

thread_local! {
    static CLIENT_THREAD: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The id of the client request running here, or None for a cell's or the model's.
pub(crate) fn current() -> Option<String> {
    CLIENT
        .try_with(Clone::clone)
        .ok()
        .or_else(|| CLIENT_THREAD.with(|held| held.borrow().clone()))
}

pub(crate) fn from_client() -> bool {
    current().is_some()
}

/// The tool call id an ask about a client request's command carries, so the client can tell
/// the ask is its own request's.
pub(crate) fn asking_id() -> String {
    current()
        .map(|id| format!("_yi/host:{id}"))
        .unwrap_or_default()
}

pub(crate) fn as_client<T>(client: Option<String>, work: impl FnOnce() -> T) -> T {
    let was = CLIENT_THREAD.with(|held| held.replace(client));
    let out = work();
    CLIENT_THREAD.with(|held| *held.borrow_mut() = was);
    out
}

/// Counts a client's cell or request while it runs; a drop, abort included, releases it.
pub(crate) struct ClientHold<'a>(&'a AtomicUsize);

impl<'a> ClientHold<'a> {
    pub(crate) fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for ClientHold<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Runs a judged cell as a client's: it names no model cell, so its `tool.call`s are refused and
/// a child it spawns names no spawner.
struct ClientBridge(Arc<KernelService>);

impl yi_tools::KernelBridge for ClientBridge {
    fn execute_cell(
        &self,
        code: &str,
        _call_id: &str,
        cancelled: &yi_tools::CancelFlag,
        recovery_dir: Option<&std::path::Path>,
    ) -> Result<yi_tools::KernelCellOutcome, String> {
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|_| "ipython requires a tokio runtime".to_owned())?;
        handle.block_on(self.0.client_cell(code, cancelled, recovery_dir))
    }
}

/// The `ipython` tool a client's cell is judged as, by the session's own adapter (#2518).
pub(crate) fn cell_tool(service: Arc<KernelService>) -> Arc<dyn yi_tools::Tool> {
    Arc::new(ClientCell(yi_tools::IpythonTool {
        contained: service.contained(),
        bridge: Arc::new(ClientBridge(service)),
        calls: None,
    }))
}

/// Judged as the model's `ipython`, but its ask carries the code: no model turn shows the call,
/// and the client ties the ask to the cell it sent by it.
struct ClientCell(yi_tools::IpythonTool);

impl yi_tools::Tool for ClientCell {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn description(&self) -> &str {
        self.0.description()
    }

    fn schema(&self) -> Value {
        self.0.schema()
    }

    fn kind(&self) -> yi_tools::ToolKind {
        self.0.kind()
    }

    fn irreversible(&self, input: &Map<String, Value>) -> bool {
        self.0.irreversible(input)
    }

    fn preview(&self, input: &Map<String, Value>, _cwd: &std::path::Path) -> Option<String> {
        input.get("code").and_then(Value::as_str).map(str::to_owned)
    }

    fn execute(
        &self,
        input: Map<String, Value>,
        context: &yi_tools::ToolContext,
    ) -> yi_tools::ToolOutput {
        self.0.execute(input, context)
    }
}

impl KernelService {
    pub(crate) async fn client_cell(
        &self,
        code: &str,
        cancelled: &yi_tools::CancelFlag,
        recovery_dir: Option<&std::path::Path>,
    ) -> Result<yi_tools::KernelCellOutcome, String> {
        let _held = ClientHold::new(&self.user_cells);
        self.execute_async(code, cancelled, recovery_dir, None)
            .await
    }

    /// A host request a client sent as data, dispatched as one from its own cell: counted as a
    /// client's cell while it runs, and a child it spawns names no model cell as its spawner.
    pub fn client_request(
        self: &Arc<Self>,
        (verb, request): (&str, String),
        payload: Map<String, Value>,
    ) -> Option<HostFuture> {
        let service = Arc::clone(self);
        let future = self.options.host.dispatch(verb, payload)?;
        Some(Box::pin(CLIENT.scope(request, async move {
            let _held = ClientHold::new(&service.user_cells);
            future.await
        })))
    }
}

impl crate::goal::GoalService {
    /// An ACP client's `_yi/goal`: a client's goal, whose check meets the gate a `_yi/host`
    /// request's does (#2518).
    pub fn act_for_client(
        &self,
        params: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<serde_json::Value, String> {
        as_client(Some("_yi/goal".to_owned()), || self.act(params))
    }
}
