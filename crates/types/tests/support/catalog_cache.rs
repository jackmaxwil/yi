//! A catalog cache file as `yi_ai::refresh` writes it, so a test can land one mid-run.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

pub fn write(dir: &Path, provider: &str, ids: &[&str], schema: u64) -> Result<PathBuf, String> {
    let entries: Map<String, Value> = ids
        .iter()
        .map(|id| {
            (
                (*id).to_owned(),
                json!({
                    "id": id,
                    "name": id,
                    "api": "openai-completions",
                    "provider": provider,
                    "baseUrl": "https://openrouter.ai/api/v1",
                    "reasoning": false,
                    "input": ["text"],
                    "cost": {"input": 1, "output": 2, "cacheRead": 0, "cacheWrite": 0},
                    "contextWindow": 8192,
                    "maxTokens": 1024,
                }),
            )
        })
        .collect();
    let path = dir.join(format!("{provider}.json"));
    std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    std::fs::write(
        &path,
        json!({"openai-completions": entries, "schema": schema}).to_string(),
    )
    .map_err(|error| error.to_string())?;
    Ok(path)
}
