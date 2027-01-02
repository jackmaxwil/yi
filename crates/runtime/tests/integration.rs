//! Every integration test of the crate but the two gate harnesses (behavior, request_budget),
//! in one binary. As 62 binaries each linked its own copy of the stack, so an edit to yi-types
//! relinked all of them: 71 of the 173 CPU-seconds that rebuild cost. Cargo.toml sets
//! `autotests = false`, so a new file here runs only once it has a line below.
mod advise_e2e;
mod affordance;
mod answer_turn;
#[path = "support/archive.rs"]
mod archive;
mod ask_user;
mod branch_diff;
mod breakpoints;
mod brief_report;
mod brief_split;
mod cache_miss;
mod caps_runtime;
mod catalog_refresh;
mod channel_e2e;
mod check_probe;
#[path = "support/checker.rs"]
mod checker;
mod checkpoint_turns;
mod child_continue;
mod child_ending;
mod child_forks;
mod child_shape;
mod child_trail;
mod child_transcript;
mod claims;
mod classifier_e2e;
mod client_read;
mod commit;
mod compaction_answer;
mod compaction_faux;
mod compaction_kept;
mod debug;
mod debug_marks;
mod documents;
mod draft;
mod effort_session;
mod egress;
mod environment;
mod ext_e2e;
mod family;
mod family_cache;
#[path = "support/faux_model.rs"]
mod faux_model;
mod fetch_grep;
mod fetch_session;
mod find_replace;
mod gate;
mod gate_battery;
mod git_lane;
mod goal_e2e;
mod harness;
mod health_fold;
mod host_facts;
mod hosts;
mod image_update;
mod injection_canary;
mod instruction_addresses;
mod ipython_faux;
mod kept_rules;
mod kernel_across_sessions;
mod kernel_data_surface;
mod kernel_lane;
mod kernel_lifecycle;
mod kernel_sandbox;
mod kernel_tools;
mod lanes;
mod lease_e2e;
mod lent_tool;
mod levers;
mod lsp_life;
mod lsp_live;
mod lsp_safety;
mod lsp_service;
mod manage_providers;
mod memo;
mod memory_inject;
mod memory_journal;
mod merge_tree;
mod noclip;
mod node;
#[path = "support/own.rs"]
mod own;
mod permission_auto;
mod permission_scope;
mod plan_arms;
mod plan_authority;
mod plan_capacity;
mod plan_declare;
mod plan_e2e;
mod plan_errors;
mod plan_fuzz;
mod plan_import;
mod plan_journal;
mod plan_ledger;
mod plan_ops;
mod plan_program;
mod plan_readers;
mod plan_recovery;
mod plan_rows;
mod plan_timer;
mod plan_trace;
mod plan_vectors;
mod plan_verify;
mod plan_walkthrough;
mod plan_why;
mod plan_worktree;
#[path = "support/play.rs"]
mod play;
mod plugin_tree;
mod prompt_drift;
mod prompts;
mod provider_keys;
mod reader_e2e;
mod reader_retry;
mod reap_kernel;
mod recap;
mod recipes;
#[path = "../../types/tests/support/recorded.rs"]
mod recorded;
mod recursion_e2e;
mod reminder_zone;
#[path = "../../types/tests/support/repo.rs"]
mod repo;
mod requests_e2e;
mod retention;
mod rewind_branch;
mod rollup;
mod route_record;
mod rules_e2e;
mod sandbox_seam;
mod schedule_e2e;
mod schedule_unit;
mod schema;
#[path = "../../types/tests/support/scratch.rs"]
mod scratch;
#[path = "../../tools/tests/support/seatbelt.rs"]
mod seatbelt_support;
mod secret_capture;
mod session_faux;
mod session_mail;
mod session_tools;
mod settle;
mod settle_commit;
mod settle_edges;
mod settle_replace;
mod settle_writes;
mod skills_e2e;
mod snapshot_e2e;
mod spec_e2e;
mod subagent;
mod subagent_fuzz;
mod supervisor;
#[path = "support/family.rs"]
mod support;
mod tailnet;
mod task_board;
mod task_register;
mod task_store;
mod telemetry;
mod testing;
#[path = "../../types/tests/support/threads.rs"]
mod threads;
mod timeline;
mod title;
mod todo_check;
mod todo_coupling;
mod todo_drive;
mod todo_e2e;
#[path = "../../types/tests/support/todo_hint.rs"]
mod todo_hint;
mod todo_mirror;
mod todo_ride;
mod tree_verbs;
mod trial;
mod two_yis;
mod undo_to;
#[path = "support/unflushed.rs"]
mod unflushed;
#[path = "support/upstream.rs"]
mod upstream;
#[path = "../../types/tests/support/usage_record.rs"]
mod usage_record;
mod wait_tool;
mod wall_e2e;
mod wall_entries;
mod wall_network;
mod wall_table;
mod wall_trees;
mod warm_checks;
mod watcher_e2e;
mod web_search;
#[path = "support/wiring.rs"]
mod wiring;
mod worker_prompt;
mod workspace_binding;
#[path = "support/worktree.rs"]
mod worktree;
mod write_scope;
#[path = "../../cli/tests/support/yi_bin.rs"]
mod yi_bin;

/// A real `pytest -v` run (#1153): 32,955 B, its FAILED row at line 223 of 419 and the verdict
/// last, past the view's 16 KiB ceiling and, as JSON, past a channel message's cap.
pub const RED_PYTEST: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../tools/tests/fixtures/reduce/pytest-verbose-one-failure.txt"
);
