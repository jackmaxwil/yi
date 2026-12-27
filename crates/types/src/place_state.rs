//! What the Hosts card draws: every machine boxes can start on, and the boxes on each. Each live
//! box keeps a [`BOX_FILE`] under `~/.yi/place/`, so the TUI card and desktop pane read the same files.

use serde::{Deserialize, Serialize};

/// The file in the place directory that holds the last [`PlaceState`] a snapshot probed.
pub const PROBE_FILE: &str = "hosts.json";

/// The file in a box's state directory that holds its [`BoxState`].
pub const BOX_FILE: &str = "box.json";

/// Where a box's egress stands: the whole internet, a list, or nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Egress {
    Open,
    Allow,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortRow {
    pub host: u16,
    pub guest: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoxState {
    pub name: String,
    /// The machine it runs on: `local` or a name from the `hosts` config.
    pub host: String,
    pub image: String,
    /// `running` or `stopped`, as the box's own runtime says.
    pub status: String,
    pub memory_mib: Option<u64>,
    pub cpus: Option<u64>,
    pub egress: Egress,
    /// The rules behind `egress: allow`, empty otherwise.
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub ports: Vec<PortRow>,
    /// Whether the session's checkout is mounted at its own path.
    #[serde(default)]
    pub lane: bool,
    /// The session or child that owns the box.
    pub owner: String,
    /// Seconds since the epoch when it started; a client subtracts this from its own clock.
    pub started_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeState {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostState {
    pub name: String,
    /// The `ssh` destination; absent for this machine.
    pub ssh: Option<String>,
    pub reachable: bool,
    /// Why a host is not reachable, in the words ssh gave.
    pub error: Option<String>,
    #[serde(default)]
    pub runtimes: Vec<RuntimeState>,
    #[serde(default)]
    pub boxes: Vec<BoxState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaceState {
    /// Where a box starts when its request names no host.
    pub default_host: String,
    /// Seconds since the epoch when this was read.
    pub taken_unix: u64,
    #[serde(default)]
    pub hosts: Vec<HostState>,
}
