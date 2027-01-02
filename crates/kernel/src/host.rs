//! What the process that holds a kernel answers for it, and lets go of when it ends.
use std::future::Future;
use std::pin::Pin;

use serde_json::{Map, Value};

pub type HostReply = Result<Map<String, Value>, String>;

pub type HostFuture = Pin<Box<dyn Future<Output = HostReply> + Send>>;

/// Host-side dispatch for `host.request` comms (design §9.2). Returning `None`
/// means the type is not registered and errors rather than replying.
pub trait HostHandlers: Send + Sync {
    fn dispatch(&self, request_type: &str, payload: Map<String, Value>) -> Option<HostFuture>;

    /// The kernel is about to end: what only waits on its behalf is answered now, so its save
    /// and its running cell do not wait for it.
    fn closing(&self, _end: &KernelEnd) {}

    /// A handle a kernel opened dies with the kernel, so whatever the host is
    /// holding for it is dropped here; a host holding nothing needs no body.
    fn retire(&self, _end: &KernelEnd) {}

    /// Ends every program the kernel process `pid` started, on a thread that may block.
    fn end_tree(&self, _pid: u32) {}
}

/// Why a kernel's host side is let go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KernelEnd {
    /// The next kernel takes over its jobs.
    Replaced,
    /// Nothing of it goes on; the words say why, to whoever loses something.
    Stopped(String),
}

pub const CRASHED: &str = "the kernel process ended by itself";
/// Nothing but the system, or a person, sends a signal that no program can refuse.
pub const KILLED: &str = "the kernel process was killed, most likely for memory";
