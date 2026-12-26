//! The `_yi/*` verbs an app asks for what the terminal reads or does in its own process.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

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
