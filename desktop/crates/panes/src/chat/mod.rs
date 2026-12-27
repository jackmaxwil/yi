//! Chat pane: the conversation, the approval card and the composer.

pub mod approval;
pub mod composer;
mod did;
pub mod messages;
mod notices;
pub mod orb;
pub mod pace;
pub mod pane;
mod pictures;
pub(crate) mod plan;
pub mod question;
pub(crate) mod read;
pub(crate) mod recap;
pub mod states;
pub mod tools;
pub mod tray;
pub(crate) mod waits;
pub mod work;

pub use pane::DEF;
