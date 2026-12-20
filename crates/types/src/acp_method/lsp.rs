use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::text;

pub const LSP_METHOD: &str = "_yi/lsp";
pub const LSP_CANCEL_METHOD: &str = "_yi/lsp_cancel";
pub const LSP_PERMIT_METHOD: &str = "_yi/lsp_permit";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLspParams {
    #[serde(default, deserialize_with = "text")]
    pub session_id: String,
    #[serde(default, deserialize_with = "text")]
    pub operation: String,
    #[serde(default, deserialize_with = "text")]
    pub path: String,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub col: Option<u32>,
    #[serde(default)]
    pub page: Option<u64>,
    #[serde(default)]
    pub offset: Option<u64>,
    #[serde(default)]
    pub new_name: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLspPermitParams {
    #[serde(default, deserialize_with = "text")]
    pub owner: String,
    #[serde(default, deserialize_with = "text")]
    pub root: String,
    #[serde(default, deserialize_with = "text")]
    pub action: String,
    #[serde(default)]
    pub max_servers: Option<usize>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLspPermitResult {
    pub admitted: bool,
    pub retry_after_ms: Option<u64>,
    pub released: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `_yi/lsp` result: the same bounded projection the root tool renders, never a raw LSP tunnel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLspResult {
    pub text: String,
    pub operation: String,
    pub provenance: String,
    pub freshness: String,
    pub page: u64,
    pub offset: u64,
    pub next_offset: Option<u64>,
    pub returned_bytes: u64,
    pub total_bytes: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
