#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

mod browser;
mod catastrophic;
mod copies;
mod decide;
mod desktop;
mod judged;
mod moli;
mod operands;
pub mod outbox;
mod rules;
mod safety;
mod scope;
pub use browser::{VERSION as BROWSER_VERSION, WEB as BROWSER_WEB, boxed as browser_boxed};
pub use catastrophic::{
    CatastrophicContext, Links, OpenHold, ReadGate, Roots, beneath, cd_target, cell_destroys_home,
    command_destroys_home, command_reads_above_store, command_reads_alias,
    command_reads_credentials, command_reads_kept, credential_stores, denied_file, file_id,
    git_dirs, host_kept, identities, is_catastrophic, judge_command_paths, lexical_normalize,
    lexically_beneath, links, read_is_catastrophic, resolve_links, resolve_target, trunk_of, wraps,
};
pub use copies::{same_place, worktrees};
pub use decide::{
    Decision, Hold, HoldPattern, HoldSource, NetworkPolicy, PermissionMode, RecoverableBy,
    ToolCall, decide, home_denial, keychain_denial, mode_fragment, network_policy, public_address,
};
pub use desktop::{drives, source};
pub use rules::{
    ConfigRule, ConfigRuleAction, Grant, PathGlob, RuleStateError, SessionRules,
    canonical_command_identity, canonical_tool_identity, egress_grant, grants, is_exact_command,
    write_grant, write_grant_dir,
};
pub use safety::{
    Class, Parsed, Verdict, classify, command_segments, host_need, parse, redirect_paths,
    refused_scopes, verdict, verdict_of, without_redirects, write_targets,
};
pub use scope::{scope_glob, write_scope};
