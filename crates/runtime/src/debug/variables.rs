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
    /// Children of variable `id`; `n` counts the questions, so an answer to one that was closed
    /// meanwhile is told from the next one's. `named` are those beside numbered ones.
    Under { id: String, n: u64, named: bool },
}

/// One opened variable, or the frame itself under the empty id.
#[derive(Debug, Default)]
struct Node {
    /// What the adapter takes for its children; 0 for the frame, whose scopes were asked for.
    reference: u64,
    /// Numbered children in all, when the adapter pages them.
    indexed: Option<u64>,
    /// Children beside the numbered ones: none until they were asked for.
    named: Option<u64>,
    asked: u64,
    /// The question under way, 0 for none.
    waits: u64,
    /// Reading it runs the program's own code, so only a person's press does.
    lazy: bool,
    children: Vec<String>,
    /// Children the adapter sent and nobody has asked to see.
    rest: VecDeque<Variable>,
}

#[derive(Debug, Default)]
pub(super) struct Variables {
    nodes: HashMap<String, Node>,
    held: BTreeMap<String, DebugVariable>,
    /// What evaluates to a variable, when that is not its id.
    evaluates: HashMap<String, String>,
    questions: u64,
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

    /// The program stopped again in the same frame: what is shown is what the next changed from.
    pub(super) fn stopped(&mut self) {
        let held = self.held.iter();
        self.was = held.map(|(id, v)| (id.clone(), v.value.clone())).collect();
    }

    /// `expression`, or what evaluates to the variable whose id it is.
    pub(super) fn evaluates<'a>(&'a self, expression: &'a str) -> &'a str {
        self.evaluates
            .get(expression)
            .map_or(expression, String::as_str)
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
        self.held.clear();
        self.evaluates.clear();
        self.nodes.clear();
        let root = Node {
            rest: mem::take(&mut self.fresh).into(),
            ..Node::default()
        };
        self.nodes.insert(String::new(), root);
        self.reveal("");
    }

    /// Takes an answer; what it returns is asked next, for variables that were open before.
    pub(super) fn take(&mut self, asks: &Asks, mut got: Vec<Variable>) -> Vec<(Asks, Value)> {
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
            Asks::Under { id, n, named } => {
                let asked = self.nodes.get_mut(id).filter(|node| node.waits == *n);
                let Some(node) = asked else {
                    return Vec::new();
                };
                node.waits = 0;
                if *named {
                    node.named = Some(got.len() as u64);
                } else if node.indexed.is_some() {
                    // `js-debug` adds a prototype to every page it is asked for.
                    got.truncate(PAGE);
                }
                node.rest.extend(got);
                self.reveal(id);
                id
            }
        };
        let node = self.nodes.get(id);
        let mut again = node.map(|node| node.children.clone()).unwrap_or_default();
        let opened = |id: &String| {
            let lazy = self.nodes.get(id).is_none_or(|node| node.lazy);
            self.opened.contains(id) && !lazy
        };
        again.retain(opened);
        // The numbered children come after the named ones, in the one press.
        if node.is_some_and(|node| node.named.is_some() && node.asked == 0) {
            again.insert(0, id.to_owned());
        }
        again.iter().filter_map(|id| self.open(id)).collect()
    }

    /// Opens a variable, or shows its next page; the request to send when the adapter has it.
    pub(super) fn open(&mut self, id: &str) -> Option<(Asks, Value)> {
        let node = self.nodes.get_mut(id).filter(|node| node.waits == 0)?;
        if !node.rest.is_empty() {
            self.reveal(id);
            return None;
        }
        self.opened.insert(id.to_owned());
        let from = node.asked;
        if node.reference == 0 || node.indexed.map_or(from > 0, |all| from >= all) {
            return None;
        }
        let mut args = json!({"variablesReference": node.reference});
        let named = node.indexed.is_some() && node.named.is_none();
        if named {
            args["filter"] = json!("named");
        } else {
            node.asked = from.saturating_add(PAGE as u64);
        }
        if node.indexed.is_some() && !named {
            args["filter"] = json!("indexed");
            args["start"] = json!(from);
            args["count"] = json!(PAGE);
        }
        self.questions = self.questions.saturating_add(1);
        node.waits = self.questions;
        let (id, n) = (id.to_owned(), self.questions);
        Some((Asks::Under { id, n, named }, args))
    }

    pub(super) fn fold(&mut self, id: &str) {
        self.opened.remove(id);
        let children = self.nodes.get_mut(id).map(|node| {
            (node.asked, node.waits) = (0, 0);
            node.named = node.named.filter(|named| *named == 0);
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
                let node = Node {
                    reference: variable.variables_reference,
                    indexed: variable.indexed_variables.filter(|n| *n > PAGE as u64),
                    named: (variable.named_variables.unwrap_or_default() == 0).then_some(0),
                    lazy: variable.presentation_hint.unwrap_or_default().lazy,
                    ..Node::default()
                };
                self.nodes.insert(child.clone(), node);
            }
            if let Some(says) = variable.evaluate_name {
                self.evaluates.insert(child.clone(), says);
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
        let all = match node.indexed {
            Some(all) => all.saturating_add(node.named.unwrap_or_default()),
            None => shown.saturating_add(rest),
        };
        (shown > 0 && all > shown).then_some(all)
    }
}
