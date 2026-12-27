//! The phone and tablet app: Desktop's model and panes in one window, joined to a host's daemon.
//! Everything but the binary's `main` builds and tests on a Mac and on Linux.
#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

pub mod cache;
pub mod hosts;
pub mod link;
pub mod push;
pub mod root;
pub mod scenes;
pub mod start;
