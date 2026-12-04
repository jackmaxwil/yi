use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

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
    ids: IdGenerator,
    unread: Option<UnreadLines>,
    resequenced: Option<UnreadLines>,
    /// Bytes of the file this store has read or written, always ending at a line's end.
    written: u64,
    /// The file (device, inode) those bytes are in; another means it was replaced by a rename.
    identity: Option<(u64, u64)>,
    /// Lines read so far, the header included, so a note names a line by its number.
    lines: usize,
    /// Every sequence number the file holds as written, for the second-writer recovery.
    written_seqs: HashSet<u64>,
    /// Bytes of a last line with no newline that a load read as a whole entry.
    tail: u64,
    /// Per lane, the leaf this writer last had in context: what its next entry parents on.
    own: HashMap<String, Option<String>>,
    torn: Option<UnreadLines>,
    branched: Option<Branched>,
    unlocked: Option<bool>,
    /// Invariant: nothing is dropped. A mutation whose write failed waits here in order, and
    /// every later write first writes these, so none lands ahead of one that failed.
    held: std::collections::VecDeque<Mutation>,
    retired: bool,
}

/// Lines another writer started on a lane from a point this one had moved past.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branched {
    pub lane: String,
    pub from: Option<String>,
    pub line: usize,
}

impl Branched {
    pub fn note(&self) -> String {
        let from = (self.from.as_ref()).map_or("the start of the session".to_owned(), |id| {
            format!("entry {id}")
        });
        format!(
            "Two writers added turns to lane {} from the same point, {from}; the turns from line {} of the file sit on a branch, and the session continues from the last entry or lane move written to that lane, as with any branch.",
            self.lane, self.line
        )
    }
}

/// Incident: a writer that met another's half-written line cut it, and an older writer still in
/// the middle of that line lost it. Now the line is waited on this long, then closed and kept.
const TAIL_WAITS: u32 = 5;
const TAIL_PAUSE: Duration = Duration::from_millis(20);
/// A writer holding the lock longer than this is stuck; the save fails and is retried later.
const LOCK_WAIT: Duration = Duration::from_secs(3);

/// Lines a load kept as written because this build cannot read them; `first_line` is 1-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnreadLines {
    pub count: usize,
    pub first_line: usize,
}

impl UnreadLines {
    pub fn resequenced_note(self) -> String {
        let lines = if self.count == 1 { "line" } else { "lines" };
        format!(
            "Two writers appended to this session at once; {} {lines} from line {} were renumbered as they were read, in file order, and the file is unchanged.",
            self.count, self.first_line
        )
    }

    pub fn torn_note(self) -> String {
        let lines = if self.count == 1 { "line" } else { "lines" };
        format!(
            "This session's file holds {} {lines} a writer left half-written, the first at line {}; they are kept as written and skipped.",
            self.count, self.first_line
        )
    }

    pub fn note(self) -> String {
        let lines = if self.count == 1 { "line" } else { "lines" };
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

fn encode_line(mutation: &Mutation) -> Result<String, SessionError> {
    serde_json::to_string(mutation)
        .map(|json| format!("{json}\n"))
        .map_err(|error| {
            SessionError::Storage(format!("Failed to encode session mutation: {error}"))
        })
}

impl SessionStore {
    pub fn in_memory(metadata: SessionMetadata) -> Self {
        Self::with_file(metadata, None)
    }

    pub fn file_backed(metadata: SessionMetadata, path: PathBuf) -> Self {
        Self::with_file(metadata, Some(path))
    }

    fn with_file(metadata: SessionMetadata, file: Option<PathBuf>) -> Self {
        Self {
            metadata,
            state: SessionState::new(),
            file,
            ids: IdGenerator::new(),
            unread: None,
            resequenced: None,
            written: 0,
            identity: None,
            lines: 1,
            written_seqs: HashSet::new(),
            tail: 0,
            own: HashMap::new(),
            torn: None,
            branched: None,
            unlocked: None,
            held: std::collections::VecDeque::new(),
            retired: false,
        }
    }

    pub fn metadata(&self) -> &SessionMetadata {
        &self.metadata
    }

    pub fn file_path(&self) -> Option<&PathBuf> {
        self.file.as_ref()
    }

    /// The bytes of `file` this store holds, and that file's identity.
    pub(crate) fn saw(&mut self, written: u64, file: Option<&std::fs::Metadata>) {
        use std::os::unix::fs::MetadataExt;
        self.written = written;
        self.identity = file.map(|meta| (meta.dev(), meta.ino()));
    }

    /// Hands the session on (evicted or closed): a write through this store after it, a late
    /// side call's result, is refused instead of landing beside the next owner's.
    pub fn retire(&mut self) {
        self.retired = true;
    }

    pub fn is_retired(&self) -> bool {
        self.retired
    }

    /// Reads the newline-ended lines of `bytes`, the file's bytes after those already read.
    pub(crate) fn consume(&mut self, bytes: &[u8]) -> Result<u64, SessionError> {
        let path = self.file.clone().unwrap_or_default();
        let mut used = 0u64;
        for (mutation, size) in crate::jsonl::complete_lines(&path, bytes, self.lines + 1)? {
            let line = self.lines + 1;
            match mutation {
                Some(mutation) => self
                    .replay_loaded(mutation, line)
                    .map_err(|error| crate::jsonl::invalid_line(&path, line, error))?,
                None => count(&mut self.torn, line),
            }
            self.lines = line;
            used = used.saturating_add(size);
        }
        self.written = self.written.saturating_add(used);
        Ok(used)
    }

    /// A last line with no newline is read when it parses whole; its bytes stay past `written`
    /// until a newline ends them, so a catch-up does not read it twice.
    pub(crate) fn read_tail(&mut self, bytes: &[u8]) -> Result<(), SessionError> {
        let Ok(mutation) = serde_json::from_slice::<Mutation>(bytes) else {
            return Ok(());
        };
        let line = self.lines + 1;
        let path = self.file.clone().unwrap_or_default();
        self.replay_loaded(mutation, line)
            .map_err(|error| crate::jsonl::invalid_line(&path, line, error))?;
        self.lines = line;
        self.tail = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        Ok(())
    }

    /// Invariant: all or nothing. A line that fails to apply leaves the store as it was, so the
    /// next append reads the same lines again instead of failing on the half it applied.
    fn catch_up(&mut self, bytes: &[u8]) -> Result<u64, SessionError> {
        let kept = (
            self.state.clone(),
            self.lines,
            self.written_seqs.clone(),
            self.resequenced,
            self.unread,
            self.torn,
            self.branched.clone(),
        );
        let read = self.consume(bytes);
        if read.is_err() {
            (
                self.state,
                self.lines,
                self.written_seqs,
                self.resequenced,
                self.unread,
                self.torn,
                self.branched,
            ) = kept;
            self.sync_name();
        }
        read
    }

    /// Invariant: a load recovers only a second writer's damage. A number at least 1 that
    /// continues one the file already used is read as the next; 0 or a gap is refused.
    fn replay_loaded(&mut self, mut mutation: Mutation, line: usize) -> Result<(), SessionError> {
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
        count(&mut self.resequenced, line);
        mutation.set_seq(next);
        self.replay_as(mutation, line, next)
    }

    pub fn take_torn_lines(&mut self) -> Option<UnreadLines> {
        self.torn.take()
    }

    pub fn take_branched(&mut self) -> Option<Branched> {
        self.branched.take()
    }

    pub fn take_unlocked(&mut self) -> bool {
        let first = self.unlocked == Some(false);
        if first {
            self.unlocked = Some(true);
        }
        first
    }

    pub fn take_resequenced_lines(&mut self) -> Option<UnreadLines> {
        self.resequenced.take()
    }

    pub(crate) fn replay(&mut self, mutation: Mutation, line: usize) -> Result<(), SessionError> {
        let seq = mutation.seq().unwrap_or_default();
        self.replay_as(mutation, line, seq)
    }

    fn replay_as(&mut self, mutation: Mutation, line: usize, seq: u64) -> Result<(), SessionError> {
        let unread = mutation.is_unread();
        let split = match &mutation {
            Mutation::Entry {
                lane: Some(lane),
                entry,
            } if self.branched.is_none() => (self.state.require_lane(lane).ok())
                .filter(|leaf| leaf.as_deref() != entry.parent_id())
                .map(|_| Branched {
                    lane: lane.clone(),
                    from: entry.parent_id().map(str::to_owned),
                    line,
                }),
            _ => None,
        };
        self.state.apply_as(mutation, seq)?;
        self.sync_name();
        if unread {
            count(&mut self.unread, line);
        }
        self.branched = self.branched.take().or(split);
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

    fn commit(&mut self, mutation: Mutation) -> Result<Mutation, SessionError> {
        self.commit_as(mutation, true)
    }

    /// With `hold`, a write that fails on the file is kept and written first by the next one;
    /// without it (a compaction, applied only if written) the failure is the caller's.
    fn commit_as(&mut self, mutation: Mutation, hold: bool) -> Result<Mutation, SessionError> {
        if self.retired {
            return Err(SessionError::Stale(format!(
                "session {} was evicted or closed in this process; a late write through its old handle is dropped",
                self.metadata.id
            )));
        }
        let written = self.flush().and_then(|()| self.write(mutation.clone()));
        if hold && let Err(SessionError::Storage(_)) = written {
            self.held.push_back(mutation);
        }
        written
    }

    pub fn flush(&mut self) -> Result<(), SessionError> {
        while let Some(next) = self.held.front().cloned() {
            self.write(next)?;
            self.held.pop_front();
        }
        Ok(())
    }

    pub fn held(&self) -> usize {
        self.held.len()
    }

    fn write(&mut self, mutation: Mutation) -> Result<Mutation, SessionError> {
        let mutation = match self.file.clone() {
            Some(path) => self.append_locked(&path, mutation)?,
            None => self.stamp(mutation)?,
        };
        if let Some(seq) = mutation.seq() {
            self.written_seqs.insert(seq);
        }
        match &mutation {
            Mutation::Entry {
                lane: Some(lane),
                entry,
            } => self.own.insert(lane.clone(), Some(entry.id().to_owned())),
            Mutation::Lane { lane, leaf_id, .. } => self.own.insert(lane.clone(), leaf_id.clone()),
            _ => None,
        };
        self.state.apply_mutation(mutation.clone())?;
        self.sync_name();
        Ok(mutation)
    }

    /// Invariant: one append at a time per file, across processes: under an exclusive lock this
    /// store first reads what others appended since it last read, then numbers its own line.
    fn append_locked(&mut self, path: &Path, mutation: Mutation) -> Result<Mutation, SessionError> {
        use std::os::unix::fs::{FileExt, MetadataExt};
        let failed = |error| io_failed(path, error);
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .open(path)
            .map_err(failed)?;
        if !lock_bounded(&file).map_err(failed)? {
            self.unlocked.get_or_insert(false);
        }
        let meta = file.metadata().map_err(failed)?;
        if meta.len() != self.written {
            for pointer in self.state.lanes() {
                self.own.entry(pointer.lane).or_insert(pointer.leaf_id);
            }
        }
        let identity = (meta.dev(), meta.ino());
        let held = self.written.saturating_add(self.tail);
        if self.identity.is_some_and(|held| held != identity) || meta.len() < held {
            let content = std::fs::read(path).map_err(failed)?;
            let mut fresh = crate::jsonl::store_from(path, &content)?;
            fresh.retired = self.retired;
            fresh.unlocked = self.unlocked;
            fresh.own = std::mem::take(&mut self.own);
            fresh.held = std::mem::take(&mut self.held);
            *self = fresh;
        }
        self.identity = Some(identity);
        self.settle(&file, path)?;
        let mut last = [b'\n'];
        if self.written > 0 {
            file.read_exact_at(&mut last, self.written.saturating_sub(1))
                .map_err(failed)?;
        }
        let mutation = self.stamp(mutation)?;
        let line = encode_line(&mutation)?;
        let line = if last == [b'\n'] {
            line
        } else {
            format!("\n{line}")
        };
        let at = self.written;
        append_line(&mut &file, at, line.as_bytes(), |len| file.set_len(len)).map_err(failed)?;
        self.written = at.saturating_add(u64::try_from(line.len()).unwrap_or(u64::MAX));
        self.lines = self.lines.saturating_add(1);
        Ok(mutation)
    }

    /// Invariant: no line is cut. Reads what others appended, then ends the file on a newline,
    /// closing one still unended after the waits and keeping it.
    fn settle(&mut self, file: &File, path: &Path) -> Result<(), SessionError> {
        use std::os::unix::fs::FileExt;
        let failed = |error| io_failed(path, error);
        let mut waits = 0;
        loop {
            let len = file.metadata().map_err(failed)?.len();
            let mut rest = vec![0; usize::try_from(len.saturating_sub(self.written)).unwrap_or(0)];
            file.read_exact_at(&mut rest, self.written)
                .map_err(failed)?;
            let tail = usize::try_from(self.tail).unwrap_or(usize::MAX);
            if self.tail > 0 && rest.get(tail) == Some(&b'\n') {
                self.written = self.written.saturating_add(self.tail).saturating_add(1);
                self.tail = 0;
                continue;
            }
            let used = self.catch_up(&rest)?;
            let left = rest.get(usize::try_from(used).unwrap_or(usize::MAX)..);
            let left = left.unwrap_or_default();
            if left.is_empty() {
                return Ok(());
            }
            if waits < TAIL_WAITS {
                waits += 1;
                std::thread::sleep(TAIL_PAUSE);
                continue;
            }
            (&*file).write_all(b"\n").map_err(failed)?;
            if self.tail > 0 {
                self.written = self.written.saturating_add(self.tail).saturating_add(1);
                self.tail = 0;
                return Ok(());
            }
            let torn = self.torn;
            self.catch_up(&[left, b"\n"].concat())?;
            if self.torn != torn {
                eprintln!(
                    "yi: {}: line {} was left half-written by another writer; closed it with a newline and kept it",
                    path.display(),
                    self.lines
                );
            }
            return Ok(());
        }
    }

    /// The mutation numbered past everything read, its target checked against it too; an entry
    /// parents on what this writer had.
    fn stamp(&self, mut mutation: Mutation) -> Result<Mutation, SessionError> {
        let next = self.state.next_sequence();
        match &mut mutation {
            Mutation::Lane { leaf_id, .. } => self.state.validate_target(leaf_id.as_deref())?,
            Mutation::Fact {
                fact: Fact::Label { target_id, .. },
                ..
            } => self.state.validate_target(Some(target_id))?,
            _ => {}
        }
        match &mut mutation {
            Mutation::Entry {
                lane: Some(lane),
                entry,
            } => {
                let leaf = self.state.require_lane(lane)?;
                let had = (self.own.get(lane.as_str()).cloned()).filter(|had| {
                    (had.as_deref()).is_none_or(|id| self.state.validate_target(Some(id)).is_ok())
                });
                self.state.validate_unused_id(entry.id())?;
                let at = entry.timestamp();
                entry.assign(had.unwrap_or(leaf), next, at);
            }
            other => other.set_seq(next),
        }
        Ok(mutation)
    }

    pub fn append_entry(&mut self, entry: Entry, lane: &str) -> Result<Entry, SessionError> {
        self.append_entry_as(entry, lane, true)
    }

    fn append_entry_as(
        &mut self,
        mut entry: Entry,
        lane: &str,
        hold: bool,
    ) -> Result<Entry, SessionError> {
        let parent_id = self.state.require_lane(lane)?;
        self.state.validate_unused_id(entry.id())?;
        entry.assign(parent_id, self.state.next_sequence(), now_ms());
        let mutation = Mutation::Entry {
            lane: Some(lane.to_owned()),
            entry,
        };
        match self.commit_as(mutation, hold)? {
            Mutation::Entry { entry, .. } => Ok(entry),
            _ => Err(SessionError::Storage(
                "an entry committed as another kind".to_owned(),
            )),
        }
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
        match self.commit(Mutation::Record { record })? {
            Mutation::Record { record } => Ok(record),
            _ => Err(SessionError::Storage(
                "a record committed as another kind".to_owned(),
            )),
        }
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
        self.append_entry_as(entry, lane, false)?;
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
        self.commit(Mutation::Lane {
            seq: self.state.next_sequence(),
            lane: lane.to_owned(),
            leaf_id: at.map(str::to_owned),
        })
        .map(drop)
    }

    pub fn move_lane(&mut self, lane: &str, to: Option<&str>) -> Result<(), SessionError> {
        self.state.require_lane(lane)?;
        self.commit(Mutation::Lane {
            seq: self.state.next_sequence(),
            lane: lane.to_owned(),
            leaf_id: to.map(str::to_owned),
        })
        .map(drop)
    }

    pub fn set_name(&mut self, name: Option<String>) -> Result<(), SessionError> {
        self.commit(Mutation::Fact {
            seq: self.state.next_sequence(),
            fact: Fact::Name { name },
        })
        .map(drop)
    }

    pub fn set_goal(&mut self, goal: yi_types::goal::Goal) -> Result<(), SessionError> {
        self.commit(Mutation::Fact {
            seq: self.state.next_sequence(),
            fact: Fact::Goal { goal },
        })
        .map(drop)
    }

    pub fn goal(&self) -> Option<yi_types::goal::Goal> {
        self.state.goal().cloned()
    }

    pub fn set_label(
        &mut self,
        target_id: &str,
        label: Option<String>,
    ) -> Result<(), SessionError> {
        self.commit(Mutation::Fact {
            seq: self.state.next_sequence(),
            fact: Fact::Label {
                target_id: target_id.to_owned(),
                label,
            },
        })
        .map(drop)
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

fn count(seen: &mut Option<UnreadLines>, line: usize) {
    let seen = seen.get_or_insert(UnreadLines {
        count: 0,
        first_line: line,
    });
    seen.count = seen.count.saturating_add(1);
}

fn io_failed(path: &Path, error: std::io::Error) -> SessionError {
    SessionError::Storage(format!(
        "Failed to append session {}: {error}",
        path.display()
    ))
}

/// Ok(false) when the file system has no locks (some network mounts): the append goes on
/// unlocked, as before locks. A lock held past [`LOCK_WAIT`] fails the save.
fn lock_bounded(file: &File) -> std::io::Result<bool> {
    let deadline = std::time::Instant::now() + LOCK_WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(true),
            Err(std::fs::TryLockError::Error(error))
                if error.kind() == std::io::ErrorKind::Unsupported =>
            {
                return Ok(false);
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() >= deadline => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!(
                        "another writer held the file's lock past {} s",
                        LOCK_WAIT.as_secs()
                    ),
                ));
            }
            Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(TAIL_PAUSE),
        }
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
