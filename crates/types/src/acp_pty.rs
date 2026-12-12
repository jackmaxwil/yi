//! A person's shell on the host for a client attached to a session: the four `_yi/pty_*` verbs
//! and the `_yi/pty` notification its output comes in.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Open or attach again, keys in, a new size, and close; output is the [`PTY_METHOD`] notification.
pub const PTY_OPEN_METHOD: &str = "_yi/pty_open";
pub const PTY_INPUT_METHOD: &str = "_yi/pty_input";
pub const PTY_RESIZE_METHOD: &str = "_yi/pty_resize";
pub const PTY_CLOSE_METHOD: &str = "_yi/pty_close";
pub const PTY_METHOD: &str = "_yi/pty";

/// Params of the four `_yi/pty_*` verbs. Open with a `terminalId` the session holds attaches to
/// that shell and sends its kept output from byte `after` on; `data` is input bytes in base64.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPtyParams {
    #[serde(default)]
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cols: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/pty_open` result: the shell's id and the byte its first output frame to this client
/// starts at.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPtyResult {
    pub terminal_id: String,
    pub seq: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/pty` params: output bytes in base64, `seq` the count of bytes the shell wrote before
/// them. `gap` is how many bytes just before `seq` the host no longer keeps; `ended`, no more come.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpPtyOutput {
    pub session_id: String,
    pub terminal_id: String,
    pub seq: u64,
    pub data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
