//! The `lsp` key of the config: the language servers, for the apps and for the model.

use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LspConfig {
    pub enabled: Option<bool>,
    pub provider: Option<LspProvider>,
    pub trust: Option<LspTrust>,
    pub max_servers: Option<usize>,
    pub multi_server: Option<bool>,
    /// The apps' language help, on unless `false`; `enabled` is the model's tool.
    pub apps: Option<bool>,
    pub servers: Option<Vec<LspServerConfig>>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LspServerConfig {
    pub name: String,
    pub language: String,
    pub id: String,
    pub extensions: Vec<String>,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub inherit: Vec<String>,
    #[serde(default)]
    pub quiescent: bool,
    #[serde(default)]
    pub offline: std::collections::BTreeMap<String, String>,
    pub options: Option<serde_json::Value>,
    pub restricted_options: Option<serde_json::Value>,
    pub convenient_options: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LspProvider {
    Ripwire,
    Lsp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LspTrust {
    Restricted,
    Convenient,
}
