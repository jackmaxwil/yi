//! Every integration test of the crate in one binary, so an edit below yi-cli links one test
//! binary here, not 12. Cargo.toml sets `autotests = false`, so a new file here runs only
//! once it has a line below.

#[path = "support/acp_schema.rs"]
mod acp_schema;
#[path = "../../types/tests/support/catalog_cache.rs"]
mod catalog_cache;
#[path = "support/config_option.rs"]
mod config_option;
#[path = "support/daemon.rs"]
mod daemon;
#[path = "support/gateway.rs"]
mod gateway;
#[path = "../../types/tests/support/loopback.rs"]
mod loopback;
mod lsp_wire;
#[path = "../../runtime/tests/support/play.rs"]
mod play;
#[path = "support/prompt_slots.rs"]
mod prompt_slots_support;
#[path = "support/pty.rs"]
mod pty;
#[path = "../../types/tests/support/real_git.rs"]
mod real_git;
#[path = "support/reaped.rs"]
mod reaped;
#[path = "../../types/tests/support/recorded_read.rs"]
mod recorded_read;
#[path = "../../types/tests/support/repo.rs"]
mod repo;
#[path = "support/rpc.rs"]
mod rpc;
#[path = "../../types/tests/support/scratch.rs"]
mod scratch;
#[path = "support/session_files.rs"]
mod session_files;
#[path = "../../types/tests/support/threads.rs"]
mod threads;
#[path = "../../tui/tests/support/tool_cell.rs"]
mod tool_cell_support;
#[path = "../../types/tests/support/usage_record.rs"]
mod usage_record;
#[path = "support/workspace.rs"]
mod workspace;
#[path = "support/yi_bin.rs"]
mod yi_bin;

mod acp_check;
mod acp_client_tools;
mod acp_host;
mod acp_lsp;
mod acp_protocol;
mod app_gaps;
mod ask_check;
mod ask_drive;
mod bind_home;
mod bind_remote;
mod browser;
mod catalog_live;
mod cli_surfaces;
mod client_signals;
mod commit_console;
mod commit_wire;
mod config_shadow;
mod console_code;
mod console_debug;
mod console_drive;
mod console_editor;
mod console_timeline;
mod container_root;
mod custom_providers;
mod daemon_send;
mod daemon_words;
mod debug_wire;
mod draft_wire;
mod health_cli;
mod history_wire;
mod host_file;
mod host_pair;
mod install_script;
mod journeys;
mod kill_ps;
mod kimi_login;
mod lanes_unlock;
mod launch_wall;
mod mcp_cli;
mod mcp_oauth;
mod monkey;
mod plan_cli;
mod plan_ops;
mod python_sdk;
mod remote_attach;
mod remote_child;
mod remote_login;
mod rewrite_drive;
mod root_words;
mod rpc_protocol;
mod search_wire;
mod second_machine;
mod secret_box;
mod secret_broker;
mod secret_reads;
mod secret_verbs;
mod secret_wire;
mod self_repair;
mod serve_daemon;
mod serve_handover;
mod serve_pty;
mod serve_signals;
mod session_ends;
mod settle_wire;
mod tests_wire;
mod tool_import;
mod trial_load;
mod tui_cells;
mod tui_drive;
#[cfg(target_os = "linux")]
mod yi_contain;
