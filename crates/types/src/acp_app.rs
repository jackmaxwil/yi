//! The `_yi/*` verbs an app asks for what the terminal reads or does in its own process.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

/// `_yi/secret` params: a value typed at an app, for the broker of the session's host.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpSecretParams {
    #[serde(default, deserialize_with = "crate::acp_method::text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "crate::acp_method::text")]
    pub name: String,
    #[serde(default)]
    pub value: crate::secret::SecretValue,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/secret`: whether the value was kept, and one line that says where it may go or why not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpSecretResult {
    pub ok: bool,
    pub text: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/quota` params. `provider` is empty for the session's own, `all` for every one with a
/// login, else one provider's id.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpQuotaParams {
    #[serde(default, deserialize_with = "crate::acp_method::text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "crate::acp_method::text")]
    pub provider: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/quota`: what each subscription says is left.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpQuotaResult {
    #[serde(default)]
    pub sections: Vec<AcpQuota>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One provider's limits; `error` in their place when it could not be read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpQuota {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<AcpQuotaGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Models that share their limits.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpQuotaGroup {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<String>,
    #[serde(default)]
    pub windows: Vec<AcpQuotaWindow>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One limit: `used` is the share of it gone, 0 to 1, `percent` that in words, and `resets` when
/// it starts over, on the host's clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpQuotaWindow {
    pub label: String,
    pub used: Number,
    pub percent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/skills`: the skills a session of `cwd` may use, asked before any session exists too.
pub const SKILLS_METHOD: &str = "_yi/skills";

/// Asked with [`crate::acp_method::AcpSessionParams`]: the client shows the session nowhere, so
/// nothing more of it is sent there. It runs on; `session/resume` attaches again.
pub const DETACH_METHOD: &str = "_yi/detach";

/// The most bytes one line between a client and the daemon may hold.
pub const LINE_MAX: usize = 32 * 1024 * 1024;

/// Why a message whose words and pictures take `bytes` as JSON cannot be sent in one line; none
/// when it can. The ids and names around them have 1 KiB of the line.
pub fn over_line(bytes: usize) -> Option<String> {
    let line = bytes.saturating_add(1024);
    (line > LINE_MAX).then(|| {
        let tenths = line.div_ceil(LINE_MAX / 320);
        let (whole, part) = (tenths / 10, tenths % 10);
        format!("Not sent: this message is {whole}.{part} MiB and one holds 32 MiB at most")
    })
}

/// A host asks a worker nobody uses whether it may end: `{"owes": [..]}`, empty once the worker
/// has written and let go of every session it held.
pub const PREPARE_EXIT_METHOD: &str = "_yi/prepare_exit";

/// `_yi/skills` params: `cwd` is a folder's absolute path on the host.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpSkillsParams {
    #[serde(default, deserialize_with = "crate::acp_method::text")]
    pub cwd: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/skills`: by name, the order the terminal lists them in.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpSkillsResult {
    #[serde(default)]
    pub skills: Vec<AcpSkill>,
    /// How many more there are than `skills` lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One skill: the word after `$` and what it is for.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpSkill {
    pub name: String,
    pub description: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
