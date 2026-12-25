//! The paused frame's variables: a tree people open, a page of children at a time, kept open and
//! compared from one stop to the next.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::mem;

use serde_json::{Value, json};
use yi_types::dap::Variable;
use yi_types::debug::{DebugVariable, PAGE};

use super::session::clip;

/// What a `variables` answer holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Asks {
    /// One of the frame's scopes.
    Scope,
    /// Every child of a variable.
    Children(String),
    /// One page of a variable's numbered children.
    Page(String),
}

/// One opened variable, or the frame itself under the empty id.
#[derive(Debug, Default)]
struct Node {
    /// What the adapter takes for its children; 0 for the frame, whose scopes were asked for.
    reference: u64,
    /// Numbered children in all, when the adapter pages them.
    indexed: Option<u64>,
    asked: u64,
    children: Vec<String>,
    /// Children the adapter sent and nobody has asked to see.
    rest: VecDeque<Variable>,
}

#[derive(Debug, Default)]
pub(super) struct Variables {
    nodes: HashMap<String, Node>,
    held: BTreeMap<String, DebugVariable>,
    was: HashMap<String, String>,
    opened: BTreeSet<String>,
    scopes: usize,
    fresh: Vec<Variable>,
}

impl Variables {
    /// The next values are another frame's: nothing before them is what they changed from.
    pub(super) fn forget(&mut self) {
        self.was.clear();
        self.held.clear();
    }

    /// A frame's `scopes` are asked for; what is shown stays until they are in.
    pub(super) fn begin(&mut self, scopes: usize) {
        self.fresh.clear();
        self.scopes = scopes;
        if scopes == 0 {
            self.renew();
        }
    }

    pub(super) fn gathered(&self) -> bool {
        self.scopes == 0
    }

    fn renew(&mut self) {
        let last = mem::take(&mut self.held);
        if !last.is_empty() {
            self.was = last
                .into_iter()
                .map(|(id, held)| (id, held.value))
                .collect();
        }
        self.nodes.clear();
        let root = Node {
            rest: mem::take(&mut self.fresh).into(),
            ..Node::default()
        };
        self.nodes.insert(String::new(), root);
        self.reveal("");
    }

    /// Takes an answer; what it returns is asked next, for variables that were open before.
    pub(super) fn take(&mut self, asks: &Asks, got: Vec<Variable>) -> Vec<(Asks, Value)> {
        let id = match asks {
            Asks::Scope => {
                self.fresh.extend(got);
                self.scopes = self.scopes.saturating_sub(1);
                if self.scopes > 0 {
                    return Vec::new();
                }
                self.renew();
                ""
            }
            Asks::Children(id) => {
                self.keep(id, got);
                id
            }
            // `js-debug` adds a prototype to every page it is asked for.
            Asks::Page(id) => {
                self.keep(id, got.into_iter().take(PAGE).collect());
                id
            }
        };
        let children = self.nodes.get(id).map(|node| node.children.clone());
        let children = children.unwrap_or_default().into_iter();
        let again: Vec<String> = children.filter(|id| self.opened.contains(id)).collect();
        again.iter().filter_map(|id| self.open(id)).collect()
    }

    fn keep(&mut self, id: &str, got: Vec<Variable>) {
        if let Some(node) = self.nodes.get_mut(id) {
            node.rest.extend(got);
        }
        self.reveal(id);
    }

    /// Opens a variable, or shows its next page; the request to send when the adapter has it.
    pub(super) fn open(&mut self, id: &str) -> Option<(Asks, Value)> {
        let node = self.nodes.get_mut(id)?;
        if !node.rest.is_empty() {
            self.reveal(id);
            return None;
        }
        self.opened.insert(id.to_owned());
        let page = u64::try_from(PAGE).unwrap_or(u64::MAX);
        let (from, reference) = (node.asked, node.reference);
        if reference == 0 || node.indexed.map_or(from > 0, |all| from >= all) {
            return None;
        }
        node.asked = from.saturating_add(page);
        let mut args = json!({"variablesReference": reference});
        if node.indexed.is_none() {
            return Some((Asks::Children(id.to_owned()), args));
        }
        args["filter"] = json!("indexed");
        args["start"] = json!(from);
        args["count"] = json!(page);
        Some((Asks::Page(id.to_owned()), args))
    }

    pub(super) fn fold(&mut self, id: &str) {
        self.opened.remove(id);
        let children = self.nodes.get_mut(id).map(|node| {
            node.asked = 0;
            node.rest.clear();
            mem::take(&mut node.children)
        });
        for child in children.unwrap_or_default() {
            self.fold(&child);
            self.nodes.remove(&child);
            self.held.remove(&child);
        }
    }

    /// Moves the next page of what the adapter sent into what is shown.
    fn reveal(&mut self, id: &str) {
        let Some(node) = self.nodes.get_mut(id) else {
            return;
        };
        let count = PAGE.min(node.rest.len());
        let page: Vec<Variable> = node.rest.drain(..count).collect();
        for variable in page {
            let mut child = match id.is_empty() {
                true => variable.name.clone(),
                false => format!("{id}.{}", variable.name),
            };
            // A block may hold a name its function holds too; both are shown.
            while self.held.contains_key(&child) {
                child.push('\'');
            }
            let value = clip(&variable.value);
            let held = DebugVariable {
                parent: (!id.is_empty()).then(|| id.to_owned()),
                name: clip(&variable.name),
                was: (self.was.get(&child)).filter(|was| **was != value).cloned(),
                value,
                kind: clip(variable.kind.as_deref().unwrap_or_default()),
                expandable: variable.variables_reference > 0,
                total: None,
                id: child.clone(),
            };
            if held.expandable {
                let page = u64::try_from(PAGE).unwrap_or(u64::MAX);
                let node = Node {
                    reference: variable.variables_reference,
                    indexed: variable.indexed_variables.filter(|all| *all > page),
                    ..Node::default()
                };
                self.nodes.insert(child.clone(), node);
            }
            self.held.insert(child.clone(), held);
            if let Some(node) = self.nodes.get_mut(id) {
                node.children.push(child);
            }
        }
    }

    /// The tree as rows, a child after its parent, and the frame's own count when it is cut.
    pub(super) fn listed(&self) -> (Vec<DebugVariable>, Option<u64>) {
        let mut rows = Vec::new();
        let mut next: Vec<&String> = self.under("");
        while let Some(id) = next.pop() {
            let Some(held) = self.held.get(id) else {
                continue;
            };
            rows.push(DebugVariable {
                total: self.total(id),
                ..held.clone()
            });
            next.extend(self.under(id));
        }
        (rows, self.total(""))
    }

    fn under(&self, id: &str) -> Vec<&String> {
        let node = self.nodes.get(id);
        node.map(|node| node.children.iter().rev().collect())
            .unwrap_or_default()
    }

    fn total(&self, id: &str) -> Option<u64> {
        let node = self.nodes.get(id)?;
        let shown = u64::try_from(node.children.len()).ok()?;
        let rest = u64::try_from(node.rest.len()).ok()?;
        let all = node.indexed.unwrap_or_else(|| shown.saturating_add(rest));
        (shown > 0 && all > shown).then_some(all)
    }
}
