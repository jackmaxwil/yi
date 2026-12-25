//! The model's view of a fix or a rename: the protocol's own edit, checked against the files as
//! they are and never applied.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use yi_lsp::edit::{EditError, applied, files};

use super::{Answer, Operation, Query, Refusal};

type Files<'a> = Vec<(PathBuf, Vec<&'a Value>)>;

/// The files an edit names with their changes, each checked against the text it is made on.
pub(super) fn checked<'a>(
    query: &Query,
    answer: &Answer,
    root: &Path,
    edit: &'a Value,
) -> Result<Files<'a>, EditError> {
    if edit.is_null() {
        return Err(EditError::Shape);
    }
    versions(answer, root, edit)?;
    let files = files(root, edit)?;
    for (path, edits) in &files {
        if yi_tools::walled(&query.deny, path) {
            return Err(EditError::Outside);
        }
        let text = answer.view.text(path).map_err(|_| EditError::Stale)?;
        let _whole = applied(&text, edits)?;
    }
    Ok(files)
}

fn versions(answer: &Answer, root: &Path, edit: &Value) -> Result<(), EditError> {
    let changes = edit.get("documentChanges").and_then(Value::as_array);
    for change in changes.into_iter().flatten() {
        let version = change.pointer("/textDocument/version");
        let Some(version) = version.filter(|version| !version.is_null()) else {
            continue;
        };
        let version = version.as_i64().ok_or(EditError::Shape)?;
        let uri = change.pointer("/textDocument/uri").and_then(Value::as_str);
        let path = uri.and_then(yi_lsp::protocol::path_of);
        let path = path.ok_or(EditError::Shape)?;
        let path = path.canonicalize()?;
        let path = path.strip_prefix(root).map_err(|_| EditError::Outside)?;
        // Incident: gopls numbers files nobody opened, and a rename over one was refused as stale;
        // the text a person is shown is checked again where it is written.
        let held = answer.versions.get(path.to_string_lossy().as_ref());
        if held.is_some_and(|held| *held != version) {
            return Err(EditError::Stale);
        }
    }
    Ok(())
}

pub fn proposed(query: &Query, answer: &Answer) -> Result<Value, Refusal> {
    let root = query.root.canonicalize();
    let root = root.map_err(|error| Refusal::Other(error.to_string()))?;
    let edit = &answer.value;
    match query.operation {
        Operation::Rename => {
            let files = checked(query, answer, &root, edit);
            let files = files.map_err(|why| Refusal::Other(why.to_string()))?;
            let mut proposal = json!({"applied": false, "checkedFiles": files.len(), "edit": edit});
            if answer.server.starts_with("clangd") {
                proposal["note"] = json!(super::items::UNREAD);
            }
            Ok(proposal)
        }
        Operation::CodeActions => {
            let actions = edit.as_array().map(Vec::as_slice).unwrap_or_default();
            Ok(actions
                .iter()
                .map(|one| proposal(query, answer, &root, one))
                .collect())
        }
        _ => Ok(edit.clone()),
    }
}

fn proposal(query: &Query, answer: &Answer, root: &Path, action: &Value) -> Value {
    if !action.is_object() {
        let error = "code action is not an object";
        return json!({"applied": false, "valid": false, "error": error});
    }
    let mut proposal = action.clone();
    proposal["applied"] = json!(false);
    if action.get("command").is_some() {
        proposal["commandProhibited"] = json!(true);
    }
    if let Some(edit) = action.get("edit")
        && let Err(why) = checked(query, answer, root, edit)
    {
        // An edit that cannot be made is not shown: it may quote a file the asker may not read.
        proposal["edit"] = Value::Null;
        proposal["valid"] = json!(false);
        proposal["error"] = json!(why.to_string());
    }
    proposal
}
