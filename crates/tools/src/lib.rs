#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]
mod builtins;
pub mod checkpoint;
pub mod diff;
mod document;
mod exec;
mod grep;
pub mod hashline;
pub mod ignore;
mod ipython;
pub mod jobs;
mod objects;
mod orient;
pub mod plugin;
#[cfg(test)]
#[path = "../../types/tests/support/poll.rs"]
mod poll;
mod process;
mod redact;
pub mod reduce;
mod renames;
pub mod ripwire;
pub mod sandbox;
#[cfg(test)]
#[path = "../../types/tests/support/scratch.rs"]
mod scratch;
pub mod search;
mod spawn;
pub mod spell;
mod spill;
mod steer;
mod syntax;
pub mod task;
#[cfg(test)]
#[path = "../../types/tests/support/threads.rs"]
mod threads;
mod tool;
mod values;

use std::sync::Arc;

pub use builtins::{
    BashTool, WriteTool, command_segments, list_files, timed_out_note, wall_refusal, walled,
};
pub use checkpoint::{Change, ChangeKind, CheckpointError, Checkpoints, TreeId, copy_index};
pub use diff::{GitPatch, patch};
pub use document::{Converter, DEFAULT_TIMEOUT, Documents, INPUT_CEILING};
pub use exec::{SkippedExecTool, discover_exec_tools};
pub use grep::{GrepTool, line_matcher};
pub use ipython::{CellCalls, CellSpill, IpythonTool, KernelBridge, KernelCellOutcome};
pub use ipython::{cell_output, shell_cell};
pub use jobs::{JobId, JobReport, LiveOutput, MAX_TIMEOUT_SECS, Run, run_or_background};
pub use objects::{Object, objects as repo_objects};
pub use orient::{
    GATES, GUIDE as GET_CONTEXT_GUIDE, GetContextTool, RoutedGetContextTool, SemanticNeighborhood,
    SemanticProvider, defined_name, schema as get_context_schema,
};
pub use process::{
    BEGAN, Below, CommandCapture, HostRefused, OUTPUT_CAP, Program, Signal, command, command_lines,
    cwds_of, days_from_civil, descendants, edit_file, end_group, git_root, group_runs,
    group_signal, host_command, host_path, keyless_command, person_git, quoted, run_captured,
    run_captured_until, run_locked, run_told, runs, spawn_reaped, spill_path,
};
pub use redact::{Redactor, SecretHit, find_secrets};
pub use reduce::{Involuntary, Reduced, VIEW_CEILING, reduce, rerun, view};
pub use renames::{Origin, RENAMES_RAW, Renames};
pub use sandbox::{
    CHANGED_KEPT, HOST_NOTES, PutBack, Sandbox, SandboxRefusal, SealBroken, denial_hint,
    exit_zero_note, host_adds, host_writes, kernel_cell_note, nested_sandbox_note, put_back_words,
    read_walk_row, refusal_rows, reseal, restore_sealed, restored_since, sandbox_refusal,
    set_wrapper, verify_seal, walk_row, writes_sealed,
};
pub use spawn::{FirstUse, Spawn, SpawnFn, SpawnRefused, forget_first_use, register_first_use};
pub use spill::private_dir;
/// The spill root's name under `~/.yi`, one dir per session inside it, before spills moved into
/// the family board; walled sessions still may not read it (D340).
pub const SPILLS: &str = "spills";
/// The dir beside it every session shared before spills were per session (D316).
pub const FLAT_SPILLS: &str = "tool-output";
pub use tool::{
    CancelFlag, DETAIL_CAP, FileChange, Fuse, READ_FILE_CAP, Tool, ToolContext, ToolKind,
    ToolOutput, cut_row, error_output, error_output_kind, glob_head, overwrite, require_str,
    shape_only, text_output,
};

pub fn builtin_tools() -> Vec<Arc<dyn Tool>> {
    builtin_tools_with(false, None)
}

/// `freeform_grammar` opts the edit tool into [`Tool::freeform`]: a grammar
/// the provider rejects fails every request carrying the tool, not just edits.
pub fn builtin_tools_with(
    freeform_grammar: bool,
    documents: Option<Documents>,
) -> Vec<Arc<dyn Tool>> {
    let state = hashline::tool::shared_hashline_state();
    hashline::tool::lock_state(&state).documents = documents;
    vec![
        Arc::new(hashline::tool::HashlineReadTool::new(Arc::clone(&state))),
        Arc::new(hashline::tool::HashlineEditTool {
            state: Arc::clone(&state),
            freeform_grammar,
        }),
        Arc::new(WriteTool {
            hashline: Some(Arc::clone(&state)),
        }),
        Arc::new(GrepTool {
            hashline: Some(Arc::clone(&state)),
        }),
        Arc::new(BashTool {
            hashline: Some(state),
            ..Default::default()
        }),
        Arc::new(GetContextTool),
    ]
}
