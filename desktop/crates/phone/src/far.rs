//! Files, Code, Changes and the terminal on a client with no disk or shell of its host's: `fs`,
//! `git` and `pty`'s asks, answered by calling the host.

#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::path::{Component, Path};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yd_core::feed::{CHANGES, FILES, FeedEvent, FeedStatus, SourceCmd};
use yd_core::ids::{FeedId, ThreadId};
use yd_core::inbox::{Closed, FeedTx};
use yd_core::reduce::step::DEADLINE;
use yd_core::row::{Row, Value as Cell};
use yd_core::wire::client::{Answer, Asker, Pending};
use yd_core::wire::frame::Refusal;
use yd_core::wire::request::{
    BRANCH_DIFF, PTY, PTY_CLOSE, PTY_ENDED, PTY_INPUT, PTY_OPEN, PTY_RESIZE, READ,
};
use yd_sources::browser::{decoded, encoded};
use yd_sources::fs::{
    MAX_CHILDREN, MAX_DEPTH, MAX_ENTRIES, MAX_TEXT, Mirror, entry, keep, moved, shown,
};
use yd_sources::git::{committed_letter, cut, split_patch};
use yd_sources::pty::Screen;

/// One page of a file: the host's own cap on a read nobody paged, so a file is read in the
/// pieces the model would see it in.
pub const PAGE: u64 = 51_200;
/// Folder reads a walk keeps in flight at once.
const IN_FLIGHT: usize = 32;
/// Notices from folders the `tree` row names one by one; the rest are counted.
const NOTICES: usize = 3;

/// A far source: the shape of a [`yd_core::feed::SourceFn`], with the host it calls.
pub type Source = fn(&Host, FeedTx, Receiver<SourceCmd>) -> Result<(), Closed>;

/// The far source that fills `feed`, when the host can.
pub fn source(feed: FeedId) -> Option<Source> {
    match feed {
        FILES => Some(files),
        CHANGES => Some(changes),
        _ => None,
    }
}

/// The host the far sources call, and the session whose folder they read.
#[derive(Debug, Clone)]
pub struct Host {
    asker: Asker,
    session: Arc<Mutex<Option<ThreadId>>>,
}

impl Host {
    pub fn new(asker: Asker) -> Self {
        Self {
            asker,
            session: Arc::default(),
        }
    }

    /// Names the session whose folder is read from now on; true when that changed it.
    pub fn aim(&self, session: Option<ThreadId>) -> bool {
        let mut aimed = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        let changed = *aimed != session;
        *aimed = session;
        changed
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

    fn call(&self, session: &ThreadId, method: &str, params: Value) -> Answer {
        self.ask(session, method, params)?.wait(until())
    }
}

/// When a call sent now has waited as long as any request of the app's own may.
fn until() -> Instant {
    let now = Instant::now();
    now.checked_add(Duration::from_millis(DEADLINE.0))
        .unwrap_or(now)
}

fn failed(out: &FeedTx, why: &Refusal) -> Result<(), Closed> {
    out.send(FeedEvent::Status(FeedStatus::Error(why.to_string())))
}

/// The tree under the session's folder and the files asked for, as `fs` sends them. The host is
/// read again when the folder moves, on `Refresh`, and for a file when it is asked for.
pub fn files(host: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    let (mut root, mut reads, mut mirror) = (None, VecDeque::new(), Mirror::default());
    let (mut tree, mut texts): (Vec<Row>, Vec<Row>) = (Vec::new(), Vec::new());
    while let Ok(ask) = cmds.recv() {
        let (walk, fresh) = match ask {
            SourceCmd::Root(folder) => {
                if !moved(&mut root, folder) {
                    continue;
                }
                reads.clear();
                texts.clear();
                mirror.clear(&out)?;
                (true, None)
            }
            SourceCmd::Refresh => (true, None),
            SourceCmd::Read(path) => match path.to_str() {
                Some(path) => {
                    keep(&mut reads, path.to_owned());
                    (tree.is_empty(), Some(path.to_owned()))
                }
                None => continue,
            },
            _ => continue,
        };
        let (Some(root), Some(session)) = (&root, host.session()) else {
            continue;
        };
        if walk {
            match walked(host, &session) {
                Ok(rows) => tree = rows,
                Err(why) => {
                    failed(&out, &why)?;
                    continue;
                }
            }
        }
        let had = std::mem::take(&mut texts);
        let kept = |path: &String| had.iter().find(|row| row.words("path") == Some(path));
        for path in &reads {
            let again = fresh.is_none() || fresh.as_ref() == Some(path);
            let row = match kept(path).filter(|_| !again) {
                Some(row) => row.clone(),
                None => read(host, &session, root, path),
            };
            texts.push(row);
        }
        mirror.publish(&out, tree.iter().chain(&texts).cloned().collect())?;
    }
    Ok(())
}

/// The session's branch against its base, as `git` sends it, read again when the folder moves
/// and on `Refresh`. Nothing is put back: a far client reads the host's changes only.
pub fn changes(host: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    let (mut root, mut mirror) = (None, Mirror::default());
    while let Ok(ask) = cmds.recv() {
        match ask {
            SourceCmd::Root(folder) => {
                if !moved(&mut root, folder) {
                    continue;
                }
                mirror.clear(&out)?;
            }
            SourceCmd::Refresh => {}
            SourceCmd::Revert { .. } => {
                let why =
                    "a hunk is put back on the host itself: this client only reads its changes";
                out.send(FeedEvent::Status(FeedStatus::Error(why.to_owned())))?;
                continue;
            }
            _ => continue,
        }
        let (Some(root), Some(session)) = (&root, host.session()) else {
            continue;
        };
        match host.call(&session, BRANCH_DIFF, json!({})) {
            Ok(diff) => mirror.publish(&out, branch(root, &diff))?,
            Err(why) => failed(&out, &why)?,
        }
    }
    Ok(())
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

/// A folder's entries, folders with a trailing `/`, and the host's own row under them: entries
/// it hid, counted, or where it cut the listing.
fn listing(answer: &Value) -> (Vec<&str>, Option<&str>) {
    let text = answer
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut names: Vec<&str> = text.lines().collect();
    let cut = answer.get("next").is_some();
    let notice = names
        .last()
        .is_some_and(|last| cut || last.starts_with("[…"));
    let notice = notice.then(|| names.pop()).flatten();
    (
        names,
        notice.map(|row| row.trim_start_matches("[…").trim_end_matches(']').trim()),
    )
}

/// What the root `.gitignore` leaves out, `(pattern, anchored, folders only)`.
// ponytail: plain names and paths only, globs and negations skipped; a matcher when globs matter.
fn ignored(host: &Host, session: &ThreadId) -> Vec<(String, bool, bool)> {
    let asked = json!({"address": address(".gitignore", false), "offset": 1, "limit": PAGE});
    let Ok(answer) = host.call(session, READ, asked) else {
        return Vec::new();
    };
    let lines = paged(&answer).0.lines().map(str::trim);
    let plain = lines.filter(|line| !line.is_empty() && !line.contains(['#', '*', '?', '[', '!']));
    plain
        .map(|line| {
            let only = line.ends_with('/');
            let line = line.trim_end_matches('/');
            (
                line.trim_start_matches('/').to_owned(),
                line.contains('/'),
                only,
            )
        })
        .collect()
}

fn skipped(rules: &[(String, bool, bool)], path: &str, folder: bool) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    rules.iter().any(|(pattern, anchored, only)| {
        (folder || !only)
            && if *anchored {
                path == pattern
            } else {
                name == pattern
            }
    })
}

/// Every folder and file under the session's folder, a level of folders at a time, as `fs`
/// names them; a `tree` row with `truncated` and `cut` says where the walk stopped and why.
fn walked(host: &Host, session: &ThreadId) -> Result<Vec<Row>, Refusal> {
    let ignore = ignored(host, session);
    let (mut rows, mut said, mut level, mut stopped) =
        (Vec::new(), Vec::new(), vec![String::new()], false);
    let mut depth = 0usize;
    while !level.is_empty() {
        let mut below = Vec::new();
        for chunk in level.chunks(IN_FLIGHT) {
            let until = until();
            let asked = |folder: &String| json!({"address": address(folder, true)});
            let sent: Vec<_> = chunk
                .iter()
                .map(|f| (f, host.ask(session, READ, asked(f))))
                .collect();
            for (folder, pending) in sent {
                let answer = match pending.and_then(|pending| pending.wait(until)) {
                    Ok(answer) => answer,
                    Err(Refusal::Server { message, .. }) if !folder.is_empty() => {
                        said.push(format!("{folder}: {message}"));
                        continue;
                    }
                    Err(why) => return Err(why),
                };
                let (names, notice) = listing(&answer);
                if let Some(notice) = notice {
                    let shown = if folder.is_empty() { "." } else { folder };
                    said.push(format!("{shown}: {notice}"));
                }
                stopped |= names.len() > MAX_CHILDREN;
                for name in names.into_iter().take(MAX_CHILDREN) {
                    if rows.len() >= MAX_ENTRIES {
                        stopped = true;
                        break;
                    }
                    let (name, inner) = name.strip_suffix('/').map_or((name, false), |n| (n, true));
                    let path = if folder.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{folder}/{name}")
                    };
                    if skipped(&ignore, &path, inner) {
                        continue;
                    }
                    rows.push(entry(&path, if inner { "folder" } else { "file" }));
                    if inner && depth < MAX_DEPTH {
                        below.push(path);
                    } else if inner {
                        stopped = true;
                    }
                }
            }
        }
        (level, depth) = (below, depth.saturating_add(1));
    }
    let files = rows
        .iter()
        .filter(|row| row.words("kind") == Some("file"))
        .count();
    let mut why = Vec::new();
    if stopped {
        why.push(format!(
            "{files} files shown: the host's folders are read to {MAX_ENTRIES} entries, \
             {MAX_DEPTH} folders deep, {MAX_CHILDREN} per folder"
        ));
    }
    let more = said.len().saturating_sub(NOTICES);
    why.extend(said.into_iter().take(NOTICES));
    if more > 0 {
        why.push(format!("{more} more folders were cut or hid entries"));
    }
    if !why.is_empty() {
        let row = Row::new("tree").cell("truncated", Cell::Flag(true));
        rows.push(row.text("cut", why.join("; ")));
    }
    Ok(rows)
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

/// The row `file:<path>` as `fs` makes it: the text a page at a time, cut at [`MAX_TEXT`].
// ponytail: one page in flight at a time; ask the pages of a long file at once if it reads slowly.
fn read(host: &Host, session: &ThreadId, root: &Path, path: &str) -> Row {
    let row = Row::new(["file:", path].concat()).text("path", path);
    let Some(rel) = relative(root, path) else {
        return row.text("error", "the path is outside the working folder");
    };
    let (mut text, mut offset) = (String::new(), Some(1));
    while let Some(from) = offset.filter(|_| text.len() <= MAX_TEXT) {
        let asked = json!({"address": address(&rel, false), "offset": from, "limit": PAGE});
        let answer = match host.call(session, READ, asked) {
            Ok(answer) => answer,
            Err(why) => return row.text("error", why.to_string()),
        };
        let (page, next) = paged(&answer);
        if next.is_some_and(|next| next <= from) {
            return row.text(
                "error",
                format!("the host's read did not move past offset {from}"),
            );
        }
        text.push_str(page);
        offset = next;
    }
    let (text, lines, truncated) = shown(text.as_bytes());
    let row = row.text("text", text).text("lines", lines.to_string());
    if truncated {
        row.cell("truncated", Cell::Flag(true))
    } else {
        row
    }
}

/// The `repo` row and a `change:<path>` row a file of a `_yi/branch_diff` answer, as `git` makes
/// them; the counts are the host's `git diff --numstat`, not counted again here.
fn branch(root: &Path, diff: &Value) -> Vec<Row> {
    let patch = diff
        .get("patch")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // The host ends a patch cut at its cap with its own `[…]` row, which is no file's diff.
    let patch = match patch.trim_end_matches('\n').rsplit_once('\n') {
        Some((head, last)) if last.starts_with("[…") => head,
        _ => patch,
    };
    let mut patches = split_patch(patch);
    let listed = diff.get("files").and_then(Value::as_array);
    let (mut rows, mut total) = (Vec::new(), (0u64, 0u64));
    for file in listed.into_iter().flatten() {
        let (Some(path), Some(added), Some(removed)) = (
            file.get(0).and_then(Value::as_str),
            file.get(1).and_then(Value::as_u64),
            file.get(2).and_then(Value::as_u64),
        ) else {
            continue;
        };
        total = (
            total.0.saturating_add(added),
            total.1.saturating_add(removed),
        );
        let patch = patches.remove(path).unwrap_or_default();
        rows.push(
            Row::new(["change:", path].concat())
                .text("path", path)
                .text("status", committed_letter(&patch))
                .text("added", added.to_string())
                .text("removed", removed.to_string())
                .text("patch", cut(patch)),
        );
    }
    let project = root.file_name().and_then(|name| name.to_str());
    let mut repo = Row::new("repo")
        .text("project", project.unwrap_or_default())
        .text("added", total.0.to_string())
        .text("removed", total.1.to_string());
    if let Some(base) = diff.get("base").and_then(Value::as_str) {
        repo = repo.text("base", base);
    }
    rows.insert(0, repo);
    rows
}

/// How often a shell's source attaches again: a link that dropped and came back sends a
/// shell's output only to a connection that asked for it.
pub const ATTACH_EVERY: Duration = Duration::from_secs(5);
/// The row drawn when the host no longer runs this tab's shell, and nothing has replaced it.
pub const ENDED_ROW: &str = "\r\n[the shell ended on the host; press a key for a new one]\r\n";
/// The row drawn over a shell started in an ended one's place, on the person's key.
pub const NEW_ROW: &str = "\r\n[the shell ended; this is a new one]\r\n";

/// The row a terminal shows where output was lost, in the words of a cut.
pub fn gap_row(lost: u64) -> String {
    format!(
        "\r\n[… {lost} bytes of output were not kept: the host keeps a terminal's last 256 KiB \
         for a client that is away or slow]\r\n"
    )
}

/// The row a terminal shows where this client itself let output go, in the words of a cut.
pub fn drop_row(lost: u64) -> String {
    format!(
        "\r\n[… {lost} bytes of output were dropped here: this client fell more than 256 frames \
         behind the host, the most it holds unread]\r\n"
    )
}

/// What a far tab knows of its shell on the host.
#[derive(Clone)]
enum Shell {
    /// Never opened here: the first ask opens it, or finds it still running after a relaunch.
    Unopened,
    Open(ThreadId),
    /// It ended. Invariant: only the person's key starts another, never a timer or a redraw.
    Ended(ThreadId),
}

/// The shown session's shell on the host, drawn into `screen` as `pty` draws a local one. `tab`
/// names it there, so the same tab finds its shell again after a drop or a relaunch.
pub fn terminal(
    host: &Host,
    tab: u32,
    screen: &Screen,
    out: FeedTx,
    cmds: Receiver<SourceCmd>,
) -> Result<(), Closed> {
    let id = format!("tab-{tab}");
    let (drawn, done) = (
        Arc::new(AtomicU64::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let ended = Arc::new(AtomicBool::new(false));
    let heard = host.asker.hear(PTY);
    let drawer = {
        let (id, screen, out) = (id.clone(), screen.clone(), out.clone());
        let (drawn, done, ended) = (Arc::clone(&drawn), Arc::clone(&done), Arc::clone(&ended));
        move || {
            while !done.load(Ordering::Relaxed) {
                match heard.recv_timeout(ATTACH_EVERY) {
                    Ok(frame) if draw(&frame, &id, &screen, (&drawn, &ended), &out).is_err() => {
                        return;
                    }
                    Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    };
    if let Err(why) = std::thread::Builder::new().spawn(drawer) {
        return out.send(FeedEvent::Status(FeedStatus::Error(why.to_string())));
    }
    let (mut shell, mut size) = (Shell::Unopened, (80_u16, 24_u16));
    let closed = loop {
        let ask = match cmds.recv_timeout(ATTACH_EVERY) {
            Ok(SourceCmd::Close) => break true,
            Err(RecvTimeoutError::Disconnected) => break false,
            Ok(ask) => Some(ask),
            Err(RecvTimeoutError::Timeout) => None,
        };
        if let Some(SourceCmd::Resize { cols, rows }) = ask {
            size = (cols.max(1), rows.max(1));
            let mut parser = screen.parser.lock().unwrap_or_else(PoisonError::into_inner);
            parser.set_size(size.1, size.0);
        }
        if let (Shell::Open(session), true) = (&shell, ended.load(Ordering::Relaxed)) {
            shell = Shell::Ended(session.clone());
        }
        let key = matches!(ask, Some(SourceCmd::Input(_)));
        let (session, reads_on) = match (&shell, &ask) {
            (Shell::Ended(session), _) if key => (session.clone(), false),
            (Shell::Ended(_), _) | (Shell::Unopened, None) => continue,
            (Shell::Open(session), None) => (session.clone(), true),
            (Shell::Open(session), Some(_)) => {
                send(host, session, &id, ask, size, &out)?;
                continue;
            }
            (Shell::Unopened, Some(_)) => match host.session() {
                Some(session) => (session, false),
                None => {
                    let why = "Open a session first: a terminal runs in its folder on the host.";
                    out.send(FeedEvent::Status(FeedStatus::Error(why.to_owned())))?;
                    continue;
                }
            },
        };
        let after = drawn.load(Ordering::Relaxed);
        // An attach that only reads on names no size: the shell is shared, and its size is
        // whichever client last resized it.
        let asked = match reads_on {
            true => json!({"terminalId": id, "after": after}),
            false => json!({"terminalId": id, "cols": size.0, "rows": size.1}),
        };
        let answer = host.call(&session, PTY_OPEN, asked);
        let seq = |opened: &Value| opened.get("seq").and_then(Value::as_u64).unwrap_or(0);
        // A shell that starts before the bytes drawn is another one under the same name.
        let other = reads_on && answer.as_ref().is_ok_and(|opened| seq(opened) < after);
        match answer {
            Ok(_) if other => {
                screen.take(ENDED_ROW.as_bytes());
                out.send(FeedEvent::Status(FeedStatus::Offline))?;
                shell = Shell::Ended(session);
            }
            Ok(opened) => {
                let replaced = matches!(shell, Shell::Ended(_));
                if replaced {
                    drawn.store(seq(&opened), Ordering::Relaxed);
                    ended.store(false, Ordering::Relaxed);
                    screen.take(NEW_ROW.as_bytes());
                }
                if !reads_on {
                    out.send(FeedEvent::Status(FeedStatus::Live))?;
                }
                let first = matches!(shell, Shell::Unopened);
                shell = Shell::Open(session.clone());
                // The key that asked for a new shell is not typed into it.
                if first {
                    send(host, &session, &id, ask, size, &out)?;
                }
            }
            Err(Refusal::Server { message, .. }) if message.contains(PTY_ENDED) => {
                screen.take(ENDED_ROW.as_bytes());
                out.send(FeedEvent::Status(FeedStatus::Offline))?;
                shell = Shell::Ended(session);
            }
            Err(why) => failed(&out, &why)?,
        }
    };
    done.store(true, Ordering::Relaxed);
    // A closed tab hangs its shell up; an app that only went away leaves it to be found again.
    if let (true, Shell::Open(session)) = (closed, shell) {
        host.ask(&session, PTY_CLOSE, json!({"terminalId": id}))
            .ok();
    }
    Ok(())
}

// ponytail: keys and sizes are sent and not waited on, so one refused is seen only at the next
// attach; wait on each when a lost key matters more than a slow one.
fn send(
    host: &Host,
    session: &ThreadId,
    id: &str,
    ask: Option<SourceCmd>,
    size: (u16, u16),
    out: &FeedTx,
) -> Result<(), Closed> {
    let sent = match ask {
        Some(SourceCmd::Input(bytes)) => {
            let typed = json!({"terminalId": id, "data": encoded(&bytes)});
            host.ask(session, PTY_INPUT, typed).map(drop)
        }
        Some(SourceCmd::Resize { .. }) => {
            let sized = json!({"terminalId": id, "cols": size.0, "rows": size.1});
            host.ask(session, PTY_RESIZE, sized).map(drop)
        }
        _ => Ok(()),
    };
    match sent {
        Ok(()) => Ok(()),
        Err(why) => failed(out, &why),
    }
}

/// Draws one `_yi/pty` frame of the shell `id`: bytes already drawn are skipped, bytes that
/// never came are said in a row, and a shell that ended leaves its `shell` row as `pty` does.
pub(super) fn draw(
    frame: &Value,
    id: &str,
    screen: &Screen,
    (drawn, ended): (&AtomicU64, &AtomicBool),
    out: &FeedTx,
) -> Result<(), Closed> {
    if frame.get("terminalId").and_then(Value::as_str) != Some(id) {
        return Ok(());
    }
    let (Some(seq), Some(data)) = (
        frame.get("seq").and_then(Value::as_u64),
        frame.get("data").and_then(Value::as_str),
    ) else {
        return Ok(());
    };
    let Ok(bytes) = decoded(data) else {
        return Ok(());
    };
    let had = drawn.load(Ordering::Relaxed);
    // What the host says it no longer keeps is the host's gap; any more missing never reached
    // this client, whose listener holds 256 frames and drops the rest.
    let missing = seq.saturating_sub(had);
    let kept_out = frame
        .get("gap")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(missing);
    if kept_out > 0 {
        screen.take(gap_row(kept_out).as_bytes());
    }
    if missing > kept_out {
        screen.take(drop_row(missing.saturating_sub(kept_out)).as_bytes());
    }
    let skip = usize::try_from(had.saturating_sub(seq)).unwrap_or(usize::MAX);
    screen.take(bytes.get(skip..).unwrap_or_default());
    let end = seq.saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
    drawn.store(end.max(had), Ordering::Relaxed);
    if frame.get("ended").and_then(Value::as_bool) == Some(true) {
        ended.store(true, Ordering::Relaxed);
        screen.take(ENDED_ROW.as_bytes());
        let row = Row::new("shell").text("exit", "unknown");
        out.send(FeedEvent::Upsert(row.text("output", screen.text())))?;
        return out.send(FeedEvent::Status(FeedStatus::Offline));
    }
    out.send(FeedEvent::Status(FeedStatus::Live))
}
