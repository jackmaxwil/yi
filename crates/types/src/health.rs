use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The `custom{yi_build}` entry: the Yi version that ran the session from here on, written at the
/// first turn a different build runs, so a failure names the build it happened on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildRecord {
    pub version: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl crate::entry::CustomRecord for BuildRecord {
    const TYPE: &'static str = "yi_build";
}

/// `~/.yi/health.json`: when the daily check last ran, the line it left for the next session, and
/// the version each failure was last mentioned on. Deleting it repeats a notice and loses nothing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthState {
    #[serde(default)]
    pub checked_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
    #[serde(default)]
    pub told: BTreeMap<String, String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
