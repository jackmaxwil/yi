use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use yi_lsp::model::Spot;
use yi_lsp::protocol;
use yi_tools::{Tool, ToolContext, ToolKind, ToolOutput, error_output, text_output};

use crate::lsp_service::{LspCancellation, LspService, Operation};

const PAGE_BYTES: usize = 16 * 1024;

type SavedViews = fn(&Path) -> Result<Value, String>;

struct Page {
    id: u64,
    operation: Operation,
    root: PathBuf,
    deny_read: Vec<PathBuf>,
    provenance: String,
    body: String,
}

#[derive(Default)]
struct Retained {
    serial: u64,
    page: Option<Page>,
}

pub struct LspTool {
    service: Arc<Mutex<LspService>>,
    cancel: LspCancellation,
    retained: Mutex<Retained>,
    saved_views: Option<SavedViews>,
    enabled: bool,
}

impl LspTool {
    pub fn new(enabled: bool, service: Arc<Mutex<LspService>>) -> Self {
        let cancel = match service.lock() {
            Ok(service) => service.cancellation(),
            Err(poisoned) => poisoned.into_inner().cancellation(),
        };
        Self {
            service,
            cancel,
            retained: Mutex::new(Retained::default()),
            saved_views: None,
            enabled,
        }
    }

    pub fn with_broker(enabled: bool, service: Arc<Mutex<LspService>>) -> Self {
        let mut tool = Self::new(enabled, service);
        tool.saved_views = Some(crate::lsp_broker::saved_views);
        tool
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    fn present(
        &self,
        operation: Operation,
        root: PathBuf,
        deny_read: &[PathBuf],
        provenance: String,
        value: Value,
    ) -> Result<ToolOutput, String> {
        authorize_locations(&value, &root, deny_read)?;
        let body = serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?;
        let mut retained = self
            .retained
            .lock()
            .map_err(|_| "language result lock failed".to_owned())?;
        retained.serial = retained
            .serial
            .checked_add(1)
            .ok_or("language result continuation ids are exhausted; start a new session")?;
        let id = retained.serial;
        retained.page = Some(Page {
            id,
            operation,
            root,
            deny_read: deny_read.to_vec(),
            provenance,
            body,
        });
        let page = retained
            .page
            .as_ref()
            .ok_or("language result was not retained")?;
        render(page, 0)
    }

    pub fn query(
        &self,
        input: &Map<String, Value>,
        cwd: &Path,
        deny_read: &[PathBuf],
    ) -> Result<ToolOutput, String> {
        if !self.enabled {
            return Err("LSP is not enabled for this session".into());
        }
        if input.get("operation").and_then(Value::as_str) == Some("continue") {
            let (id, offset) = continuation_of(input)?;
            return self.continue_page(id, offset, cwd, deny_read);
        }
        let operation = operation_of(input)?;
        let spot = spot_of(input, operation)?;
        let root = cwd.canonicalize().map_err(|error| error.to_string())?;
        if operation != Operation::Servers {
            authorize_file(&root, &spot.path, deny_read)?;
        }
        if operation == Operation::Servers
            && let Some(saved_views) = self.saved_views
        {
            let provenance = format!("server=broker root={}", root.display());
            let views = saved_views(&root)?;
            return self.present(operation, root, deny_read, provenance, views);
        }
        let mut service = self
            .service
            .lock()
            .map_err(|_| "language service lock failed".to_owned())?;
        let new_name = input.get("newName").and_then(Value::as_str);
        let value = service.execute_named(operation, &spot, &root, new_name)?;
        let provenance = service.provenance(&spot.path);
        drop(service);
        self.present(operation, root, deny_read, provenance, value)
    }

    fn continue_page(
        &self,
        id: u64,
        offset: usize,
        cwd: &Path,
        deny_read: &[PathBuf],
    ) -> Result<ToolOutput, String> {
        let root = cwd.canonicalize().map_err(|error| error.to_string())?;
        let retained = self
            .retained
            .lock()
            .map_err(|_| "language result lock failed".to_owned())?;
        let page = retained
            .page
            .as_ref()
            .filter(|page| page.id == id)
            .ok_or("that language result expired; run its original operation again")?;
        if page.root != root || page.deny_read != deny_read {
            return Err(
                "the working folder or read policy changed; run the original LSP operation again"
                    .into(),
            );
        }
        render(page, offset)
    }
}

impl Tool for LspTool {
    fn name(&self) -> &str {
        "lsp"
    }

    fn description(&self) -> &str {
        "Read-only language-server navigation and diagnostics. Prefer grep/read for plain text and use native checks for verification."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "operation": {"type": "string", "enum": ["hover", "definition", "references", "diagnostics", "codeActions", "rename", "servers", "continue"]},
                "path": {"type": "string", "description": "A file under the current worktree"},
                "line": {"type": "integer", "minimum": 1},
                "col": {"type": "integer", "minimum": 1},
                "newName": {"type": "string", "description": "The replacement name for rename"},
                "page": {"type": "integer", "minimum": 1, "description": "The retained result id from a cut notice"},
                "offset": {"type": "integer", "minimum": 0, "description": "The byte offset from a cut notice"}
            },
            "required": ["operation"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn validate(&self, input: &Map<String, Value>) -> Result<(), String> {
        if input.get("operation").and_then(Value::as_str) == Some("continue") {
            return continuation_of(input).map(drop);
        }
        let operation = operation_of(input)?;
        spot_of(input, operation).map(drop)
    }

    fn execute(&self, input: Map<String, Value>, context: &ToolContext) -> ToolOutput {
        match self.query(&input, &context.cwd, &context.deny_read) {
            Ok(output) => output,
            Err(why) => error_output(why),
        }
    }
}

fn render(page: &Page, offset: usize) -> Result<ToolOutput, String> {
    if offset > page.body.len() || !page.body.is_char_boundary(offset) {
        return Err(format!(
            "offset {offset} is outside or inside a character of retained result {}; use the offset in its cut notice",
            page.id
        ));
    }
    let end = offset.saturating_add(PAGE_BYTES).min(page.body.len());
    let end = page.body.floor_char_boundary(end);
    let body = page
        .body
        .get(offset..end)
        .ok_or("the retained result page is not on character boundaries")?;
    let next = (end < page.body.len()).then_some(end);
    let notice = if offset > 0 || next.is_some() {
        let call = next.map_or_else(
            || "end of retained result; rerun its original operation for fresh data".to_owned(),
            |at| {
                format!(
                    "continue with lsp(operation=\"continue\", page={}, offset={at})",
                    page.id
                )
            },
        );
        format!(
            "\n[… kept {end} of {} bytes; LSP_PAGE_BYTES is {PAGE_BYTES}; showing bytes {offset}..{end}: {call}]",
            page.body.len()
        )
    } else {
        String::new()
    };
    let source = format!(
        "{} operation={} freshness=snapshot offset={offset}",
        page.provenance,
        page.operation.as_str()
    );
    let text = crate::fetch::fence_untrusted(&source, &format!("{body}{notice}"), None);
    let mut output = text_output(text);
    output.result.details = json!({
        "operation": page.operation.as_str(),
        "provenance": page.provenance,
        "freshness": "snapshot",
        "page": page.id,
        "offset": offset,
        "nextOffset": next,
        "returnedBytes": body.len(),
        "totalBytes": page.body.len(),
    });
    Ok(output)
}

fn operation_of(input: &Map<String, Value>) -> Result<Operation, String> {
    match input.get("operation").and_then(Value::as_str) {
        Some("hover") => Ok(Operation::Hover),
        Some("definition") => Ok(Operation::Definition),
        Some("references") => Ok(Operation::References),
        Some("diagnostics") => Ok(Operation::Diagnostics),
        Some("codeActions") => Ok(Operation::CodeActions),
        Some("rename") => Ok(Operation::Rename),
        Some("servers") => Ok(Operation::Servers),
        Some(other) => Err(format!("unsupported LSP operation: {other}")),
        None => Err(
            "operation is required: hover, definition, references, diagnostics, codeActions, rename, servers or continue".into(),
        ),
    }
}

fn spot_of(input: &Map<String, Value>, operation: Operation) -> Result<Spot, String> {
    if operation == Operation::Servers {
        return Ok(Spot {
            path: String::new(),
            line: 1,
            col: 1,
        });
    }
    let path = input
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .ok_or("path is required")?;
    if operation == Operation::Diagnostics {
        return Ok(Spot {
            path: path.to_owned(),
            line: 1,
            col: 1,
        });
    }
    Ok(Spot {
        path: path.to_owned(),
        line: positive(input, "line")?,
        col: positive(input, "col")?,
    })
}

fn positive(input: &Map<String, Value>, key: &str) -> Result<usize, String> {
    input
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .filter(|value| *value > 0)
        .ok_or_else(|| format!("{key} must be a positive integer"))
}

fn continuation_of(input: &Map<String, Value>) -> Result<(u64, usize), String> {
    let id = input
        .get("page")
        .and_then(Value::as_u64)
        .filter(|id| *id > 0)
        .ok_or("page must be the positive integer from a cut notice")?;
    let offset = input
        .get("offset")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or("offset must be the nonnegative integer from a cut notice")?;
    Ok((id, offset))
}

fn authorize_file(root: &Path, path: &str, deny_read: &[PathBuf]) -> Result<PathBuf, String> {
    let relative = Path::new(path);
    if relative.is_absolute() {
        return Err(format!("{path} is not a file in the working folder"));
    }
    let abs = root
        .join(relative)
        .canonicalize()
        .map_err(|error| format!("{path}: {error}"))?;
    authorize_path(root, &abs, deny_read)?;
    Ok(abs)
}

fn authorize_path(root: &Path, path: &Path, deny_read: &[PathBuf]) -> Result<(), String> {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !canonical.starts_with(root) || yi_tools::walled(deny_read, &canonical) {
        return Err(format!(
            "language-server result is outside the authorized read scope: {}",
            path.display()
        ));
    }
    Ok(())
}

pub fn authorize_locations(
    value: &Value,
    root: &Path,
    deny_read: &[PathBuf],
) -> Result<(), String> {
    match value {
        Value::Array(items) => {
            for item in items {
                authorize_locations(item, root, deny_read)?;
            }
        }
        Value::Object(map) => {
            for (key, value) in map {
                if let Some(path) = protocol::path_of(key) {
                    authorize_path(root, &path, deny_read)?;
                }
                if matches!(key.as_str(), "uri" | "targetUri" | "rootUri")
                    && let Some(uri) = value.as_str()
                    && let Some(path) = protocol::path_of(uri)
                {
                    authorize_path(root, &path, deny_read)?;
                }
                authorize_locations(value, root, deny_read)?;
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    fn page(body: String) -> Page {
        Page {
            id: 1,
            operation: Operation::References,
            root: PathBuf::from("/work"),
            deny_read: Vec::new(),
            provenance: "server=fake generation=1 root=/work".into(),
            body,
        }
    }

    #[test]
    fn a_cut_page_names_its_cap_and_the_exact_continuation() -> Result<(), Box<dyn Error>> {
        let page = page("é".repeat(PAGE_BYTES));
        let first = render(&page, 0)?;
        let Some(yi_types::message::Content::Text { text, .. }) = first.result.content.first()
        else {
            return Err("the page has no text".into());
        };
        assert!(text.contains("LSP_PAGE_BYTES"));
        assert!(text.contains("operation=\"continue\""), "{text}");
        let offset = first
            .result
            .details
            .get("nextOffset")
            .and_then(Value::as_u64)
            .ok_or("no continuation")?;
        let offset = usize::try_from(offset)?;
        let second = render(&page, offset)?;
        assert_eq!(second.result.details.get("nextOffset"), Some(&Value::Null));
        assert_eq!(
            first
                .result
                .details
                .get("returnedBytes")
                .and_then(Value::as_u64),
            Some(16_384)
        );
        Ok(())
    }

    #[test]
    fn saved_views_need_no_file_but_diagnostics_do() -> Result<(), Box<dyn Error>> {
        spot_of(&Map::new(), Operation::Servers)?;
        assert!(spot_of(&Map::new(), Operation::Diagnostics).is_err());
        Ok(())
    }

    #[test]
    fn a_denied_input_file_is_not_read() -> Result<(), Box<dyn Error>> {
        let root = std::env::temp_dir().join(format!("yi-lsp-tool-denied-{}", std::process::id()));
        let secret = root.join("secret");
        std::fs::create_dir_all(&secret)?;
        std::fs::write(secret.join("lib.rs"), "fn secret() {}\n")?;
        let error = authorize_file(
            &root.canonicalize()?,
            "secret/lib.rs",
            &[secret.canonicalize()?],
        )
        .err()
        .ok_or("a denied input file passed authorization")?;
        assert!(
            error.contains("outside the authorized read scope"),
            "{error}"
        );
        Ok(())
    }

    #[test]
    fn a_location_outside_the_worktree_is_not_returned() -> Result<(), Box<dyn Error>> {
        let root = std::env::temp_dir().join(format!("yi-lsp-tool-auth-{}", std::process::id()));
        let outside =
            std::env::temp_dir().join(format!("yi-lsp-tool-outside-{}", std::process::id()));
        std::fs::create_dir_all(&root)?;
        std::fs::create_dir_all(&outside)?;
        let value = json!([{"targetUri": protocol::uri_of(&outside.join("secret.rs"))}]);
        let error = authorize_locations(&value, &root.canonicalize()?, &[]).unwrap_err();
        assert!(
            error.contains("outside the authorized read scope"),
            "{error}"
        );
        let uri = protocol::uri_of(&outside.join("secret.rs"));
        let edit = json!({"changes": {uri: []}});
        let error = authorize_locations(&edit, &root.canonicalize()?, &[]).unwrap_err();
        assert!(
            error.contains("outside the authorized read scope"),
            "{error}"
        );
        Ok(())
    }
}
