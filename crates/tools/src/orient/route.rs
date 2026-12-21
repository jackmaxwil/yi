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
}

impl RoutedGetContextTool {
    pub fn new(provider: Arc<dyn SemanticProvider>) -> Self {
        Self { provider }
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
        execute_with(input, context, Some(self.provider.as_ref()))
    }
}

pub(super) fn execute_with(
    input: Map<String, Value>,
    context: &ToolContext,
    route: Option<&dyn SemanticProvider>,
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
    route: Option<&dyn SemanticProvider>,
    symbols: &[String],
    dropped_symbols: usize,
    repo_root: &Path,
    context: &ToolContext,
) -> Result<Near, String> {
    let Some(provider) = route else {
        return crate::ripwire::neighborhood(symbols, dropped_symbols, repo_root, context);
    };
    let primary = provider.neighborhood(symbols, dropped_symbols, repo_root, context)?;
    Ok(Near {
        body: format!("[lsp]\n{}", primary.body),
        files: primary.files,
        slices: primary.slices,
    })
}
