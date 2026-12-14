//! A Desktop feed shared through the daemon: the Mac app puts a feed's rows, a paired device reads
//! them and hears each new set. Only this machine's own clients put; a paired device only reads.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Desktop puts one feed's rows; the daemon keeps the newest set and tells every other client.
pub const FEED_PUT_METHOD: &str = "_yi/feed_put";
/// A client reads the newest set of one feed, or null when none was put.
pub const FEED_GET_METHOD: &str = "_yi/feed_get";
/// The notification every other client hears when a feed's rows change.
pub const FEED_METHOD: &str = "_yi/feed";
/// The feeds a Desktop may share: its language servers, its debugger and its plugins.
pub const SHARED_FEEDS: [&str; 3] = ["lsp", "debugger", "plugins"];
/// Rows kept of one put; past it the daemon keeps the first and says so in [`AcpFeed::cut`].
pub const MAX_FEED_ROWS: usize = 500;
/// The least time between two puts of one feed, in milliseconds; a faster put is refused by name.
pub const FEED_PUT_EVERY_MS: u64 = 250;

/// `_yi/feed_put` params, `_yi/feed_get`'s answer and the `_yi/feed` notification: a feed by its
/// Desktop name and its rows as Desktop's list rows serialize, which the daemon never reads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpFeed {
    #[serde(default)]
    pub feed: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<Value>,
    /// Set by the daemon when it kept [`MAX_FEED_ROWS`] of more: the cut a reader shows as a row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
