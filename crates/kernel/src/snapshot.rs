use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use yi_types::kernel::{ExecuteResult, ExecuteStatus, KernelRestoreResult, KernelSnapshotResult};

use crate::client::{AbortFlag, ExecuteError, ExecuteOptions, KernelManager};
use crate::{
    DEFAULT_SNAPSHOT_DEBOUNCE_MS, SNAPSHOT_EXECUTION_TIMEOUT_MS, SNAPSHOT_MAX_OUTPUT_CHARS,
};

pub const DEFAULT_SNAPSHOT_MAX_BYTES: u64 = 256 * 1024 * 1024;
pub const DEFAULT_SNAPSHOT_MAX_VARIABLE_BYTES: u64 = 16 * 1024 * 1024;

// Incident: a listing that spent its whole budget queued behind the snapshot the previous cell
// scheduled reported "no names", and the gate reddened on a tree the change never touched.
const LISTING_ATTEMPTS: u32 = 2;
const KERNEL_STATE_BASENAME: &str = "kernel-state";
// Lowercase deliberately: the env-surface guardrail scans for YI_[A-Z_]+ and
// this marker is a stdout sentinel, not an env var.
const RESULT_MARKER: &str = "__yi_kernel_state__";
pub const RESTORE_FAILURES_VAR: &str = "_yi_restore_failures";

pub fn snapshot_path_in(artifact_dir: &Path) -> PathBuf {
    artifact_dir.join(format!("{KERNEL_STATE_BASENAME}.dill"))
}

/// The blob directory beside a snapshot index; write and restore must derive
/// it from the same path or restore misses every blob.
pub fn blobs_dir_for(snapshot_path: &Path) -> PathBuf {
    snapshot_path.with_extension("blobs")
}

// JSON string escaping is a valid subset of Python string-literal escaping.
fn py_str(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

fn py_path(path: &Path) -> String {
    py_str(&path.to_string_lossy())
}

/// Names the runtime bootstrap binds on every start; a snapshot or a listing of them is noise.
fn always_skip() -> String {
    let fixed = [
        "rlm",
        "mcp",
        "asyncio",
        "fetch",
        "bash",
        "yi",
        "In",
        "Out",
        "get_ipython",
        "exit",
        "quit",
        "open",
    ];
    let skills = crate::bootstrap::PYTHON_SKILLS.map(|(name, _)| name);
    let names: Vec<&str> = fixed.into_iter().chain(skills).collect();
    serde_json::to_string(&names).unwrap_or_else(|_| "[]".to_owned())
}

/// `cells` is `None` for a full pass; otherwise a variable no cell could change, unchanged in
/// (id, type, size) and sharing no id with one that could, keeps its last blob.
pub fn build_snapshot_code(
    out_path: &Path,
    max_bytes: u64,
    max_variable_bytes: u64,
    cells: Option<&[String]>,
) -> String {
    let out = py_path(out_path);
    let marker = py_str(RESULT_MARKER);
    let skip = always_skip();
    let cells = match cells {
        Some(cells) => serde_json::to_string(cells).unwrap_or_else(|_| "None".to_owned()),
        None => "None".to_owned(),
    };
    // All builtins are sourced via the locally-imported _b alias so the helper
    // keeps working even when the user namespace shadows names like list/open.
    let blobs = py_path(&blobs_dir_for(out_path));
    format!(
        r#"def _yi_snapshot_state():
    import builtins as _b, hashlib, io, json, os, sys, types
    try:
        import dill
    except _b.Exception as _err:
        _b.print({marker} + json.dumps({{"error": "dill unavailable: " + _b.str(_err)}}))
        return
    dill.settings["recurse"] = True

    ip = None
    try:
        ip = get_ipython()  # noqa: F821 (injected by IPython)
    except _b.Exception:
        ip = None
    ns = ip.user_ns if ip is not None else _b.globals()
    hidden = _b.set(_b.getattr(ip, "user_ns_hidden", {{}}) or {{}}) if ip is not None else _b.set()
    always_skip = _b.set({skip})
    blobs = {blobs}

    class SnapshotSizeLimitExceeded(_b.Exception):
        pass

    class SnapshotBuffer(io.BytesIO):
        def __init__(self, limit):
            io.BytesIO.__init__(self)
            self.limit = limit

        def write(self, chunk):
            if self.tell() + _b.len(chunk) > self.limit:
                raise SnapshotSizeLimitExceeded()
            return io.BytesIO.write(self, chunk)

    def touched_names(cells, ns, ip):
        if cells is None:
            return None
        import ast
        pure = {{"print", "len", "repr", "str", "int", "float", "bool", "type", "isinstance",
                 "sorted", "sum", "min", "max", "list", "dict", "set", "tuple", "range",
                 "enumerate", "zip", "any", "all", "abs", "round", "id", "hash", "format"}}
        names = _b.set()
        flags = ast.PyCF_ONLY_AST | ast.PyCF_ALLOW_TOP_LEVEL_AWAIT
        for cell in cells:
            try:
                source = ip.transform_cell(cell) if ip is not None else cell
                tree = _b.compile(source, "<cell>", "exec", flags)
            except _b.Exception:
                # Invariant: a cell that does not compile ran nothing, so it changed no name.
                continue
            for node in ast.walk(tree):
                if _b.isinstance(node, ast.Name) and not _b.isinstance(node.ctx, ast.Load):
                    names.add(node.id)
                elif _b.isinstance(node, (ast.Global, ast.Nonlocal)):
                    names.update(node.names)
                elif _b.isinstance(node, (ast.Attribute, ast.Subscript)) and _b.isinstance(node.value, ast.Name):
                    names.add(node.value.id)
                elif _b.isinstance(node, ast.Call):
                    called = node.func
                    if _b.isinstance(called, ast.Name):
                        names.add(called.id)
                        if called.id in pure and called.id not in ns:
                            continue
                    for arg in node.args + [keyword.value for keyword in node.keywords]:
                        arg = arg.value if _b.isinstance(arg, ast.Starred) else arg
                        if _b.isinstance(arg, ast.Name):
                            names.add(arg.id)
        for name in _b.list(names):
            if _b.isinstance(ns.get(name), types.FunctionType):
                names.update(ns[name].__code__.co_names)
        return names

    def memo_of(attr):
        found = _b.getattr(ip, attr, None) if ip is not None else None
        if found is None:
            found = {{}}
            if ip is not None:
                _b.setattr(ip, attr, found)
        return found

    payload = {{}}
    reused = {{}}
    seen_of = {{}}
    skipped = []
    # ponytail: keyed by id, type and getsizeof, which an in-place edit of a list, dict or
    # instance leaves unchanged, so such a variable stays skipped or reused until rebound.
    over_cap = memo_of("_yi_snapshot_over_cap")
    last = memo_of("_yi_snapshot_last")
    for name in [name for name in over_cap if name not in ns]:
        del over_cap[name]
    mentioned = touched_names({cells}, ns, ip)
    touched = _b.set() if mentioned is None else {{_b.id(ns[name]) for name in mentioned if name in ns}}
    total = 0
    for name in _b.list(ns.keys()):
        # Skip internals (dunder/underscore), IPython-injected names, and live
        # handles. A name matching a builtin (e.g. "list") is a user shadow worth
        # keeping — builtins themselves are not enumerated as user_ns keys.
        if name.startswith("_") or name in hidden or name in always_skip:
            continue
        value = ns[name]
        try:
            seen = (_b.id(value), _b.type(value), sys.getsizeof(value))
        except _b.Exception:
            seen = None
        if seen is not None and over_cap.get(name) == seen:
            skipped.append({{"name": name, "reason": "exceeds per-variable snapshot size cap"}})
            continue
        prior = last.get(name)
        if (
            mentioned is not None
            and seen is not None
            and name not in mentioned
            and _b.id(value) not in touched
            and prior is not None
            and prior[0] == seen
            and total + prior[2] <= {max_bytes}
            and os.path.exists(os.path.join(blobs, prior[1] + ".pkl"))
        ):
            reused[name] = prior
            total += prior[2]
            continue
        remaining = {max_bytes} - total
        buffer = SnapshotBuffer(_b.min({max_variable_bytes}, remaining))
        # Modules are pickled by reference and re-imported on restore.
        try:
            dill.dump(value, buffer)
            blob = buffer.getvalue()
            over_cap.pop(name, None)
        except SnapshotSizeLimitExceeded:
            if remaining < {max_variable_bytes}:
                skipped.append({{"name": name, "reason": "exceeds aggregate snapshot size cap"}})
            else:
                skipped.append({{"name": name, "reason": "exceeds per-variable snapshot size cap"}})
                if seen is not None:
                    over_cap[name] = seen
            continue
        except _b.Exception as _err:
            skipped.append({{"name": name, "reason": _b.type(_err).__name__ + ": " + _b.str(_err)[:200]}})
            continue
        payload[name] = blob
        seen_of[name] = seen
        total += _b.len(blob)

    def fresh(path, mode):
        try:
            os.remove(path)
        except _b.FileNotFoundError:
            pass
        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
        return os.fdopen(os.open(path, flags, 0o600), mode)

    os.makedirs(os.path.dirname({out}), exist_ok=True)
    os.makedirs(blobs, exist_ok=True)

    def durable(path, data):
        tmp = path + ".tmp-" + _b.str(os.getpid())
        try:
            with fresh(tmp, "wb") as fh:
                fh.write(data)
                fh.flush()
                os.fsync(fh.fileno())
            os.replace(tmp, path)
        except _b.BaseException:
            try:
                os.remove(tmp)
            except _b.Exception:
                pass
            raise

    def sync_dir(path):
        fd = os.open(path, os.O_RDONLY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)

    # Each variable is a content-named blob written once; the index is the commit point, so a
    # cell that changed one small name rewrites one small file, not the whole namespace.
    index = {{name: prior[1] for name, prior in reused.items()}}
    keep = {{digest + ".pkl" for digest in index.values()}}
    try:
        for name, blob in payload.items():
            digest = hashlib.blake2b(blob, digest_size=16).hexdigest()
            index[name] = digest
            keep.add(digest + ".pkl")
            path = os.path.join(blobs, digest + ".pkl")
            if not os.path.exists(path):
                durable(path, blob)
        sync_dir(blobs)
        # Reserved key: names starting with "_" are skipped above, so it cannot collide with a
        # variable, and one write commits the names and the skips together.
        index["_skips"] = _b.list(skipped)
        durable({out}, dill.dumps(index))
        sync_dir(os.path.dirname({out}))
    except _b.BaseException as _err:
        if not _b.isinstance(_err, _b.Exception):
            raise
        _b.print({marker} + json.dumps({{"error": "write failed: " + _b.str(_err)}}))
        return
    last.clear()
    last.update(reused)
    for name, blob in payload.items():
        if seen_of[name] is not None:
            last[name] = (seen_of[name], index[name], _b.len(blob))
    for entry in os.listdir(blobs):
        if entry not in keep:
            try:
                os.remove(os.path.join(blobs, entry))
            except _b.Exception:
                pass

    saved = _b.sorted(name for name in index if name != "_skips")
    _b.print({marker} + json.dumps({{"saved": saved, "skipped": skipped, "bytes": total}}))


try:
    _yi_snapshot_state()
finally:
    del _yi_snapshot_state"#
    )
}

pub fn build_restore_code(in_path: &Path) -> String {
    let source = py_path(in_path);
    let marker = py_str(RESULT_MARKER);
    let failures = py_str(RESTORE_FAILURES_VAR);
    // Builtins via the local _b alias so a shadowed name in the user namespace
    // (list/open/print/…) can't break the restore path.
    let blobs = py_path(&blobs_dir_for(in_path));
    format!(
        r#"def _yi_restore_state():
    import builtins as _b, json, os
    if not os.path.exists({source}):
        _b.print({marker} + json.dumps({{"restored": [], "failed": []}}))
        return
    try:
        import dill
    except _b.Exception as _err:
        _b.print({marker} + json.dumps({{"restored": [], "failed": [], "error": "dill unavailable: " + _b.str(_err)}}))
        return

    try:
        with _b.open({source}, "rb") as fh:
            payload = dill.load(fh)
    except _b.Exception as _err:
        _b.print({marker} + json.dumps({{"restored": [], "failed": [], "error": "load failed: " + _b.str(_err)}}))
        return
    if not _b.isinstance(payload, _b.dict):
        _b.print({marker} + json.dumps({{"restored": [], "failed": [], "error": "corrupt snapshot: not a dict"}}))
        return

    ip = None
    try:
        ip = get_ipython()  # noqa: F821
    except _b.Exception:
        ip = None
    ns = ip.user_ns if ip is not None else _b.globals()

    restored = []
    failed = []
    blobs = {blobs}
    skipped = payload.pop("_skips", [])
    for name, blob in payload.items():
        try:
            # A digest names a blob beside the index; bytes are the pre-blob single-file form.
            if _b.isinstance(blob, _b.str):
                with _b.open(os.path.join(blobs, blob + ".pkl"), "rb") as fh:
                    blob = fh.read()
            ns[name] = dill.loads(blob)
            restored.append(name)
        except _b.Exception as _err:
            failed.append({{"name": name, "reason": _b.type(_err).__name__ + ": " + _b.str(_err)[:200]}})
    # A skip entry reaches the marker as a normalised pair, so no stored shape can make the
    # model read as "nothing was revived".
    for entry in skipped if _b.isinstance(skipped, _b.list) else []:
        name = entry.get("name") if _b.isinstance(entry, _b.dict) else None
        if _b.isinstance(name, _b.str) and name not in ns:
            reason = entry.get("reason")
            failed.append({{"name": name, "reason": reason if _b.isinstance(reason, _b.str) else ""}})
    ns[{failures}] = failed
    _b.print({marker} + json.dumps({{"restored": _b.sorted(restored), "failed": failed}}))


try:
    _yi_restore_state()
finally:
    del _yi_restore_state"#
    )
}

/// Marker-line list of live user-defined names, filtered like the snapshot.
pub fn build_list_names_code() -> String {
    let marker = py_str(RESULT_MARKER);
    let names = live_names();
    format!(
        r#"def _yi_list_state_names():
    import builtins as _b, json
    _b.print({marker} + json.dumps({{"names": {names}}}))


try:
    _yi_list_state_names()
finally:
    del _yi_list_state_names"#
    )
}

/// The one live-name filter, read by the listing cell and a user cell's own reply. Builtins and
/// the shell come by import, since a cell may rebind `sorted`, `set` or `get_ipython`.
fn live_names() -> String {
    format!(
        r#"(lambda _b: (lambda ip, skip: _b.sorted(n for n in _b.list(ip.user_ns) if not n.startswith("_") and n not in ip.user_ns_hidden and n not in skip))(_b.__import__("IPython").get_ipython(), _b.set({})))(__import__("builtins"))"#,
        always_skip()
    )
}

const NAMES_EXPRESSION: &str = "_yi_names";
/// How long a user cell's names wait on its `execute_reply` after its idle status arrived.
const REPLY_WAIT_MS: u64 = 1_000;

/// The names a user cell's own `execute_reply` carried; [`CellReply::done`] once it arrived.
#[derive(Default)]
pub(crate) struct CellReply {
    request: String,
    names: Option<Vec<String>>,
    done: bool,
}

/// A user cell asks for its names in its own request, so no listing cell follows it; ipykernel
/// evaluates user expressions only when the cell succeeded.
pub(crate) fn user_expressions(internal: bool) -> serde_json::Value {
    if internal {
        return serde_json::json!({});
    }
    let expression = format!("__import__('IPython').display.JSON({})", live_names());
    serde_json::json!({ NAMES_EXPRESSION: expression })
}

impl crate::client::Inner {
    pub(crate) fn expect_reply(&self, request: &str, internal: bool) {
        if !internal {
            self.cell_reply.send_replace(CellReply {
                request: request.to_owned(),
                ..CellReply::default()
            });
        }
    }

    pub(crate) fn take_reply(&self, reply: &yi_types::kernel::JupyterMessage) {
        if reply.header.msg_type != "execute_reply" {
            return;
        }
        let Some(parent) = crate::reduce::parent_msg_id(reply) else {
            return;
        };
        let names = (reply.content.get("user_expressions"))
            .and_then(|found| {
                found
                    .get(NAMES_EXPRESSION)?
                    .get("data")?
                    .get("application/json")
            })
            .and_then(serde_json::Value::as_array)
            .map(|names| {
                (names.iter())
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect()
            });
        self.cell_reply.send_if_modified(|held| {
            let ours = held.request == parent && !held.done;
            if ours {
                held.names = names;
                held.done = true;
            }
            ours
        });
    }
}

fn marker_line(stdout: &str) -> Option<&str> {
    let index = stdout.rfind(RESULT_MARKER)?;
    let rest = stdout.get(index.saturating_add(RESULT_MARKER.len())..)?;
    let line = rest.lines().next()?.trim();
    (!line.is_empty()).then_some(line)
}

fn marker_value(stdout: &str) -> Option<serde_json::Value> {
    let line = marker_line(stdout)?;
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    (value.get("error").is_none()).then_some(value)
}

fn marker_error(stdout: &str) -> String {
    (marker_line(stdout))
        .and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .and_then(|value| value.get("error")?.as_str().map(str::to_owned))
        .unwrap_or_else(|| "its answer could not be read".to_owned())
}

pub fn parse_snapshot_result(stdout: &str, path: &Path) -> Option<KernelSnapshotResult> {
    let mut result: KernelSnapshotResult = serde_json::from_value(marker_value(stdout)?).ok()?;
    result.path = path.to_string_lossy().into_owned();
    Some(result)
}

pub fn parse_restore_result(stdout: &str, path: &Path) -> Option<KernelRestoreResult> {
    let mut result: KernelRestoreResult = serde_json::from_value(marker_value(stdout)?).ok()?;
    result.path = path.to_string_lossy().into_owned();
    Some(result)
}

/// Sorted list of live user-defined names, or None if the marker was
/// absent/invalid.
pub fn parse_list_names(stdout: &str) -> Option<Vec<String>> {
    let value = marker_value(stdout)?;
    let names = value.get("names")?.as_array()?;
    Some(
        names
            .iter()
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect(),
    )
}

/// The cells this many apart get a full pass, which catches a mutation no cell's text named.
const FULL_SNAPSHOT_EVERY: u64 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotState {
    Clean,
    Pending,
    Lossy,
}

/// User cells run against the count the last written checkpoint had seen: a dispose whose
/// checkpoint already holds every cell re-serialized the whole namespace for nothing.
#[derive(Default)]
pub(crate) struct Checkpoints {
    cells: AtomicU64,
    saved: AtomicU64,
    full_at: AtomicU64,
    state: AtomicU8,
    state_lock: std::sync::Mutex<()>,
    /// The last snapshot left a name out (over a cap, or unpicklable).
    lossy: std::sync::atomic::AtomicBool,
    /// Invariant: an incremental pass committed since the last full one, so blobs it reused
    /// may miss a mutation no cell named; the dispose flush owes a full pass.
    partial: std::sync::atomic::AtomicBool,
    sources: std::sync::Mutex<Vec<String>>,
    /// Why saves fail since the last that committed, and whether a cell was told.
    fault: std::sync::Mutex<Option<(String, bool)>>,
}

impl Checkpoints {
    pub(crate) fn behind(&self) -> bool {
        self.saved.load(Ordering::SeqCst) < self.cells.load(Ordering::SeqCst)
    }

    pub(crate) fn flush_owed(&self) -> bool {
        self.behind() || self.partial.load(Ordering::SeqCst)
    }

    fn sources(&self) -> Vec<String> {
        (self.sources.lock()).map_or_else(|_| Vec::new(), |held| held.clone())
    }

    /// The first failed save since one that committed is what somebody has to hear of.
    pub(crate) fn failed(&self, why: &str) {
        if let Ok(mut fault) = self.fault.lock() {
            fault.get_or_insert_with(|| (why.to_owned(), false));
        }
    }

    fn committed(&self) {
        if let Ok(mut fault) = self.fault.lock() {
            *fault = None;
        }
    }

    /// Invariant: a cell's source leaves only once a pass that read it committed; an aborted
    /// debounce pass must leave it for the next one.
    fn forget(&self, read: usize) {
        if let Ok(mut held) = self.sources.lock() {
            let read = read.min(held.len());
            held.drain(..read);
        }
    }

    fn record(&self, code: &str) {
        if let Ok(mut held) = self.sources.lock() {
            held.push(code.to_owned());
        }
    }

    fn snapshot_state(&self) -> SnapshotState {
        match self.state.load(Ordering::SeqCst) {
            1 => SnapshotState::Pending,
            2 => SnapshotState::Lossy,
            _ => SnapshotState::Clean,
        }
    }

    fn record_cell(&self, has_snapshot: bool) {
        let _guard = self
            .state_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.cells.fetch_add(1, Ordering::SeqCst);
        if has_snapshot {
            self.state.store(1, Ordering::SeqCst);
        }
    }

    fn settle(&self, seen: u64, lossy: bool) {
        let _guard = self
            .state_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.lossy.store(lossy, Ordering::SeqCst);
        let state = if self.cells.load(Ordering::SeqCst) > seen {
            1
        } else if lossy {
            2
        } else {
            0
        };
        self.state.store(state, Ordering::SeqCst);
    }
}

impl KernelManager {
    /// Invariant: a kernel whose namespace its snapshot does not hold whole loses names when
    /// disposed, so a worker evicting idle sessions keeps it.
    pub fn unsaved(&self) -> bool {
        let checkpoints = &self.inner.checkpoints;
        self.is_running() && (checkpoints.behind() || checkpoints.lossy.load(Ordering::SeqCst))
    }

    /// Why the kernel's state is not being saved, once for each time the saves begin to fail.
    pub fn take_save_fault(&self) -> Option<String> {
        let mut fault = self.inner.checkpoints.fault.lock().ok()?;
        let (why, told) = fault.as_mut()?;
        (!std::mem::replace(told, true)).then(|| why.clone())
    }

    /// Why the last save failed, told or not; none once one committed.
    pub fn save_fault(&self) -> Option<String> {
        let fault = self.inner.checkpoints.fault.lock().ok()?;
        fault.as_ref().map(|(why, _)| why.clone())
    }

    /// Whether the last written snapshot could hold the whole namespace.
    pub fn checkpoint_state(&self) -> SnapshotState {
        if self.is_running() {
            self.inner.checkpoints.snapshot_state()
        } else {
            SnapshotState::Clean
        }
    }

    /// A cell that ran at all may have bound names, failed or not, so it checkpoints.
    pub(crate) fn after_user_cell(&self, code: &str, result: &Result<ExecuteResult, ExecuteError>) {
        if result.is_err() {
            // Its start took away the save an earlier cell is still owed.
            if self.inner.checkpoints.behind() {
                self.schedule_snapshot();
            }
            return;
        }
        let checkpoints = &self.inner.checkpoints;
        if self.inner.snapshot.is_some() {
            checkpoints.record(code);
        }
        checkpoints.record_cell(self.inner.snapshot.is_some());
        self.schedule_snapshot();
    }

    pub(crate) fn schedule_snapshot(&self) {
        let Some(config) = &self.inner.snapshot else {
            return;
        };
        let debounce = config.debounce_ms.unwrap_or(DEFAULT_SNAPSHOT_DEBOUNCE_MS);
        let inner = Arc::clone(&self.inner);
        let task = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(debounce)).await;
            let manager = KernelManager { inner };
            let _ = manager.capture_snapshot(true).await;
        });
        if let Ok(mut timer) = self.inner.snapshot_timer.lock() {
            if let Some(previous) = timer.take() {
                previous.abort();
            }
            *timer = Some(task);
        }
    }

    /// Persist the namespace now (final flush path). Best-effort: `None` on
    /// any failure, with a diagnostic in the kernel stderr tail.
    pub async fn snapshot_state(&self) -> Option<KernelSnapshotResult> {
        self.capture_snapshot(false).await
    }

    async fn capture_snapshot(&self, bounded: bool) -> Option<KernelSnapshotResult> {
        let config = self.inner.snapshot.clone()?;
        if !self.is_running() {
            return None;
        }
        let checkpoints = &self.inner.checkpoints;
        let seen = checkpoints.cells.load(Ordering::SeqCst);
        let sources = checkpoints.sources();
        let full = !bounded
            || seen.saturating_sub(checkpoints.full_at.load(Ordering::SeqCst))
                >= FULL_SNAPSHOT_EVERY;
        let _span = yi_types::trace::span("kernel.snapshot").arg("full", full);
        if full {
            // Invariant: an attempt, not a commit, moves this; else a full pass that outruns the
            // debounce bound makes every later pass full, and each one times out too.
            checkpoints.full_at.fetch_max(seen, Ordering::SeqCst);
        }
        let code = build_snapshot_code(
            &config.path,
            config.max_bytes.unwrap_or(DEFAULT_SNAPSHOT_MAX_BYTES),
            config
                .max_variable_bytes
                .unwrap_or(DEFAULT_SNAPSHOT_MAX_VARIABLE_BYTES),
            (!full).then_some(sources.as_slice()),
        );
        let result = self
            .execute_internal(&code, bounded.then_some(SNAPSHOT_EXECUTION_TIMEOUT_MS))
            .await;
        let parsed = match result {
            Ok(result) if result.status == ExecuteStatus::Ok => {
                parse_snapshot_result(&result.stdout, &config.path)
                    .ok_or_else(|| marker_error(&result.stdout))
            }
            Ok(result) if result.status == ExecuteStatus::Aborted => Err(format!(
                "it took longer than {} s",
                SNAPSHOT_EXECUTION_TIMEOUT_MS / 1_000
            )),
            Ok(result) => Err(cell_detail(result)),
            Err(error) => Err(error.to_string()),
        };
        match &parsed {
            Ok(_) => checkpoints.committed(),
            Err(why) => {
                self.inner
                    .diagnostic(&format!("state snapshot failed: {why}"));
                checkpoints.failed(why);
            }
        }
        let parsed = parsed.ok();
        let lossy = match &parsed {
            Some(parsed) => {
                checkpoints.forget(sources.len());
                checkpoints.saved.fetch_max(seen, Ordering::SeqCst);
                checkpoints.partial.store(!full, Ordering::SeqCst);
                !parsed.skipped.is_empty()
            }
            None => true,
        };
        checkpoints.settle(seen, lossy);
        parsed
    }

    /// Revive a snapshotted namespace. Call after start() and before the runtime bootstrap,
    /// which refreshes live handles over anything restored. Never fails a boot.
    pub async fn restore_state(&self) -> Option<KernelRestoreResult> {
        let config = self.inner.snapshot.clone()?;
        let _span = yi_types::trace::span("kernel.restore");
        let code = build_restore_code(&config.path);
        match self.execute_internal(&code, None).await {
            Ok(result) if result.status == ExecuteStatus::Ok => {
                parse_restore_result(&result.stdout, &config.path)
            }
            Ok(result) => {
                self.inner
                    .diagnostic(&format!("state restore failed: {}", cell_detail(result)));
                None
            }
            Err(error) => {
                self.inner
                    .diagnostic(&format!("state restore error: {error}"));
                None
            }
        }
    }

    /// Live user-defined top-level names, or None if the kernel isn't
    /// running. Never fails a caller; bounded like a snapshot cell.
    pub async fn list_namespace_names(&self) -> Option<Vec<String>> {
        self.list_namespace_within(LISTING_ATTEMPTS).await
    }

    /// The names the last user cell's reply carried; past a failed cell or a reply that never
    /// came, one listing attempt, since a retry would double the stall the cell's result waits on.
    pub async fn names_after_cell(&self) -> Option<Vec<String>> {
        let mut reply = self.inner.cell_reply.subscribe();
        let wait = std::time::Duration::from_millis(REPLY_WAIT_MS);
        let carried = tokio::time::timeout(wait, reply.wait_for(|held| held.done))
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|held| held.names.clone());
        match carried {
            Some(names) => Some(names),
            None => self.list_namespace_within(1).await,
        }
    }

    async fn list_namespace_within(&self, attempts: u32) -> Option<Vec<String>> {
        if !self.is_running() {
            return None;
        }
        let _span = yi_types::trace::span("kernel.list_names");
        let code = build_list_names_code();
        match run_listing_attempts(attempts, |budget_ms| self.listing_attempt(&code, budget_ms))
            .await
        {
            Ok(names) => Some(names),
            Err(failure) => {
                self.inner.diagnostic(&failure);
                None
            }
        }
    }

    async fn listing_attempt(&self, code: &str, budget_ms: u64) -> Result<Vec<String>, String> {
        match self.execute_internal(code, Some(budget_ms)).await {
            Ok(result) if result.status == ExecuteStatus::Ok => {
                parse_list_names(&result.stdout).ok_or_else(|| "unreadable marker".to_owned())
            }
            Ok(result) => Err(cell_detail(result)),
            Err(error) => Err(error.to_string()),
        }
    }

    async fn execute_internal(
        &self,
        code: &str,
        timeout_ms: Option<u64>,
    ) -> Result<ExecuteResult, ExecuteError> {
        let abort = AbortFlag::default();
        let timer = timeout_ms.map(|timeout| {
            let abort = abort.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(timeout)).await;
                abort.fire();
            })
        });
        let outcome = self
            .execute(
                code,
                ExecuteOptions {
                    abort: Some(abort),
                    max_output_chars: Some(SNAPSHOT_MAX_OUTPUT_CHARS),
                    internal: true,
                    ..ExecuteOptions::default()
                },
            )
            .await;
        if let Some(timer) = timer {
            timer.abort();
        }
        outcome
    }
}

// One deadline over every attempt, each capped at the listing budget: a retry may not
// hand a caller two full budgets plus two graces, and every attempt's cause survives.
async fn run_listing_attempts<F, Fut>(attempts: u32, mut run: F) -> Result<Vec<String>, String>
where
    F: FnMut(u64) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<String>, String>>,
{
    let cap = std::time::Duration::from_millis(crate::KERNEL_STATE_LISTING_TIMEOUT_MS);
    let deadline = tokio::time::Instant::now() + cap * attempts;
    let mut reasons: Vec<String> = Vec::new();
    for attempt in 1..=attempts {
        let remaining = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .min(cap);
        let budget_ms = u64::try_from(remaining.as_millis()).unwrap_or(u64::MAX);
        if budget_ms == 0 {
            push_listing_reason(
                &mut reasons,
                attempt,
                attempts,
                "the attempt budget was spent",
            );
            break;
        }
        match run(budget_ms).await {
            Ok(names) => return Ok(names),
            Err(failure) => push_listing_reason(&mut reasons, attempt, attempts, &failure),
        }
    }
    Err(listing_failure(&reasons))
}

fn listing_failure(reasons: &[String]) -> String {
    format!("namespace listing failed: {}", reasons.join("; "))
}

fn cell_detail(result: ExecuteResult) -> String {
    let detail = result
        .error
        .map(|error| error.evalue)
        .unwrap_or(result.stderr);
    if detail.is_empty() && result.status == ExecuteStatus::Aborted {
        return "timed out waiting on the execution queue".to_owned();
    }
    detail
}

fn push_listing_reason(reasons: &mut Vec<String>, attempt: u32, attempts: u32, detail: &str) {
    reasons.push(format!("attempt {attempt} of {attempts}: {detail}"));
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_state_is_pending_until_settled_and_latched_lossy() {
        let checkpoints = Checkpoints::default();
        assert_eq!(checkpoints.snapshot_state(), SnapshotState::Clean);
        checkpoints.record_cell(true);
        assert_eq!(checkpoints.snapshot_state(), SnapshotState::Pending);
        checkpoints.settle(1, false);
        assert_eq!(checkpoints.snapshot_state(), SnapshotState::Clean);
        checkpoints.record_cell(true);
        checkpoints.settle(2, true);
        assert_eq!(checkpoints.snapshot_state(), SnapshotState::Lossy);
        checkpoints.record_cell(true);
        assert_eq!(checkpoints.snapshot_state(), SnapshotState::Pending);
        checkpoints.settle(2, false);
        assert_eq!(checkpoints.snapshot_state(), SnapshotState::Pending);
    }

    #[test]
    fn marker_line_parses_and_rejects() -> Result<(), String> {
        let path = Path::new("/tmp/kernel-state.dill");
        let ok = format!(
            "noise\n{RESULT_MARKER}{}\n",
            r#"{"saved": ["x"], "skipped": [{"name": "s", "reason": "socket"}], "bytes": 12}"#
        );
        let result =
            parse_snapshot_result(&ok, path).ok_or("valid marker line must parse".to_owned())?;
        assert_eq!(result.saved, vec!["x"]);
        assert_eq!(result.skipped[0].name, "s");
        assert_eq!(result.bytes, 12);
        assert_eq!(result.path, "/tmp/kernel-state.dill");

        assert!(
            parse_snapshot_result("no marker at all", path).is_none(),
            "absent marker must be a soft failure"
        );
        assert!(
            parse_snapshot_result(&format!("{RESULT_MARKER}not-json\n"), path).is_none(),
            "garbage after the marker must be a soft failure"
        );
        assert!(
            parse_snapshot_result(
                &format!("{RESULT_MARKER}{}", r#"{"error": "dill unavailable"}"#),
                path
            )
            .is_none(),
            "a kernel-side error line must not parse as success"
        );

        let restored = format!(
            "{RESULT_MARKER}{}",
            r#"{"restored": ["a", "b"], "failed": []}"#
        );
        let result =
            parse_restore_result(&restored, path).ok_or("restore line must parse".to_owned())?;
        assert_eq!(result.restored, vec!["a", "b"]);
        Ok(())
    }

    #[test]
    fn generated_python_carries_caps_and_paths() {
        let code = build_snapshot_code(
            Path::new("/tmp/out.dill"),
            DEFAULT_SNAPSHOT_MAX_BYTES,
            DEFAULT_SNAPSHOT_MAX_VARIABLE_BYTES,
            None,
        );
        assert!(code.contains("268435456"), "aggregate cap must be inlined");
        assert!(
            code.contains("16777216"),
            "per-variable cap must be inlined"
        );
        assert!(
            code.contains("\"/tmp/out.blobs\""),
            "snapshot must name the blobs dir the shared Rust derivation yields"
        );
        assert!(code.contains("os.replace"), "the write must be atomic");
        let restore = build_restore_code(Path::new("/tmp/out.dill"));
        assert!(
            restore.contains("\"/tmp/out.blobs\""),
            "restore must read the blobs dir the writer derives"
        );
    }

    #[tokio::test]
    async fn every_listing_attempt_reason_reaches_the_diagnostic() -> Result<(), String> {
        let calls = std::sync::atomic::AtomicU32::new(0);
        let outcome = run_listing_attempts(2, |_| async {
            let n = calls.fetch_add(1, Ordering::SeqCst);
            Err(format!("cause {n}"))
        })
        .await;
        let message = outcome.err().ok_or("both attempts failed")?;
        assert_eq!(
            message, "namespace listing failed: attempt 1 of 2: cause 0; attempt 2 of 2: cause 1",
            "the first attempt's cause must survive the second"
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_failed_first_attempt_still_reports_the_second_attempt() -> Result<(), String> {
        let calls = std::sync::atomic::AtomicU32::new(0);
        let outcome = run_listing_attempts(2, |_| async {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                Err("timed out waiting on the execution queue".to_owned())
            } else {
                Ok(vec!["alpha".to_owned()])
            }
        })
        .await;
        assert_eq!(outcome.map_err(|e| e.to_string())?, vec!["alpha"]);
        Ok(())
    }

    #[test]
    fn an_aborted_cell_with_no_detail_names_the_queue_timeout() {
        let aborted = ExecuteResult {
            stdout: String::new(),
            stderr: String::new(),
            result: None,
            result_mime: None,
            attachments: Vec::new(),
            status: ExecuteStatus::Aborted,
            error: None,
            duration_ms: 0,
            displays: Vec::new(),
            notices: Vec::new(),
        };
        assert_eq!(
            cell_detail(aborted.clone()),
            "timed out waiting on the execution queue",
            "an aborted cell with no stderr must not print an empty reason"
        );
        let errored = ExecuteResult {
            status: ExecuteStatus::Error,
            ..aborted
        };
        assert!(
            cell_detail(errored).is_empty(),
            "an errored cell with no detail has no queue timeout to name"
        );
    }
}
