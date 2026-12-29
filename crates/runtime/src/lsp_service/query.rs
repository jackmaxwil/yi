//! One question as its asker puts it, and the protocol request it becomes.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::{Value, json};
use yi_lsp::model::{LanguageRef, Spot};
use yi_lsp::protocol::utf16_of;

use super::actor::What;
use super::items::Kept;
use super::{Operation, Refusal};

/// The model waits for a server that is still reading the project.
const PATIENT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct Query {
    pub operation: Operation,
    pub root: PathBuf,
    pub path: String,
    pub line: usize,
    pub col: usize,
    /// The end of a selection, when there is one.
    pub end: Option<(usize, usize)>,
    /// The new name, the symbol looked for, or the character that opened a completion.
    pub text: Option<String>,
    /// The name a rename is for, which must stand at the place.
    pub named: Option<String>,
    /// The item `resolve` asks the rest of.
    pub id: Option<String>,
    /// The hash of the text the asker sees.
    pub over: Option<String>,
    /// Reads a file's unsaved text where there is one.
    pub drafts: bool,
    pub patience: Duration,
    pub cancelled: Arc<AtomicBool>,
    /// The asker's own word that it no longer waits.
    pub halt: Option<yi_tools::CancelFlag>,
    /// Places the asker may not read.
    pub deny: Vec<PathBuf>,
}

impl Query {
    pub fn new(operation: Operation, spot: &Spot, root: &Path) -> Self {
        Self {
            operation,
            root: root.to_path_buf(),
            path: spot.path.clone(),
            line: spot.line,
            col: spot.col,
            end: None,
            text: None,
            named: None,
            id: None,
            over: None,
            drafts: false,
            patience: PATIENT,
            cancelled: Arc::default(),
            halt: None,
            deny: Vec::new(),
        }
    }

    pub(super) fn method(
        &self,
        text: &str,
        language: &LanguageRef,
        kept: &Kept,
    ) -> Result<What, Refusal> {
        let uri = |path: &str| {
            let root = self
                .root
                .canonicalize()
                .unwrap_or_else(|_| self.root.clone());
            let file = root.join(path);
            yi_lsp::protocol::uri_of(&file.canonicalize().unwrap_or(file))
        };
        let doc = json!({"uri": uri(&self.path)});
        let start = position(text, self.line, self.col);
        let at = json!({"textDocument": doc, "position": start});
        let with = |key: &str, value: Value| {
            let mut params = at.clone();
            params[key] = value;
            params
        };
        let trigger = self.text.as_ref().filter(|text| !text.is_empty());
        let range =
            |(line, col): (usize, usize)| json!({"start": start, "end": position(text, line, col)});
        Ok(match self.operation {
            Operation::Hover => What::Method("textDocument/hover", at),
            Operation::Definition => What::Method("textDocument/definition", at),
            Operation::References => What::Method(
                "textDocument/references",
                with("context", json!({"includeDeclaration": true})),
            ),
            Operation::Diagnostics => What::Problems,
            Operation::CodeActions => {
                let end = self.end.unwrap_or((self.line, self.col));
                What::Fixes(json!({"textDocument": doc, "range": range(end)}))
            }
            Operation::Rename => {
                let name = trigger
                    .ok_or_else(|| Refusal::Other("newName is required for rename".to_owned()))?;
                let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
                let (line, col) = (count(self.line), count(self.col));
                // Incident: an app's words reached the host between a question and its answer, and
                // the question asked again named the line above.
                if (self.named.iter()).any(|name| !yi_types::lang::named(text, line, col, name)) {
                    return Err(Refusal::Unanswered(yi_types::lang::MOVED.to_owned()));
                }
                What::Method("textDocument/rename", with("newName", json!(name)))
            }
            Operation::Completion => {
                let context = trigger.map_or_else(
                    || json!({"triggerKind": 1}),
                    |typed| json!({"triggerKind": 2, "triggerCharacter": typed}),
                );
                What::Method("textDocument/completion", with("context", context))
            }
            Operation::Signature => What::Method("textDocument/signatureHelp", at),
            Operation::Format => {
                let mut params = json!({"textDocument": doc, "options": indent(text)});
                match self.end {
                    None => What::Method("textDocument/formatting", params),
                    Some(end) => {
                        params["range"] = range(end);
                        What::Method("textDocument/rangeFormatting", params)
                    }
                }
            }
            Operation::Outline => {
                What::Method("textDocument/documentSymbol", json!({"textDocument": doc}))
            }
            Operation::Hints => {
                let end = (text.split('\n').count(), usize::MAX);
                let whole = json!({"textDocument": doc, "range": range(end)});
                What::Method("textDocument/inlayHint", whole)
            }
            Operation::Symbols => {
                let query = self.text.clone().unwrap_or_default();
                What::Method("workspace/symbol", json!({"query": query}))
            }
            Operation::Resolve => {
                let held = self.id.as_deref().and_then(|id| kept.get(id));
                let (of, item) = held.ok_or(Refusal::Stale)?;
                match of {
                    Operation::Completion => What::Method("completionItem/resolve", item),
                    _ => What::Method("codeAction/resolve", item),
                }
            }
            Operation::Servers => {
                let why = format!("{} has no such list", language.server());
                return Err(Refusal::Other(why));
            }
        })
    }
}

/// `line` and `col`, from 1 and in characters, as the protocol counts them.
fn position(text: &str, line: usize, col: usize) -> Value {
    let line = line.saturating_sub(1);
    let words = text.split('\n').nth(line).unwrap_or_default();
    json!({"line": line, "character": utf16_of(words, col.saturating_sub(1))})
}

/// How the file indents already: a formatter with settings of its own ignores it.
fn indent(text: &str) -> Value {
    let lead = |line: &&str| line.starts_with(['\t', ' ']) && !line.trim().is_empty();
    let first = text.lines().find(lead).unwrap_or_default();
    let spaces = first.chars().take_while(|c| *c == ' ').count();
    let tabs = first.starts_with('\t');
    json!({"tabSize": if (1..=8).contains(&spaces) { spaces } else { 4 }, "insertSpaces": !tabs})
}
