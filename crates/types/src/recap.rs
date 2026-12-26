use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The `custom{recap}` entry: what a stretch of work came to, kept so every client shows one text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecapRecord {
    /// The id of the last message the recap covers; a later message makes it stale.
    pub through: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl crate::entry::CustomRecord for RecapRecord {
    const TYPE: &'static str = "recap";
}

/// `_yi/recap` result: the summary as `text`, null when there is no work to recap, with the
/// `next` step when one is agreed; or the `reason` no recap was written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpRecapResult {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl AcpRecapResult {
    pub fn of(answer: Result<Option<RecapRecord>, String>) -> Self {
        let (recap, reason) = match answer {
            Ok(recap) => (recap, None),
            Err(reason) => (None, Some(reason)),
        };
        let (text, next) = recap.map_or((None, None), |recap| (Some(recap.summary), recap.next));
        Self {
            text,
            next,
            reason,
            extra: Map::new(),
        }
    }
}
