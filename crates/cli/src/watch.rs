use std::path::{Path, PathBuf};

use yi_runtime::schedule::watcher;
use yi_runtime::schedule::{JobStore, schedules_root};
use yi_types::schedule::{Job, JobStatus};

const USAGE: &str =
    "usage: yi watch [list | show <id> | check <id> | cancel <id>] [--json] [--session <id>]";

fn ledger_paths(session_dir: &Path, session_filter: Option<&str>) -> Vec<PathBuf> {
    let root = schedules_root(session_dir);
    if let Some(session_id) = session_filter {
        let path = root.join(session_id).join("scheduled-jobs.json");
        return path.is_file().then_some(path).into_iter().collect();
    }
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("scheduled-jobs.json"))
        .filter(|path| path.is_file())
        .collect();
    paths.sort();
    paths
}

fn all_watchers(session_dir: &Path, session_filter: Option<&str>) -> Vec<(PathBuf, Job)> {
    let mut out = Vec::new();
    for path in ledger_paths(session_dir, session_filter) {
        let store = JobStore::open(path.clone());
        for job in store.snapshot().jobs {
            if job.watcher.is_some() {
                out.push((path.clone(), job));
            }
        }
    }
    out.sort_by_key(|(_, job)| std::cmp::Reverse(job.created_at));
    out
}

/// Active watchers of every session, with the session id each one belongs to.
pub(crate) fn active_watchers(session_dir: &Path) -> Vec<(String, Job)> {
    all_watchers(session_dir, None)
        .into_iter()
        .filter(|(_, job)| job.status == JobStatus::Active)
        .filter_map(|(path, job)| {
            let session = path.parent()?.file_name()?.to_str()?.to_owned();
            Some((session, job))
        })
        .collect()
}

fn print_json(res: serde_json::Result<String>) -> i32 {
    let Err(error) = crate::print_line(res) else {
        return 0;
    };
    eprintln!("error: {error}");
    1
}

pub fn run(args: &crate::Args) -> i32 {
    let session_dir = crate::default_session_dir(args);
    let session_filter = match &args.resume {
        crate::args::Resume::Named(id) => Some(id.as_str()),
        crate::args::Resume::Fresh | crate::args::Resume::Leaf => None,
    };
    let now_ms = yi_runtime::session_store::now_ms();
    let trimmed = args.prompt.trim();
    let (verb, rest) = trimmed
        .split_once(char::is_whitespace)
        .map_or((trimmed, ""), |(head, tail)| (head, tail.trim()));

    match verb {
        "" | "list" => {
            let watchers = all_watchers(&session_dir, session_filter);
            if args.json {
                let jobs: Vec<&Job> = watchers.iter().map(|(_, job)| job).collect();
                return print_json(serde_json::to_string_pretty(&jobs));
            }
            let refs: Vec<&Job> = watchers.iter().map(|(_, job)| job).collect();
            println!("{}", watcher::render_list(&refs, now_ms));
            0
        }
        "show" if !rest.is_empty() => {
            let watchers = all_watchers(&session_dir, session_filter);
            let Some((_, job)) = watchers.iter().find(|(_, job)| job.id == rest) else {
                eprintln!("no watcher with id {rest:?}");
                return 1;
            };
            if args.json {
                return print_json(serde_json::to_string_pretty(job));
            }
            println!("{}", watcher::render_detail(job, now_ms));
            0
        }
        "check" if !rest.is_empty() => {
            let watchers = all_watchers(&session_dir, session_filter);
            let Some((path, job)) = watchers.into_iter().find(|(_, job)| job.id == rest) else {
                eprintln!("no watcher with id {rest:?}");
                return 1;
            };
            let checker = yi_runtime::goal::Checker::default();
            let (wake, updated_job) =
                watcher::check_in(&JobStore::open(path), job, &checker, now_ms);
            if args.json {
                return print_json(serde_json::to_string_pretty(&updated_job));
            }
            if let Some(wake) = wake {
                let reason = updated_job
                    .watcher
                    .as_ref()
                    .and_then(|w| w.trigger_reason.as_deref())
                    .unwrap_or_default();
                println!(
                    "Watcher {} triggered ({}): {reason}",
                    updated_job.id,
                    wake.as_str()
                );
            }
            println!("{}", watcher::render_detail(&updated_job, now_ms));
            0
        }
        "cancel" if !rest.is_empty() => {
            let watchers = all_watchers(&session_dir, session_filter);
            let Some((path, job)) = watchers.into_iter().find(|(_, job)| job.id == rest) else {
                eprintln!("no watcher with id {rest:?}");
                return 1;
            };
            watcher::cancel_in(&JobStore::open(path), &job.id, None, now_ms);
            println!("Cancelled watcher {rest}.");
            0
        }
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}
