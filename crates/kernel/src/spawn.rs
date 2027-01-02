//! The kernel process as it is started: its flags, its environment and the pid it watches.
use std::sync::Arc;

use crate::client::Inner;

const BOOT_EXEC_LINES: &str = "--IPKernelApp.exec_lines=[\"__import__('faulthandler').enable(getattr(__import__('sys').stderr, '_original_stdstream_copy', 2), all_threads=False)\", \"with __import__('contextlib').suppress(OSError): open('/proc/self/oom_score_adj', 'w').write('500')\", \"__import__('rlm.parent').parent.watch()\"]";

/// Incident: ipykernel imports debugpy after IOPub is up, debugpy's `platform.processor()` forks a
/// child that never exits under Rosetta, and `kernel_info` times out; a failed import is debugging off.
pub(crate) fn shadow_debugpy(
    connection_path: &std::path::Path,
    existing: Option<std::ffi::OsString>,
) -> Option<std::ffi::OsString> {
    let dir = connection_path.parent()?;
    let stub = "raise ImportError('yi kernel does not load debugpy')\n";
    std::fs::write(dir.join("debugpy.py"), stub).ok()?;
    let rest = existing
        .iter()
        .flat_map(std::env::split_paths)
        .collect::<Vec<_>>();
    std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(rest)).ok()
}

pub(crate) fn spawn_kernel_process(
    inner: &Arc<Inner>,
    python: &std::path::Path,
    connection_path: &std::path::Path,
) -> Result<tokio::process::Child, String> {
    let mut command = match &inner.wrap {
        Some((program, prefix)) => {
            let mut command = tokio::process::Command::new(program);
            command.args(prefix).arg(python);
            command
        }
        None => tokio::process::Command::new(python),
    };
    command
        .args(["-m", "ipykernel_launcher", "-f"])
        .arg(connection_path)
        // Incident: every cell, Yi's own included, landed in the user's ~/.ipython history.
        .args([
            "--HistoryManager.enabled=False",
            "--InteractiveShell.cache_size=0",
            // Incident: a SIGSEGV left no Python line, as ipykernel drains fd 2; the saved copy
            // gets it. A cell out of memory took the worker down; Linux now ends this one first.
            BOOT_EXEC_LINES,
        ])
        // Invariant: `rlm.parent` watches this pid, and ends the kernel's programs before it;
        // the poller JPY_PARENT_PID starts ends the kernel alone.
        .env("RLM_PARENT_PID", std::process::id().to_string())
        .env_remove("JPY_PARENT_PID")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = &inner.cwd {
        command.current_dir(cwd);
    }
    for variable in yi_types::child_dropped_vars() {
        command.env_remove(variable);
    }
    for (key, value) in &inner.env {
        command.env(key, value);
    }
    let existing = inner
        .env
        .iter()
        .find(|(key, _)| key == "PYTHONPATH")
        .map(|(_, value)| std::ffi::OsString::from(value))
        .or_else(|| std::env::var_os("PYTHONPATH"));
    if let Some(path) = shadow_debugpy(connection_path, existing) {
        command.env("PYTHONPATH", path);
    }
    command
        .spawn()
        .map_err(|error| format!("failed to spawn ipykernel: {error}"))
}
