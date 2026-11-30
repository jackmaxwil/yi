//! A host request an ACP client sends as data (`_yi/host`), run as one its own cell would send.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Map, Value};
use yi_kernel::client::HostFuture;

use crate::kernel::KernelService;

tokio::task_local! {
    static CLIENT: ();
}

thread_local! {
    static CLIENT_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn from_client() -> bool {
    CLIENT.try_with(|_| ()).is_ok() || CLIENT_THREAD.with(std::cell::Cell::get)
}

pub(crate) fn as_client<T>(client: bool, work: impl FnOnce() -> T) -> T {
    let was = CLIENT_THREAD.with(|flag| flag.replace(client));
    let out = work();
    CLIENT_THREAD.with(|flag| flag.set(was));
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
        verb: &str,
        payload: Map<String, Value>,
    ) -> Option<HostFuture> {
        let service = Arc::clone(self);
        let future = self.options.host.dispatch(verb, payload)?;
        Some(Box::pin(CLIENT.scope((), async move {
            let _held = ClientHold::new(&service.user_cells);
            future.await
        })))
    }
}
