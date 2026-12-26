//! One module per pane. Most are descriptions over an engine in `yd-ui`.
#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]
#[cfg(test)]
#[path = "../../../../crates/types/tests/support/dice.rs"]
mod dice;
#[cfg(test)]
pub(crate) mod test_support;

pub mod agents;
pub mod assets;
pub mod changes;
pub mod chat;
pub mod chat_doc;
pub mod code_view;
pub mod compact;
pub mod containers;
pub mod copy;
pub mod daemons;
pub mod debugger;
pub mod design;
pub mod far;
pub mod files;
pub mod findings;
pub mod has;
pub mod hosts;
pub mod ipython;
pub mod live_page;
pub mod logs;
pub mod lsp;
pub mod new_chat;
pub mod notifications;
pub mod plugin_kit;
pub mod plugins;
pub mod registry;
pub mod remote;
pub mod report;
pub mod script_pane;
pub mod search;
pub mod settings;
pub mod starts;
pub mod terminal;
pub mod testing;
pub mod themes;
pub mod thread_list;
pub mod trace;
pub mod vms;
pub mod web;
