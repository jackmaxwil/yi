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

    #[must_use]
    pub fn tag(&self) -> &str {
        self.0.get(..TAG_CHARS).unwrap_or_default()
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
