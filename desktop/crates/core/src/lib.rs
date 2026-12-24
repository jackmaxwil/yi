//! Everything with no pixels: the model, its one `step`, feeds, the grid, addresses, commands,
//! tokens and settings. Tested without a window.
#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

pub mod address;
pub mod command;
pub mod feed;
pub mod findings;
pub mod grid;
pub mod ids;
pub mod inbox;
pub mod json;
pub mod kind;
pub mod list;
pub mod model;
pub mod msg;
pub mod pane;
pub mod path;
pub mod reduce;
pub mod row;
pub mod settings;
pub mod tokens;
pub mod trace;
pub mod wire;

pub use yi_types::config::local_engine_of;
pub use yi_types::event::writes;
/// Yi's one span API, named apart from the Trace pane's [`trace`]: the console times its
/// frames, keys and clicks through the same names.
pub use yi_types::trace as spans;
