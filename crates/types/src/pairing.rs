//! Pairing a host by a typed code: the Curve25519 keys each side keeps, the daemon's list of the
//! clients it admits, and the code a person reads on the host and types on the laptop.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// Lowercase hex, two digits a byte: the spelling of every key, digest and rendezvous id.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A 32-byte Curve25519 key, written as 64 lowercase hex digits.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NoiseKey(pub [u8; 32]);

impl NoiseKey {
    #[must_use]
    pub fn hex(&self) -> String {
        hex(&self.0)
    }

    pub fn parse(hex: &str) -> Result<Self, PairingError> {
        let bad = || PairingError::Key(hex.chars().take(80).collect());
        if hex.len() != 64 || !hex.is_ascii() {
            return Err(bad());
        }
        let mut key = [0u8; 32];
        for (slot, pair) in key.iter_mut().zip(hex.as_bytes().chunks(2)) {
            let digits = std::str::from_utf8(pair).map_err(|_| bad())?;
            *slot = u8::from_str_radix(digits, 16).map_err(|_| bad())?;
        }
        Ok(Self(key))
    }
}

/// Invariant: a private key never reaches a log line, so the debug form shows eight digits.
impl std::fmt::Debug for NoiseKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hex = self.hex();
        write!(f, "NoiseKey({}…)", hex.get(..8).unwrap_or_default())
    }
}

impl Serialize for NoiseKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for NoiseKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let hex = String::deserialize(deserializer)?;
        Self::parse(&hex).map_err(serde::de::Error::custom)
    }
}

/// `~/.yi/keys/daemon.json` or `~/.yi/keys/client.json`, mode 0600: one side's long-lived pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyFile {
    pub version: u32,
    pub public: NoiseKey,
    pub private: NoiseKey,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// `~/.yi/paired.json` on a host: the clients whose keys it admits, by the name each sent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedClients {
    pub version: u32,
    #[serde(default)]
    pub clients: BTreeMap<String, PairedClient>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedClient {
    pub key: NoiseKey,
    pub paired_ms: u64,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// `~/.yi/push.json` on a host, mode 0600: where to post when a session waits, by paired name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushDevices {
    pub version: u32,
    #[serde(default)]
    pub devices: BTreeMap<String, PushHandle>,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// `_yi/push_register` params and one `push.json` entry: the gateway, and the device's token there.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushHandle {
    pub gateway: String,
    pub token: String,
    pub environment: String,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// Invariant: whoever holds the token can push to the phone, so no log line shows it.
impl std::fmt::Debug for PushHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            gateway,
            environment,
            ..
        } = self;
        write!(f, "PushHandle({gateway}, {environment}, token …)")
    }
}

/// What a session turned to; a kind a newer host sends decodes to `Other`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushKind {
    Ask,
    Done,
    Failed,
    #[serde(untagged)]
    Other(String),
}

/// The whole body a host posts to a gateway: the device's own token, the host's name, a session
/// id, the session's name when it has one, and a kind. A gateway parses these bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushMessage {
    pub token: String,
    pub environment: String,
    pub host: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_name: Option<String>,
    pub kind: PushKind,
}

/// Crockford base32: no I, L, O or U, so a misread letter is a digit or nothing.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
pub const CODE_CHARS: usize = 8;
/// The first three characters (15 bits) are a public meeting tag; the other five stay secret.
pub const TAG_CHARS: usize = 3;
/// A square code's secret: 128 random bits in 26 characters, the last carrying three.
pub const SQUARE_CHARS: usize = 26;

/// Eight base32 characters, 40 bits; shown on the host, typed on the laptop, never stored.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingCode(String);

impl PairingCode {
    /// The 40 random bits, five to a character, most significant first.
    #[must_use]
    pub fn from_random(bytes: [u8; 5]) -> Self {
        let bits = bytes
            .iter()
            .fold(0u64, |acc, byte| (acc << 8) | u64::from(*byte));
        let code = (0..CODE_CHARS)
            .map(|at| {
                let shift = 40usize.saturating_sub(5usize.saturating_mul(at.saturating_add(1)));
                let index = usize::try_from((bits >> shift) & 31).unwrap_or(0);
                char::from(ALPHABET.get(index).copied().unwrap_or(b'0'))
            })
            .collect();
        Self(code)
    }

    /// A square code's secret from 16 random bytes, five bits to a character, zeros after the last.
    #[must_use]
    pub fn square(bytes: [u8; 16]) -> Self {
        let (mut held, mut bits, mut code) = (0u32, 0u32, String::with_capacity(SQUARE_CHARS));
        let mut put = |index: u32| {
            let at = usize::try_from(index & 31).unwrap_or(0);
            code.push(char::from(ALPHABET.get(at).copied().unwrap_or(b'0')));
        };
        for byte in bytes {
            (held, bits) = ((held << 8) | u32::from(byte), bits + 8);
            while bits >= 5 {
                bits -= 5;
                put(held >> bits);
            }
            held &= (1 << bits) - 1;
        }
        put(held << (5 - bits));
        Self(code)
    }

    /// Takes the code as a person types it: any case, with or without dashes and spaces.
    pub fn parse(typed: &str) -> Result<Self, PairingError> {
        let mut code = String::with_capacity(CODE_CHARS);
        for typed_char in typed.chars().filter(|c| !matches!(c, '-' | ' ')) {
            let upper = match typed_char.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                other => other,
            };
            if !u8::try_from(upper).is_ok_and(|byte| ALPHABET.contains(&byte)) {
                return Err(PairingError::Code(format!(
                    "`{typed_char}` is not in a pairing code"
                )));
            }
            code.push(upper);
        }
        if code.chars().count() != CODE_CHARS {
            let got = code.chars().count();
            return Err(PairingError::Code(format!(
                "a pairing code has {CODE_CHARS} characters, not {got}"
            )));
        }
        Ok(Self(code))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// What the relay id is made from: a typed code's public tag, or the whole of a square's,
    /// which has no public part.
    #[must_use]
    pub fn tag(&self) -> &str {
        match self.0.len() {
            CODE_CHARS => self.0.get(..TAG_CHARS).unwrap_or_default(),
            _ => &self.0,
        }
    }
}

/// Grouped in fours for reading aloud: `7K4M-2P9Q`.
impl std::fmt::Display for PairingCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let chars: Vec<char> = self.0.chars().collect();
        let groups: Vec<String> = chars
            .chunks(4)
            .map(|group| group.iter().collect())
            .collect();
        f.write_str(&groups.join("-"))
    }
}

impl std::fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PairingCode(…)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PairingError {
    #[error("not a 64-digit hex key: {0}")]
    Key(String),
    #[error("{0}")]
    Code(String),
    #[error("not a pairing link: {0}")]
    Link(String),
}

/// What each side says first inside the finished channel: the name the other pins it under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairHello {
    pub name: String,
    pub os: String,
    pub arch: String,
    #[serde(default, flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// The answer to `_yi/pair_code`: a fresh code and how long it lives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairCodeResult {
    pub code: PairingCode,
    pub expires_in_secs: u64,
}

/// What `_yi/pair_code` takes. `square` asks for a pairing a phone's camera reads in place of a
/// typed code; a host waits under one or the other, never both, since a watcher takes the weaker.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairCodeParams {
    #[serde(default)]
    pub square: bool,
}

/// The answer to `_yi/pair_code` with `square`: the link, and the QR code that holds it as one
/// string a row, `1` dark and `0` light, without the quiet zone a drawing adds round it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairSquareResult {
    pub link: PairLink,
    pub rows: Vec<String>,
    pub expires_in_secs: u64,
}

/// Sent, with params `{"id": <the asking request's id>}`, to the client that asked for a code
/// once the host stops waiting under it: it paired, expired, or a newer code took its place.
pub const PAIR_CODE_ENDED: &str = "_yi/pair_code_ended";

pub const LINK_PREFIX: &str = "yi://pair/";
/// A link longer than this is not one a host wrote, and is not read further.
pub const LINK_MAX: usize = 1024;
/// The most characters of a host's name a link carries.
pub const LINK_NAME_MAX: usize = 64;

/// `yi://pair/<secret>?relay=<host:port>&host=<name>`: a square code's secret, the relay the host
/// waits at, and the name it goes by, which only labels the question until the host says its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairLink {
    pub code: PairingCode,
    pub relay: String,
    pub host: String,
}

impl PairLink {
    pub fn parse(link: &str) -> Result<Self, PairingError> {
        let bad = |why: &str| PairingError::Link(why.to_owned());
        if link.len() > LINK_MAX {
            return Err(bad(&format!("longer than {LINK_MAX} bytes")));
        }
        if link.contains('#') {
            return Err(bad("it carries a #fragment"));
        }
        let rest = link
            .strip_prefix(LINK_PREFIX)
            .ok_or_else(|| bad(&format!("it does not start {LINK_PREFIX}")))?;
        let (code, fields) = rest
            .split_once('?')
            .ok_or_else(|| bad("it names no relay or host"))?;
        let in_alphabet = code.bytes().all(|byte| ALPHABET.contains(&byte));
        if code.len() != SQUARE_CHARS || !in_alphabet {
            return Err(bad(&format!(
                "its code is not {SQUARE_CHARS} pairing-code characters"
            )));
        }
        let last = code
            .bytes()
            .last()
            .and_then(|b| ALPHABET.iter().position(|&a| a == b));
        if last.is_none_or(|index| index & 0b11 != 0) {
            return Err(bad(
                "its code's last character sets bits past the secret's 128",
            ));
        }
        let (mut relay, mut host) = (None, None);
        for field in fields.split('&') {
            let (key, value) = field.split_once('=').unwrap_or((field, ""));
            let slot = match key {
                "relay" => &mut relay,
                "host" => &mut host,
                _ => return Err(bad("it has a field other than relay and host")),
            };
            if slot.replace(unescape(value)?).is_some() {
                return Err(bad(&format!("it names its {key} twice")));
            }
        }
        let relay = relay.ok_or_else(|| bad("it names no relay"))?;
        if !relay_ok(&relay) {
            return Err(bad("its relay is not a host:port address"));
        }
        let host = host.ok_or_else(|| bad("it names no host"))?;
        let chars = host.chars().count();
        let hidden = |ch: char| ch.is_control() || crate::encoding::invisible(ch);
        if chars == 0 || chars > LINK_NAME_MAX || host.chars().any(hidden) {
            return Err(bad(&format!(
                "its host name is not 1 to {LINK_NAME_MAX} printable characters"
            )));
        }
        Ok(Self {
            code: PairingCode(code.to_owned()),
            relay,
            host,
        })
    }
}

/// `host:port` with a DNS name or an IPv4 address, or `[IPv6]:port`; the port is 1 to 65535
/// in digits alone, with no sign and no leading zero.
fn relay_ok(relay: &str) -> bool {
    let Some((host, port)) = relay.rsplit_once(':') else {
        return false;
    };
    let digits = port.bytes().all(|b| b.is_ascii_digit()) && !port.starts_with('0');
    let port_ok = digits && port.parse::<u16>().is_ok_and(|port| port > 0);
    let label = |label: &str| {
        (1..=63).contains(&label.len())
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    let host_ok = match host.strip_prefix('[').and_then(|v6| v6.strip_suffix(']')) {
        Some(v6) => v6.parse::<std::net::Ipv6Addr>().is_ok(),
        None => host.len() <= 253 && host.split('.').all(label),
    };
    port_ok && host_ok
}

/// Every byte but a letter, a digit, `-._~` and `:` is written `%XX`.
fn escape(text: &str) -> String {
    let kept = |b: u8| b.is_ascii_alphanumeric() || b"-._~:".contains(&b);
    text.bytes()
        .map(|b| match kept(b) {
            true => char::from(b).to_string(),
            false => format!("%{b:02X}"),
        })
        .collect()
}

fn unescape(text: &str) -> Result<String, PairingError> {
    let bad = || PairingError::Link("a field's %-escape is broken".to_owned());
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let digit = |d: Option<u8>| d.and_then(|d| char::from(d).to_digit(16));
        let (high, low) = (
            digit(rest.next()).ok_or_else(bad)?,
            digit(rest.next()).ok_or_else(bad)?,
        );
        bytes.push(u8::try_from(high * 16 + low).map_err(|_| bad())?);
    }
    String::from_utf8(bytes).map_err(|_| PairingError::Link("a field is not UTF-8".to_owned()))
}

impl std::fmt::Display for PairLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (code, relay, host) = (self.code.as_str(), escape(&self.relay), escape(&self.host));
        write!(f, "{LINK_PREFIX}{code}?relay={relay}&host={host}")
    }
}

impl Serialize for PairLink {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PairLink {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let link = String::deserialize(deserializer)?;
        Self::parse(&link).map_err(serde::de::Error::custom)
    }
}
