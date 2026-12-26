//! A message in the plain terms a pane draws, read from its typed form.

use yi_types::message::{AgentMessage, Attribution, Content, HostSource, StopReason, UserContent};
pub use yi_types::notice::Level;

use crate::ids::AgentId;
use crate::reduce::turns::{Body, Message};

/// One block of what was said, as a pane draws it.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Text(String),
    Thinking(String),
    /// A tool call, by its id.
    Call(String),
}

/// A message in the plain terms a pane reads.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Said {
    pub user: bool,
    pub blocks: Vec<Block>,
    /// `provider/model`, for an answer.
    pub model: String,
    /// Output tokens, for an answer.
    pub output: u64,
    /// An answer the user's Stop cut short.
    pub stopped: bool,
    /// The turn's final reply as its `answer` call has it so far.
    pub answer: Option<Answer>,
}

/// The tool a model ends its turn with, whose words are the reply.
pub const ANSWER_TOOL: &str = "answer";

/// The reply an `answer` call carries, headed as the host heads the one it stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The call's id; empty while the call is being written.
    pub call: String,
    pub words: String,
}

/// A notice as a pane draws it: its kind, the source that said it, a tag and its lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub level: Level,
    /// The source's word, `spend` or `mail alice → bob`; empty when the notice names none.
    pub source: String,
    pub tag: Option<String>,
    pub lines: Vec<String>,
}

impl Notice {
    /// Reads `text` as Yi's other surfaces do; none when no line of it is left to show.
    pub fn read(source: Option<&str>, text: &str) -> Option<Self> {
        let (level, tag) = Level::of(source, text);
        let lines = yi_types::notice::rows(source, text);
        let shown = source.map(|_| level.shown(source).to_owned());
        (!lines.is_empty()).then(|| Self {
            level,
            source: shown.unwrap_or_default(),
            tag: tag.map(str::to_owned),
            lines,
        })
    }
}

impl Message {
    /// The message as a notice: words the host wrote, or a custom message made to be shown.
    pub fn notice(&self) -> Option<Notice> {
        let Body::Message(body) = &self.body else {
            return None;
        };
        match body.as_ref() {
            AgentMessage::User {
                attribution: Attribution::Host(host),
                ..
            } => {
                let source = match host {
                    HostSource::Mail => Some("mail"),
                    HostSource::Deadline => Some("deadline"),
                    _ => None,
                };
                Notice::read(source, &body.plain_text())
            }
            AgentMessage::Custom {
                custom_type,
                display: true,
                details,
                ..
            } => {
                let source = yi_types::notice::source(custom_type, details.as_ref());
                Notice::read(Some(&source), &body.plain_text())
            }
            _ => None,
        }
    }

    /// The child whose ending this message is the host's word on, which its own row says.
    pub fn told_end(&self) -> Option<AgentId> {
        let Body::Message(body) = &self.body else {
            return None;
        };
        crate::reduce::agents::told(body).map(|(_, id, _)| id)
    }

    /// The pictures a prompt carries whole, each its type and its bytes in base64.
    pub fn pictures(&self) -> Vec<(&str, &str)> {
        let Body::Message(body) = &self.body else {
            return Vec::new();
        };
        let AgentMessage::User {
            content: UserContent::Blocks(blocks),
            ..
        } = body.as_ref()
        else {
            return Vec::new();
        };
        let pictures = blocks.iter().filter_map(|block| match block {
            Content::Image { data, mime_type } => Some((mime_type.as_str(), data.as_str())),
            _ => None,
        });
        pictures.collect()
    }

    /// What the message says; none for a kind no pane shows, a tool's result among them.
    pub fn said(&self) -> Option<Said> {
        let Body::Message(body) = &self.body else {
            return None;
        };
        match body.as_ref() {
            AgentMessage::User { content, .. } => Some(Said {
                user: true,
                blocks: match content {
                    UserContent::Text(words) => vec![Block::Text(words.clone())],
                    UserContent::Blocks(blocks) => plain(blocks),
                },
                ..Said::default()
            }),
            AgentMessage::Assistant {
                content,
                provider,
                model,
                stop_reason,
                ..
            } => Some(Said {
                user: false,
                blocks: plain(content),
                model: format!("{provider}/{model}"),
                output: self.spent().map_or(0, |spent| spent.output),
                stopped: matches!(stop_reason, StopReason::Aborted),
                answer: content.iter().rev().find_map(answer),
            }),
            _ => None,
        }
    }
}

/// The reply `block` carries when it is an `answer` call. A summary alone is none: over a reply
/// already on screen the host keeps it for a parent agent and shows nothing of it.
fn answer(block: &Content) -> Option<Answer> {
    let Content::ToolCall {
        id,
        name,
        arguments,
        ..
    } = block
    else {
        return None;
    };
    let word = |field: &str| arguments.get(field).and_then(|word| word.as_str());
    let text = word("text").filter(|text| name == ANSWER_TOOL && !text.trim().is_empty())?;
    let (line, body) = (word("summary").unwrap_or("").trim(), text.trim_start());
    let whole = line.is_empty()
        || body.starts_with(line)
        || line.starts_with(body)
        || body.starts_with(['{', '[']);
    Some(Answer {
        call: id.clone(),
        words: match whole {
            true => text.to_owned(),
            false => format!("{line}\n\n{text}"),
        },
    })
}

fn plain(content: &[Content]) -> Vec<Block> {
    let blocks = content.iter().filter_map(|block| match block {
        Content::Text { text, .. } => Some(Block::Text(text.clone())),
        Content::Thinking { thinking, .. } => Some(Block::Thinking(thinking.clone())),
        Content::ToolCall { id, .. } => Some(Block::Call(id.clone())),
        Content::Image { .. } | Content::Other(_) => None,
    });
    blocks.collect()
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::{Block, Level, Notice};
    use crate::model::Model;
    use crate::wire::replay::play;

    /// A real turn off the wire: a prompt, eight tool calls and the word that ends it.
    const TOOLS: &str = include_str!("../../../../fixtures/wire/tools-turn.jsonl");

    /// A start that failed carries its error class as its last word, as a refused one does.
    #[test]
    fn a_notice_reads_its_kind_from_its_error_class_and_never_from_its_prose() {
        let read = |text| Notice::read(None, text).map(|notice| (notice.level, notice.tag));
        let failed = read("the session could not start: connect timed out [transport:timeout]");
        assert_eq!(failed, Some((Level::Failed, Some("timeout".to_owned()))));
        let plain = read("the build failed and was refused; resumed on the new build");
        assert_eq!(plain, Some((Level::Note, None)));
        assert_eq!(read(" \n"), None);
    }

    #[test]
    fn a_recorded_turn_reads_as_a_prompt_its_calls_and_its_answer() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        play(&mut model, TOOLS).map_err(|e| e.to_string())?;
        let thread = model.wire.threads.values().next().ok_or("no thread")?;
        let read: Vec<_> = thread
            .transcript
            .messages
            .iter()
            .map(|m| m.said())
            .collect();
        let said: Vec<_> = read.iter().flatten().collect();
        let prompt = said.first().ok_or("nothing was said")?;
        assert!(prompt.user && prompt.model.is_empty());
        assert!(
            matches!(prompt.blocks.as_slice(), [Block::Text(words)] if words.starts_with("Make exactly these tool calls")),
            "the prompt is the words typed: {:?}",
            prompt.blocks
        );
        let calls: Vec<&str> = said
            .iter()
            .flat_map(|said| &said.blocks)
            .filter_map(|block| match block {
                Block::Call(id) => Some(id.as_str()),
                Block::Text(_) | Block::Thinking(_) => None,
            })
            .collect();
        assert_eq!(calls, ["t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8"]);
        let last = said.last().ok_or("nothing was said")?;
        assert_eq!(last.model, "faux/faux-1");
        assert!(!last.user && !last.stopped);
        assert!(matches!(last.blocks.as_slice(), [Block::Text(words)] if words.contains("done")));
        Ok(())
    }
}
