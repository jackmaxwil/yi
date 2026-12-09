//! Workspace shapes: the id a checkout keeps, the client's bindings and the home's checkouts.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A checkout's workspace id: random, minted at the first bind and kept in the checkout. Two
/// clones of one repository hold two ids unless one adopted the other's.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorkspaceId(String);

impl WorkspaceId {
    pub const HEX_LEN: usize = 32;

    /// Only 32 lowercase hex characters: a hand-typed or truncated id is refused, never stored.
    pub fn parse(text: &str) -> Option<Self> {
        let hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
        (text.len() == Self::HEX_LEN && text.chars().all(hex)).then(|| Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for WorkspaceId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Where a workspace's sessions live: this machine, or a host named in the client's config.
/// Stored as the bare string, with `local` reserved for this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Home {
    Local,
    Host(String),
}

impl From<String> for Home {
    fn from(name: String) -> Self {
        if name == "local" {
            Self::Local
        } else {
            Self::Host(name)
        }
    }
}

impl From<Home> for String {
    fn from(home: Home) -> Self {
        match home {
            Home::Local => "local".to_owned(),
            Home::Host(name) => name,
        }
    }
}

impl std::fmt::Display for Home {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local => formatter.write_str("local"),
            Self::Host(name) => formatter.write_str(name),
        }
    }
}

/// `~/.yi/bindings.json` on a client: each workspace's home. A checkout whose id is absent
/// here is unbound and joins the local daemon.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Bindings(pub BTreeMap<WorkspaceId, Home>);

/// `~/.yi/workspaces.json` on a daemon: each workspace's checkout on this machine, an absolute
/// path, so a client that sends only the id starts its session in the right tree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Workspaces(pub BTreeMap<WorkspaceId, String>);
