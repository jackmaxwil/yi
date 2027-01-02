//! Code viewer pane: an open file on the code surface.

mod bars;
pub mod begin;
pub mod edit;
mod find;
pub(crate) mod head;
pub mod help;
pub mod pane;
pub mod past;
mod place;
pub mod refs;
mod settle;
pub mod states;

pub use pane::DEF;
