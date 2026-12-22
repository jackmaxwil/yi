use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;
use yi_types::entry::{CustomRecord, Entry};
use yi_types::message::AgentMessage;
use yi_types::record::LaneRecord;
use yi_types::wire::{Fact, Mutation};

use crate::error::SessionError;
use crate::id::{IdGenerator, now_ms};
use crate::query::{
    BranchBounds, EntryOrder, EntryQuery, ForkScope, HistoryHit, LanePointer, LogOptions,
    RecordQuery, SessionMetadata, SessionStats,
};
use crate::state::SessionState;

pub struct SessionStore {
    metadata: SessionMetadata,
    state: SessionState,
    file: Option<PathBuf>,
    /// The lines a store holds while it has no file yet, in write order; `attach_file` writes them.
    pending: Vec<String>,
    ids: IdGenerator,
    unread: Option<UnreadLines>,
    resequenced: Option<UnreadLines>,
    /// Every sequence number the file holds as written, for the second-writer recovery.
    written_seqs: std::collections::HashSet<u64>,
    /// The last line was repaired before this store's first write.
    prepared: bool,
    /// Why every write through this store is refused: it was handed on, or a save failed.
    refusal: Option<String>,
    retired: bool,
}

/// Lines a load kept as written because this build cannot read them; `first_line` is 1-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnreadLines {
    pub count: usize,
    pub first_line: usize,
}

impl UnreadLines {
    fn lines(self) -> &'static str {
        if self.count == 1 { "line" } else { "lines" }
    }

    pub fn resequenced_note(self) -> String {
        let lines = self.lines();
        format!(
            "Two writers appended to this session at once; {} {lines} from line {} reused a number already taken and were renumbered as they were read, in file order. The file is unchanged, and each writer's turns follow what it had loaded, so the second writer's sit on a branch.",
            self.count, self.first_line
        )
    }

    pub fn note(self) -> String {
        let lines = self.lines();
        format!(
            "This session holds {} {lines} this build cannot read, the first at line {}; they are kept as written and left out of the context.",
            self.count, self.first_line
        )
    }
}

/// Incident: a short write (disk full) left half a line, the next append landed after it, and
/// the session no longer loaded. Invariant: on failure `file` is cut back to `at`.
pub fn append_line(
    file: &mut (impl Write + ?Sized),
    at: u64,
    line: &[u8],
    truncate: impl FnOnce(u64) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let written = file.write_all(line).and_then(|()| file.flush());
    if let Err(error) = written {
        truncate(at)?;
        return Err(error);
    }
    Ok(())
}

fn append_to(path: &Path, line: &str) -> Result<(), SessionError> {
    let failed = |error: std::io::Error| {
        SessionError::Storage(format!(
            "Failed to append session {}: {error}",
            path.display()
        ))
    };
    let file = OpenOptions::new().append(true).open(path).map_err(failed)?;
    let at = file.metadata().map_err(failed)?.len();
    append_line(&mut &file, at, line.as_bytes(), |len| file.set_len(len)).map_err(failed)
}

fn encode_line(mutation: &Mutation) -> Result<String, SessionError> {
    serde_json::to_string(mutation)
        .map(|json| format!("{json}\n"))
        .map_err(|error| {
            SessionError::Storage(format!("Failed to encode session mutation: {error}"))
        })
}

impl SessionStore {
    pub fn in_memory(metadata: SessionMetadata) -> Self {
        Self {
            metadata,
            state: SessionState::new(),
            file: None,
            pending: Vec::new(),
            ids: IdGenerator::new(),
            unread: None,
            resequenced: None,
            written_seqs: std::collections::HashSet::new(),
            prepared: false,
            refusal: None,
            retired: false,
        }
    }

    pub fn file_backed(metadata: SessionMetadata, path: PathBuf) -> Self {
        Self {
            metadata,
            state: SessionState::new(),
            file: Some(path),
            ids: IdGenerator::new(),
            pending: Vec::new(),
            unread: None,
            resequenced: None,
            written_seqs: std::collections::HashSet::new(),
            prepared: false,
            refusal: None,
            retired: false,
        }
    }

    pub fn metadata(&self) -> &SessionMetadata {
        &self.metadata
    }

    pub fn file_path(&self) -> Option<&PathBuf> {
        self.file.as_ref()
    }
    /// Invariant: a session made before its first input keeps its lines in memory, and attaching
    /// the file publishes the header and every one of them at once, so no load ever sees a partial.
    pub fn attach_file(&mut self, path: PathBuf, header: &str) -> Result<(), SessionError> {
        let mut body = String::from(header);
        for line in &self.pending {
            body.push_str(line);
        }
        crate::jsonl::publish_atomically(&path, body.as_bytes())?;
        self.pending.clear();
        self.prepared = true;
        self.file = Some(path);
        Ok(())
    }

    /// Whether the person has said anything here, which is what makes a session a conversation.
    pub fn holds_user_message(&self) -> Result<bool, SessionError> {
        let entries = self.find_entries_on_branch(
            "main",
            &EntryQuery {
                order: EntryOrder::OldestFirst,
                ..EntryQuery::default()
            },
            &BranchBounds::default(),
        )?;
        Ok(entries.iter().any(|entry| {
            matches!(
                entry,
                Entry::Message {
                    message: AgentMessage::User { .. },
                    ..
                }
            )
        }))
    }

    /// Invariant: a load never writes, so a store about to write repairs the last line first,
    /// with the repair a load on main made; a retired or closed store writes nothing.
    fn prepare_to_write(&mut self) -> Result<(), SessionError> {
        match &self.file {
            Some(path) if self.refusal.is_none() && !self.prepared => {
                crate::jsonl::repair_tail(path)?;
                self.prepared = true;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Hands the session on (evicted or closed): a write through this store after it, a late
    /// side call's result, is refused instead of landing beside the next owner's.
    pub fn retire(&mut self) {
        self.retired = true;
        let id = &self.metadata.id;
        self.refuse(format!(
            "session {id} was evicted or closed in this process; a late write through its old handle is dropped"
        ));
    }

    /// Every later write through this store is refused with `why`; the first refusal stands.
    pub fn refuse(&mut self, why: String) {
        self.refusal.get_or_insert(why);
    }

    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }

    pub fn is_retired(&self) -> bool {
        self.retired
    }

    /// Invariant: a load recovers only a second writer's damage. A number n >= 1 whose n - 1 an
    /// earlier line used is read as the next; 0 or a gap is refused, as no second writer leaves one.
    pub(crate) fn replay_loaded(
        &mut self,
        mut mutation: Mutation,
        line: usize,
    ) -> Result<(), SessionError> {
        let Some(seq) = mutation.seq() else {
            return self.replay(mutation, line);
        };
        let next = self.state.next_sequence();
        let follows_read = (seq.checked_sub(1))
            .is_some_and(|before| before == 0 || self.written_seqs.contains(&before));
        self.written_seqs.insert(seq);
        if seq == next || !follows_read {
            return self.replay(mutation, line);
        }
        let seen = self.resequenced.get_or_insert(UnreadLines {
            count: 0,
            first_line: line,
        });
        seen.count = seen.count.saturating_add(1);
        mutation.set_seq(next);
        self.replay_as(mutation, line, Some(next))
    }

    pub fn take_resequenced_lines(&mut self) -> Option<UnreadLines> {
        self.resequenced.take()
    }

    pub(crate) fn replay(&mut self, mutation: Mutation, line: usize) -> Result<(), SessionError> {
        self.replay_as(mutation, line, None)
    }

    /// `renumbered` is the number a load gave a line whose own was taken.
    fn replay_as(
        &mut self,
        mutation: Mutation,
        line: usize,
        renumbered: Option<u64>,
    ) -> Result<(), SessionError> {
        let unread = mutation.is_unread();
        match renumbered {
            Some(seq) => self.state.apply_renumbered(mutation, seq)?,
            None => self.state.apply_mutation(mutation)?,
        }
        self.sync_name();
        if unread {
            let seen = self.unread.get_or_insert(UnreadLines {
                count: 0,
                first_line: line,
            });
            seen.count = seen.count.saturating_add(1);
        }
        Ok(())
    }

    /// Taken, not read: a store attached again must not queue its note twice.
    pub fn take_unread_lines(&mut self) -> Option<UnreadLines> {
        self.unread.take()
    }

    /// Mirrors a replayed `Fact::Name` into the metadata snapshot every caller reads.
    fn sync_name(&mut self) {
        self.metadata.name = self.state.name().map(str::to_owned);
    }

    fn commit(&mut self, mutation: Mutation) -> Result<(), SessionError> {
        if let Some(why) = &self.refusal {
            return Err(SessionError::Refused(why.clone()));
        }
        self.prepare_to_write()?;
        if let Some(path) = self.file.as_deref() {
            append_to(path, &encode_line(&mutation)?)?;
        } else {
            self.pending.push(encode_line(&mutation)?);
        }
        self.state.apply_mutation(mutation)?;
        self.sync_name();
        Ok(())
    }

    pub fn append_entry(&mut self, mut entry: Entry, lane: &str) -> Result<Entry, SessionError> {
        let parent_id = self.state.require_lane(lane)?;
        self.state.validate_unused_id(entry.id())?;
        entry.assign(parent_id, self.state.next_sequence(), now_ms());
        self.commit(Mutation::Entry {
            lane: Some(lane.to_owned()),
            entry: entry.clone(),
        })?;
        Ok(entry)
    }

    pub fn append_record(&mut self, mut record: LaneRecord) -> Result<LaneRecord, SessionError> {
        self.state.require_lane(record.lane())?;
        self.state.validate_unused_id(record.id())?;
        if matches!(record, LaneRecord::OperationStarted { .. })
            && let Some(open_id) = self.state.open_operation_id(record.lane())
        {
            return Err(SessionError::Storage(format!(
                "Lane {} already has an open operation {open_id}",
                record.lane()
            )));
        }
        record.assign(self.state.next_sequence(), now_ms());
        self.commit(Mutation::Record {
            record: record.clone(),
        })?;
        Ok(record)
    }

    pub fn append_message(
        &mut self,
        lane: &str,
        message: AgentMessage,
    ) -> Result<String, SessionError> {
        self.append_message_with_terminate(lane, message, None)
    }

    pub fn append_message_with_terminate(
        &mut self,
        lane: &str,
        message: AgentMessage,
        terminate: Option<bool>,
    ) -> Result<String, SessionError> {
        let id = self.ids.next_id();
        let entry = Entry::Message {
            id: id.clone(),
            message,
            terminate,
            parent_id: None,
            seq: 0,
            timestamp: 0,
        };
        self.append_entry(entry, lane)?;
        Ok(id)
    }

    pub fn next_id(&mut self) -> String {
        self.ids.next_id()
    }

    pub fn append_compaction(
        &mut self,
        lane: &str,
        summary: String,
        retained_tail: Vec<AgentMessage>,
        tokens_before: u64,
        details: Option<Value>,
    ) -> Result<String, SessionError> {
        let id = self.ids.next_id();
        let entry = Entry::Compaction {
            id: id.clone(),
            summary,
            retained_tail,
            tokens_before,
            details,
            usage: None,
            parent_id: None,
            seq: 0,
            timestamp: 0,
        };
        self.append_entry(entry, lane)?;
        Ok(id)
    }

    /// `from_id` is the leaf the lane left, so a reader can tell which attempt the summary stands in for.
    pub fn append_branch_summary(
        &mut self,
        lane: &str,
        from_id: String,
        summary: String,
    ) -> Result<String, SessionError> {
        let id = self.ids.next_id();
        let entry = Entry::BranchSummary {
            id: id.clone(),
            from_id,
            summary,
            details: None,
            usage: None,
            parent_id: None,
            seq: 0,
            timestamp: 0,
        };
        self.append_entry(entry, lane)?;
        Ok(id)
    }

    pub fn append_custom(
        &mut self,
        lane: &str,
        custom_type: &str,
        data: Option<Value>,
    ) -> Result<String, SessionError> {
        let id = self.ids.next_id();
        let entry = Entry::Custom {
            id: id.clone(),
            custom_type: custom_type.to_owned(),
            data,
            parent_id: None,
            seq: 0,
            timestamp: 0,
        };
        self.append_entry(entry, lane)?;
        Ok(id)
    }

    pub fn append_custom_record<T: CustomRecord>(
        &mut self,
        record: &T,
    ) -> Result<String, SessionError> {
        let data = serde_json::to_value(record)
            .map_err(|error| SessionError::InvalidPayload(format!("{}: {error}", T::TYPE)))?;
        self.append_custom("main", T::TYPE, Some(data))
    }

    /// Records a newer build wrote in a shape this one cannot read are skipped, never an error.
    pub fn custom_records<T: CustomRecord>(
        &self,
        order: EntryOrder,
        limit: Option<usize>,
    ) -> Vec<T> {
        let query = EntryQuery {
            custom_type: Some(T::TYPE.to_owned()),
            order,
            limit,
            ..EntryQuery::default()
        };
        let entries = self.find_entries(&query).unwrap_or_default();
        entries
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Custom {
                    data: Some(data), ..
                } => serde_json::from_value(data).ok(),
                _ => None,
            })
            .collect()
    }

    pub fn create_lane(&mut self, lane: &str, at: Option<&str>) -> Result<(), SessionError> {
        self.state.validate_new_lane(lane)?;
        self.state.validate_target(at)?;
        self.commit(Mutation::Lane {
            seq: self.state.next_sequence(),
            lane: lane.to_owned(),
            leaf_id: at.map(str::to_owned),
        })
    }

    pub fn move_lane(&mut self, lane: &str, to: Option<&str>) -> Result<(), SessionError> {
        self.state.require_lane(lane)?;
        self.state.validate_target(to)?;
        self.commit(Mutation::Lane {
            seq: self.state.next_sequence(),
            lane: lane.to_owned(),
            leaf_id: to.map(str::to_owned),
        })
    }

    pub fn set_name(&mut self, name: Option<String>) -> Result<(), SessionError> {
        self.commit(Mutation::Fact {
            seq: self.state.next_sequence(),
            fact: Fact::Name { name },
        })
    }

    pub fn set_goal(&mut self, goal: yi_types::goal::Goal) -> Result<(), SessionError> {
        self.commit(Mutation::Fact {
            seq: self.state.next_sequence(),
            fact: Fact::Goal { goal },
        })
    }

    pub fn goal(&self) -> Option<yi_types::goal::Goal> {
        self.state.goal().cloned()
    }

    pub fn set_label(
        &mut self,
        target_id: &str,
        label: Option<String>,
    ) -> Result<(), SessionError> {
        self.state.validate_target(Some(target_id))?;
        self.commit(Mutation::Fact {
            seq: self.state.next_sequence(),
            fact: Fact::Label {
                target_id: target_id.to_owned(),
                label,
            },
        })
    }

    pub fn lanes(&self) -> Vec<LanePointer> {
        self.state.lanes()
    }

    pub fn leaf_id(&self, lane: &str) -> Result<Option<String>, SessionError> {
        self.state.require_lane(lane)
    }

    pub fn entry(&self, id: &str) -> Option<Entry> {
        self.state.entry(id).cloned()
    }

    /// Every entry, oldest first, borrowed: a walk that keeps nothing copies nothing.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.state.entries()
    }

    pub fn find_entries(&self, query: &EntryQuery) -> Result<Vec<Entry>, SessionError> {
        self.state.find_entries(query)
    }

    pub fn grep(&self, needle: &str, limit: usize) -> Vec<HistoryHit> {
        self.grep_page(needle, 0, limit).0
    }

    pub fn grep_page(&self, needle: &str, offset: usize, limit: usize) -> (Vec<HistoryHit>, usize) {
        let needle = needle.trim();
        if needle.is_empty() {
            return (Vec::new(), 0);
        }
        let limit = limit.clamp(1, GREP_PAGE_MAX);
        let lowered_needle = needle.to_lowercase();
        let mut total = 0usize;
        let mut hits = Vec::new();
        for entry in self.state.entries() {
            let text = searchable_text(entry);
            let lowered = text.to_lowercase();
            if !lowered.contains(&lowered_needle) {
                continue;
            }
            total = total.saturating_add(1);
            if total > offset && hits.len() < limit {
                let at = (lowered.lines()).position(|line| line.contains(&lowered_needle));
                let line = text.lines().nth(at.unwrap_or(0)).unwrap_or("");
                let (snippet, cut) = snippet(line, [lowered_needle.as_str()]);
                hits.push(HistoryHit {
                    entry_id: entry.id().to_owned(),
                    entry_type: entry.type_name().to_owned(),
                    snippet,
                    cut,
                });
            }
        }
        (hits, total)
    }

    pub fn find_entries_on_branch(
        &self,
        lane: &str,
        query: &EntryQuery,
        bounds: &BranchBounds,
    ) -> Result<Vec<Entry>, SessionError> {
        crate::state::validate_limit(query.limit)?;
        let start = match &bounds.start {
            Some(start) => Some(start.clone()),
            None => self.state.require_lane(lane)?,
        };
        match start {
            None => Ok(Vec::new()),
            Some(start) => self.state.find_entries_on_branch(&start, query, bounds),
        }
    }

    /// The first entry `visit` maps, from `lane`'s leaf toward the root, cloning none it passes.
    /// Invariant: an entry is applied only after its parent and ids are unique, so the walk ends.
    pub fn find_on_branch<T>(
        &self,
        lane: &str,
        mut visit: impl FnMut(&Entry) -> Option<T>,
    ) -> Option<T> {
        let leaf = self.state.require_lane(lane).ok()??;
        let mut entry = self.state.entry(&leaf)?;
        loop {
            if let Some(found) = visit(entry) {
                return Some(found);
            }
            entry = self.state.entry(entry.parent_id()?)?;
        }
    }

    /// The first entry `visit` maps, oldest first, cloning none it passes.
    pub fn find_entry<T>(&self, visit: impl FnMut(&Entry) -> Option<T>) -> Option<T> {
        self.state.entries().find_map(visit)
    }

    pub fn find_records(&self, query: &RecordQuery) -> Result<Vec<LaneRecord>, SessionError> {
        self.state.find_records(query)
    }

    pub fn find_open_operations(
        &self,
        lane: &str,
        limit: Option<usize>,
    ) -> Result<Vec<LaneRecord>, SessionError> {
        self.state.find_open_operations(lane, limit)
    }

    pub fn log(&self, options: &LogOptions) -> Result<Vec<Mutation>, SessionError> {
        self.state.log(options)
    }

    pub fn name(&self) -> Option<String> {
        self.state.name().map(str::to_owned)
    }

    pub fn label(&self, id: &str) -> Option<String> {
        self.state.label(id).map(str::to_owned)
    }

    pub fn stats(&self) -> SessionStats {
        self.state.stats()
    }

    pub fn mark(&self) -> crate::state::LogMark {
        self.state.mark()
    }

    pub fn usage_since(&self, mark: crate::state::LogMark) -> yi_types::message::Usage {
        self.state.usage_since(mark)
    }

    pub fn usage_between(
        &self,
        span: (crate::state::LogMark, crate::state::LogMark),
        cause: &str,
    ) -> yi_types::message::Usage {
        self.state.usage_between(span, cause)
    }

    pub fn end_run(&mut self) {
        self.state.end_run();
    }

    pub fn run_ends(&self) -> impl Iterator<Item = (u64, crate::state::LogMark)> + '_ {
        self.state.run_ends()
    }

    pub fn fork_mutations(&self, scope: &ForkScope) -> Result<Vec<Mutation>, SessionError> {
        self.state.fork_mutations(scope)
    }
}

pub const SNIPPET_CHARS: usize = 160;
pub const GREP_PAGE_MAX: usize = 32;

fn searchable_text(entry: &Entry) -> String {
    match entry {
        Entry::Message { message, .. } => message.plain_text(),
        Entry::Compaction { summary, .. } | Entry::BranchSummary { summary, .. } => summary.clone(),
        _ => String::new(),
    }
}

/// `text` in its own case, cut to [`SNIPPET_CHARS`] around the first needle; the flag says cut.
pub fn snippet<'a>(text: &str, needles: impl IntoIterator<Item = &'a str>) -> (String, bool) {
    if text.chars().nth(SNIPPET_CHARS).is_none() {
        return (text.to_owned(), false);
    }
    let lowered = text.to_lowercase();
    let first = (needles.into_iter())
        .filter_map(|needle| lowered.find(&needle.to_lowercase()))
        .min()
        .unwrap_or(0);
    // Invariant: lowercasing resizes some chars ('İ' becomes two), so `first` is a byte of
    // `lowered`; count the chars of `text` whose lowercase ends at or before it.
    let mut bytes = 0usize;
    let at = (text.chars())
        .take_while(|c| {
            bytes = bytes.saturating_add(c.to_lowercase().map(char::len_utf8).sum::<usize>());
            bytes <= first
        })
        .count();
    let start = at.saturating_sub(SNIPPET_CHARS / 2);
    (text.chars().skip(start).take(SNIPPET_CHARS).collect(), true)
}
