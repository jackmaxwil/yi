//! Which rows `session/list` leaves out: a conversation nobody is attached to that holds nothing
//! yet. Hiding is all it does; the file and the stored row stay, and the session opens by id.

use std::collections::HashMap;
use std::io::{BufRead, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;
use yi_runtime::schedule::{jobs_path, schedules_root};
use yi_runtime::session_store::session_directory_name;
use yi_types::acp_method::AcpDaemonSessionList;
use yi_types::checkpoint::{FILE_SAVED_ENTRY_TYPE, MERGED_IN_ENTRY_TYPE};
use yi_types::debug::DEBUG_METHOD;
use yi_types::testing::TESTS_METHOD;

use super::{SessionEntry, Supervisor};

/// Past this a session file or job file is not a blank one, and the row stays listed.
const BLANK_BYTES_MAX: u64 = 64 * 1024;

/// What a session's file was last found to hold, a blank one read as far as its second half
/// says. One that held something stays listed.
enum Log {
    Blank(PathBuf, u64),
    Kept,
}

#[derive(Default)]
pub(crate) struct Seen {
    rows: HashMap<String, Log>,
    /// Every session file at the first list, so that list reads each folder once.
    files: Option<HashMap<String, PathBuf>>,
}

impl Supervisor {
    pub(super) fn send_list(&mut self, client: u64, id: Option<Value>) {
        if let Some(id) = id {
            let list = crate::method::daemon_session_list(self.listed());
            self.send_client(client, super::result_frame(id, list));
        }
    }

    fn listed(&mut self) -> AcpDaemonSessionList {
        let mut list = crate::method::daemon_listed(&self.sessions);
        let dir = &self.options.session_dir;
        list.sessions.retain(|row| {
            !self.sessions.get(&row.session_id).is_some_and(|entry| {
                idle(entry) && self.blank.holds_nothing(dir, &row.session_id, &entry.root)
            })
        });
        list
    }

    /// Invariant: a shell, a cell, a test run or a debugged program writes no session line, so asking
    /// for one keeps the session listed until the daemon restarts.
    pub(super) fn keep_worked(&mut self, method: &str, frame: &Value) {
        let ask = frame.pointer("/params/do").and_then(Value::as_str);
        let works = match method {
            "_yi/pty_open" | "_yi/kernel_execute" | "_yi/host" => true,
            DEBUG_METHOD => matches!(ask, Some("launch" | "attach")),
            TESTS_METHOD => matches!(ask, Some("run" | "debug")),
            _ => false,
        };
        if works && let Some(id) = frame.pointer("/params/sessionId").and_then(Value::as_str) {
            self.blank.rows.insert(id.to_owned(), Log::Kept);
        }
    }
}

fn idle(entry: &SessionEntry) -> bool {
    matches!(entry.last_state.as_deref(), None | Some("idle"))
        && entry.attached.is_empty()
        && entry.turns.is_empty()
        && entry.owed.is_empty()
        && entry.unseen == 0
        && entry.name.is_none()
        && entry.pinned_ms.is_none()
}

impl Seen {
    /// Invariant: every doubt keeps the row, so a read that fails never hides a conversation.
    fn holds_nothing(&mut self, sessions: &Path, id: &str, root: &str) -> bool {
        let files = self.files.get_or_insert_with(|| stored_files(sessions));
        let log = self.rows.entry(id.to_owned()).or_insert_with(|| {
            let found = files.remove(id);
            found
                .or_else(|| log_of(&sessions.join(session_directory_name(root)), id))
                .map_or(Log::Kept, |path| Log::Blank(path, 0))
        });
        let Log::Blank(path, read) = log else {
            return false;
        };
        if !holds_no_chat(path, read).unwrap_or(false) {
            *log = Log::Kept;
            return false;
        }
        no_mail(sessions, id) && no_schedule(sessions, id)
    }
}

fn stored_files(sessions: &Path) -> HashMap<String, PathBuf> {
    let mut found = HashMap::new();
    for project in std::fs::read_dir(sessions).into_iter().flatten().flatten() {
        for file in std::fs::read_dir(project.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = file.file_name();
            let stem = name.to_str().and_then(|name| name.strip_suffix(".jsonl"));
            if let Some((_, id)) = stem.and_then(|stem| stem.split_once('_')) {
                found.insert(id.to_owned(), file.path());
            }
        }
    }
    found
}

fn log_of(project: &Path, id: &str) -> Option<PathBuf> {
    let suffix = format!("_{id}.jsonl");
    std::fs::read_dir(project)
        .ok()?
        .flatten()
        .find(|file| file.file_name().to_string_lossy().ends_with(&suffix))
        .map(|file| file.path())
}

/// Invariant: this runs on the daemon's one loop, so a pipe or a link is never opened and no
/// read is unbounded.
fn small(path: &Path) -> std::io::Result<Vec<u8>> {
    let refused = || std::io::Error::from(ErrorKind::InvalidData);
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(refused());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(BLANK_BYTES_MAX.saturating_add(1))
        .read_to_end(&mut bytes)?;
    let fits = u64::try_from(bytes.len()).is_ok_and(|len| len <= BLANK_BYTES_MAX);
    fits.then_some(bytes).ok_or_else(refused)
}

/// Every message, name, goal and plan is a line after the header; so is a file saved in an
/// editor or main brought in, which leaves the chat empty. The lines before `read` were all of those.
fn holds_no_chat(path: &Path, read: &mut u64) -> std::io::Result<bool> {
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Ok(false);
    }
    let files = [FILE_SAVED_ENTRY_TYPE, MERGED_IN_ENTRY_TYPE];
    let files = files.map(|kind| format!(r#""customType":"{kind}""#));
    let mut file = std::io::BufReader::new(std::fs::File::open(path)?);
    file.seek(SeekFrom::Start(*read))?;
    loop {
        let mut line = Vec::new();
        let mut next = (&mut file).take(BLANK_BYTES_MAX.saturating_add(1));
        let len = u64::try_from(next.read_until(b'\n', &mut line)?).unwrap_or(u64::MAX);
        let said = String::from_utf8_lossy(&line);
        let blank = *read == 0 || files.iter().any(|kind| said.contains(kind));
        match len {
            0 => return Ok(*read > 0),
            1..=BLANK_BYTES_MAX if blank => *read = read.saturating_add(len),
            _ => return Ok(false),
        }
    }
}

fn no_mail(sessions: &Path, id: &str) -> bool {
    let letters = sessions.join(format!("channels/mail-{id}.jsonl"));
    match std::fs::symlink_metadata(letters) {
        Ok(letters) => letters.is_file() && letters.len() == 0,
        Err(error) => error.kind() == ErrorKind::NotFound,
    }
}

/// The job on the session's own mailbox is the one it is born with; any other is the person's.
fn no_schedule(sessions: &Path, id: &str) -> bool {
    let jobs = jobs_path(&schedules_root(sessions), id);
    let bytes = match small(&jobs) {
        Ok(bytes) => bytes,
        Err(error) => return error.kind() == ErrorKind::NotFound,
    };
    let own = yi_runtime::post::mailbox(id);
    serde_json::from_slice::<Value>(&bytes).is_ok_and(|file| {
        file["jobs"].as_array().is_some_and(|jobs| {
            jobs.iter()
                .all(|job| job["channel"]["address"] == own.as_str())
        })
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};
    use yi_runtime::session_store::{
        CreateOptions, JsonlRepo, SessionRepo, SharedSession, lock_session,
    };
    use yi_types::message::{AgentMessage, UserContent};

    use super::{BLANK_BYTES_MAX, FILE_SAVED_ENTRY_TYPE, MERGED_IN_ENTRY_TYPE, TESTS_METHOD};
    use crate::daemon::tests::supervisor_with_rows;
    use crate::daemon::{SessionEntry, Supervisor};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A supervisor over a sessions directory of its own, and one unattached row on a session the
    /// real repo wrote.
    fn blank_row(
        case: &str,
    ) -> Result<(Supervisor, SharedSession, String), Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!("yi-blank-{case}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut repo = JsonlRepo::new(root.clone(), "/repo");
        let session = repo.create(CreateOptions::default())?;
        let id = lock_session(&session).metadata().id.clone();
        let mut supervisor = supervisor_with_rows();
        supervisor.options.session_dir = root;
        supervisor.sessions.clear();
        let row = SessionEntry::new("/repo".to_owned(), None);
        supervisor.sessions.insert(id.clone(), row);
        Ok((supervisor, session, id))
    }

    fn listed(supervisor: &mut Supervisor) -> usize {
        supervisor.listed().sessions.len()
    }

    fn write(supervisor: &Supervisor, path: &str, body: &str) -> std::io::Result<()> {
        let path = supervisor.options.session_dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap_or(Path::new("")))?;
        std::fs::write(path, body)
    }

    /// The job every daemon session is born with, in the shape a real one has on disk.
    fn born(id: &str) -> Value {
        let address = yi_runtime::post::mailbox(id);
        json!({"id": "sub-1", "label": "mail", "channel": {"address": address}})
    }

    fn jobs(id: &str, label: Option<&str>) -> String {
        json!({"jobs": [born(id), {"id": "hb-1", "label": label}]}).to_string()
    }

    /// Dies with the sidebar filling up with windows nobody typed into.
    #[test]
    fn a_blank_unattached_session_is_hidden_and_stays_on_disk() -> TestResult {
        let (mut supervisor, session, id) = blank_row("hidden")?;
        let born = json!({"jobs": [born(&id)]}).to_string();
        write(
            &supervisor,
            &format!("schedules/{id}/scheduled-jobs.json"),
            &born,
        )?;
        assert_eq!(listed(&mut supervisor), 0);
        let saved = json!({"root": "/repo", "path": "日 本.rs", "now": "00"});
        for _ in 0..600 {
            let saved = Some(saved.clone());
            lock_session(&session).append_custom("main", FILE_SAVED_ENTRY_TYPE, saved)?;
        }
        let log = lock_session(&session).file_path().cloned();
        let size = std::fs::metadata(log.ok_or("no file")?)?.len();
        assert!(size > BLANK_BYTES_MAX, "{size}");
        assert_eq!(listed(&mut supervisor), 0, "files saved are no chat");
        lock_session(&session).append_custom("main", FILE_SAVED_ENTRY_TYPE, Some(saved))?;
        assert_eq!(listed(&mut supervisor), 0, "nor is one more");
        let merged = json!({"root": "/repo", "was": "00", "now": "01", "at": 0});
        lock_session(&session).append_custom("main", MERGED_IN_ENTRY_TYPE, Some(merged))?;
        assert_eq!(listed(&mut supervisor), 0, "nor is main brought in");
        assert!(
            supervisor.sessions.contains_key(&id),
            "the row stays routable"
        );
        let mut repo = JsonlRepo::new(supervisor.options.session_dir.clone(), "/repo");
        assert!(repo.open(&id).is_ok(), "nothing is deleted");
        Ok(())
    }

    fn write_jobs(supervisor: &Supervisor, id: &str, body: &str) -> std::io::Result<()> {
        write(
            supervisor,
            &format!("schedules/{id}/scheduled-jobs.json"),
            body,
        )
    }

    fn change(
        case: &str,
        supervisor: &mut Supervisor,
        session: &SharedSession,
        id: &str,
    ) -> TestResult {
        let row = supervisor.sessions.get_mut(id).ok_or("no row")?;
        match case {
            "attached" => {
                row.attached.insert(1);
            }
            "named" => row.name = Some("Notes".to_owned()),
            "pinned" => row.pinned_ms = Some(1),
            "unseen" => row.unseen = 1,
            "asking" => row.last_state = Some("requires_action".to_owned()),
            "message" => {
                let said = AgentMessage::user_input(UserContent::Text("hi".to_owned()), 0);
                lock_session(session).append_message("main", said)?;
            }
            "goal-or-plan-record" => {
                lock_session(session).append_custom("main", "goal", Some(json!({})))?;
            }
            "unread-mail" => write(supervisor, &format!("channels/mail-{id}.jsonl"), "{}\n")?,
            "heartbeat" => write_jobs(supervisor, id, &jobs(id, None))?,
            "schedule" => write_jobs(supervisor, id, &jobs(id, Some("ci")))?,
            "unreadable-jobs" => write_jobs(supervisor, id, "{")?,
            "shell" => {
                let open = json!({"id": 1, "method": "_yi/pty_open", "params": {"sessionId": id}});
                let runtime = tokio::runtime::Builder::new_current_thread().build()?;
                runtime.block_on(supervisor.handle_client_line(1, open));
            }
            "cell" | "host-call" => {
                let method = match case {
                    "cell" => "_yi/kernel_execute",
                    _ => "_yi/host",
                };
                supervisor.keep_worked(method, &json!({"params": {"sessionId": id}}));
            }
            "launch" | "attach" => {
                for ask in ["look", "break", case] {
                    assert_eq!(listed(supervisor), 0, "{ask}: nothing runs yet");
                    let params = json!({"sessionId": id, "do": ask, "pid": 7, "program": "é"});
                    supervisor.keep_worked("_yi/debug", &json!({"params": params}));
                }
            }
            "tests-run" | "tests-debug" => {
                for ask in ["open", case.trim_start_matches("tests-")] {
                    assert_eq!(listed(supervisor), 0, "{ask}: nothing runs yet");
                    let params = json!({"sessionId": id, "do": ask, "what": "all"});
                    supervisor.keep_worked(TESTS_METHOD, &json!({"params": params}));
                }
            }
            "another-job-labelled-mail" => {
                let other = json!({"jobs": [born("someone-else")]}).to_string();
                write_jobs(supervisor, id, &other)?;
            }
            "linked-jobs" => {
                let elsewhere = supervisor.options.session_dir.join("elsewhere.json");
                std::fs::write(&elsewhere, json!({"jobs": [born(id)]}).to_string())?;
                write_jobs(supervisor, id, "")?;
                let jobs = format!("schedules/{id}/scheduled-jobs.json");
                let jobs = supervisor.options.session_dir.join(jobs);
                std::fs::remove_file(&jobs)?;
                std::os::unix::fs::symlink(elsewhere, jobs)?;
            }
            "linked-log" => {
                let log = lock_session(session)
                    .file_path()
                    .cloned()
                    .ok_or("no file")?;
                let elsewhere = supervisor.options.session_dir.join("elsewhere");
                std::fs::rename(&log, &elsewhere)?;
                std::os::unix::fs::symlink(elsewhere, log)?;
            }
            _ => return Err("no such case".into()),
        }
        Ok(())
    }

    /// Dies with a conversation that holds anything at all dropping out of the list.
    #[test]
    fn anything_the_session_holds_keeps_it_listed() -> TestResult {
        let cases = [
            "attached",
            "named",
            "pinned",
            "unseen",
            "asking",
            "message",
            "goal-or-plan-record",
            "unread-mail",
            "heartbeat",
            "schedule",
            "unreadable-jobs",
            "shell",
            "cell",
            "host-call",
            "launch",
            "attach",
            "tests-run",
            "tests-debug",
            "another-job-labelled-mail",
            "linked-jobs",
            "linked-log",
        ];
        for case in cases {
            let (mut supervisor, session, id) = blank_row(case)?;
            assert_eq!(listed(&mut supervisor), 0, "{case}: blank first");
            change(case, &mut supervisor, &session, &id)?;
            assert_eq!(listed(&mut supervisor), 1, "{case}");
        }
        Ok(())
    }

    /// Dies with an unbounded read on the daemon's loop, or a blank session listed for its size.
    #[test]
    fn a_read_is_capped_and_past_the_cap_the_row_stays() -> TestResult {
        let cap = usize::try_from(BLANK_BYTES_MAX)?;
        for (over, rows) in [(0, 0), (1, 1)] {
            for file in ["log", "jobs"] {
                let (mut supervisor, session, id) = blank_row(&format!("cap-{file}-{over}"))?;
                let log = lock_session(&session)
                    .file_path()
                    .cloned()
                    .ok_or("no file")?;
                let (path, body) = match file {
                    "log" => (log.clone(), std::fs::read_to_string(&log)?),
                    _ => {
                        let jobs = format!("schedules/{id}/scheduled-jobs.json");
                        let body = json!({"jobs": [born(&id)]}).to_string();
                        write(&supervisor, &jobs, &body)?;
                        (supervisor.options.session_dir.join(jobs), body)
                    }
                };
                let pad = " ".repeat(cap + over - body.len());
                std::fs::write(path, format!("{pad}{body}"))?;
                assert_eq!(
                    listed(&mut supervisor),
                    rows,
                    "{file} at the cap plus {over}"
                );
            }
        }
        Ok(())
    }
}
