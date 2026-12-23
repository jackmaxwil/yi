//! A value as JSON text, for a store that keeps a JSON type of its own.

use serde::Serialize;
use serde::de::DeserializeOwned;

pub trait Kept: Sized {
    fn to_text(&self) -> Result<String, serde_json::Error>;
    /// None when the text is not this value's shape.
    fn from_text(text: &str) -> Option<Self>;
}

impl<T: Serialize + DeserializeOwned> Kept for T {
    fn to_text(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    fn from_text(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }
}
