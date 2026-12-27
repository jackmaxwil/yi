//! Hosts pane: the machines boxes run on and the boxes on each, as a tree over the `hosts` feed.

pub mod desc;
pub mod pane;
pub mod states;

pub use pane::DEF;
#[cfg(test)]
mod tests;
