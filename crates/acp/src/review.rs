use std::path::{Path, PathBuf};

use serde_json::Value;
use yi_runtime::AgentSession;
use yi_types::acp_method::AcpWhyAnswer;
use yi_types::history::HistoryRow;

use crate::{INTERNAL_ERROR, INVALID_PARAMS};

pub(crate) fn root(session: &AgentSession, cwd: &Path) -> PathBuf {
    session
        .lane()
        .and_then(|lane| lane.path())
        .unwrap_or_else(|| cwd.to_path_buf())
}

/// `_yi/branch_diff`: the session's branch against its base, and its uncommitted edits if asked.
pub(crate) fn branch_diff(session: &AgentSession, cwd: &Path, params: &Value) -> Value {
    let asked: yi_types::lane::BranchDiffParams = crate::method::parse(params);
    let diff = yi_runtime::environment::branch_diff_of(&root(session, cwd), asked.worktree);
    serde_json::to_value(diff).unwrap_or(Value::Null)
}

impl crate::AcpState {
    /// `_yi/commits`: the session folder's commits since a time, a page at a time, or one's
    /// patch; answered from a blocking task, so git does not hold the worker's other requests.
    pub(crate) fn commits(
        &mut self,
        request: Value,
        params: &Value,
    ) -> Option<Result<Value, (i64, String)>> {
        if let Ok(id) = Self::session_id(params) {
            self.ensure_loaded(&id);
        }
        let root = match self.session(params) {
            Ok((handle, _)) => root(&handle.session, &self.cwd),
            Err(error) => return Some(Err(error)),
        };
        let asked: yi_types::lane::CommitsParams = crate::method::parse(params);
        let sink = std::sync::Arc::clone(&self.sink);
        tokio::spawn(async move {
            let read = move || match asked.commit {
                Some(sha) => yi_runtime::environment::commit_patch(&root, &sha).map(|patch| {
                    yi_types::lane::CommitsResult {
                        patch: Some(patch),
                        ..Default::default()
                    }
                }),
                None => yi_runtime::environment::commits(&root, asked.since, asked.skip),
            };
            let answer = match tokio::task::spawn_blocking(read).await {
                Ok(found) => Ok(serde_json::to_value(found).unwrap_or(Value::Null)),
                Err(error) => Err((INTERNAL_ERROR, format!("the commits task failed: {error}"))),
            };
            crate::respond(&sink, request, answer);
        });
        None
    }
}

/// A call answers at most [`WHY_LINES`]; the lines past it come back as `unasked`, for the client
/// to name. `by` says who wrote a line no commit has yet, or why that is not known.
pub fn why_answers(
    root: &Path,
    path: &str,
    lines: &[u32],
    by: &dyn Fn(u32) -> Result<Option<HistoryRow>, String>,
) -> Value {
    let plans = root.join(yi_runtime::plan::PLANS_DIR);
    let (asked, unasked) = lines.split_at(lines.len().min(WHY_LINES));
    let answers = asked
        .iter()
        .map(
            |&line| match yi_runtime::plan::why::answer(root, &plans, path, line) {
                Ok(found) => AcpWhyAnswer::Found {
                    line,
                    commit: found.commit.get(..12).unwrap_or(&found.commit).to_owned(),
                    subject: found.subject,
                    todo: found.todo,
                    goal: found.goal,
                },
                Err(yi_runtime::plan::why::WhyError::Uncommitted { .. }) => {
                    let (by, note) = match by(line) {
                        Ok(by) => (by.map(Box::new), None),
                        Err(why) => (None, Some(why)),
                    };
                    AcpWhyAnswer::Uncommitted {
                        line,
                        uncommitted: true,
                        by,
                        note,
                    }
                }
                Err(error) => AcpWhyAnswer::Failed {
                    line,
                    error: error.to_string(),
                },
            },
        )
        .collect();
    crate::method::why(path.to_owned(), answers, unasked.to_vec())
}

pub const WHY_LINES: usize = 8;

pub(crate) fn restore_before(
    session: &AgentSession,
    entry_id: &str,
    cwd: &Path,
) -> Result<(yi_runtime::Rewound, String), (i64, String)> {
    yi_runtime::ensure_idle(session).map_err(|error| (INVALID_PARAMS, error))?;
    let store = session.store().ok_or((
        INVALID_PARAMS,
        "no store to read checkpoints from".to_owned(),
    ))?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let mut rewound = None;
    let rewind = || {
        rewound = Some(yi_runtime::rewind_to(session, entry_id)?);
        Ok(())
    };
    match yi_runtime::undo_to(&store, entry_id, &root(session, cwd), &home, rewind) {
        yi_runtime::UndoOutcome::Restored {
            changes, scoped, ..
        } => rewound
            .map(|rewound| (rewound, yi_runtime::describe_undo(&changes, scoped)))
            .ok_or((
                INTERNAL_ERROR,
                "the restore ran without its rewind".to_owned(),
            )),
        yi_runtime::UndoOutcome::NoCheckpoint => Err((
            INVALID_PARAMS,
            "no checkpoint holds the files from before that message".to_owned(),
        )),
        yi_runtime::UndoOutcome::Failed(error) => Err((INTERNAL_ERROR, error)),
    }
}
