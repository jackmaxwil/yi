//! Debugger pane: source with marks, controls, side lists and a console. The host runs the
//! debugger; this draws what it told and asks it for what a person presses.

pub mod console;
pub mod desc;
pub mod fields;
pub mod pane;
pub mod rows;
pub mod source;
pub mod states;

pub use pane::DEF;
