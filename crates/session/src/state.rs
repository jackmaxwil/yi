use std::collections::{HashMap, HashSet};

use yi_types::entry::Entry;
use yi_types::message::Usage;
use yi_types::record::LaneRecord;
use yi_types::wire::{Fact, Mutation};

use crate::error::SessionError;
use crate::query::{
    BranchBounds, EntryOrder, EntryQuery, ForkPosition, ForkScope, LanePointer, LogOptions,
    RecordQuery, SessionStats,
};

pub(crate) fn validate_limit(limit: Option<usize>) -> Result<(), SessionError> {
    match limit {
        Some(0) => Err(SessionError::InvalidQuery(
            "limit must be a positive integer".to_owned(),
        )),
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LogMark(usize);

/// Run ends kept for a reader that lags behind the runs: past this many, the oldest goes.
const RUN_ENDS: usize = 64;

pub struct SessionState {
    sequence: u64,
    used_ids: HashSet<String>,
    /// Indices are positions in the append-only mutation log; the log owns the one copy of each
    /// entry and record, since a second copy doubled a long session's resident size.
    entries_by_id: HashMap<String, usize>,
    open_ops_by_lane: HashMap<String, Vec<usize>>,
    lanes: Vec<(String, Option<String>)>,
    log: Vec<Mutation>,
    message_count: u64,
    usage: Usage,
    name: Option<String>,
    labels: HashMap<String, String>,
    goal: Option<yi_types::goal::Goal>,
    /// Where each run ended in the log, numbered from 1 in this process; never written to disk.
    run_ends: std::collections::VecDeque<(u64, LogMark)>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionState {
    pub fn new() -> Self {
        Self {
            entries_by_id: HashMap::new(),
            open_ops_by_lane: HashMap::new(),
            sequence: 0,
            used_ids: HashSet::new(),
            lanes: vec![("main".to_owned(), None)],
            log: Vec::new(),
            message_count: 0,
            usage: Usage::zero(),
            name: None,
            goal: None,
            labels: HashMap::new(),
            run_ends: std::collections::VecDeque::new(),
        }
    }

    pub fn next_sequence(&self) -> u64 {
        self.sequence.saturating_add(1)
    }

    pub fn lanes(&self) -> Vec<LanePointer> {
        self.lanes
            .iter()
            .map(|(lane, leaf_id)| LanePointer {
                lane: lane.clone(),
                leaf_id: leaf_id.clone(),
            })
            .collect()
    }

    fn lane_leaf(&self, lane: &str) -> Option<&Option<String>> {
        self.lanes
            .iter()
            .find(|(name, _)| name == lane)
            .map(|(_, leaf)| leaf)
    }

    pub fn require_lane(&self, lane: &str) -> Result<Option<String>, SessionError> {
        self.lane_leaf(lane)
            .cloned()
            .ok_or_else(|| SessionError::InvalidLane(lane.to_owned()))
    }

    pub fn validate_new_lane(&self, lane: &str) -> Result<(), SessionError> {
        if self.lane_leaf(lane).is_some() {
            return Err(SessionError::AlreadyExists(format!(
                "Lane already exists: {lane}"
            )));
        }
        Ok(())
    }

    pub fn validate_target(&self, target_id: Option<&str>) -> Result<(), SessionError> {
        match target_id {
            Some(id) if !self.entries_by_id.contains_key(id) => {
                Err(SessionError::NotFound(format!("Entry not found: {id}")))
            }
            _ => Ok(()),
        }
    }

    pub fn validate_unused_id(&self, id: &str) -> Result<(), SessionError> {
        if self.used_ids.contains(id) {
            return Err(SessionError::AlreadyExists(format!(
                "Session id already exists: {id}"
            )));
        }
        Ok(())
    }

    pub fn open_operation_id(&self, lane: &str) -> Option<&str> {
        self.open_ops_by_lane
            .get(lane)
            .and_then(|indices| indices.last())
            .and_then(|index| record_at(&self.log, *index))
            .map(LaneRecord::id)
    }

    pub fn apply_mutation(&mut self, mutation: Mutation) -> Result<(), SessionError> {
        let Some(seq) = mutation.seq() else {
            return Err(SessionError::InvalidEntry(
                "Invalid session mutation: has no seq".to_owned(),
            ));
        };
        self.apply(mutation, seq, true)
    }

    /// A line a load renumbered is a second writer's, chained to what that writer loaded rather
    /// than to this lane's leaf; an unknown line's bytes are never edited to carry `seq`.
    pub fn apply_renumbered(&mut self, mutation: Mutation, seq: u64) -> Result<(), SessionError> {
        self.apply(mutation, seq, false)
    }

    fn apply(&mut self, mutation: Mutation, seq: u64, chained: bool) -> Result<(), SessionError> {
        let invalid = |message: String| {
            SessionError::InvalidEntry(format!("Invalid session mutation: {message}"))
        };
        if seq != self.next_sequence() {
            return Err(invalid(format!("has non-consecutive seq {seq}")));
        }
        match &mutation {
            Mutation::Entry { lane, entry } => {
                if self.used_ids.contains(entry.id()) {
                    return Err(invalid(format!("contains duplicate id {}", entry.id())));
                }
                if let Some(lane) = lane {
                    let leaf = self
                        .lane_leaf(lane)
                        .ok_or_else(|| invalid(format!("references missing lane {lane}")))?;
                    if chained && entry.parent_id() != leaf.as_deref() {
                        return Err(invalid("does not chain to the lane leaf".to_owned()));
                    }
                }
                if let Some(parent) = entry.parent_id()
                    && !self.entries_by_id.contains_key(parent)
                {
                    return Err(invalid(format!("references missing parent {parent}")));
                }
                self.sequence = seq;
                self.used_ids.insert(entry.id().to_owned());
                self.entries_by_id
                    .insert(entry.id().to_owned(), self.log.len());
                if let Some(lane) = lane
                    && let Some(slot) = self.lanes.iter_mut().find(|(name, _)| name == lane)
                {
                    slot.1 = Some(entry.id().to_owned());
                }
                if matches!(entry, Entry::Message { .. }) {
                    self.message_count = self.message_count.saturating_add(1);
                }
            }
            Mutation::Record { record } => {
                if self.lane_leaf(record.lane()).is_none() {
                    return Err(invalid(format!(
                        "references missing lane {}",
                        record.lane()
                    )));
                }
                if self.used_ids.contains(record.id()) {
                    return Err(invalid(format!("contains duplicate id {}", record.id())));
                }
                self.sequence = seq;
                self.used_ids.insert(record.id().to_owned());
                match record {
                    LaneRecord::OperationStarted { .. } => {
                        self.open_ops_by_lane
                            .entry(record.lane().to_owned())
                            .or_default()
                            .push(self.log.len());
                    }
                    LaneRecord::OperationFinished { run_id, .. } => {
                        if let Some(open) = self.open_ops_by_lane.get_mut(record.lane()) {
                            let log = &self.log;
                            open.retain(|open_index| {
                                record_at(log, *open_index)
                                    .is_none_or(|started| started.id() != run_id)
                            });
                        }
                    }
                    _ => {}
                }
            }
            Mutation::Lane { lane, leaf_id, .. } => {
                if let Some(leaf) = leaf_id
                    && !self.entries_by_id.contains_key(leaf)
                {
                    return Err(invalid(format!("references missing lane target {leaf}")));
                }
                self.sequence = seq;
                match self.lanes.iter_mut().find(|(name, _)| name == lane) {
                    Some(slot) => slot.1 = leaf_id.clone(),
                    None => self.lanes.push((lane.clone(), leaf_id.clone())),
                }
            }
            Mutation::Fact { fact, .. } => match fact {
                Fact::Name { name } => {
                    self.sequence = seq;
                    self.name = name.clone();
                }
                Fact::Goal { goal } => {
                    self.sequence = seq;
                    self.goal = Some(goal.clone());
                }
                Fact::Plan { .. } | Fact::Other(_) => self.sequence = seq,
                Fact::Label { target_id, label } => {
                    if !self.entries_by_id.contains_key(target_id) {
                        return Err(invalid(format!(
                            "references missing label target {target_id}"
                        )));
                    }
                    self.sequence = seq;
                    match label {
                        Some(label) => {
                            self.labels.insert(target_id.clone(), label.clone());
                        }
                        None => {
                            self.labels.remove(target_id);
                        }
                    }
                }
            },
            Mutation::Other(_) => self.sequence = seq,
        }
        if let Some(usage) = billed(&mutation) {
            self.usage.absorb(usage);
        }
        self.log.push(mutation);
        Ok(())
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries_by_id
            .get(id)
            .and_then(|index| entry_at(&self.log, *index))
    }

    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.log.iter().filter_map(|mutation| match mutation {
            Mutation::Entry { entry, .. } => Some(entry),
            Mutation::Record { .. }
            | Mutation::Lane { .. }
            | Mutation::Fact { .. }
            | Mutation::Other(_) => None,
        })
    }

    fn records(&self) -> impl DoubleEndedIterator<Item = &LaneRecord> {
        self.log.iter().filter_map(|mutation| match mutation {
            Mutation::Record { record } => Some(record),
            Mutation::Entry { .. }
            | Mutation::Lane { .. }
            | Mutation::Fact { .. }
            | Mutation::Other(_) => None,
        })
    }

    pub fn find_entries(&self, query: &EntryQuery) -> Result<Vec<Entry>, SessionError> {
        validate_limit(query.limit)?;
        let mut results = Vec::new();
        let iter: Box<dyn Iterator<Item = &Entry>> = match query.order {
            EntryOrder::OldestFirst => Box::new(self.entries()),
            EntryOrder::NewestFirst => Box::new(self.entries().rev()),
        };
        for entry in iter {
            if !matches_entry_query(entry, query) {
                continue;
            }
            results.push(entry.clone());
            if Some(results.len()) == query.limit {
                break;
            }
        }
        Ok(results)
    }

    pub fn find_entries_on_branch(
        &self,
        start: &str,
        query: &EntryQuery,
        bounds: &BranchBounds,
    ) -> Result<Vec<Entry>, SessionError> {
        validate_limit(query.limit)?;
        let mut results = Vec::new();
        match query.order {
            EntryOrder::OldestFirst => {
                let path = self.walk_to_root(start, &BranchBounds::default())?;
                for entry in path.iter().rev() {
                    let reached_bound = Some(entry.id()) == bounds.stop_at_id.as_deref()
                        || Some(entry.type_name()) == bounds.stop_at_type;
                    if matches_entry_query(entry, query) {
                        results.push((*entry).clone());
                    }
                    if reached_bound || Some(results.len()) == query.limit {
                        break;
                    }
                }
            }
            EntryOrder::NewestFirst => {
                for entry in self.walk_to_root(start, bounds)? {
                    if matches_entry_query(entry, query) {
                        results.push(entry.clone());
                    }
                    if Some(results.len()) == query.limit {
                        break;
                    }
                }
            }
        }
        Ok(results)
    }

    pub fn find_records(&self, query: &RecordQuery) -> Result<Vec<LaneRecord>, SessionError> {
        validate_limit(query.limit)?;
        if query.operation_kind.is_some() && query.record_type != Some("operation_started") {
            return Err(SessionError::InvalidQuery(
                "operationKind requires type \"operation_started\"".to_owned(),
            ));
        }
        let mut results = Vec::new();
        let iter: Box<dyn Iterator<Item = &LaneRecord>> = match query.order {
            EntryOrder::OldestFirst => Box::new(self.records()),
            EntryOrder::NewestFirst => Box::new(self.records().rev()),
        };
        for record in iter {
            if !matches_record_query(record, query) {
                continue;
            }
            results.push(record.clone());
            if Some(results.len()) == query.limit {
                break;
            }
        }
        Ok(results)
    }

    pub fn find_open_operations(
        &self,
        lane: &str,
        limit: Option<usize>,
    ) -> Result<Vec<LaneRecord>, SessionError> {
        validate_limit(limit)?;
        let open = self
            .open_ops_by_lane
            .get(lane)
            .map(|indices| {
                indices
                    .iter()
                    .rev()
                    .filter_map(|index| record_at(&self.log, *index).cloned())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Ok(match limit {
            Some(limit) => open.into_iter().take(limit).collect(),
            None => open,
        })
    }

    pub fn log(&self, options: &LogOptions) -> Result<Vec<Mutation>, SessionError> {
        validate_limit(options.limit)?;
        let mut results = Vec::new();
        for item in &self.log {
            if let Some(after) = options.after_seq
                && item.seq().is_some_and(|seq| seq <= after)
            {
                continue;
            }
            results.push(item.clone());
            if Some(results.len()) == options.limit {
                break;
            }
        }
        Ok(results)
    }

    pub fn goal(&self) -> Option<&yi_types::goal::Goal> {
        self.goal.as_ref()
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn label(&self, id: &str) -> Option<&str> {
        self.labels.get(id).map(String::as_str)
    }

    /// Invariant: read off the one [`Usage`] sum [`Self::usage_since`] also takes, so the two
    /// cannot disagree on a row.
    pub fn stats(&self) -> SessionStats {
        let usage = &self.usage;
        SessionStats {
            message_count: self.message_count,
            cached_tokens: usage.cache_read,
            uncached_tokens: usage.input.saturating_add(usage.cache_write),
            total_tokens: usage.total_tokens,
            cost_total: usage.cost.total.as_f64().unwrap_or(0.0),
            unknown_usage: usage.unknown,
        }
    }

    pub fn mark(&self) -> LogMark {
        LogMark(self.log.len())
    }

    /// What the mutations after `mark` billed, by the rule [`Self::stats`] sums.
    pub fn usage_since(&self, mark: LogMark) -> Usage {
        let mut sum = Usage::zero();
        let after = self.log.get(mark.0..).unwrap_or_default();
        after
            .iter()
            .filter_map(billed)
            .for_each(|usage| sum.absorb(usage));
        sum
    }

    /// What the mutations in `from..to` billed, by the same rule, less the usage rows of `cause`.
    pub fn usage_between(&self, (from, to): (LogMark, LogMark), cause: &str) -> Usage {
        let mut sum = Usage::zero();
        let other = |mutation: &&Mutation| !matches!(mutation, Mutation::Record { record: LaneRecord::Usage { cause: row, .. } } if row == cause);
        (self.log.get(from.0..to.0).unwrap_or_default().iter())
            .filter(other)
            .filter_map(billed)
            .for_each(|usage| sum.absorb(usage));
        sum
    }

    /// Called by the run itself as it ends, after its last message is saved.
    pub fn end_run(&mut self) {
        let ordinal = (self.run_ends.back()).map_or(1, |(n, _)| n.saturating_add(1));
        self.run_ends.push_back((ordinal, self.mark()));
        if self.run_ends.len() > RUN_ENDS {
            self.run_ends.pop_front();
        }
    }

    /// The kept run ends, oldest first: `(ordinal, the log's mark as that run ended)`.
    pub fn run_ends(&self) -> impl Iterator<Item = (u64, LogMark)> + '_ {
        self.run_ends.iter().copied()
    }

    pub fn fork_mutations(&self, scope: &ForkScope) -> Result<Vec<Mutation>, SessionError> {
        let (copied, fork_lanes) = match scope {
            ForkScope::Tree => (
                self.find_entries(&EntryQuery {
                    order: EntryOrder::OldestFirst,
                    ..EntryQuery::default()
                })?,
                self.lanes(),
            ),
            ForkScope::Branch { entry_id, position } => {
                let selected = match entry_id {
                    Some(id) => Some(id.clone()),
                    None => self.require_lane("main")?,
                };
                let target_id = match selected {
                    None => None,
                    Some(selected) => {
                        let entry = self
                            .entry(&selected)
                            .filter(|entry| matches!(entry, Entry::Message { .. }));
                        let Some(entry) = entry else {
                            return Err(SessionError::InvalidForkTarget(format!(
                                "Fork target is not a message entry: {selected}"
                            )));
                        };
                        let position = position.unwrap_or(if entry_id.is_none() {
                            ForkPosition::At
                        } else {
                            ForkPosition::Before
                        });
                        match position {
                            ForkPosition::At => Some(entry.id().to_owned()),
                            ForkPosition::Before => entry.parent_id().map(str::to_owned),
                        }
                    }
                };
                let copied = match &target_id {
                    None => Vec::new(),
                    Some(start) => self.find_entries_on_branch(
                        start,
                        &EntryQuery {
                            order: EntryOrder::OldestFirst,
                            ..EntryQuery::default()
                        },
                        &BranchBounds::default(),
                    )?,
                };
                (
                    copied,
                    vec![LanePointer {
                        lane: "main".to_owned(),
                        leaf_id: target_id,
                    }],
                )
            }
        };

        let mut mutations = Vec::new();
        let mut sequence: u64 = 1;
        for source in &copied {
            let mut entry = source.clone();
            entry.set_seq(sequence);
            sequence = sequence.saturating_add(1);
            mutations.push(Mutation::Entry { lane: None, entry });
        }
        for pointer in fork_lanes {
            mutations.push(Mutation::Lane {
                seq: sequence,
                lane: pointer.lane,
                leaf_id: pointer.leaf_id,
            });
            sequence = sequence.saturating_add(1);
        }
        if let Some(name) = &self.name {
            mutations.push(Mutation::Fact {
                seq: sequence,
                fact: Fact::Name {
                    name: Some(name.clone()),
                },
            });
            sequence = sequence.saturating_add(1);
        }
        for entry in &copied {
            if let Some(label) = self.labels.get(entry.id()) {
                mutations.push(Mutation::Fact {
                    seq: sequence,
                    fact: Fact::Label {
                        target_id: entry.id().to_owned(),
                        label: Some(label.clone()),
                    },
                });
                sequence = sequence.saturating_add(1);
            }
        }
        Ok(mutations)
    }

    fn walk_to_root<'a>(
        &'a self,
        start: &str,
        bounds: &BranchBounds,
    ) -> Result<Vec<&'a Entry>, SessionError> {
        let mut visited = HashSet::new();
        let mut path = Vec::new();
        let mut current = self
            .entry(start)
            .ok_or_else(|| SessionError::NotFound(format!("Entry not found: {start}")))?;
        loop {
            if !visited.insert(current.id().to_owned()) {
                return Err(SessionError::InvalidEntry(format!(
                    "Session branch contains a cycle at {}",
                    current.id()
                )));
            }
            path.push(current);
            let at_bound = Some(current.id()) == bounds.stop_at_id.as_deref()
                || Some(current.type_name()) == bounds.stop_at_type;
            let Some(parent_id) = current.parent_id() else {
                break;
            };
            if at_bound {
                break;
            }
            current = self.entry(parent_id).ok_or_else(|| {
                SessionError::InvalidEntry(format!("Entry not found: {parent_id}"))
            })?;
        }
        Ok(path)
    }
}

fn entry_at(log: &[Mutation], index: usize) -> Option<&Entry> {
    match log.get(index)? {
        Mutation::Entry { entry, .. } => Some(entry),
        Mutation::Record { .. }
        | Mutation::Lane { .. }
        | Mutation::Fact { .. }
        | Mutation::Other(_) => None,
    }
}

/// Main-lane tokens live on assistant entries; child lanes arrive as
/// Usage records. Counting only records reported ~zero for the main lane.
fn billed(mutation: &Mutation) -> Option<&Usage> {
    match mutation {
        Mutation::Entry {
            entry:
                Entry::Message {
                    message: yi_types::message::AgentMessage::Assistant { usage, .. },
                    ..
                },
            ..
        } => Some(usage),
        Mutation::Record { record } => record.billed_usage(),
        Mutation::Entry { .. }
        | Mutation::Lane { .. }
        | Mutation::Fact { .. }
        | Mutation::Other(_) => None,
    }
}

fn record_at(log: &[Mutation], index: usize) -> Option<&LaneRecord> {
    match log.get(index)? {
        Mutation::Record { record } => Some(record),
        Mutation::Entry { .. }
        | Mutation::Lane { .. }
        | Mutation::Fact { .. }
        | Mutation::Other(_) => None,
    }
}

fn matches_entry_query(entry: &Entry, query: &EntryQuery) -> bool {
    (query.entry_type.is_none() || Some(entry.type_name()) == query.entry_type)
        && (query.custom_type.is_none() || entry.custom_type() == query.custom_type.as_deref())
        && query.after_seq.is_none_or(|after| match query.order {
            EntryOrder::OldestFirst => entry.seq() > after,
            EntryOrder::NewestFirst => entry.seq() < after,
        })
}

fn matches_record_query(record: &LaneRecord, query: &RecordQuery) -> bool {
    (query.lane.is_none() || Some(record.lane()) == query.lane.as_deref())
        && (query.record_type.is_none() || Some(record.type_name()) == query.record_type)
        && query.run_id.as_deref().is_none_or(|run_id| {
            if matches!(record, LaneRecord::OperationStarted { .. }) {
                record.id() == run_id
            } else {
                record.run_id() == Some(run_id)
            }
        })
        && (query.operation_kind.is_none() || record.operation_kind() == query.operation_kind)
        && query.after_seq.is_none_or(|after| record.seq() > after)
}

#[cfg(test)]
mod tests {
    use yi_types::entry::Entry;
    use yi_types::wire::Mutation;

    /// Dies with a live write chained off its lane's leaf being applied: only a line a load
    /// renumbered may branch, so a commit with a wrong parent is refused as before.
    #[test]
    fn a_live_entry_off_its_lanes_leaf_is_refused() -> Result<(), Box<dyn std::error::Error>> {
        let entry = |id: &str, parent: Option<&str>, seq: u64| Mutation::Entry {
            lane: Some("main".to_owned()),
            entry: Entry::Custom {
                id: id.to_owned(),
                custom_type: "note".to_owned(),
                data: None,
                parent_id: parent.map(str::to_owned),
                seq,
                timestamp: 1,
            },
        };
        let mut state = super::SessionState::new();
        state.apply_mutation(entry("e1", None, 1))?;
        state.apply_mutation(entry("e2", Some("e1"), 2))?;
        let refused = state.apply_mutation(entry("e3", Some("e1"), 3));
        assert!(
            refused.is_err_and(|error| error.to_string().contains("does not chain")),
            "a live entry off the leaf was applied"
        );
        state.apply_renumbered(entry("e3", Some("e1"), 3), 3)?;
        Ok(())
    }
}
