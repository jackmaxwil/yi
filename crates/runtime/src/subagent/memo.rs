//! Remembered answers: a reader with `tools=[]` sees only its brief, so the brief's digest keys
//! its answer. One file per key under the session's directory: a cache, read by nothing else.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::{Fork, Isolation, SubagentHost, build, reader};
use crate::args::Args;
use crate::lease::off_executor;

pub(crate) const MEMO_ENTRY_CAP: usize = 65_536;

const TOOL_LESS_ONLY: &str = "rlm.recall remembers only a reader with tools=[]: a child that can read or grep can look past its brief, so its brief does not key its answer";
const ASKED_AGAIN: &str = "the next rlm.ask(..., remember=True) asks the child again";

/// Invariant: 64 lowercase hex characters, so a digest is a safe file name.
struct Digest(String);

impl Digest {
    fn parse(raw: &str) -> Result<Self, String> {
        let hex = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
        if raw.len() == 64 && raw.bytes().all(hex) {
            return Ok(Self(raw.to_owned()));
        }
        Err(format!(
            "rlm.remember digest must be the 64 lowercase hex characters rlm.recall replied; got {} characters that are not",
            raw.chars().count()
        ))
    }
}

impl SubagentHost {
    fn memo_file(&self, digest: &Digest) -> Option<PathBuf> {
        let dir = self.own_dir()?.join("memo");
        Some(dir.join(format!("{}.json", digest.0)))
    }

    /// The brief is assembled by the spawn's own [`reader::brief`], after the spawn's checks.
    fn digest(
        self: &Arc<Self>,
        prompt: String,
        mut kwargs: Map<String, Value>,
    ) -> Result<Digest, String> {
        build::require_kwargs(&kwargs)?;
        kwargs
            .entry("role")
            .or_insert_with(|| Value::from("reader"));
        let parsed = reader::parse(&kwargs)?;
        if !parsed.is_some_and(|child| child.role == reader::Role::Reader && child.tools.is_empty())
        {
            return Err(TOOL_LESS_ONLY.to_owned());
        }
        reader::walls_writes(&mut kwargs);
        super::optional_string(&kwargs, "name")?;
        let (fork, isolation) = (
            super::parse_fork(&kwargs)?,
            super::parse_isolation(&kwargs)?,
        );
        let shape = (fork != Fork::None, isolation != Isolation::None);
        let (depth, max_depth) = (self.options.depth, self.options.max_depth);
        reader::admits(Some(reader::Role::Reader), shape, depth, max_depth)?;
        crate::lease::Ask::from_kwargs(&kwargs)?;
        let context = crate::mailbox::context_block(&kwargs)?;
        let mut cast = self.cast(&kwargs, &isolation, None)?;
        let (seed, question) = reader::brief(self, &kwargs, prompt, &mut cast)?;
        let (model, thinking, _, child) = cast;
        let key = json!([
            super::models::selector_of(&model),
            thinking.to_string(),
            "reader",
            child.map(|child| child.turns),
            kwargs.get("schema"),
            seed,
            context,
            question,
        ]);
        Ok(Digest(crate::fetch::content_hash(&key.to_string())))
    }

    fn recall(
        self: &Arc<Self>,
        prompt: String,
        kwargs: Map<String, Value>,
    ) -> Result<Map<String, Value>, String> {
        let digest = self.digest(prompt, kwargs)?;
        let answer = (self.memo_file(&digest))
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        let mut reply = Map::new();
        if let Some(answer) = answer {
            reply.insert("answer".to_owned(), answer);
        }
        reply.insert("digest".to_owned(), Value::String(digest.0));
        Ok(reply)
    }

    fn remember(&self, digest: &str, answer: &Value) -> Result<Map<String, Value>, String> {
        let digest = Digest::parse(digest)?;
        let bytes = serde_json::to_vec(answer).map_err(|error| error.to_string())?;
        let stored = |file: &PathBuf| {
            let dir = file.parent().ok_or("a memo file has a directory")?;
            std::fs::create_dir_all(dir)
                .and_then(|()| yi_session::replace_file(file, &bytes))
                .map_err(|error| error.to_string())
        };
        let note = match self.memo_file(&digest) {
            None => Some(format!(
                "[… not remembered: this session has no directory to keep answers in; {ASKED_AGAIN}]"
            )),
            Some(_) if bytes.len() > MEMO_ENTRY_CAP => Some(format!(
                "[… not remembered: the answer is {} bytes, past the memo entry cap of {MEMO_ENTRY_CAP} bytes; {ASKED_AGAIN}]",
                bytes.len()
            )),
            Some(file) => stored(&file)
                .err()
                .map(|error| format!("[… not remembered: {error}; {ASKED_AGAIN}]")),
        };
        let mut reply = Map::new();
        reply.insert("stored".to_owned(), Value::Bool(note.is_none()));
        if let Some(note) = note {
            reply.insert("note".to_owned(), Value::String(note));
        }
        Ok(reply)
    }

    pub(super) fn register_memo(self: &Arc<Self>, registry: &mut crate::kernel::HostRegistry) {
        let host = Arc::clone(self);
        registry.register("rlm.recall", move |payload| {
            let prompt = payload.str_of("prompt").map(str::to_owned);
            let kwargs = payload.get("kwargs").and_then(Value::as_object).cloned();
            let host = Arc::clone(&host);
            Box::pin(async move {
                let prompt = prompt.ok_or("rlm.recall requires a prompt")?;
                let kwargs = kwargs.unwrap_or_default();
                off_executor("rlm.recall", move || host.recall(prompt, kwargs)).await
            })
        });
        let host = Arc::clone(self);
        registry.register("rlm.remember", move |payload| {
            let digest = payload.str_of("digest").map(str::to_owned);
            let answer = payload.get("answer").cloned();
            let host = Arc::clone(&host);
            Box::pin(async move {
                let (digest, answer) = digest
                    .zip(answer)
                    .ok_or("rlm.remember requires a digest and an answer")?;
                off_executor("rlm.remember", move || host.remember(&digest, &answer)).await
            })
        });
    }
}
