#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

mod cassette;
mod error;
mod id;
mod jsonl;
mod listing;
mod query;
mod repo;
mod state;
mod store;

pub use cassette::cassette;
pub use error::SessionError;
pub use id::{IdGenerator, age_label, nonce, now_ms, session_title, validate_session_id};
pub use jsonl::{
    JsonlRepo, create_flat_session, create_owner_only_dir, delete_session_file, load_session,
    lock_file, replace_file, rotate_log, session_directory_name, try_lock_file,
};
pub use listing::peek as list_dir;
pub use query::{
    BranchBounds, CreateOptions, EntryOrder, EntryQuery, ForkPosition, ForkScope, HistoryHit,
    LanePointer, LogOptions, RecordQuery, SessionMetadata, SessionStats,
};
pub use repo::{MemRepo, SessionRepo, SharedSession, lock_session, open_shared};
pub use state::LogMark;
pub use store::{GREP_PAGE_MAX, SNIPPET_CHARS, SessionStore, UnreadLines, append_line, snippet};
