//! Reaching a host over ssh, with what a tailnet adds: the host keys it lists, the check-mode
//! approval it may ask for, and whether the path to a peer is direct or relayed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::Value;

/// Incident: ssh's keepalive interval defaults to 0, so a dead link went unnoticed; 15 s three
/// times notices it within 45 s. Forwards are cleared, since Tailscale SSH refuses socket ones.
pub const SSH_OPTIONS: [&str; 10] = [
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=10",
    "-o",
    "ServerAliveInterval=15",
    "-o",
    "ServerAliveCountMax=3",
    "-o",
    "ClearAllForwardings=yes",
];
pub const FIRST_REPLY: Duration = Duration::from_secs(15);
const STATUS_WAIT: Duration = Duration::from_secs(3);
const CAPTURE_CAP: usize = 64 * 1024;
const GLOBAL_KNOWN: &str = "/etc/ssh/ssh_known_hosts /etc/ssh/ssh_known_hosts2";

/// `tailscale status --json`, read once.
pub struct Status(Value);

/// One tailnet device, as the status lists it.
pub struct Peer<'a>(&'a Value);

/// How packets reach a peer: straight to its address, or through a relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Direct,
    Relay(String),
    PeerRelay,
}

#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("{host} wants a Tailscale check: open {address}")]
    Check { host: String, address: String },
    #[error("no reply from {host} within {}s{}", waited.as_secs(), hint_line(hint.as_deref()))]
    Silent {
        host: String,
        waited: Duration,
        hint: Option<String>,
    },
    #[error("{said}{}", hint_line(hint.as_deref()))]
    Failed { said: String, hint: Option<String> },
    #[error("ssh did not run: {0}")]
    Spawn(String),
    #[error("could not write the tailnet's host keys: {0}")]
    Keys(#[from] std::io::Error),
}

fn hint_line(hint: Option<&str>) -> String {
    hint.map(|hint| format!("\n{hint}")).unwrap_or_default()
}

impl std::fmt::Display for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Direct => f.write_str("direct"),
            Self::Relay(region) => write!(f, "relay ({region})"),
            Self::PeerRelay => f.write_str("peer relay"),
        }
    }
}

impl Status {
    /// `None` when `tailscale` is not installed or does not answer.
    #[must_use]
    pub fn read(cwd: &Path) -> Option<Self> {
        let mut command = yi_tools::host_command("tailscale", cwd).ok()?;
        command.args(["status", "--json"]);
        let capture =
            yi_tools::run_captured_until(command, None, None, STATUS_WAIT, CAPTURE_CAP).ok()?;
        Self::parse(&capture.stdout)
    }

    #[must_use]
    pub fn parse(json: &str) -> Option<Self> {
        serde_json::from_str::<Value>(json)
            .ok()
            .filter(Value::is_object)
            .map(Self)
    }

    fn running(&self) -> bool {
        self.0["BackendState"] == "Running"
    }

    /// The peer an ssh destination names, by MagicDNS name, short name or tailnet address.
    #[must_use]
    pub fn peer(&self, dest: &str) -> Option<Peer<'_>> {
        let host = host_of(dest).to_ascii_lowercase();
        self.0["Peer"]
            .as_object()?
            .values()
            .map(Peer)
            .find(|peer| peer.names().contains(&host))
    }
}

impl Peer<'_> {
    fn dns(&self) -> String {
        let dns = self.0["DNSName"].as_str().unwrap_or_default();
        dns.trim_end_matches('.').to_ascii_lowercase()
    }

    fn names(&self) -> Vec<String> {
        let dns = self.dns();
        let short = dns.split('.').next().unwrap_or_default().to_owned();
        let ips = self.0["TailscaleIPs"].as_array().into_iter().flatten();
        let mut names: Vec<String> = ips.filter_map(Value::as_str).map(str::to_owned).collect();
        names.extend([dns, short]);
        names.retain(|name| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_graphic() && c != ',')
        });
        names.dedup();
        names
    }

    fn keys(&self) -> Vec<&str> {
        let keys = self.0["sshHostKeys"].as_array().into_iter().flatten();
        keys.filter_map(Value::as_str)
            .filter(|key| {
                key.split(' ').count() == 2 && key.chars().all(|c| c.is_ascii_graphic() || c == ' ')
            })
            .collect()
    }

    fn online(&self) -> bool {
        self.0["Online"] == true
    }

    /// `None` while the peer is offline.
    #[must_use]
    pub fn route(&self) -> Option<Route> {
        let text = |field: &str| self.0[field].as_str().filter(|text| !text.is_empty());
        if !self.online() {
            return None;
        }
        Some(match (text("CurAddr"), text("PeerRelay"), text("Relay")) {
            (Some(_), _, _) => Route::Direct,
            (None, Some(_), _) => Route::PeerRelay,
            (None, None, region) => Route::Relay(region.unwrap_or("unknown").to_owned()),
        })
    }

    /// Every name ssh may look this peer up by, beside each key the tailnet lists for it.
    #[must_use]
    pub fn known_hosts(&self, dest: &str) -> String {
        let mut names = self.names();
        let host = host_of(dest).to_ascii_lowercase();
        if !names.contains(&host) && host.chars().all(|c| c.is_ascii_graphic() && c != ',') {
            names.push(host);
        }
        let names = names.join(",");
        self.keys()
            .iter()
            .map(|key| format!("{names} {key}\n"))
            .collect()
    }
}

fn host_of(dest: &str) -> &str {
    let host = dest.rsplit_once('@').map_or(dest, |(_, host)| host);
    host.strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host)
}

/// The options ssh takes to reach `dest`, as [`hostname`] resolves it. A tailnet peer with listed
/// keys gets a known-hosts file of them under `dir`: first contact asks nothing, other keys stop.
pub fn ssh_options(
    dest: &str,
    status: Option<&Status>,
    dir: &Path,
) -> std::io::Result<Vec<String>> {
    let mut options: Vec<String> = SSH_OPTIONS
        .iter()
        .map(|&option| option.to_owned())
        .collect();
    let Some(peer) = status.and_then(|status| status.peer(dest)) else {
        return Ok(options);
    };
    let lines = peer.known_hosts(dest);
    if lines.is_empty() {
        return Ok(options);
    }
    let file = write_keys(dir, &peer.dns(), &lines)?;
    options.push("-o".to_owned());
    options.push(format!(
        "GlobalKnownHostsFile={GLOBAL_KNOWN} \"{}\"",
        file.display()
    ));
    Ok(options)
}

/// Invariant: written whole under a name of its own, then renamed, so a concurrent ssh reading
/// the same peer's file never sees half of it.
fn write_keys(dir: &Path, stem: &str, lines: &str) -> std::io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(dir)?;
    let file = dir.join(format!("{stem}.known_hosts"));
    let unique = NEXT.fetch_add(1, Ordering::Relaxed);
    let staged = dir.join(format!(".{stem}.{}.{unique}", std::process::id()));
    std::fs::write(&staged, lines)?;
    std::fs::rename(&staged, &file)?;
    Ok(file)
}

/// The ssh a tailnet link runs, with no provider key in its environment.
#[must_use]
pub fn ssh() -> Command {
    yi_tools::keyless_command("ssh")
}

/// Opens one ssh login to `dest` that runs `true`, bounded by `wait`. A check-mode approval is
/// returned with its address rather than waited on.
pub fn probe(
    mut ssh: Command,
    dest: &str,
    status: Option<&Status>,
    dir: &Path,
    wait: Duration,
) -> Result<(), Refused> {
    let target = hostname(&ssh, dest).unwrap_or_else(|| host_of(dest).to_owned());
    ssh.args(ssh_options(&target, status, dir)?);
    ssh.args([dest, "true"]);
    let capture =
        yi_tools::run_captured_until(ssh, None, None, wait, CAPTURE_CAP).map_err(Refused::Spawn)?;
    let host = host_of(dest).to_owned();
    if capture.cancelled {
        return Err(match check_address(&capture.stderr) {
            Some(address) => Refused::Check { host, address },
            None => Refused::Silent {
                hint: explain(&target, "", status),
                host,
                waited: wait,
            },
        });
    }
    if capture.exit_code == Some(0) {
        return Ok(());
    }
    Err(Refused::Failed {
        hint: explain(&target, &capture.stderr, status),
        said: capture.stderr.trim().to_owned(),
    })
}

/// Incident: the owner's ssh config sent a tailnet short name to a LAN address, so the machine
/// a destination reaches is read from `ssh -G` with the caller's own options.
#[must_use]
pub fn hostname(ssh: &Command, dest: &str) -> Option<String> {
    let mut command = yi_tools::keyless_command(ssh.get_program());
    command.args(ssh.get_args()).args(["-G", dest]);
    let capture =
        yi_tools::run_captured_until(command, None, None, STATUS_WAIT, CAPTURE_CAP).ok()?;
    let line = capture
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix("hostname "));
    line.filter(|_| capture.exit_code == Some(0))
        .map(str::to_owned)
}

/// The approval address a Tailscale SSH check prints as its login banner.
#[must_use]
pub fn check_address(stderr: &str) -> Option<String> {
    stderr
        .split_whitespace()
        .find(|word| word.starts_with("https://"))
        .map(str::to_owned)
}

/// One line on what to run, for the failures a tailnet adds to ssh's own.
#[must_use]
pub fn explain(host: &str, stderr: &str, status: Option<&Status>) -> Option<String> {
    let status = status?;
    if !status.running() {
        let state = status.0["BackendState"].as_str().unwrap_or("not running");
        return Some(match state {
            "NeedsLogin" => {
                "this machine's Tailscale login has lapsed: run `tailscale up`".to_owned()
            }
            _ => format!("Tailscale is {state} on this machine: run `tailscale up`"),
        });
    }
    if stderr.contains("tailscale: tailnet policy") || stderr.contains("tailscale: access denied") {
        return Some(format!(
            "the tailnet's SSH policy refuses this login: add an ssh rule for it to the tailnet policy file, then retry `ssh {host}`"
        ));
    }
    let peer = status.peer(host)?;
    if peer.0["Expired"] == true {
        return Some(format!(
            "{host}'s Tailscale key has expired: run `tailscale up` on {host}, or turn off its key expiry in the admin console"
        ));
    }
    if !peer.online() {
        return Some(format!(
            "{host} is offline on the tailnet: start it, then check `tailscale status`"
        ));
    }
    let listed = !peer.keys().is_empty();
    (listed && stderr.contains("Host key verification failed")).then(|| {
        format!(
            "{host} presented a host key the tailnet does not list for it; compare `tailscale status --json` sshHostKeys with the key on {host}"
        )
    })
}
