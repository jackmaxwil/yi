#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

pub mod admission;
pub mod advise;
pub mod affordance;
mod annotate;
mod answer;
mod args;
pub mod ask_user;
mod browser_host;
pub mod cache_miss;
mod cell_live;
pub mod checkpoint;
pub mod classifier;

mod client_tool;
pub mod commit;
pub mod compaction;
pub mod debug;
pub mod draft;
pub mod egress;
pub mod environment;
pub mod ext;
pub mod family;
pub mod fetch;
mod file_cache;
pub mod find;
pub mod gate;
pub mod goal;
pub mod handoff;
pub mod hangup;
pub mod harness;
pub mod health;
pub mod history;
pub mod host;
pub mod hosts;
pub mod image;
pub mod journal;
pub mod kernel;
mod kernel_bootstrap;
mod kernel_doctor;
mod kernel_state;
pub mod kernel_tools;
mod kernel_variables;
pub mod lane;
pub mod lease;
pub mod levers;
mod listed;
pub mod local;
pub mod lsp_distribution;
pub mod lsp_semantic;
pub mod lsp_service;
pub mod lsp_tool;
mod mail;
pub mod mailbox;
pub mod manage;
pub mod mcp_page;
pub mod memory;
pub mod node;
mod packed;
pub mod page_host;
pub mod permission;
pub mod place;
pub mod plan;
pub mod plugin;
pub mod post;
pub mod provider;
pub mod push;
pub mod quota_view;
pub mod recap;
mod reclaim;
pub mod reload;
pub mod retention;
pub mod rewind;
pub mod rewrite;
pub mod ride;
pub mod rollup;
pub mod rules;
pub mod run_close;
pub mod runs;
pub mod schedule;
pub mod schema;
#[cfg(test)]
#[path = "../../types/tests/support/scratch.rs"]
mod scratch;
pub mod secret;
pub mod select;
pub mod session;
pub mod session_tools;
pub mod settings;
mod show;
pub mod skills;
pub mod slash;
pub mod spec;
pub mod spend;
pub mod stop;
pub mod subagent;
pub use subagent::tree::{discard_session_forks, held_forks, release_forks};
pub mod suggest;
pub mod tailnet;
pub mod task;
pub mod telemetry;
#[cfg(test)]
#[path = "../tests/support/archive.rs"]
mod test_archive;
pub mod testing;
#[cfg(test)]
#[path = "../../types/tests/support/threads.rs"]
mod threads;
pub mod timeline;
pub mod title;
pub mod todo;
pub mod tools;
mod visual_check;
pub use visual_check::snapshot as visual_snapshot;
pub use yi_browser::{MAX_FENCE, fits as fence_fits, visual_fences};
pub mod wait;
pub use tools::{DEFERRED, is_deferred};
mod wake;
pub mod wall;
pub mod web_search;
pub mod wiring;
pub mod workspace;

pub use checkpoint::{
    RecordedCheckpoint, Scope, Turn, UndoOutcome, describe_undo, over_budget, preview, recorded,
    restore_files, restore_scoped, snapshots_off_row, take_snapshots_off_row, turns, undo,
    undo_notes, undo_to, wire_turn_checkpoints,
};
pub use compaction::{CompactStatus, Compactor};

/// Hands the session a message for its transcript: the classifier's verdicts and the
/// extension host's reminders and late fragments ride it.
pub type Deliver = std::sync::Arc<dyn Fn(yi_types::message::AgentMessage) + Send + Sync>;
pub use client_tool::{ClientAnswer, ClientCall, ClientCaller, check_lent};
pub use ext::{ExtOptions, Host as ExtensionHost, Trust, TrustGate};
pub use handoff::{HandoffAsk, HandoffId, Passer};
pub use kernel::{
    HostRegistry, KernelService, KernelServiceOptions, compaction_notice, restore_notice_text,
};
pub use kernel_doctor::{
    doctor_boot, doctor_toolchain, listeners_detail, reachable_listeners, sandbox_listeners,
};
pub use mailbox::ParentLink;
pub use permission::{AskOutcome, Asker, PermissionAsk, PermissionBroker};
pub use place::{forget as remove_resting_box, forget_all as remove_resting_boxes};
pub use provider::{
    CATALOG_PROVIDERS, DEFAULT_REFRESH_HOURS, MODELS_DEV, ProviderStream, available_models,
    catalog_age, catalog_cache_dir, catalog_is_stale, catalog_list_url, catalog_needs_credential,
    catalog_rejected, dynamic_model_count, listed_models, pickable_models, pickable_models_cached,
    proxy_from_env, refresh_catalog, resolve_model, select_model, set_catalog_cache_dir,
    set_custom_providers, unlisted_providers, usable_routes, warm_routes,
};
pub use rewind::{BranchStub, Rewound, ensure_idle, rewind_to, summarize_branch};
pub use session::ending::Ending;
pub use session::{AgentSession, SessionConfig, SessionError, Status, next_event};
pub use show::{ShowAsk, Shower, tool as show_tool};
pub use skills::{Skill, skills_catalog};
pub use subagent::{
    ChildBuild, ChildFeed, ChildStatus, ChildUpdate, ChildView, PARENT_CLOSED, SubagentHost,
    SubagentHostOptions,
};
pub use telemetry::Telemetry;
pub use tools::ToolAdapter;
pub use wall::Wall;
pub use wiring::{RuntimeWiring, attach_runtime};
pub use yi_ai::auth;
pub use yi_ai::quota;
pub use yi_ai::recommend;
pub use yi_ai::request::ProxyConfig;
pub use yi_ai::roots;
pub use yi_ai::search;
pub use yi_ai::tls;
pub use yi_kernel::bootstrap::{python_root, unpack_embedded_python};
pub use yi_kernel::tarball;
pub use yi_session::replace_file;

/// Stops shell jobs whose reaper would otherwise end with this process.
pub fn kill_running_jobs() {
    testing::halt();
    yi_tools::jobs::registry().kill_running();
    testing::tidy();
}

/// None where the platform has no sandbox: a contained decision then degrades
/// to a question rather than to an unenforced allowance.
pub fn workspace_sandbox(
    cwd: &std::path::Path,
    home: &std::path::Path,
    session_dir: Option<&std::path::Path>,
) -> Option<yi_tools::Sandbox> {
    yi_tools::Sandbox::available()
        .then(|| yi_tools::Sandbox::for_workspace(cwd, home, session_dir).with_caches(home))
}

pub use yi_tools::set_wrapper as set_sandbox_wrapper;

static IDENTITY: std::sync::LazyLock<String> = crate::packed::packed!("identity");
static DOCTRINE: std::sync::LazyLock<String> = crate::packed::packed!("doctrine");
static DELEGATION: std::sync::LazyLock<String> = crate::packed::packed!("delegation");
static MEMORY_DOCTRINE: std::sync::LazyLock<String> = crate::packed::packed!("memory");
static UNATTENDED: std::sync::LazyLock<String> = crate::packed::packed!("unattended");
pub fn identity_fragment() -> &'static str {
    IDENTITY.as_str()
}

/// Stable text: it rides the cached prefix, so every byte is paid per turn.
pub fn doctrine_fragment() -> &'static str {
    DOCTRINE.as_str()
}

/// Attached only where [`ext::ExtOptions::can_delegate`]: a leaf never reads it.
pub fn delegation_fragment() -> &'static str {
    DELEGATION.as_str()
}

pub fn memory_doctrine_fragment() -> &'static str {
    MEMORY_DOCTRINE.as_str()
}

/// Rides the system prompt only when no asker is wired, so no person can answer.
pub fn unattended_fragment() -> &'static str {
    UNATTENDED.as_str()
}
pub use yi_ai::faux;
pub use yi_context::{Bytes, SourceBudgets, Truncated, reply_tokens};
pub use yi_loop::ExecutionMode;
pub use yi_permission::{
    Class, ConfigRule, ConfigRuleAction, Decision, Grant, PermissionMode, Verdict, git_dirs,
    mode_fragment,
};
pub use yi_session as session_store;
pub use yi_tools::CancelFlag;
pub use yi_tools::ignore::Ignore;
pub use yi_tools::spell;
pub use yi_tools::{
    Change, ChangeKind, Converter, Documents, builtin_tools, builtin_tools_with,
    discover_exec_tools, edit_file, list_files,
};

/// A job of this owner's runs still or has a result to tell: unloading its session would lose it.
pub fn jobs_running(owner: yi_tools::jobs::JobOwner) -> bool {
    yi_tools::jobs::registry().running_for(owner)
}

/// Every job running in this process but a test run's, which [`testing::live`] tells of.
pub fn running_jobs() -> Vec<String> {
    // An empty root prefixes every path.
    let mut jobs = yi_tools::jobs::registry().running_under(std::path::Path::new(""));
    jobs.retain(|command| !testing::runs(command));
    jobs
}

pub fn documents(home: &std::path::Path) -> Documents {
    let venv_home = home.to_path_buf();
    Documents {
        home: home.to_path_buf(),
        converter: std::sync::Arc::new(move || {
            let (python, formats) = yi_kernel::bootstrap::document_converter(&venv_home);
            Converter { python, formats }
        }),
        timeout: yi_tools::DEFAULT_TIMEOUT,
    }
}

/// The tool table a session opens with: the builtins plus the exec tools under
/// `exec_dir`. The CLI and the surface lock both build it here.
pub fn session_tools(
    freeform_grammar: bool,
    documents: Option<Documents>,
    exec_dir: Option<std::path::PathBuf>,
) -> Vec<std::sync::Arc<dyn yi_tools::Tool>> {
    let mut tools = builtin_tools_with(freeform_grammar, documents);
    if let Some(dir) = exec_dir {
        for tool in discover_exec_tools(&dir).0 {
            tools.push(std::sync::Arc::new(tool));
        }
    }
    tools
}
