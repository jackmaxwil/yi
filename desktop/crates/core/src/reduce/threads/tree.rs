//! A thread's entry tree, branches a rewind left included, as the terminal's `/tree` lists it.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::Value;
use yi_types::entry::Entry;
use yi_types::message::{AgentMessage, Content};

use crate::ids::EntryId;
use crate::wire::frame::Kept;

/// Characters of an entry's words its row keeps, as the terminal's tree keeps them.
const WORDS: usize = 70;

/// Who an entry's row says spoke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    Tool,
    Custom,
    Compaction,
}

impl Role {
    /// The word a row leads with; only the two sides of the conversation have one.
    pub fn lead(self) -> &'static str {
        match self {
            Self::User => "user: ",
            Self::Assistant => "assistant: ",
            Self::Tool | Self::Custom | Self::Compaction => "",
        }
    }
}

/// Which rows the tree shows; Tab steps through them, as in the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    /// The conversation: what the user and the assistant said.
    #[default]
    Said,
    User,
    All,
}

impl Filter {
    pub fn next(self) -> Self {
        match self {
            Self::Said => Self::User,
            Self::User => Self::All,
            Self::All => Self::Said,
        }
    }

    /// What the tree's foot says while the filter is not the default.
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Said => None,
            Self::User => Some("[user]"),
            Self::All => Some("[all]"),
        }
    }

    fn keeps(self, role: Role) -> bool {
        match self {
            Self::All => true,
            Self::User => role == Role::User,
            Self::Said => matches!(role, Role::User | Role::Assistant),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Node {
    id: EntryId,
    parent: Option<EntryId>,
    said: Option<(Role, String)>,
}

/// Every entry the server stored for a thread, and the leaf its branch ends at.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Entries {
    nodes: Vec<Node>,
    seen: BTreeSet<EntryId>,
    pub leaf: Option<EntryId>,
}

/// One row of the tree: the entry, how deep its branch sits, and whether the leaf's branch
/// runs through it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: EntryId,
    pub role: Role,
    pub words: String,
    pub depth: usize,
    /// The last of its parent's branches, drawn with a closing connector.
    pub last: bool,
    pub on_path: bool,
}

impl Entries {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Takes in one stored entry, once; an entry of a kind newer than this app keeps its place.
    pub(crate) fn take(&mut self, entry: &Kept<Entry>) {
        let (id, parent, said) = match entry {
            Kept::Known(entry) => (entry.id(), entry.parent_id(), said(entry)),
            Kept::Raw(raw) => {
                let text = |key| raw.get(key).and_then(Value::as_str);
                let Some(id) = text("id") else {
                    return;
                };
                (id, text("parentId"), None)
            }
        };
        let id = EntryId::new(id);
        if self.seen.insert(id.clone()) {
            let parent = parent.map(EntryId::new);
            self.nodes.push(Node { id, parent, said });
        }
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The leaf and the entries above it, newest first.
    fn walk<'a>(&'a self, held: &HashMap<&'a EntryId, &'a Node>) -> Vec<&'a EntryId> {
        let (mut path, mut met) = (Vec::new(), HashSet::new());
        let mut cursor = self.leaf.as_ref();
        // Invariant: a parent cycle in a damaged store ends the walk at the first repeat.
        while let Some(id) = cursor.filter(|id| met.insert(*id)) {
            path.push(id);
            cursor = held.get(id).and_then(|node| node.parent.as_ref());
        }
        path
    }

    /// Where each entry stands in the store.
    pub(crate) fn order(&self) -> HashMap<&EntryId, usize> {
        let nodes = self.nodes.iter().enumerate();
        nodes.map(|(at, node)| (&node.id, at)).collect()
    }

    /// The entries of the leaf's branch, when some are held off it. None too for a store that
    /// lost entries, whose walk stops short: all of it is shown, as the terminal shows it.
    pub(crate) fn branch(&self) -> Option<HashSet<EntryId>> {
        if self.leaf.is_none() {
            return Some(HashSet::new());
        }
        let held: HashMap<&EntryId, &Node> = self.nodes.iter().map(|n| (&n.id, n)).collect();
        let path = self.walk(&held);
        let root = held.get(path.last()?)?;
        let others = self.nodes.len().saturating_sub(path.len());
        let roots = self.nodes.iter().filter(|node| node.parent.is_none());
        let first = self.nodes.first().is_some_and(|first| first.id == root.id);
        let short =
            root.parent.is_some() || (!first && roots.count().saturating_sub(1) > others / 2);
        (others > 0 && !short).then(|| path.into_iter().cloned().collect())
    }

    /// The tree depth first, a fork's branches one step in. An entry whose parent is not
    /// held is a root, so a store that lost an entry still lists what hangs under it.
    pub fn rows(&self) -> Vec<Row> {
        let held: HashMap<&EntryId, &Node> = self.nodes.iter().map(|n| (&n.id, n)).collect();
        let mut children: HashMap<Option<&EntryId>, Vec<&Node>> = HashMap::new();
        for node in &self.nodes {
            let parent = node
                .parent
                .as_ref()
                .filter(|parent| held.contains_key(parent));
            children.entry(parent).or_default().push(node);
        }
        let path: HashSet<&EntryId> = self.walk(&held).into_iter().collect();
        let mut rows = Vec::new();
        let mut stack: Vec<(&Node, usize, bool)> = Vec::new();
        push(&mut stack, children.get(&None), 0);
        while let Some((node, depth, last)) = stack.pop() {
            if let Some((role, words)) = &node.said {
                rows.push(Row {
                    id: node.id.clone(),
                    role: *role,
                    words: words.clone(),
                    depth,
                    last,
                    on_path: path.contains(&node.id),
                });
            }
            let kids = children.get(&Some(&node.id));
            let forked = kids.is_some_and(|kids| kids.len() > 1);
            push(&mut stack, kids, depth.saturating_add(usize::from(forked)));
        }
        rows
    }
}

/// A node's children onto the walk's stack, so the first is popped first and the last says so.
fn push<'a>(stack: &mut Vec<(&'a Node, usize, bool)>, kids: Option<&Vec<&'a Node>>, depth: usize) {
    for (n, kid) in kids.into_iter().flatten().rev().enumerate() {
        stack.push((kid, depth, n == 0));
    }
}

/// The rows `filter` keeps whose words hold `query`, any case.
pub fn shown<'a>(rows: &'a [Row], filter: Filter, query: &str) -> Vec<&'a Row> {
    let needle = query.to_lowercase();
    let found = |row: &&Row| needle.is_empty() || row.words.to_lowercase().contains(&needle);
    (rows.iter())
        .filter(|row| filter.keeps(row.role))
        .filter(found)
        .collect()
}

/// The row a tree opens on: the newest on the leaf's branch.
pub fn start(rows: &[&Row]) -> Option<EntryId> {
    let on_path = rows.iter().rev().find(|row| row.on_path);
    on_path.or(rows.last()).map(|row| row.id.clone())
}

/// What an entry's row says, on one line; none for an entry the tree does not list.
fn said(entry: &Entry) -> Option<(Role, String)> {
    let (role, words) = match entry {
        Entry::Message { message, .. } => match message {
            AgentMessage::User { .. } => (Role::User, message.plain_text()),
            AgentMessage::Assistant { content, .. } => (Role::Assistant, answer(content)),
            AgentMessage::ToolResult { tool_name, .. } => (Role::Tool, format!("[{tool_name}]")),
            AgentMessage::Custom { custom_type, .. } => (Role::Custom, format!("[{custom_type}]")),
            _ => return None,
        },
        Entry::Compaction { .. } => (Role::Compaction, "[compaction]".to_owned()),
        _ => return None,
    };
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = words.chars().count() > WORDS;
    let kept: String = words.chars().take(WORDS).collect();
    Some((role, if cut { kept + "…" } else { kept }))
}

/// An answer's words, else the tools it called, else a word for neither.
fn answer(content: &[Content]) -> String {
    let words: Vec<&str> = (content.iter())
        .filter_map(|block| match block {
            Content::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let words = words.join(" ");
    if !words.trim().is_empty() {
        return words;
    }
    let calls: Vec<String> = (content.iter())
        .filter_map(|block| match block {
            Content::ToolCall { name, .. } => Some(format!("⚙ {name}")),
            _ => None,
        })
        .collect();
    match calls.is_empty() {
        true => "(no content)".to_owned(),
        false => calls.join(" · "),
    }
}
