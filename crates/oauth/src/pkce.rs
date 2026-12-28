use std::io::Read;

use sha2::Digest;
use yi_types::encoding::base64url_nopad;

/// Secrets-grade randomness (D37): /dev/urandom directly — `rand` is banned
/// and hash-seed tricks are for ids, never for PKCE verifiers or CSRF state.
pub fn random_bytes(count: usize) -> Result<Vec<u8>, String> {
    let mut buffer = vec![0u8; count];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut buffer))
        .map_err(|error| format!("cannot read /dev/urandom: {error}"))?;
    Ok(buffer)
}

pub use yi_types::pairing::hex;

pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

pub fn generate() -> Result<Pkce, String> {
    from_verifier(hex(&random_bytes(32)?))
}

pub fn generate_codex() -> Result<Pkce, String> {
    from_verifier(base64url_nopad(&random_bytes(64)?))
}

pub fn generate_anthropic() -> Result<Pkce, String> {
    from_verifier_and_state(
        base64url_nopad(&random_bytes(32)?),
        base64url_nopad(&random_bytes(32)?),
    )
}

fn from_verifier(verifier: String) -> Result<Pkce, String> {
    from_verifier_and_state(verifier, hex(&random_bytes(16)?))
}

fn from_verifier_and_state(verifier: String, state: String) -> Result<Pkce, String> {
    let digest = sha2::Sha256::digest(verifier.as_bytes());
    Ok(Pkce {
        challenge: base64url_nopad(&digest),
        verifier,
        state,
    })
}

pub(crate) fn pkce_for(spec: &crate::registry::OauthCode) -> Result<Pkce, String> {
    if spec.id == crate::registry::CODEX_ID {
        generate_codex()
    } else if spec.id == crate::claude::ANTHROPIC_ID {
        generate_anthropic()
    } else {
        generate()
    }
}
