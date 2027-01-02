//! Provider login. An OAuth provider is a file at `~/.yi/oauth/<provider>.json`,
//! except `cursor`, `openai-codex`, `claude` and `antigravity`, whose endpoints are compiled in.

#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

pub mod antigravity;
pub mod claude;
pub mod cli;
pub mod clients;
pub mod cursor;
pub mod device;
pub mod flow;
pub mod loopback;
pub mod mirror;
pub mod pkce;
pub mod registry;
pub mod relay;
pub mod roots;
pub mod store;
#[cfg(all(test, target_os = "macos"))]
#[path = "../../types/tests/support/threads.rs"]
mod threads;
pub mod tls;
pub mod url;

/// Every public function returns this, so a caller matches instead of parsing
/// strings. `Message` carries the actionable texts (`token expired; run: yi login anthropic`).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Message(String),
}

impl From<String> for Error {
    fn from(text: String) -> Self {
        Self::Message(text)
    }
}

impl From<&str> for Error {
    fn from(text: &str) -> Self {
        Self::Message(text.to_owned())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
