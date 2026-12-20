use std::path::Path;

use serde_json::{Value, json};
use yi_lsp::edit::{EditError, applied, files};

use super::LspService;

impl LspService {
    fn check_versions(&self, root: &Path, edit: &Value) -> Result<(), EditError> {
        let Some(changes) = edit.get("documentChanges").and_then(Value::as_array) else {
            return Ok(());
        };
        for change in changes {
            let Some(version) = change.pointer("/textDocument/version") else {
                continue;
            };
            if version.is_null() {
                continue;
            }
            let version = version.as_i64().ok_or(EditError::Shape)?;
            let uri = change
                .pointer("/textDocument/uri")
                .ok_or(EditError::Shape)?;
            let path = yi_lsp::protocol::path_of(uri.as_str().ok_or(EditError::Shape)?)
                .ok_or(EditError::Shape)?;
            let relative = path.strip_prefix(root).map_err(|_| EditError::Outside)?;
            let current = self
                .server
                .as_ref()
                .and_then(|server| server.docs.get(&relative.to_string_lossy().into_owned()))
                .map(|doc| doc.version.0)
                .ok_or(EditError::Stale)?;
            if current != version {
                return Err(EditError::Stale);
            }
        }
        Ok(())
    }

    fn validate_workspace_edit(&self, root: &Path, edit: &Value) -> Result<usize, EditError> {
        if edit.is_null() {
            return Err(EditError::Shape);
        }
        self.check_versions(root, edit)?;
        let files = files(root, edit)?;
        for (path, edits) in &files {
            let relative = path.strip_prefix(root).map_err(|_| EditError::Outside)?;
            let text = std::fs::read_to_string(path)?;
            if self
                .server
                .as_ref()
                .and_then(|server| server.docs.get(&relative.to_string_lossy().into_owned()))
                .is_some_and(|doc| doc.text != text)
            {
                return Err(EditError::Stale);
            }
            let _checked = applied(&text, edits)?;
        }
        Ok(files.len())
    }

    pub(super) fn propose_rename(
        &mut self,
        result: Result<Value, String>,
        root: &Path,
    ) -> Result<Value, String> {
        let edit = result?;
        let checked = self
            .validate_workspace_edit(root, &edit)
            .map_err(|error| error.to_string())?;
        Ok(json!({"applied": false, "checkedFiles": checked, "edit": edit}))
    }

    pub(super) fn propose_code_actions(
        &mut self,
        result: Result<Value, String>,
        root: &Path,
    ) -> Result<Value, String> {
        let actions = result?;
        let actions = actions.as_array().ok_or("code actions are not an array")?;
        let mut proposals = Vec::new();
        for action in actions {
            if !action.is_object() {
                proposals.push(json!({
                    "applied": false,
                    "valid": false,
                    "error": "code action is not an object",
                }));
                continue;
            }
            let mut proposal = action.clone();
            proposal["applied"] = json!(false);
            if action.get("command").is_some() {
                proposal["commandProhibited"] = json!(true);
            }
            if let Some(edit) = action.get("edit")
                && let Err(why) = self.validate_workspace_edit(root, edit)
            {
                proposal["valid"] = json!(false);
                proposal["error"] = json!(why.to_string());
            }
            proposals.push(proposal);
        }
        Ok(Value::Array(proposals))
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use yi_lsp::model::{Language, Spot};

    use super::*;

    const FAKE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../lsp/tests/fixtures/fake/server.py"
    );
    const BASIC: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../lsp/tests/fixtures/fake/basic.json"
    );
    const LANGUAGES: &[Language] = &[Language {
        server: "fake",
        language: "Rust",
        id: "rust",
        quiescent: false,
        extensions: &["rs"],
        program: "python3",
        args: &[FAKE, BASIC],
        inherit: &[],
        offline: |_| &[],
        options: |_| Value::Null,
    }];

    #[test]
    fn an_invalid_command_action_is_still_unapplied_and_prohibited() -> Result<(), Box<dyn Error>> {
        let root = std::env::temp_dir();
        let mut service = LspService::new();
        let result = service.propose_code_actions(
            Ok(json!([{"title": "bad", "edit": null, "command": {"title": "run"}}, null])),
            &root,
        )?;
        assert_eq!(result[0]["applied"], false);
        assert_eq!(result[0]["commandProhibited"], true);
        assert_eq!(result[0]["valid"], false);
        assert_eq!(result[1]["applied"], false);
        assert_eq!(result[1]["valid"], false);
        assert_eq!(result[1]["error"], "code action is not an object");
        Ok(())
    }

    #[test]
    fn an_external_disk_change_makes_a_proposal_stale() -> Result<(), Box<dyn Error>> {
        let root = std::env::temp_dir().join(format!("yi-lsp-edit-stale-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src"))?;
        let root = root.canonicalize()?;
        let path = root.join("src/lib.rs");
        std::fs::write(&path, "fn main() {\n    let x = 1;\n}\n")?;
        let spot = Spot {
            path: "src/lib.rs".to_owned(),
            line: 2,
            col: 10,
        };
        let mut service = LspService::with_languages(LANGUAGES);
        service.execute(crate::lsp_service::Operation::Hover, &spot, &root)?;
        let uri = yi_lsp::protocol::uri_of(&path);
        let edit = json!({"changes": {uri: [{"range": {"start": {"line": 1, "character": 8}, "end": {"line": 1, "character": 9}}, "newText": "_x"}]}});
        std::fs::write(&path, "fn changed() {}\n")?;
        assert!(matches!(
            service.validate_workspace_edit(&root, &edit),
            Err(EditError::Stale)
        ));
        Ok(())
    }

    #[test]
    fn a_non_integer_document_version_is_not_a_versionless_edit() -> Result<(), Box<dyn Error>> {
        let service = LspService::new();
        let edit = json!({"documentChanges": [{"textDocument": {"uri": "file:///tmp/a.rs", "version": "one"}, "edits": []}]});
        assert!(matches!(
            service.check_versions(Path::new("/tmp"), &edit),
            Err(EditError::Shape)
        ));
        Ok(())
    }
}
