use serde_json::Value;
use yi_lsp::model::DocumentVersion;
use yi_lsp::protocol;

use super::LspService;
use super::files::rel_of;

pub(super) struct PullState {
    pub(super) result_id: Option<String>,
    items: Vec<Value>,
}

impl LspService {
    pub(super) fn pull_answer(
        &mut self,
        path: &str,
        result: Result<Value, String>,
    ) -> Result<Value, String> {
        let value = result?;
        let kind = value
            .get("kind")
            .and_then(Value::as_str)
            .ok_or("a diagnostic report has no kind")?;
        let result_id = value
            .get("resultId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        match kind {
            "full" => {
                let items = value
                    .get("items")
                    .and_then(Value::as_array)
                    .cloned()
                    .ok_or("a full diagnostic report has no items")?;
                self.pulled.insert(
                    path.to_owned(),
                    PullState {
                        result_id,
                        items: items.clone(),
                    },
                );
                self.pull_related(&value)?;
                Ok(Value::Array(items))
            }
            "unchanged" => {
                let state = self.pulled.get_mut(path).ok_or(
                    "the server reported unchanged diagnostics without a retained full report",
                )?;
                if result_id.is_some() {
                    state.result_id = result_id;
                }
                Ok(Value::Array(state.items.clone()))
            }
            other => Err(format!("unsupported diagnostic report kind {other}")),
        }
    }

    fn pull_related(&mut self, value: &Value) -> Result<(), String> {
        let Some(root) = self.root.clone() else {
            return Ok(());
        };
        let Some(related) = value.get("relatedDocuments").and_then(Value::as_object) else {
            return Ok(());
        };
        for (uri, report) in related {
            let Some(path) = protocol::path_of(uri).and_then(|abs| rel_of(&root, &abs)) else {
                continue;
            };
            let kind = report
                .get("kind")
                .and_then(Value::as_str)
                .ok_or("a related diagnostic report has no kind")?;
            let result_id = report
                .get("resultId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            match kind {
                "full" => {
                    let items = report
                        .get("items")
                        .and_then(Value::as_array)
                        .cloned()
                        .ok_or("a related full diagnostic report has no items")?;
                    self.pulled.insert(path, PullState { result_id, items });
                }
                "unchanged" => {
                    let state = self.pulled.get_mut(&path).ok_or(
                        "a related unchanged diagnostic report has no retained full report",
                    )?;
                    if result_id.is_some() {
                        state.result_id = result_id;
                    }
                }
                other => {
                    return Err(format!(
                        "unsupported related diagnostic report kind {other}"
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn diagnosed(&mut self, params: &Value) -> Result<(), String> {
        let Some(uri) = params.get("uri").and_then(Value::as_str) else {
            return Ok(());
        };
        let Some(abs) = protocol::path_of(uri) else {
            return Ok(());
        };
        let list = params
            .get("diagnostics")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let path = self
            .root
            .as_ref()
            .and_then(|root| rel_of(root, &abs))
            .unwrap_or_default();
        self.diagnostics.insert(path.clone(), list.clone());
        if let Some(version) = params.get("version").and_then(Value::as_i64) {
            self.diagnostic_versions
                .insert(path.clone(), DocumentVersion(version));
        } else {
            self.diagnostic_versions.remove(&path);
        }
        let ready = self
            .server
            .as_ref()
            .is_none_or(|server| !server.lang.quiescent() || server.idle);
        if ready && self.waiting_diagnostic.as_deref() == Some(path.as_str()) {
            self.waiting_diagnostic = None;
            self.diagnostic_started = None;
            self.response = Some(Ok(Value::Array(list)));
        }
        Ok(())
    }
}
