#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

/// The words an environment variable's name carries when it holds a secret: a checker manifest
/// refuses a name containing one, and a sandboxed process inherits none ending in one (D324).
pub const SECRET_NAME_MARKS: [&str; 5] = ["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL"];

/// Each provider's key variable, by provider name. No host process running code the model wrote
/// or can edit (bash, the kernel, checks, lane setup) inherits one, contained or not (#906).
pub const PROVIDER_KEY_VARS: [(&str, &str); 7] = [
    ("anthropic", "ANTHROPIC_API_KEY"),
    ("openai", "OPENAI_API_KEY"),
    ("openrouter", "OPENROUTER_API_KEY"),
    ("lyber", "LYBER_API_KEY"),
    ("google", "GEMINI_API_KEY"),
    ("fireworks", "FIREWORKS_API_KEY"),
    ("exa", "EXA_API_KEY"),
];

/// Set by `yi serve` on a worker it starts, to the daemon's pid: a worker keeps a session's
/// journaled deadline across rebuilds; a process that is not the daemon's child ignores it.
pub const SERVED_WORKER_VAR: &str = "YI_SERVED_WORKER";

/// A host reading admission uses in place of the live one (`cpus=8 load=200`, KiB for `mem`,
/// `disk`, `disk_size`), set by whoever starts yi, such as a test rig; model-run code never sees it.
pub const HOST_SAMPLE_VAR: &str = "YI_HOST_SAMPLE";

/// Milliseconds an idle session or kernel waits before a worker cleans it up, ten minutes when
/// unset; set by whoever starts yi, such as a test rig that needs an unload now.
pub const IDLE_UNLOAD_VAR: &str = "YI_IDLE_UNLOAD_MS";

/// Variables meant for the one process Yi set them on: every child Yi builds drops them.
pub const HOST_ONLY_VARS: [&str; 3] = [SERVED_WORKER_VAR, HOST_SAMPLE_VAR, IDLE_UNLOAD_VAR];

/// What a process running code the model wrote never inherits: provider keys and host-only marks.
pub fn child_dropped_vars() -> impl Iterator<Item = &'static str> {
    (PROVIDER_KEY_VARS.into_iter().map(|(_, var)| var)).chain(HOST_ONLY_VARS)
}

/// The providers the compiled-in catalog carries, in its load order; a custom provider in
/// `config.json` may take none of these ids.
pub const CATALOG_PROVIDERS: [&str; 9] = [
    "anthropic",
    "openai",
    "openrouter",
    "openai-codex",
    "google",
    "cursor",
    "kimi",
    "antigravity",
    "fireworks",
];

/// Every provider, catalog and login request names Yi; ureq's default named the HTTP library.
pub const USER_AGENT: &str = concat!("yi/", env!("CARGO_PKG_VERSION"));

pub const CODEX_CLIENT_VERSION: &str = "0.180.0";
pub const CODEX_ORIGINATOR: &str = "codex_exec";

pub const VIEW_VERBS: [&str; 6] = ["cat", "head", "tail", "sed", "rg", "grep"];

/// Expands a leading `~/` against `home`; a path without one, or with no home, is returned as given.
pub fn expand_tilde(path: &str, home: Option<&str>) -> String {
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => format!("{home}/{rest}"),
        _ => path.to_owned(),
    }
}

pub fn same_file(one: &str, other: &str) -> bool {
    let (one, other) = (std::path::Path::new(one), std::path::Path::new(other));
    one.ends_with(other) || other.ends_with(one)
}

pub fn canonical_or_original<'a>(
    path: &'a std::path::Path,
    resolve: impl FnOnce(&'a std::path::Path) -> std::io::Result<std::path::PathBuf>,
) -> std::path::PathBuf {
    resolve(path).unwrap_or_else(|_| path.to_path_buf())
}

/// A key written as `null` is present: `Some(null)`, never folded into an absent key.
fn present<'de, T: serde::Deserialize<'de>, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

pub mod acp;
pub mod acp_app;
pub mod acp_feed;
pub mod acp_method;
pub mod acp_page;
pub mod acp_pty;
pub mod acp_update;
pub mod agent_row;
pub mod ask_close;
pub mod backoff;
pub mod cdp;
pub mod channel;
pub mod checkpoint;
pub mod classifier;
pub mod commit;
pub mod compaction;
pub mod compress;
pub mod config;
pub mod dap;
pub mod debug;
pub mod desktop;
pub mod diff;
mod discovery;
pub mod draft;
pub mod edits;
pub mod egress;
pub mod encoding;
pub mod entry;
pub mod event;
pub mod exa;
pub mod fetch;
pub mod goal;
pub mod graph;
pub mod health;
pub mod history;
pub mod host_verb;
pub mod image;
pub mod install;
pub mod job;
pub mod json_salvage;
pub mod kernel;
pub mod lane;
pub mod lang;
pub mod lease;
pub mod mail;
pub mod manage;
pub mod mcp;
pub mod memory;
pub mod message;
pub mod model;
pub mod node;
pub mod notice;
pub mod oauth;
pub mod pairing;
pub mod pairing_wire;
pub mod past;
pub mod permission;
pub mod place_state;
pub mod plan;
pub mod plan_row;
pub mod recap;
pub mod reclaim;
pub mod record;
pub mod schedule;
pub mod search;
pub mod secret;
pub mod settings;
pub mod settle;
pub mod settle_screen;
pub mod spec;
pub mod spec_row;
pub mod status_mark;
pub mod steps;
pub mod subagent;
pub mod task;
pub mod telemetry;
pub mod testing;
pub mod text;
pub mod todo;
pub mod todo_row;
pub mod tool_value;
pub mod trace;
pub mod url;
pub mod wire;
pub mod workspace;
