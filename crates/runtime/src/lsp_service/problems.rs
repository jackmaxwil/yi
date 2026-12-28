//! The problems a server reported, each with the text it was about: one about an older text, or
//! from before the project's files moved, is never answered as today's.

use std::collections::{BTreeMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_lsp::model::{Doc, DocumentVersion};
use yi_lsp::protocol;

use super::files::rel_of;

/// How many of a file's last texts a late word can still be told to be about.
const GIVEN: usize = 64;
/// How many problems of one file are kept, of each of the two ways a server tells them.
const KEPT: usize = 1000;

/// The first of `list`, the last row saying how many there were where it is cut. Incident: three
/// lists of 8 MB each took the host from 17 MB to 1.17 GB.
fn kept(list: &[Value]) -> Vec<Value> {
    let all = list.len();
    if all <= KEPT {
        return list.to_vec();
    }
    let first = KEPT.saturating_sub(1);
    let start = json!({"line": 0, "character": 0});
    let message = format!(
        "[…] {first} of {all} problems of this file kept (KEPT {KEPT}); fix some of these, then \
         ask for its diagnostics again"
    );
    let cut = json!({"range": {"start": start, "end": start}, "severity": 2, "source": "Yi",
        "message": message});
    let first = list.iter().take(first).cloned();
    first.chain([cut]).collect()
}

#[derive(Default)]
struct File {
    pulled: Vec<Value>,
    result_id: Option<String>,
    published: Vec<Value>,
    version: Option<DocumentVersion>,
    /// The text it was published about, where the server named its version.
    about: Option<u64>,
    /// The digests of the last texts the server was given, today's last.
    given: VecDeque<(DocumentVersion, u64)>,
    at: Option<Instant>,
    /// Whether the text changed since.
    edited: bool,
}

impl File {
    /// Incident: clangd says nothing of a text it has checked, and its word on one may come late, so
    /// a letter typed and taken back stayed "still checking". A word is judged by its text.
    fn today(&mut self) {
        let Some((version, text)) = self.given.back() else {
            return;
        };
        self.edited = self.about != Some(*text);
        if !self.edited {
            self.version = Some(*version);
        }
    }
}

#[derive(Default)]
pub(super) struct Problems {
    files: BTreeMap<String, File>,
    moved: Option<Instant>,
}

impl Problems {
    pub(super) fn edited(&mut self, path: &str, doc: &Doc) {
        let mut text = DefaultHasher::new();
        doc.text.hash(&mut text);
        let file = self.files.entry(path.to_owned()).or_default();
        file.given.push_back((doc.version, text.finish()));
        if file.given.len() > GIVEN {
            file.given.pop_front();
        }
        file.today();
    }

    pub(super) fn closed(&mut self, path: &str) {
        self.files.remove(path);
    }

    pub(super) fn unsettle(&mut self) {
        self.moved = Some(Instant::now());
    }

    /// Reports the server says are out of date are asked for whole.
    pub(super) fn forget(&mut self) {
        for file in self.files.values_mut() {
            file.result_id = None;
        }
    }

    pub(super) fn settles(&self, after: Duration) -> Option<Instant> {
        self.moved?
            .checked_add(after)
            .filter(|at| *at > Instant::now())
    }

    /// What was published about the text the server holds now; none while it may still come.
    pub(super) fn published(
        &self,
        path: &str,
        version: Option<DocumentVersion>,
        recheck: Duration,
    ) -> Option<Vec<Value>> {
        let file = self.files.get(path).filter(|file| !file.edited)?;
        let at = file.at?;
        let current = file.version.is_none() || file.version == version;
        let checked = self
            .moved
            .is_none_or(|moved| at >= moved || moved.elapsed() >= recheck);
        (current && checked).then(|| file.published.clone())
    }

    /// Takes a published list; the file's name when it says something new.
    pub(super) fn told(&mut self, root: &Path, params: &Value) -> Option<String> {
        let abs = protocol::path_of(params.get("uri")?.as_str()?)?;
        let path = rel_of(root, &abs)?;
        let list = params.get("diagnostics").and_then(Value::as_array);
        let list = kept(list.map(Vec::as_slice).unwrap_or_default());
        let file = self.files.entry(path.clone()).or_default();
        let news = file.edited || file.at.is_none() || file.published != list;
        file.published = list;
        (file.at, file.edited) = (Some(Instant::now()), false);
        file.version = (params.get("version"))
            .and_then(Value::as_i64)
            .map(DocumentVersion);
        let mut given = file.given.iter();
        let about = given.find(|(version, _)| Some(*version) == file.version);
        file.about = about.map(|(_, text)| *text);
        if file.version.is_some() {
            file.today();
        }
        news.then_some(path)
    }

    pub(super) fn ask(&self, path: &str, uri: &str) -> Value {
        let mut params = json!({"textDocument": {"uri": uri}});
        let known = self.files.get(path).and_then(|file| file.result_id.clone());
        if let (Some(id), Some(fields)) = (known, params.as_object_mut()) {
            fields.insert("previousResultId".to_owned(), json!(id));
        }
        params
    }

    pub(super) fn pulled(&mut self, root: &Path, path: &str, report: &Value) -> Result<(), String> {
        self.report(path, report)?;
        let related = report.get("relatedDocuments").and_then(Value::as_object);
        for (uri, report) in related.into_iter().flatten() {
            if let Some(path) = protocol::path_of(uri).and_then(|abs| rel_of(root, &abs)) {
                // One that cannot be read says nothing against the file that was asked about.
                let _unread = self.report(&path, report);
            }
        }
        Ok(())
    }

    fn report(&mut self, path: &str, report: &Value) -> Result<(), String> {
        let word = |key: &str| report.get(key).and_then(Value::as_str);
        let result_id = word("resultId").map(str::to_owned);
        // Incident: gopls 0.19 sends whole reports with an empty `kind`, so the items decide.
        if let Some(items) = report.get("items").and_then(Value::as_array) {
            let file = self.files.entry(path.to_owned()).or_default();
            (file.pulled, file.result_id) = (kept(items), result_id);
            return Ok(());
        }
        match word("kind").unwrap_or_default() {
            "unchanged" => {
                let file = self
                    .files
                    .get_mut(path)
                    .filter(|file| file.result_id.is_some());
                let file = file.ok_or(
                    "the server reported unchanged diagnostics without a retained full report",
                )?;
                file.result_id = result_id.or(file.result_id.take());
            }
            other => return Err(format!("a problems report of kind {other:?} has no items")),
        }
        Ok(())
    }

    /// What a server that is asked says of a file, with what it published about the same text.
    pub(super) fn of(&self, path: &str) -> Vec<Value> {
        let Some(file) = self.files.get(path) else {
            return Vec::new();
        };
        let mut list = file.pulled.clone();
        let more = file.published.iter().filter(|_| !file.edited);
        let more: Vec<Value> = more.filter(|one| !list.contains(one)).cloned().collect();
        list.extend(more);
        list
    }

    /// The problems whose lines a range touches: a fix is offered for the ones under the caret.
    pub(super) fn near(&self, path: &str, range: Option<&Value>) -> Vec<Value> {
        let line = |range: Option<&Value>, end: &str| range?.get(end)?.get("line")?.as_u64();
        let (from, to) = (line(range, "start"), line(range, "end"));
        let touches = |one: &Value| {
            let one = one.get("range");
            line(one, "start") <= to && line(one, "end") >= from
        };
        self.of(path).into_iter().filter(touches).collect()
    }

    pub(super) fn all(&self) -> Value {
        let files = self.files.keys().map(|path| (path, self.of(path)));
        files
            .filter(|(_, list)| !list.is_empty())
            .map(|(path, list)| json!({"path": path, "diagnostics": list}))
            .collect()
    }
}
