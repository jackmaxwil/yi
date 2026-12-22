use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use yi_runtime::{AgentSession, lsp_tool::LspTool};
use yi_types::acp_method::{AcpLspParams, AcpLspResult};

use crate::{INTERNAL_ERROR, INVALID_PARAMS, METHOD_NOT_FOUND, method};

pub fn handles(method: &str) -> bool {
    matches!(
        method,
        yi_types::acp_method::LSP_METHOD | yi_types::acp_method::LSP_CANCEL_METHOD
    )
}

pub fn capabilities() -> [(String, Value); 2] {
    let mut meta = yi_types::acp::AcpMeta::default();
    meta.yi.lsp = Some(yi_types::acp::AcpLspCapabilities {
        version: 1,
        operations: [
            "hover",
            "definition",
            "references",
            "diagnostics",
            "codeActions",
            "rename",
            "servers",
            "continue",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        cancellation: true,
    });
    [
        ("authMethods".to_owned(), json!([])),
        ("_meta".to_owned(), json!(meta)),
    ]
}

impl crate::AcpState {
    pub async fn lsp(&mut self, method: &str, params: &Value) -> Result<Value, (i64, String)> {
        if let Some(id) = params.get("sessionId").and_then(Value::as_str) {
            let id = id.to_owned();
            self.ensure_loaded(&id);
        }
        let (handle, _) = self.session(params)?;
        if method == yi_types::acp_method::LSP_CANCEL_METHOD {
            return Ok(cancel(&handle.session));
        }
        let session = Arc::clone(&handle.session);
        let params = params.clone();
        tokio::task::spawn_blocking(move || query(&session, &params))
            .await
            .map_err(|error| (INTERNAL_ERROR, format!("language query failed: {error}")))?
    }
}

pub fn query(session: &AgentSession, params: &Value) -> Result<Value, (i64, String)> {
    let tool = session.lsp_tool().ok_or((
        METHOD_NOT_FOUND,
        "this session has no language-intelligence adapter".to_owned(),
    ))?;
    let root = session.working_folder().ok_or((
        INTERNAL_ERROR,
        "this session has no working folder".to_owned(),
    ))?;
    let wall = session.wall();
    run(tool, root, wall.deny_read, method::parse(params))
}

pub fn cancel(session: &AgentSession) -> Value {
    if let Some(tool) = session.lsp_tool() {
        tool.cancel();
    }
    crate::method::empty()
}

fn run(
    tool: Arc<LspTool>,
    root: PathBuf,
    deny_read: Vec<PathBuf>,
    asked: AcpLspParams,
) -> Result<Value, (i64, String)> {
    let mut input = Map::new();
    input.insert("operation".to_owned(), json!(asked.operation));
    if !asked.path.is_empty() {
        input.insert("path".to_owned(), json!(asked.path));
    }
    if let Some(line) = asked.line {
        input.insert("line".to_owned(), json!(line));
    }
    if let Some(col) = asked.col {
        input.insert("col".to_owned(), json!(col));
    }
    if let Some(page) = asked.page {
        input.insert("page".to_owned(), json!(page));
    }
    if let Some(offset) = asked.offset {
        input.insert("offset".to_owned(), json!(offset));
    }
    if let Some(new_name) = asked.new_name {
        input.insert("newName".to_owned(), json!(new_name));
    }
    let output = tool
        .query(&input, &root, &deny_read)
        .map_err(|error| (INVALID_PARAMS, error))?;
    let mut text = String::new();
    for block in &output.result.content {
        let yi_types::message::Content::Text { text: block, .. } = block else {
            return Err((
                INTERNAL_ERROR,
                "the language adapter returned non-text content".to_owned(),
            ));
        };
        text.push_str(block);
    }
    let details = output.result.details;
    let string = |name: &str| {
        details
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or((INTERNAL_ERROR, format!("language page has no {name}")))
    };
    let number = |name: &str| {
        details
            .get(name)
            .and_then(Value::as_u64)
            .ok_or((INTERNAL_ERROR, format!("language page has no {name}")))
    };
    let result = AcpLspResult {
        text,
        operation: string("operation")?,
        provenance: string("provenance")?,
        freshness: string("freshness")?,
        page: number("page")?,
        offset: number("offset")?,
        next_offset: details.get("nextOffset").and_then(Value::as_u64),
        returned_bytes: number("returnedBytes")?,
        total_bytes: number("totalBytes")?,
        extra: Map::new(),
    };
    Ok(crate::method::lsp(result))
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::sync::Mutex;

    use yi_lsp::model::Language;
    use yi_runtime::lsp_service::LspService;

    use super::*;

    const FAKE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../lsp/tests/fixtures/fake/server.py"
    );
    const BASIC: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../lsp/tests/fixtures/fake/basic.json"
    );
    const QUIET: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../lsp/tests/fixtures/fake/cancel.json"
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
    const SILENT: &[Language] = &[Language {
        server: "quiet-fake",
        language: "Rust",
        id: "rust",
        quiescent: false,
        extensions: &["rs"],
        program: "python3",
        args: &[FAKE, QUIET],
        inherit: &[],
        offline: |_| &[],
        options: |_| Value::Null,
    }];

    #[test]
    fn a_direct_query_shares_the_engine_but_not_the_models_retained_page()
    -> Result<(), Box<dyn Error>> {
        let root = std::env::temp_dir().join(format!("yi-acp-lsp-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src"))?;
        std::fs::write(root.join("src/lib.rs"), "fn main() { let x = 1; }\n")?;
        let service = Arc::new(Mutex::new(LspService::with_languages(LANGUAGES)));
        let client = Arc::new(LspTool::new(true, Arc::clone(&service)));
        let asked = AcpLspParams {
            operation: "hover".to_owned(),
            path: "src/lib.rs".to_owned(),
            line: Some(1),
            col: Some(14),
            ..AcpLspParams::default()
        };
        let reply = run(client, root.clone(), Vec::new(), asked).map_err(|error| error.1)?;
        assert_eq!(reply["operation"], "hover");
        assert_eq!(reply["page"], 1);
        assert_eq!(reply["freshness"], "snapshot");
        assert!(
            reply["provenance"]
                .as_str()
                .is_some_and(|text| text.contains("server=fake")),
            "{reply}"
        );
        assert!(
            reply["text"]
                .as_str()
                .is_some_and(|text| text.contains("untrusted")),
            "{reply}"
        );

        let model = Arc::new(LspTool::new(true, service));
        let continuation = AcpLspParams {
            operation: "continue".to_owned(),
            page: Some(1),
            offset: Some(0),
            ..AcpLspParams::default()
        };
        let error = run(model, root, Vec::new(), continuation)
            .err()
            .ok_or("the model continued the client's page")?;
        assert!(error.1.contains("expired"), "{error:?}");
        Ok(())
    }

    #[test]
    fn cancellation_ends_the_query_and_names_the_request_on_the_wire() -> Result<(), Box<dyn Error>>
    {
        let root = std::env::temp_dir().join(format!("yi-acp-lsp-cancel-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src"))?;
        std::fs::write(root.join("src/lib.rs"), "fn main() { let x = 1; }\n")?;
        let service = Arc::new(Mutex::new(LspService::with_languages(SILENT)));
        let client = Arc::new(LspTool::new(true, Arc::clone(&service)));
        let asked = AcpLspParams {
            operation: "hover".to_owned(),
            path: "src/lib.rs".to_owned(),
            line: Some(1),
            col: Some(14),
            ..AcpLspParams::default()
        };
        let running = {
            let client = Arc::clone(&client);
            let root = root.clone();
            std::thread::spawn(move || run(client, root, Vec::new(), asked))
        };
        let methods = root.join(".fake.methods");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !std::fs::read_to_string(&methods)
            .is_ok_and(|text| text.contains("textDocument/hover"))
        {
            if std::time::Instant::now() >= deadline {
                return Err("the fake server never received hover".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        client.cancel();
        let reply = running.join().map_err(|_| "language query panicked")?;
        let error = reply.err().ok_or("the query survived cancellation")?;
        assert!(error.1.contains("cancelled"), "{error:?}");
        let written = std::fs::read_to_string(methods)?;
        assert!(written.contains("$/cancelRequest"), "{written}");
        Ok(())
    }
}
