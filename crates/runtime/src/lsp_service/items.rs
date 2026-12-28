//! What a server said, as a screen draws it: places from 1 and in characters, never the
//! protocol's own units, and the list no longer than one can look through.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};

use serde_json::Value;
use yi_lsp::protocol::{self, char_of};
use yi_types::acp_method::{LspEdit, LspItem, LspSpan};
use yi_types::draft::hash;
use yi_types::lang::{rank, word_start};
use yi_types::search::SearchFile;

use super::edits::{checked, refused};
use super::files::rel_of;
use super::{Answer, LspService, Operation, Query, Refusal};

/// Most items of one answer, and of a completion's, which are the best matches of what is typed.
const ITEMS: usize = 1000;
const COMPLETED: usize = 100;
/// Lists whose items can still be resolved.
const LISTS: usize = 8;

/// The raw items of the last lists, for `resolve`.
#[derive(Default)]
pub(super) struct Kept {
    serial: u64,
    lists: VecDeque<(u64, Operation, Vec<Value>)>,
}

impl Kept {
    fn keep(&mut self, operation: Operation, items: Vec<Value>) -> u64 {
        self.serial = self.serial.saturating_add(1);
        self.lists.push_back((self.serial, operation, items));
        while self.lists.len() > LISTS {
            self.lists.pop_front();
        }
        self.serial
    }

    pub(super) fn get(&self, id: &str) -> Option<(Operation, Value)> {
        let (serial, at) = id.split_once(':')?;
        let (serial, at): (u64, usize) = (serial.parse().ok()?, at.parse().ok()?);
        let (_, operation, items) = self.lists.iter().find(|(held, ..)| *held == serial)?;
        Some((*operation, items.get(at)?.clone()))
    }
}

pub struct Typed {
    pub items: Vec<LspItem>,
    /// How many there were, when `items` holds fewer.
    pub total: Option<usize>,
    /// What is missing from the answer, in words.
    pub note: Option<String>,
}

pub(super) const UNREAD: &str =
    "clangd reads only the files that are open here, so others may still use the old name.";

/// The texts places are in, each read once, as the asker reads it.
struct Texts<'a> {
    root: PathBuf,
    answer: &'a Answer,
    held: BTreeMap<PathBuf, Vec<String>>,
    /// Why the answer is not shown: a place in it is in other words than the asker reads.
    refused: Option<Refusal>,
}

fn lines(text: &str) -> Vec<String> {
    text.split('\n').map(str::to_owned).collect()
}

impl Texts<'_> {
    fn line(&mut self, abs: &Path, line: u64) -> String {
        let nth = usize::try_from(line).unwrap_or(usize::MAX);
        if !self.held.contains_key(abs) {
            let text = self.answer.text_of(&self.root, abs);
            let text = text.unwrap_or_else(|why| self.refuse(why));
            self.held.insert(abs.to_path_buf(), lines(&text));
        }
        let held = self.held.get(abs).and_then(|lines| lines.get(nth));
        held.cloned().unwrap_or_default()
    }

    /// A file that cannot be read, or a fix that cannot be made, leaves the rest of the answer.
    fn refuse(&mut self, why: Refusal) -> String {
        if matches!(why, Refusal::Stale | Refusal::Unanswered(_)) {
            self.refused.get_or_insert(why);
        }
        String::new()
    }

    fn span(&mut self, abs: &Path, range: &Value) -> Option<LspSpan> {
        let (line, unit) = protocol::position(range.get("start")?)?;
        let (end_line, end_unit) = protocol::position(range.get("end")?)?;
        let count = |n: u64| u32::try_from(n.saturating_add(1)).unwrap_or(u32::MAX);
        let start = self.line(abs, line);
        let col = |text: &str, unit| {
            let col = char_of(text.trim_end_matches('\r'), unit).saturating_add(1);
            u32::try_from(col).unwrap_or(u32::MAX)
        };
        Some(LspSpan {
            line: count(line),
            col: col(&start, unit),
            end_line: count(end_line),
            end_col: match end_line == line {
                true => col(&start, end_unit),
                false => {
                    let end = self.line(abs, end_line);
                    col(&end, end_unit)
                }
            },
        })
    }

    /// How the file is named to the asker, and whether it is outside the folder.
    fn name(&self, abs: &Path) -> (String, bool) {
        match rel_of(&self.root, abs) {
            Some(path) => (path, false),
            None => (abs.to_string_lossy().into_owned(), true),
        }
    }

    fn place(&mut self, uri: &Value, range: &Value) -> Option<LspItem> {
        let abs = protocol::path_of(uri.as_str()?)?;
        let abs = abs.canonicalize().unwrap_or(abs);
        if self.answer.view.hides(&abs) {
            return None;
        }
        let at = self.span(&abs, range)?;
        let (path, outside) = self.name(&abs);
        let line = u64::from(at.line).saturating_sub(1);
        Some(LspItem {
            path,
            outside,
            at: Some(at),
            text: clip(self.line(&abs, line).trim()),
            ..LspItem::default()
        })
    }

    fn edit(&mut self, abs: &Path, edit: &Value) -> Option<LspEdit> {
        let range = edit.get("range").or_else(|| edit.get("replace"))?;
        Some(LspEdit {
            path: self.name(abs).0,
            at: self.span(abs, range)?,
            put: edit.get("newText")?.as_str()?.replace("\r\n", "\n"),
            ..LspEdit::default()
        })
    }

    /// Every edit of a workspace edit, and the same file by file when it reaches past the file
    /// asked about, or why it cannot be shown whole.
    fn edits(
        &mut self,
        asked: &Path,
        edit: &Value,
    ) -> Result<(Vec<LspEdit>, Vec<SearchFile>), Refusal> {
        let files = checked(self.answer, &self.root, edit)?;
        let past = files.iter().any(|(abs, _)| abs != asked);
        let (mut all, mut each) = (Vec::new(), Vec::new());
        for (abs, edits) in files {
            for edit in &edits {
                let edit = self.edit(&abs, edit);
                all.push(edit.ok_or_else(|| refused(yi_lsp::edit::EditError::Shape))?);
            }
            if past && !edits.is_empty() {
                each.push(self.file(&abs, &edits)?);
            }
        }
        Ok((all, each))
    }

    fn file(&self, abs: &Path, edits: &[&Value]) -> Result<SearchFile, Refusal> {
        let text = self.answer.text_of(&self.root, abs)?;
        let home = self.answer.view.drafts.as_ref();
        let spans = yi_lsp::edit::spans(&text, edits).map_err(refused)?;
        Ok(SearchFile {
            path: self.name(abs).0,
            hash: hash(text.as_bytes()),
            unsaved: home.is_some_and(|home| crate::draft::unsaved_text(home, abs).is_some()),
            hits: super::preview::hits(&text, &spans),
        })
    }
}

/// One line on a list, in at most this many characters.
const LINE: usize = 200;

fn clip(line: &str) -> String {
    line.chars().take(LINE).collect()
}

fn word(value: &Value, key: &str) -> Option<String> {
    let word = value.get(key).and_then(Value::as_str)?.trim();
    (!word.is_empty()).then(|| word.to_owned())
}

/// Marked text in any of its shapes: a string, a `{value}`, a `{language, value}`, or a list.
fn prose(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Array(parts) => {
            let parts = parts.iter().map(prose).filter(|part| !part.is_empty());
            parts.collect::<Vec<_>>().join("\n\n")
        }
        Value::Object(fields) => {
            let text = fields.get("value").and_then(Value::as_str);
            let text = text.unwrap_or_default().trim();
            match fields.get("language").and_then(Value::as_str) {
                Some(language) if !text.is_empty() => format!("```{language}\n{text}\n```"),
                _ => text.to_owned(),
            }
        }
        _ => String::new(),
    }
}

fn list(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(items) => items.iter().collect(),
        Value::Null => Vec::new(),
        one => vec![one],
    }
}

/// The answer as items; `kept` lists are the ones `resolve` can ask more of.
pub fn typed(service: &LspService, query: &Query, answer: &Answer) -> Result<Typed, Refusal> {
    let root = query.root.canonicalize();
    let root = root.map_err(|error| Refusal::Other(error.to_string()))?;
    let asked = root.join(&query.path);
    let asked = asked.canonicalize().unwrap_or(asked);
    let mut texts = Texts {
        root,
        answer,
        held: BTreeMap::from([(asked.clone(), lines(&answer.text))]),
        refused: None,
    };
    let value = &answer.value;
    let mut note = None;
    let keep = |items: Vec<Value>| service.kept().keep(query.operation, items);
    let items = match query.operation {
        Operation::Hover => {
            let text = value.get("contents").map(prose).unwrap_or_default();
            let at = value
                .get("range")
                .and_then(|range| texts.span(&asked, range));
            let hover = LspItem {
                at,
                text,
                ..LspItem::default()
            };
            Vec::from_iter(Some(hover).filter(|hover| !hover.text.is_empty()))
        }
        Operation::Definition | Operation::References => {
            let places = list(value).into_iter().filter_map(|place| {
                let uri = place.get("targetUri").or_else(|| place.get("uri"))?;
                let range = (place.get("targetSelectionRange")).or_else(|| place.get("range"))?;
                texts.place(uri, range)
            });
            places.collect()
        }
        Operation::Diagnostics => {
            note.clone_from(&answer.part);
            let problems = list(value).into_iter();
            let problems = problems.filter_map(|problem| texts.problem(&asked, problem));
            problems.collect()
        }
        Operation::Completion => {
            let raw = value.get("items").unwrap_or(value);
            let typed = typed_so_far(&answer.text, query);
            let mut found: Vec<(u8, String, &Value)> = list(raw)
                .into_iter()
                .filter_map(|item| {
                    let label = word(item, "label")?;
                    let by = word(item, "filterText").unwrap_or_else(|| label.clone());
                    let order = word(item, "sortText").unwrap_or(label);
                    Some((rank(&by, &typed)?, order, item))
                })
                .collect();
            found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
            let total = found.len();
            found.truncate(COMPLETED);
            let kept = keep(found.iter().map(|(_, _, item)| (*item).clone()).collect());
            let items = found.iter().enumerate().map(|(at, (_, _, item))| {
                texts.completion(&asked, item, &typed, query, format!("{kept}:{at}"))
            });
            let items = items.collect();
            return Ok(Typed {
                items,
                total: (total > COMPLETED).then_some(total),
                note: None,
            });
        }
        Operation::Resolve => {
            let typed = typed_so_far(&answer.text, query);
            let held = query.id.clone().unwrap_or_default();
            let (of, item) = service.kept().get(&held).ok_or(Refusal::Stale)?;
            let value = &filled(item, value);
            vec![match of {
                Operation::Completion => texts.completion(&asked, value, &typed, query, held),
                _ => texts.fix(&asked, value, Some(held))?,
            }]
        }
        Operation::CodeActions => {
            let raw: Vec<Value> = list(value).into_iter().cloned().collect();
            let kept = keep(raw.clone());
            let fixes = raw.iter().enumerate();
            let fixes: Vec<LspItem> = fixes
                .filter_map(|(at, fix)| {
                    let fix = texts.fix(&asked, fix, Some(format!("{kept}:{at}")));
                    fix.map_err(|why| _ = texts.refuse(why)).ok()
                })
                .collect();
            note = left_out(raw.len().saturating_sub(fixes.len()));
            fixes
        }
        Operation::Rename => {
            if value.is_null() {
                return Err(Refusal::Other("this cannot be renamed".to_owned()));
            }
            let (edits, files) = texts.edits(&asked, value)?;
            note = answer
                .server
                .starts_with("clangd")
                .then(|| UNREAD.to_owned());
            vec![LspItem {
                text: query.text.clone().unwrap_or_default(),
                edits,
                files,
                ..LspItem::default()
            }]
        }
        Operation::Format => {
            let edits = list(value).into_iter();
            let edits: Vec<LspEdit> = edits.filter_map(|edit| texts.edit(&asked, edit)).collect();
            Vec::from_iter((!edits.is_empty()).then(|| LspItem {
                edits,
                ..LspItem::default()
            }))
        }
        Operation::Signature => signatures(value),
        Operation::Outline => {
            let mut items = Vec::new();
            texts.outline(&asked, value, &mut items);
            items
        }
        Operation::Hints => {
            let hints = list(value).into_iter();
            hints.filter_map(|hint| texts.hint(&asked, hint)).collect()
        }
        Operation::Symbols => {
            let symbols = list(value).into_iter().filter_map(|symbol| {
                let location = symbol.get("location")?;
                let mut item = texts.place(location.get("uri")?, location.get("range")?)?;
                item.text = word(symbol, "name")?;
                item.detail = word(symbol, "containerName");
                item.kind = kind(symbol, &SYMBOLS);
                Some(item)
            });
            symbols.collect()
        }
        Operation::Servers => Vec::new(),
    };
    if let Some(why) = texts.refused {
        return Err(why);
    }
    let total = items.len();
    Ok(Typed {
        items: items.into_iter().take(ITEMS).collect(),
        total: (total > ITEMS).then_some(total),
        note,
    })
}

fn left_out(fixes: usize) -> Option<String> {
    let (count, each) = match fixes {
        0 => return None,
        1 => ("1 more fix is".to_owned(), "it"),
        many => (format!("{many} more fixes are"), "each"),
    };
    Some(format!(
        "{count} left out: {each} makes or moves a file, reaches outside the folder or runs a command."
    ))
}

/// `item` with what its server added since: an answer names some of the fields, or none.
fn filled(mut item: Value, more: &Value) -> Value {
    for (key, value) in more.as_object().into_iter().flatten() {
        if !value.is_null() {
            item[key] = value.clone();
        }
    }
    item
}

/// The word the caret stands at the end of.
fn typed_so_far(text: &str, query: &Query) -> String {
    let line = text.split('\n').nth(query.line.saturating_sub(1));
    let head = line.unwrap_or_default().chars();
    let head: String = head.take(query.col.saturating_sub(1)).collect();
    head.get(word_start(&head)..).unwrap_or_default().to_owned()
}

const SYMBOLS: [&str; 26] = [
    "file",
    "module",
    "namespace",
    "package",
    "class",
    "method",
    "property",
    "field",
    "constructor",
    "enum",
    "interface",
    "function",
    "variable",
    "constant",
    "string",
    "number",
    "boolean",
    "array",
    "object",
    "key",
    "null",
    "variant",
    "struct",
    "event",
    "operator",
    "type parameter",
];
const COMPLETIONS: [&str; 25] = [
    "text",
    "method",
    "function",
    "constructor",
    "field",
    "variable",
    "class",
    "interface",
    "module",
    "property",
    "unit",
    "value",
    "enum",
    "keyword",
    "snippet",
    "color",
    "file",
    "reference",
    "folder",
    "variant",
    "constant",
    "struct",
    "event",
    "operator",
    "type parameter",
];
const PROBLEMS: [&str; 4] = ["error", "warning", "info", "hint"];

fn kind(value: &Value, names: &[&str]) -> Option<String> {
    let key = if names.len() == PROBLEMS.len() {
        "severity"
    } else {
        "kind"
    };
    let nth = usize::try_from(value.get(key)?.as_u64()?).ok()?;
    names.get(nth.checked_sub(1)?).map(|&name| name.to_owned())
}

impl Texts<'_> {
    fn problem(&mut self, asked: &Path, problem: &Value) -> Option<LspItem> {
        let at = self.span(asked, problem.get("range")?)?;
        let code = problem.get("code").and_then(|code| match code {
            Value::String(code) => Some(code.clone()),
            Value::Number(code) => Some(code.to_string()),
            _ => None,
        });
        Some(LspItem {
            path: self.name(asked).0,
            at: Some(at),
            text: word(problem, "message")?,
            detail: match (word(problem, "source"), code) {
                (Some(source), Some(code)) => Some(format!("{source} {code}")),
                (source, code) => source.or(code),
            },
            kind: kind(problem, &PROBLEMS).or_else(|| Some("error".to_owned())),
            ..LspItem::default()
        })
    }

    fn hint(&mut self, asked: &Path, hint: &Value) -> Option<LspItem> {
        let at = hint.get("position")?;
        let at = self.span(asked, &serde_json::json!({"start": at, "end": at}))?;
        let words = match hint.get("label")? {
            Value::Array(parts) => {
                let parts = parts.iter().filter_map(|part| part.get("value")?.as_str());
                parts.collect()
            }
            label => label.as_str()?.to_owned(),
        };
        Some(LspItem {
            at: Some(at),
            text: words,
            ..LspItem::default()
        })
    }

    fn completion(
        &mut self,
        asked: &Path,
        item: &Value,
        typed: &str,
        query: &Query,
        id: String,
    ) -> LspItem {
        let label = word(item, "label").unwrap_or_default();
        let details = item.get("labelDetails");
        let detail = word(item, "detail")
            .or_else(|| details.and_then(|details| word(details, "description")));
        // An item that names no range takes the place of the word typed so far.
        let main = item.get("textEdit").and_then(|edit| self.edit(asked, edit));
        let main = main.unwrap_or_else(|| {
            let line = u32::try_from(query.line).unwrap_or(u32::MAX);
            let col = |col: usize| u32::try_from(col).unwrap_or(u32::MAX);
            LspEdit {
                path: self.name(asked).0,
                at: LspSpan {
                    line,
                    col: col(query.col.saturating_sub(typed.chars().count())),
                    end_line: line,
                    end_col: col(query.col),
                },
                put: (word(item, "insertText"))
                    .map_or_else(|| label.clone(), |put| put.replace("\r\n", "\n")),
                ..LspEdit::default()
            }
        });
        let more = item.get("additionalTextEdits").and_then(Value::as_array);
        let more = more.into_iter().flatten();
        let mut edits = vec![main];
        edits.extend(more.filter_map(|edit| self.edit(asked, edit)));
        LspItem {
            detail,
            docs: (item.get("documentation").map(prose)).filter(|docs| !docs.is_empty()),
            kind: kind(item, &COMPLETIONS),
            id: Some(id),
            filter: word(item, "filterText").filter(|by| *by != label),
            preferred: item.get("preselect") == Some(&Value::Bool(true)),
            text: label,
            edits,
            ..LspItem::default()
        }
    }

    fn fix(&mut self, asked: &Path, fix: &Value, id: Option<String>) -> Result<LspItem, Refusal> {
        let title = word(fix, "title");
        let title = title.ok_or_else(|| Refusal::Other("a fix has no title".to_owned()))?;
        let (edits, files) = match fix.get("edit") {
            Some(edit) => self.edits(asked, edit)?,
            None => (Vec::new(), Vec::new()),
        };
        // A fix that is a command runs in the server, which Yi never asks it to do.
        if edits.is_empty() && fix.get("command").is_some() && fix.get("data").is_none() {
            return Err(Refusal::Other(format!(
                "{title} runs a command, so it is not offered"
            )));
        }
        Ok(LspItem {
            text: title,
            kind: word(fix, "kind"),
            preferred: fix.get("isPreferred") == Some(&Value::Bool(true)),
            id: id.filter(|_| edits.is_empty()),
            edits,
            files,
            ..LspItem::default()
        })
    }

    /// The symbols in reading order with their depth; an explicit stack, so a deep tree is safe.
    fn outline(&mut self, asked: &Path, value: &Value, out: &mut Vec<LspItem>) {
        let mut stack: Vec<(u32, &Value)> =
            list(value).into_iter().rev().map(|one| (0, one)).collect();
        while let Some((depth, symbol)) = stack.pop() {
            let children = symbol.get("children").and_then(Value::as_array);
            let below = depth.saturating_add(1);
            stack.extend(children.into_iter().flatten().rev().map(|one| (below, one)));
            let flat = symbol.pointer("/location/range");
            let whole = symbol.get("range").or(flat);
            let name = symbol.get("selectionRange").or(whole);
            let (Some(whole), Some(name)) = (whole, name) else {
                continue;
            };
            let (Some(at), Some(end)) = (self.span(asked, name), self.span(asked, whole)) else {
                continue;
            };
            out.push(LspItem {
                path: self.name(asked).0,
                // From its name to the end of its body, so a caret inside it finds it.
                at: Some(LspSpan {
                    end_line: end.end_line,
                    end_col: end.end_col,
                    ..at
                }),
                text: word(symbol, "name").unwrap_or_default(),
                detail: word(symbol, "detail").or_else(|| word(symbol, "containerName")),
                kind: kind(symbol, &SYMBOLS),
                depth,
                ..LspItem::default()
            });
        }
    }
}

fn signatures(value: &Value) -> Vec<LspItem> {
    let nth = |value: &Value, key: &str| {
        let nth = value.get(key).and_then(Value::as_u64).unwrap_or_default();
        usize::try_from(nth).unwrap_or(usize::MAX)
    };
    let (active, next) = (nth(value, "activeSignature"), nth(value, "activeParameter"));
    let all = value.get("signatures").and_then(Value::as_array);
    let items = all.into_iter().flatten().enumerate();
    items
        .filter_map(|(at, one)| {
            let label = one.get("label").and_then(Value::as_str)?.to_owned();
            let next = if one.get("activeParameter").is_some() {
                nth(one, "activeParameter")
            } else {
                next
            };
            let part = one.get("parameters").and_then(|parts| parts.get(next));
            let mark = part.and_then(|part| match part.get("label")? {
                Value::String(name) => {
                    let start = label.find(name.as_str())?;
                    let start = label.get(..start)?.chars().count();
                    Some([start, start.saturating_add(name.chars().count())])
                }
                Value::Array(ends) => {
                    let end = |at: usize| Some(char_of(&label, ends.get(at)?.as_u64()?));
                    Some([end(0)?, end(1)?])
                }
                _ => None,
            });
            let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
            Some(LspItem {
                mark: mark.map(|mark| mark.map(count)),
                docs: (one.get("documentation").map(prose)).filter(|docs| !docs.is_empty()),
                preferred: at == active,
                text: label,
                ..LspItem::default()
            })
        })
        .collect()
}
