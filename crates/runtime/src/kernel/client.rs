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

impl KernelService {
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
