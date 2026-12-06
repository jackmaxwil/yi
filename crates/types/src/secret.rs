use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretName(pub String);

impl fmt::Debug for SecretName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretValue(pub String);

impl SecretValue {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for SecretValue {
    fn drop(&mut self) {
        let length = self.0.len();
        self.0.replace_range(.., &"\0".repeat(length));
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue(***)")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Custody {
    Wire,
    Box,
    #[default]
    Never,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RegistryEntry {
    pub custody: Custody,
    pub host: Option<String>,
    pub header: Option<String>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub path_prefix: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SecretRegistry {
    pub version: u32,
    pub entries: BTreeMap<SecretName, RegistryEntry>,
    pub digest: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BrokerRequest {
    Put {
        name: SecretName,
        value: SecretValue,
    },
    Grant {
        name: SecretName,
        custody: Custody,
        host: Option<String>,
        header: Option<String>,
        #[serde(default)]
        method: Option<String>,
        #[serde(default)]
        path_prefix: Option<String>,
    },
    Keep {
        name: SecretName,
    },
    SetSecurityCli {
        path: std::path::PathBuf,
    },
    Mask {
        text: String,
    },
    Names,
    Routes,
    Spawn {
        command: String,
        cwd: std::path::PathBuf,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BrokerResponse {
    Stored,
    Masked {
        text: String,
    },
    Names {
        names: Vec<SecretName>,
    },
    Error {
        message: String,
    },
    Ready {
        port: u16,
    },
    Routes {
        entries: BTreeMap<SecretName, RegistryEntry>,
    },
    Spawn {
        status: i32,
        stdout: String,
        stderr: String,
    },
}
