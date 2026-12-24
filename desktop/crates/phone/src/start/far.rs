//! Files, Code, Changes and the terminal on a client with no disk or shell of its host's: `fs`,
//! `git` and `pty`'s asks, answered by calling the host.

mod diff;
mod host;
mod machines;
mod page;
pub mod plugins;
pub(super) mod shared;
mod terminal;
#[cfg(test)]
mod tests;
mod walk;

pub use terminal::{ATTACH_EVERY, ENDED_ROW, NEW_ROW, terminal};

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yd_core::command::tools::changes::{COMMIT_OPEN, COMMITS_MORE, MERGE as MERGE_COMMAND};
use yd_core::feed::{
    ASSETS, CHANGES, CONTAINERS, DAEMONS, DEBUGGER, FILES, FOLDERS, FeedEvent, FeedStatus, LSP,
    REMOTE, REPORT, SourceCmd, VMS, WEB,
};
use yd_core::ids::{FeedId, ThreadId};
use yd_core::inbox::{Closed, FeedTx};
use yd_core::pane::PaneKind;
use yd_core::reduce::step::DEADLINE;
use yd_core::row::{Row, Value as Cell};
use yd_core::wire::client::{Answer, Asker, Pending, by_test};
use yd_core::wire::frame::Refusal;
use yd_core::wire::request::{
    BRANCH_DIFF, BranchDiff, COMMITS, CommitsResult, FoldersResult, MERGE, MergeResult, PTY_OPEN,
    READ, REVERT_HUNK,
};
use yd_sources::fs::{MAX_TEXT, Mirror, keep, moved, shown};
use yd_sources::git::commits::{self, Commits, of_host};
use yd_ui::screen::surface::Screen;
use yi_types::settle::{BRING_METHOD, BringResult};

/// One page of a file: the host's own cap on a read nobody paged, so a file is read in the
/// pieces the model would see it in.
pub const PAGE: u64 = 51_200;
/// The words a `null` branch diff stands for: the host gives no reason, so none is guessed.
const NO_BASE: &str = "no comparison: the host found no base commit, or git did not answer in time";

/// The Logs feed, which `yd-sources` names and `yd-core` does not.
const LOGS: FeedId = yd_sources::logs::FEED;

/// A far source: the shape of a [`yd_core::feed::SourceFn`], with the host it calls.
pub type Source = fn(&Host, FeedTx, Receiver<SourceCmd>) -> Result<(), Closed>;

/// The far source that fills `feed`, when the host can.
pub fn source(feed: FeedId) -> Option<Source> {
    match feed {
        FILES => Some(files),
        CHANGES => Some(changes),
        CONTAINERS => Some(host::containers),
        DAEMONS => Some(host::daemons),
        LOGS => Some(host::logs),
        FOLDERS => Some(folders),
        VMS => Some(machines::vms),
        ASSETS => Some(machines::assets),
        REMOTE => Some(machines::remote),
        LSP | DEBUGGER => Some(shared::shared),
        feed if feed.source == WEB.source => Some(page::page),
        _ => None,
    }
}

/// The panels the far sources fill, each with the feed it reads: Code reads through Files, and
/// Design through the page Browser shows. A phone's All lists every other panel as one it lacks.
pub const SERVED: [(PaneKind, FeedId); 12] = [
    (PaneKind::Files, FILES),
    (PaneKind::Code, FILES),
    (PaneKind::Changes, CHANGES),
    (PaneKind::Logs, LOGS),
    (PaneKind::Containers, CONTAINERS),
    (PaneKind::Daemons, DAEMONS),
    (PaneKind::Web, WEB),
    (PaneKind::Report, REPORT),
    (PaneKind::Design, WEB),
    (PaneKind::Vms, VMS),
    (PaneKind::Assets, ASSETS),
    (PaneKind::Remote, REMOTE),
];

pub use yd_core::feed::SHARED;

/// The feeds read only while a pane of theirs is on screen, each with that pane's kind.
pub const WATCHED: [(FeedId, PaneKind); 6] = [
    (LOGS, PaneKind::Logs),
    (CONTAINERS, PaneKind::Containers),
    (DAEMONS, PaneKind::Daemons),
    (VMS, PaneKind::Vms),
    (ASSETS, PaneKind::Assets),
    (REMOTE, PaneKind::Remote),
];

/// The feeds the machines adapter fills, told which adapter answers as Desktop tells them.
pub const MACHINES: [FeedId; 3] = [VMS, ASSETS, REMOTE];

/// The host the far sources call, and the session whose folder they read.
#[derive(Debug, Clone)]
pub struct Host {
    asker: Asker,
    name: String,
    session: Arc<Mutex<Option<ThreadId>>>,
    /// The session's folder on the host, which its `local://` addresses are relative to.
    folder: Arc<Mutex<Option<PathBuf>>>,
    /// The screen each page feed's frames are drawn to, named before its source starts.
    screens: Arc<Mutex<HashMap<FeedId, Screen>>>,
}

impl Host {
    /// A host called `name`, the name its link gave.
    pub fn new(asker: Asker, name: String) -> Self {
        Self {
            asker,
            name,
            session: Arc::default(),
            folder: Arc::default(),
            screens: Arc::default(),
        }
    }

    /// Names the screen the page of `feed` is drawn to.
    pub fn show(&self, feed: FeedId, screen: Screen) {
        let mut screens = self.screens.lock().unwrap_or_else(PoisonError::into_inner);
        screens.insert(feed, screen);
    }

    fn screen(&self, feed: FeedId) -> Option<Screen> {
        let screens = self.screens.lock().unwrap_or_else(PoisonError::into_inner);
        screens.get(&feed).cloned()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Names the session whose folder is read from now on; true when that changed it.
    pub fn aim(&self, session: Option<ThreadId>) -> bool {
        let mut aimed = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        let changed = *aimed != session;
        *aimed = session;
        changed
    }

    /// Names the host folder the session's `local://` addresses are read relative to.
    pub fn root(&self, folder: PathBuf) {
        *self.folder.lock().unwrap_or_else(PoisonError::into_inner) = Some(folder);
    }

    /// The folder last sent to the far sources: a session shown in it sends no new one.
    pub(crate) fn folder(&self) -> Option<PathBuf> {
        self.folder
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn session(&self) -> Option<ThreadId> {
        self.session
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn ask(&self, session: &ThreadId, method: &str, mut params: Value) -> Result<Pending, Refusal> {
        if let Some(params) = params.as_object_mut() {
            params.insert("sessionId".to_owned(), Value::from(session.as_str()));
        }
        self.asker.send(method, params)
    }

    /// A call the host did not answer in time is asked once more before the panel says so; a
    /// terminal open is left to its own retry.
    fn call(&self, session: &ThreadId, method: &str, params: Value) -> Answer {
        match self.ask(session, method, params.clone())?.wait(until()) {
            Err(Refusal::TimedOut) if method != PTY_OPEN => {
                self.ask(session, method, params)?.wait(until())
            }
            answer => answer,
        }
    }
}

/// As long as any request of the app's own may wait; a test's host times out sooner.
const WAIT: Duration = by_test(
    Duration::from_millis(DEADLINE.0),
    Duration::from_millis(2_000),
    cfg!(test),
);

/// When a call sent now has waited [`WAIT`].
fn until() -> Instant {
    let now = Instant::now();
    now.checked_add(WAIT).unwrap_or(now)
}

fn failed(out: &FeedTx, why: &str) -> Result<(), Closed> {
    out.send(FeedEvent::Status(FeedStatus::Error(why.to_owned())))
}

/// JSON-RPC's "method not found".
const UNKNOWN_METHOD: i64 = -32601;

/// What a refused call means to a person: a host whose Yi predates the call says to update it,
/// which the server's own "unknown method" does not.
pub(super) fn plain(host: &Host, why: &Refusal) -> String {
    match why {
        Refusal::Server { code, .. } if *code == UNKNOWN_METHOD => {
            let name = host.name();
            format!("Yi on {name} {}", yd_ui::states::status::OLDER)
        }
        why => why.to_string(),
    }
}

/// [`failed`] in [`plain`] words.
fn refused(host: &Host, out: &FeedTx, why: &Refusal) -> Result<(), Closed> {
    failed(out, &plain(host, why))
}

/// The tree under the session's folder and the files asked for, as `fs` sends them. Asks that
/// queued while the host was busy are taken as one: one walk however many refreshes waited.
pub fn files(host: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    let (mut root, mut reads, mut mirror) = (None, VecDeque::new(), Mirror::default());
    let (mut tree, mut texts): (Vec<Row>, Vec<Row>) = (Vec::new(), Vec::new());
    while let Ok(first) = cmds.recv() {
        let (mut walk, mut again, mut asked) = (false, false, BTreeSet::new());
        for ask in std::iter::once(first).chain(cmds.try_iter()) {
            match ask {
                SourceCmd::Root(folder) => {
                    if moved(&mut root, folder) {
                        reads.clear();
                        texts.clear();
                        mirror.clear(&out)?;
                        walk = true;
                    }
                }
                SourceCmd::Refresh => (walk, again) = (true, true),
                SourceCmd::Read(path) => {
                    if let Some(path) = path.to_str() {
                        keep(&mut reads, path.to_owned());
                        asked.insert(path.to_owned());
                    }
                }
                _ => {}
            }
        }
        let (Some(root), Some(session)) = (&root, host.session()) else {
            continue;
        };
        if walk || tree.is_empty() {
            match walk::walked(host, &session) {
                Ok(rows) => tree = rows,
                Err(why) => {
                    refused(host, &out, &why)?;
                    continue;
                }
            }
        }
        let had = std::mem::take(&mut texts);
        for path in &reads {
            let old = had.iter().find(|row| row.words("path") == Some(path));
            let look = again || asked.contains(path);
            let row = match old {
                Some(old) if !look || same(host, &session, root, old) => old.clone(),
                _ => read(host, &session, root, path),
            };
            texts.push(row);
        }
        mirror.publish(&out, tree.iter().chain(&texts).cloned().collect())?;
    }
    Ok(())
}

/// The session's changes against its base, the working tree's edits in them, as `git` sends
/// them; read when the folder moves and on `Refresh`. A hunk goes back by the host's verb.
pub fn changes(host: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    let (mut root, mut mirror) = (None, Mirror::default());
    let mut commits = Commits::default();
    let mut said = Said::default();
    while let Ok(first) = cmds.recv() {
        let mut read = false;
        for ask in std::iter::once(first).chain(cmds.try_iter()) {
            match ask {
                SourceCmd::Root(folder) => {
                    if moved(&mut root, folder) {
                        mirror.clear(&out)?;
                        commits = Commits::default();
                        said = Said::default();
                        read = true;
                    }
                }
                SourceCmd::Refresh => read = true,
                SourceCmd::Run(run) if run.command == COMMITS_MORE => {
                    commits.pages = commits.pages.saturating_add(1);
                    read = true;
                }
                SourceCmd::Run(run) if run.command == COMMIT_OPEN => {
                    let (Some(sha), Some(session)) = (run.text, host.session()) else {
                        continue;
                    };
                    let asked = host.call(&session, COMMITS, json!({"commit": sha}));
                    let read_back = asked
                        .ok()
                        .map(serde_json::from_value::<Option<CommitsResult>>);
                    if let Some(patch) = read_back
                        .and_then(Result::ok)
                        .flatten()
                        .and_then(|r| r.patch)
                    {
                        commits.patches.insert(sha, patch);
                    }
                    read = true;
                }
                SourceCmd::Revert { file, hunk } => {
                    let (Some(path), Some(session)) = (file.to_str(), host.session()) else {
                        continue;
                    };
                    let asked = json!({"path": path, "hunk": hunk});
                    match host.call(&session, REVERT_HUNK, asked) {
                        Ok(_) => read = true,
                        Err(why) => refused(host, &out, &why)?,
                    }
                }
                SourceCmd::Run(run) if run.command == MERGE_COMMAND => {
                    let Some(session) = host.session() else {
                        continue;
                    };
                    said.done = said.done.saturating_add(1);
                    match host.call(&session, MERGE, json!({"dry": false})) {
                        Ok(answer) => {
                            said.words = serde_json::from_value::<Option<MergeResult>>(answer)
                                .ok()
                                .flatten()
                                .and_then(|result| result.said.or(result.refused))
                                .unwrap_or_default();
                            read = true;
                        }
                        Err(why) => refused(host, &out, &why)?,
                    }
                }
                _ => {}
            }
        }
        let (Some(root), Some(session), true) = (&root, host.session(), read) else {
            continue;
        };
        match host.call(&session, BRANCH_DIFF, json!({"worktree": true})) {
            Ok(answer) => match serde_json::from_value::<Option<BranchDiff>>(answer) {
                Ok(Some(answer)) => {
                    let mut rows = diff::rows(root, &answer);
                    if let Some(repo) = rows.first_mut().filter(|_| base_moved(host, &session)) {
                        *repo = std::mem::replace(repo, Row::new("repo")).text("moved", "1");
                    }
                    rows.extend(merge_row(host, &session, &said));
                    rows.extend(listed(host, &session, &commits));
                    mirror.publish(&out, rows)?;
                }
                Ok(None) => {
                    mirror.clear(&out)?;
                    failed(&out, NO_BASE)?;
                }
                Err(why) => failed(&out, &format!("the host's branch diff did not read: {why}"))?,
            },
            Err(why) => refused(host, &out, &why)?,
        }
    }
    Ok(())
}

/// What the phone asked the host's `_yi/merge` to do: how many times and the host's words of the
/// last, as the Changes pane reads them off the `merge` row.
#[derive(Default)]
struct Said {
    done: u32,
    words: String,
}

/// Whether the base has commits this checkout's branch lacks, or is being brought into it.
fn base_moved(host: &Host, session: &ThreadId) -> bool {
    let answer = host.call(session, BRING_METHOD, json!({"do": "look"}));
    let stands = answer
        .ok()
        .and_then(|told| serde_json::from_value::<BringResult>(told).ok());
    stands.is_some_and(|stands| {
        stands.active || (stands.refused.is_none() && !stands.from.is_empty())
    })
}

/// What merging this checkout's branch into its project folder would take, from the host's dry
/// `_yi/merge`: the plan the pane's button reads, or why not.
fn merge_row(host: &Host, session: &ThreadId, said: &Said) -> Option<Row> {
    let answer = host.call(session, MERGE, json!({"dry": true})).ok()?;
    let result = serde_json::from_value::<Option<MergeResult>>(answer).ok()??;
    let row = Row::new("merge")
        .text("said", said.words.as_str())
        .text("done", said.done.to_string());
    match (result.plan, result.refused) {
        (Some(plan), refused) => Some(
            row.text("branch", plan.branch)
                .text("base", plan.base)
                .text("home", plan.home)
                .text("commits", plan.commits.to_string())
                .text("files", plan.files.to_string())
                .text("refused", refused.unwrap_or_default()),
        ),
        (None, Some(why)) if !why.contains("is not a Yi checkout's branch") => Some(
            row.text("refused", why)
                .text("uncommitted", if result.uncommitted { "1" } else { "0" }),
        ),
        _ => None,
    }
}

/// The folder's commits, the pages asked for, as the host's `_yi/commits` lists them; none from
/// a host that predates the call.
fn listed(host: &Host, session: &ThreadId, commits: &Commits) -> Vec<Row> {
    let (mut all, mut more) = (Vec::new(), false);
    for page in 0..commits.pages {
        let skip = page.saturating_mul(commits::PAGE);
        let Ok(answer) = host.call(session, COMMITS, json!({"skip": skip})) else {
            return Vec::new();
        };
        let Ok(Some(answer)) = serde_json::from_value::<Option<CommitsResult>>(answer) else {
            return Vec::new();
        };
        all.extend(answer.commits.iter().map(of_host));
        more = answer.more;
        if !more {
            break;
        }
    }
    commits.rows(&all, more)
}

/// The folders in one folder of the host, its home for an empty path: New chat's browser, asked
/// before any session exists, so no session names the call. Only the newest of queued asks is read.
pub fn folders(host: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    while let Ok(first) = cmds.recv() {
        let asks = std::iter::once(first).chain(cmds.try_iter());
        let Some(at) = asks
            .filter_map(|ask| match ask {
                SourceCmd::Root(at) => Some(at),
                _ => None,
            })
            .last()
        else {
            continue;
        };
        let asked = match at.to_str() {
            Some("") | None => json!({}),
            Some(path) => json!({"path": path}),
        };
        let answer = host.asker.send(yd_core::wire::request::FOLDERS, asked);
        let listed = match answer.and_then(|pending| pending.wait(until())) {
            Ok(answer) => answer,
            Err(why) => {
                // Incident: a daemon older than the call hands a call with no session to a
                // session, and answers "unknown sessionId" where "unknown method" was meant.
                let why = match why {
                    Refusal::Server { message, .. } if message == "unknown sessionId" => {
                        Refusal::Server {
                            code: UNKNOWN_METHOD,
                            message,
                        }
                    }
                    why => why,
                };
                // The folder asked stays named, so a folder that cannot be read still has a way up.
                let named = at.to_str().filter(|path| !path.is_empty());
                let kept = named.map(|path| Row::new("at").text("path", path));
                out.send(FeedEvent::Reset(kept.into_iter().collect()))?;
                refused(host, &out, &why)?;
                continue;
            }
        };
        match serde_json::from_value::<FoldersResult>(listed) {
            Ok(listed) => out.send(FeedEvent::Reset(listing(&listed)))?,
            Err(why) => failed(&out, &format!("the host's folders did not read: {why}"))?,
        }
    }
    Ok(())
}

/// The `at` row, the folder listed and how many the host left out, then `folder:<name>` rows.
fn listing(listed: &FoldersResult) -> Vec<Row> {
    let mut at = Row::new("at").text("path", &listed.path);
    if let Some(more) = listed.more {
        at = at.text("more", more.to_string());
    }
    let names = listed.folders.iter();
    let rows = names.map(|name| Row::new(["folder:", name].concat()).text("name", name));
    std::iter::once(at).chain(rows).collect()
}

/// `path` as an address the host's resolver reads, relative to the session's folder.
fn address(path: &str, folder: bool) -> String {
    let path = path.replace(' ', "%20");
    match (path.as_str(), folder) {
        ("", _) => "local://.".to_owned(),
        (path, true) => format!("local://{path}/"),
        (path, false) => format!("local://{path}"),
    }
}

/// A page's text without the host's cut row, which is its last line whenever `next` names more.
fn paged(answer: &Value) -> (&str, Option<u64>) {
    let text = answer
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match answer.get("next").and_then(Value::as_u64) {
        Some(next) => (
            text.rsplit_once('\n').map_or("", |(page, _)| page),
            Some(next),
        ),
        None => (text, None),
    }
}

/// The text at `address` on the host, a page at a time until it passes `cap` bytes or ends.
// ponytail: one page in flight at a time; ask the pages of a long file at once if it reads slowly.
pub(super) fn whole(
    host: &Host,
    session: &ThreadId,
    address: &str,
    cap: usize,
) -> Result<String, String> {
    let (mut text, mut offset) = (String::new(), Some(1));
    while let Some(from) = offset.filter(|_| text.len() <= cap) {
        let asked = json!({"address": address, "offset": from, "limit": PAGE});
        let answer = host
            .call(session, READ, asked)
            .map_err(|why| plain(host, &why))?;
        let (page, next) = paged(&answer);
        if next.is_some_and(|next| next <= from) {
            return Err(format!("the host's read did not move past offset {from}"));
        }
        text.push_str(page);
        offset = next;
    }
    Ok(text)
}

/// `path` relative to the session's folder `root`, or none when it names a place outside it.
fn relative(root: &Path, path: &str) -> Option<String> {
    let path = Path::new(path);
    let rel = if path.is_absolute() {
        path.strip_prefix(root).ok()?
    } else {
        path
    };
    let inside = rel
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    let rel = rel.to_str().filter(|rel| inside && !rel.is_empty())?;
    Some(rel.to_owned())
}

/// Whether the host's file still ends where `row` ended, on the same character: one read of
/// its last few bytes. An edit that keeps the size and the last character is not seen.
fn same(host: &Host, session: &ThreadId, root: &Path, row: &Row) -> bool {
    let (Some(path), Some(text)) = (row.words("path"), row.words("text")) else {
        return false;
    };
    let Some(rel) = relative(root, path).filter(|_| row.get("truncated").is_none()) else {
        return false;
    };
    let last = text
        .chars()
        .next_back()
        .map(String::from)
        .unwrap_or_default();
    let offset = text.len().saturating_sub(last.len()).saturating_add(1);
    let asked = json!({"address": address(&rel, false), "offset": offset, "limit": 4});
    host.call(session, READ, asked)
        .is_ok_and(|answer| paged(&answer) == (last.as_str(), None))
}

/// The row `file:<path>` as `fs` makes it: the text a page at a time, cut at [`MAX_TEXT`].
fn read(host: &Host, session: &ThreadId, root: &Path, path: &str) -> Row {
    let row = Row::new(["file:", path].concat()).text("path", path);
    let Some(rel) = relative(root, path) else {
        return row.text("error", "the path is outside the working folder");
    };
    let text = match whole(host, session, &address(&rel, false), MAX_TEXT) {
        Ok(text) => text,
        Err(why) => return row.text("error", why),
    };
    let (text, lines, truncated) = shown(text.as_bytes());
    let row = row.text("text", text).text("lines", lines.to_string());
    if truncated {
        row.cell("truncated", Cell::Flag(true))
    } else {
        row
    }
}
