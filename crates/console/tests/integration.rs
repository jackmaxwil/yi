//! Every integration test of the crate in one binary, so an edit below yi-console links one test
//! binary here, not 9. Cargo.toml sets `autotests = false`, so a new file here runs only
//! once it has a line below.

#[path = "../../types/tests/support/scratch.rs"]
mod scratch;

mod browser;
mod chrome;
mod copy;
mod drive;
mod editor_view;
mod keys;
mod notebook_cut;
mod notebook_text;
mod quit_flush;
mod redraw;
mod review;
mod sessions;
#[path = "../../types/tests/support/threads.rs"]
mod threads;
