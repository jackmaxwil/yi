#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

pub mod account;
pub mod attribution;
pub mod budget;
pub mod charge;
pub mod convert;
pub mod cut;
pub mod details;
pub mod fit;
pub mod floor;
pub mod policy;
pub mod prepare;
pub mod project;
pub mod prompts;
pub mod serialize;
pub mod view;
pub mod wrapper;

pub use account::{
    Estimate, Tokens, context_tokens, estimate_context, estimate_message, reply_tokens,
};
pub use attribution::{CHILD_USAGE_CAUSE, attribute_child_usage};
pub use budget::{Bytes, SourceBudgets, Truncated, fit};
pub use charge::{
    Charge, DEFAULT_ALPHA_MILLI, OUTPUT_CEILING, RequestParts, output_cap, text_tokens, wide,
};
pub use convert::convert_to_llm;
pub use cut::{Cut, is_cut_point, select_cut};
pub use details::{FileOps, nested_calls};
pub use fit::{
    EXCERPT_READ, FitRules, Fitted, OverheadTooLarge, budget_for, excerpt_message, excerpt_text,
    fit_window,
};
pub use floor::{RETENTION_FLOOR_BUDGET, retain_floor};
pub use policy::{
    BLOCK_BELOW, ContextUsage, Settings, THRESHOLD_BELOW, WARN_BELOW, should_compact,
    should_compact_with, usage_level,
};
pub use prepare::{
    DROPPED_CARRIED_CAP, Preparation, VALUES_CARRIED_CAP, compose_summary, keep_values,
    prepare_compaction,
};
pub use project::{project, project_attributed};
pub use serialize::{
    KEY_HEAD_CHARS, KEY_ROWS, mark_unmatched_quotes, serialize_conversation, user_key,
};
pub use view::{
    Attributed, BRIEF_LINE_CAP, BRIEF_LINE_CHARS, BriefLine, CompiledView, EARLIER_CAP,
    OUTSTANDING_CAP, compile_view, view_extra, view_from_extra,
};
pub use wrapper::{drop_internal, internal_source, wrap_content, wrap_internal};
