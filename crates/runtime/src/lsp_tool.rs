use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value, json};
use yi_lsp::model::Spot;
use yi_lsp::protocol;
use yi_tools::{CancelFlag, Tool, ToolContext, ToolKind, ToolOutput, error_output, text_output};
use yi_types::acp_method::AcpLspResult;

use crate::lsp_service::{Answer, LspService, Operation, Query, proposed};

const PAGE_BYTES: usize = 16 * 1024;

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
    service: LspService,
    retained: Mutex<Retained>,
}

impl LspTool {
    pub fn new(service: LspService) -> Self {
        Self {
            service,
            retained: Mutex::new(Retained::default()),
        }
    }

    pub fn service(&self) -> &LspService {
        &self.service
    }

    fn present(
        &self,
        operation: Operation,
        root: PathBuf,
        deny_read: &[PathBuf],
        provenance: String,
        mut value: Value,
    ) -> Result<ToolOutput, String> {
        let hidden = authorize_locations(&mut value, &root, deny_read);
        let mut body = serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?;
        if hidden > 0 {
            body.push_str(&format!(
                "\n[… {hidden} place(s) hidden by the read policy]"
            ));
        }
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

    /// The model's view of an answer an app was given.
    pub fn present_answer(&self, query: &Query, answer: &Answer) -> Result<ToolOutput, String> {
        let value = proposed(query, answer).map_err(|why| why.to_string())?;
        let root = query
            .root
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let provenance = answer.provenance.clone();
        self.present(query.operation, root, &query.deny, provenance, value)
    }

    /// The page as `_yi/lsp` carries it beside its items.
    pub fn page_into(&self, output: &ToolOutput, result: &mut AcpLspResult) {
        for block in &output.result.content {
            if let yi_types::message::Content::Text { text, .. } = block {
                result.text.push_str(text);
            }
        }
        let details = &output.result.details;
        let word = |name: &str| {
            details
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
        };
        let number = |name: &str| details.get(name).and_then(Value::as_u64);
        result.operation = word("operation").to_owned();
        result.provenance = word("provenance").to_owned();
        result.freshness = word("freshness").to_owned();
        result.page = number("page");
        result.offset = number("offset");
        result.next_offset = number("nextOffset");
        result.returned_bytes = number("returnedBytes");
        result.total_bytes = number("totalBytes");
        if result.state.is_empty() {
            result.state = "ready".to_owned();
        }
    }

    pub fn query(
        &self,
        input: &Map<String, Value>,
        cwd: &Path,
        deny_read: &[PathBuf],
        halt: Option<CancelFlag>,
    ) -> Result<ToolOutput, String> {
        if input.get("operation").and_then(Value::as_str) == Some("continue") {
            let (id, offset) = continuation_of(input)?;
            return self.continue_page(id, offset, cwd, deny_read);
        }
        let operation = operation_of(input)?;
        let spot = spot_of(input, operation)?;
        let root = cwd.canonicalize().map_err(|error| error.to_string())?;
        let query = Query {
            text: input
                .get("newName")
                .and_then(Value::as_str)
                .map(str::to_owned),
            deny: deny_read.to_vec(),
            halt,
            ..Query::new(operation, &spot, &root)
        };
        let answered = self.service.for_model(&query);
        let (value, provenance) = answered.map_err(|why| why.to_string())?;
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
        let halt = Some(context.cancelled.clone());
        match self.query(&input, &context.cwd, &context.deny_read, halt) {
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
    let name = input.get("operation").and_then(Value::as_str).ok_or(
        "operation is required: hover, definition, references, diagnostics, codeActions, rename, servers or continue",
    )?;
    Operation::named(name)
        .filter(|operation| operation.for_model())
        .ok_or_else(|| format!("unsupported LSP operation: {name}"))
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

/// Takes out of `value` every place the read policy walls off, and says how many; one outside
/// the folder is marked so, since it can be read and not edited.
pub fn authorize_locations(value: &mut Value, root: &Path, deny_read: &[PathBuf]) -> usize {
    let place = |value: &Value| {
        let uri = ["targetUri", "uri"]
            .iter()
            .find_map(|key| value.get(*key))?;
        let path = protocol::path_of(uri.as_str()?)?;
        Some(path.canonicalize().unwrap_or(path))
    };
    let walled =
        |value: &Value| place(value).is_some_and(|path| yi_tools::walled(deny_read, &path));
    match value {
        Value::Array(items) => {
            let before = items.len();
            items.retain(|item| !walled(item));
            let hidden = before.saturating_sub(items.len());
            let within = items.iter_mut();
            within.fold(hidden, |hidden, item| {
                hidden.saturating_add(authorize_locations(item, root, deny_read))
            })
        }
        Value::Object(_) if walled(value) => {
            *value = Value::Null;
            1
        }
        Value::Object(_) => {
            let outside = place(value).is_some_and(|path| !path.starts_with(root));
            let Some(map) = value.as_object_mut() else {
                return 0;
            };
            let hidden = map.values_mut().fold(0_usize, |hidden, item| {
                hidden.saturating_add(authorize_locations(item, root, deny_read))
            });
            if outside {
                map.insert("outside".to_owned(), Value::Bool(true));
            }
            hidden
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => 0,
    }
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
    fn a_walled_place_is_taken_out_and_counted_and_one_outside_is_marked()
    -> Result<(), Box<dyn Error>> {
        let base = std::env::temp_dir().join(format!("yi-lsp-tool-auth-{}", std::process::id()));
        let (root, secret) = (base.join("project"), base.join("secret"));
        std::fs::create_dir_all(&root)?;
        std::fs::create_dir_all(&secret)?;
        let (root, secret) = (root.canonicalize()?, secret.canonicalize()?);
        let at = |path: PathBuf| json!({"targetUri": protocol::uri_of(&path)});
        let (own, core) = (root.join("lib.rs"), base.canonicalize()?.join("core.rs"));
        let mut value = json!([at(own.clone()), at(secret.join("key.rs")), at(core.clone())]);
        let hidden = authorize_locations(&mut value, &root, std::slice::from_ref(&secret));
        assert_eq!(hidden, 1);
        let mut outside = at(core);
        outside["outside"] = json!(true);
        assert_eq!(value, json!([at(own), outside]));
        let mut one = at(secret.join("key.rs"));
        assert_eq!(authorize_locations(&mut one, &root, &[secret]), 1);
        assert_eq!(one, Value::Null);
        Ok(())
    }
}
