//! Every integration test of the crate in one binary, so an edit below yi-tools links one test
//! binary here, not 11. Cargo.toml sets `autotests = false`, so a new file here runs only
//! once it has a line below.

#[path = "../../types/tests/support/poll.rs"]
mod poll;
#[cfg(target_os = "macos")]
#[path = "../../types/tests/support/real_git.rs"]
mod real_git;
#[path = "../../types/tests/support/scratch.rs"]
mod scratch;

#[path = "support/seatbelt.rs"]
mod seatbelt;

mod bash;
mod checkpoint;
mod contain;
mod documents;
mod endings;
mod hashline_blocks;
mod hashline_parser;
mod hashline_patcher;
mod hashline_read;
mod kernel_cell;
mod orient;
mod paths;
mod program_values;
mod sandbox;
mod spell;
mod stop;
#[path = "../../types/tests/support/threads.rs"]
mod threads;
mod tools;
mod write_atomic;

/// Invariant: `--exact` matches the whole name path, which starts at the caller's file module.
fn exact_path(module_path: &str, name: &str) -> String {
    module_path.split_once("::").map_or_else(
        || name.to_owned(),
        |(_, module)| format!("{module}::{name}"),
    )
}
