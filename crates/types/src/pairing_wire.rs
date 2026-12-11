//! The pairing channel's protocol constants, so a second client reads them here and not out of
//! the tokio code in the acp crate that speaks them.

use sha2::{Digest, Sha256};

use crate::pairing::NoiseKey;

pub const NOISE_PAIR: &str = "Noise_XXpsk0_25519_ChaChaPoly_SHA256";
pub const NOISE_CONNECT: &str = "Noise_KK_25519_ChaChaPoly_SHA256";

/// The pairing pattern takes the pre-shared key before message 1, so a stranger without the code
/// cannot open message 2 and read the host's key; the connect pattern (KK) takes none.
pub const PSK_POSITION: u8 = 0;

pub const PAIR_PROLOGUE: &[u8] = b"yi pair v1";
/// The connect prologue is this, then the client's 32-byte public key.
pub const CONNECT_PROLOGUE: &[u8] = b"yi kk v1";

/// After the host's go, the joiner then the host send one SPAKE2 frame (Ed25519 group, password the
/// eight code characters); the agreed key, not the code, is HKDF's input for the pre-shared key.
pub const SPAKE2_ID_JOINER: &[u8] = b"yi pair joiner";
pub const SPAKE2_ID_HOST: &[u8] = b"yi pair host";

/// The pairing relay id is HKDF of the code's public tag alone, its first three characters.
pub const HKDF_SALT: &[u8] = b"yi pairing v1";
pub const HKDF_INFO_PSK: &[u8] = b"psk";
pub const HKDF_INFO_RENDEZVOUS: &[u8] = b"rendezvous";

/// Every frame is a big-endian `u16` length then that many bytes; a Noise message is never longer.
pub const FRAME_MAX: usize = 65_535;
pub const TAG_LEN: usize = 16;

/// A frame of length zero is the relay speaking, never a client: its reason follows as one frame.
pub const RELAY_FRAME_MARK: [u8; 2] = [0, 0];

/// The client's first frame: `OPEN_PAIR` alone, or `OPEN_CONNECT` then its public key.
pub const OPEN_PAIR: u8 = 1;
pub const OPEN_CONNECT: u8 = 2;
/// The host's answer frame: `VERDICT_GO` alone, or `VERDICT_REFUSED` then the reason as text.
pub const VERDICT_GO: u8 = 0;
pub const VERDICT_REFUSED: u8 = 1;

/// The host rendezvous id is hex SHA-256 of this, then the host's 32-byte public key.
pub const HOST_RENDEZVOUS_PREFIX: &[u8] = b"yi host v1";

/// The join line is `YI-RELAY 1 <role> <purpose> <id>\n`; the relay answers `ok` or `refused <why>`.
pub const JOIN_MAGIC: &str = "YI-RELAY";
pub const JOIN_VERSION: &str = "1";
pub const JOIN_ROLE_HOST: &str = "host";
pub const JOIN_ROLE_PEER: &str = "peer";
pub const JOIN_PURPOSE_PAIR: &str = "pair";
pub const JOIN_PURPOSE_CONNECT: &str = "connect";
pub const JOIN_OK: &str = "ok";
pub const JOIN_REFUSED_PREFIX: &str = "refused ";
/// A rendezvous id is 1 to this many hex digits.
pub const JOIN_ID_MAX: usize = 128;

/// The line a client writes to join `id` at the relay.
#[must_use]
pub fn join_line(role: &str, purpose: &str, id: &str) -> String {
    format!("{JOIN_MAGIC} {JOIN_VERSION} {role} {purpose} {id}\n")
}

/// The relay id a paired host waits under for every later connection: hex SHA-256 of its key.
#[must_use]
pub fn host_rendezvous(key: &NoiseKey) -> String {
    let mut hash = Sha256::new();
    hash.update(HOST_RENDEZVOUS_PREFIX);
    hash.update(key.0);
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
