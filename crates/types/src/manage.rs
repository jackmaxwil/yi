//! The rows the Plugins and MCP tabs draw, and the actions a press on one may ask for.
//! A row never carries a secret: an MCP server's env values and a URL's query stay in its file.

use crate::settings::Applies;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManageKind {
    Plugin,
    Mcp,
    Provider,
    #[serde(untagged)]
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManageState {
    Installed,
    Stale,
    OnPath,
    Missing,
    Unsupported,
    Live,
    Unauthorized,
    Expired,
    Disconnected,
    Disabled,
    Unknown,
    #[serde(untagged)]
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManageAction {
    Add,
    Install,
    Update,
    Remove,
    Enable,
    Disable,
    Probe,
    Restart,
    Login,
    Logout,
    OpenFile,
    #[serde(untagged)]
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManageRow {
    pub kind: ManageKind,
    pub id: String,
    pub state: ManageState,
    pub applies: Applies,
    pub actions: Vec<ManageAction>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub summary: String,
    /// Where it lives: a plugin's path, or the config file an MCP server is written in.
    #[serde(default)]
    pub source: String,
    /// A plain sentence on what installing it lets it do, set only when that is more than reading.
    #[serde(default)]
    pub needs: Option<String>,
    /// `http` or `stdio`, for an MCP server.
    #[serde(default)]
    pub transport: Option<String>,
    /// The command, or the URL without its credentials and query.
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub tools: Option<u64>,
    /// False for a server written in a file yi does not edit.
    #[serde(default)]
    pub editable: bool,
}
