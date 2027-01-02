use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
/// A name a person types into `/secret` or `yi secret add`, never a raw `String` at a boundary.
pub struct SecretName(pub String);

impl SecretName {
    /// Only flat names: one becomes a placeholder and a registry key, so path characters
    /// must not reach it.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let name = raw.trim();
        if name.is_empty() {
            return Err("a secret needs a name".to_owned());
        }
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':'))
        {
            return Err(
                "a name may only use letters, digits, dots, dashes, underscores and colons"
                    .to_owned(),
            );
        }
        if name.contains("..") || name.starts_with('.') || name.ends_with('.') {
            return Err("a name may not start or end with a dot, or repeat one".to_owned());
        }
        if !name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            return Err("a name must start with a letter or digit".to_owned());
        }
        if name.chars().count() > 64 {
            return Err("a name may be at most 64 characters".to_owned());
        }
        Ok(Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What each card that keeps a secret says of who else can read it.
pub const KEYCHAIN_ASKS: &str = "Any program you run can read it there through macOS's own keychain tool, and so can an agent in yolo mode or with a script. macOS may ask you first, as when the keychain is locked.";

/// The host a name's first part sends its value to, and the header it goes in; none is for a command.
pub fn host_header(name: &str) -> (Option<String>, Option<String>) {
    match name.split('.').next().unwrap_or_default() {
        "github" => (
            Some("api.github.com".to_owned()),
            Some("Authorization: token {}".to_owned()),
        ),
        "slack" => (
            Some("slack.com".to_owned()),
            Some("Authorization: Bearer {}".to_owned()),
        ),
        "google" => (
            Some("generativelanguage.googleapis.com".to_owned()),
            Some("x-goog-api-key: {}".to_owned()),
        ),
        _ => (None, None),
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretValue(pub String);

impl SecretValue {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn push(&mut self, c: char) {
        self.0.push(c);
    }

    pub fn pop(&mut self) -> Option<char> {
        self.0.pop()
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
    Mask {
        text: String,
    },
    Names,
    Routes,
    Spawn {
        command: String,
        cwd: std::path::PathBuf,
        #[serde(default)]
        timeout_secs: Option<u64>,
    },
    /// Stops the command of the request before it; it has no answer of its own.
    Cancel,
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
        /// It was cancelled, or ran past its `timeout_secs`.
        #[serde(default)]
        stopped: bool,
    },
}
