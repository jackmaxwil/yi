use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value};
use yi_types::tool_value::ContextSlice;

use crate::ripwire::Near;
use crate::tool::{Tool, ToolContext, ToolKind, ToolOutput};

pub struct SemanticNeighborhood {
    pub body: String,
    pub files: Vec<String>,
    pub slices: Vec<ContextSlice>,
    pub complete: bool,
}

pub trait SemanticProvider: Send + Sync {
    fn neighborhood(
        &self,
        symbols: &[String],
        dropped_symbols: usize,
        repo_root: &Path,
        context: &ToolContext,
    ) -> Result<SemanticNeighborhood, String>;
}

pub struct RoutedGetContextTool {
    provider: Arc<dyn SemanticProvider>,
    fallback: bool,
}

impl RoutedGetContextTool {
    pub fn new(provider: Arc<dyn SemanticProvider>, fallback: bool) -> Self {
        Self { provider, fallback }
    }
}

impl Tool for RoutedGetContextTool {
    fn name(&self) -> &str {
        "get_context"
    }

    fn description(&self) -> &str {
        "Scoped context packet with language-server semantics and ripwire's task, test and document layers. Guide: read(\"yi://tools/get_context\")."
    }

    fn schema(&self) -> Value {
        super::schema()
    }

    fn table_schema(&self) -> Value {
        crate::shape_only(&self.schema())
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }

    fn execute(&self, input: Map<String, Value>, context: &ToolContext) -> ToolOutput {
        execute_with(
            input,
            context,
            Some((self.provider.as_ref(), self.fallback)),
        )
    }
}

pub(super) fn execute_with(
    input: Map<String, Value>,
    context: &ToolContext,
    route: Option<(&dyn SemanticProvider, bool)>,
) -> ToolOutput {
    let query = super::Query::parse(&input, &context.cwd, context);
    let (text, data) = super::packet(&query, context, route);
    let mut output = crate::tool::text_output(text);
    output.value = context.program.then(|| {
        let layer = |layer: super::Layer| {
            let (body, absent) = match layer.body {
                Some(Ok(text)) => (Some(text), None),
                Some(Err(why)) => (None, Some(why)),
                None => (None, Some(format!("not asked: {}", layer.unasked))),
            };
            yi_types::tool_value::ContextLayer {
                name: layer.name.to_owned(),
                body,
                absent,
            }
        };
        let value = yi_types::tool_value::ContextValue {
            layers: data.layers.into_iter().map(layer).collect(),
            slices: data.slices,
            tests: data.tests,
            docs: data.docs,
        };
        serde_json::to_value(value).unwrap_or(Value::Null)
    });
    output
}

pub(super) fn routed_neighborhood(
    route: Option<(&dyn SemanticProvider, bool)>,
    symbols: &[String],
    dropped_symbols: usize,
    repo_root: &Path,
    context: &ToolContext,
) -> Result<Near, String> {
    let legacy = || crate::ripwire::neighborhood(symbols, dropped_symbols, repo_root, context);
    let Some((provider, fallback)) = route else {
        return legacy();
    };
    match provider.neighborhood(symbols, dropped_symbols, repo_root, context) {
        Ok(primary) => {
            let complete = primary.complete;
            let mut near = Near {
                body: format!("[lsp]\n{}", primary.body),
                files: primary.files,
                slices: primary.slices,
            };
            if complete || !fallback {
                return Ok(near);
            }
            match legacy() {
                Ok(legacy) => {
                    near.body
                        .push_str(&format!("\n\n[ripwire coverage]\n{}", legacy.body));
                    for file in legacy.files {
                        if !near.files.contains(&file) {
                            near.files.push(file);
                        }
                    }
                    near.slices.extend(legacy.slices);
                }
                Err(why) => near
                    .body
                    .push_str(&format!("\n\n[ripwire coverage absent: {why}]")),
            }
            Ok(near)
        }
        Err(why) if fallback => {
            let mut near =
                legacy().map_err(|legacy| format!("{why}; ripwire fallback failed: {legacy}"))?;
            near.body = format!("[LSP unavailable: {why}]\n\n[ripwire]\n{}", near.body);
            Ok(near)
        }
        Err(why) => Err(why),
    }
}
