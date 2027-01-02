use std::sync::Arc;

/// Binds `rlm` and `mcp` in the namespace, or a loud placeholder when the
/// runtime package is missing. [`rlm_bootstrap_code`] appends bundled skills.
pub const RLM_BOOTSTRAP_CODE: &str = r#"
import asyncio
import os as _yi_os

_yi_os.environ["NO_COLOR"] = "1"
_yi_os.environ["PIP_NO_COLOR"] = "1"
_yi_os.environ["PIP_DISABLE_PIP_VERSION_CHECK"] = "1"
get_ipython().colors = "nocolor"

try:
    import nest_asyncio as _yi_nest_asyncio
    _yi_nest_asyncio.apply()
except Exception:
    pass

# Incident: an interrupt queued its cancel on the loop without waking it, so a cell awaiting
# a 30 s sleep outlived the busy window and the kernel was killed with its namespace.
try:
    import signal as _yi_signal
    asyncio.get_event_loop().add_signal_handler(_yi_signal.SIGINT, lambda: None)
except Exception:
    pass

try:
    import rlm
    import rlm.mcp as mcp
    fetch, bash = rlm.fetch, rlm.bash
except Exception as _yi_rlm_error:
    _RLM_IMPORT_ERROR = str(_yi_rlm_error)

    class _YiMissingRlm:
        def __getattr__(self, name):
            if name.startswith("_"):
                raise AttributeError(name)
            raise RuntimeError(
                "yi-runtime is not installed in this IPython kernel. "
                "Remove ~/.yi/kernel-venv-* so yi can rebuild it, or set "
                "YI_KERNEL_PYTHON to a kernel environment with yi-runtime installed. "
                f"Import error: {_RLM_IMPORT_ERROR}"
            )

        def __call__(self, *args, **kwargs):
            return self.run(*args, **kwargs)

    rlm = _YiMissingRlm()

# Imported here so its pre_run_cell hook sees every later cell's source (plan section 8.3).
try:
    import yi
except Exception:
    pass
"#;

const SKILL_WRAPPER_CODE: &str = r#"
import importlib as _yi_importlib
import inspect as _yi_inspect
import sys as _yi_sys
import types as _yi_types

class _YiCallableSkillModule(_yi_types.ModuleType):
    async def __call__(self, *args, **kwargs):
        result = self.run(*args, **kwargs)
        if _yi_inspect.isawaitable(result):
            return await result
        return result

class _YiUnavailableSkill:
    def __init__(self, name, error):
        self.__name__ = name
        self._yi_import_error = error
        self.__doc__ = f"Python skill {name} is unavailable: {error}"

    async def run(self, *args, **kwargs):
        raise RuntimeError(
            f"Python skill {self.__name__} is unavailable in this IPython kernel. "
            f"Import error: {self._yi_import_error}"
        )

    async def __call__(self, *args, **kwargs):
        return await self.run(*args, **kwargs)

    def __repr__(self):
        return f"<unavailable Python skill {self.__name__!r}: {self._yi_import_error}>"

def _yi_wrap_skill_module(module):
    run = getattr(module, "run", None)
    if not callable(run):
        return module
    if isinstance(module, _YiCallableSkillModule):
        return module
    wrapped = _YiCallableSkillModule(module.__name__)
    wrapped.__dict__.update(module.__dict__)
    try:
        wrapped.__signature__ = _yi_inspect.signature(run)
    except Exception:
        pass
    doc = getattr(run, "__doc__", None)
    if doc:
        wrapped.__doc__ = doc
    _yi_sys.modules[module.__name__] = wrapped
    return wrapped

_SKILL_IMPORT_ERRORS = {}

for _yi_skill_name in %IMPORTS%:
    try:
        globals()[_yi_skill_name] = _yi_wrap_skill_module(
            _yi_importlib.import_module(_yi_skill_name)
        )
    except Exception as _yi_skill_error:
        _SKILL_IMPORT_ERRORS[_yi_skill_name] = str(_yi_skill_error)
        globals()[_yi_skill_name] = _YiUnavailableSkill(
            _yi_skill_name,
            str(_yi_skill_error),
        )
"#;

/// The base cell plus a skill-module wrapper per bundled Python skill.
pub fn rlm_bootstrap_code(import_names: &[&str]) -> String {
    if import_names.is_empty() {
        return RLM_BOOTSTRAP_CODE.trim().to_owned();
    }
    let imports = serde_json::to_string(import_names).unwrap_or_else(|_| "[]".to_owned());
    format!(
        "{}\n{}",
        RLM_BOOTSTRAP_CODE.trim(),
        SKILL_WRAPPER_CODE.replace("%IMPORTS%", &imports).trim()
    )
}

const RESTORE_NAMES_SHOWN: usize = 40;
const RESTORE_FAILED_SHOWN: usize = 40;
const NAMES_SHOWN: usize = 40;

/// The post-compaction note; `None` names is a listing that failed, so it claims nothing.
pub fn compaction_notice(names: Option<&[String]>) -> String {
    let detail = match names {
        None => String::new(),
        Some([]) => " You have not defined any names yet.".to_owned(),
        Some(names) => format!(
            " These names are still defined: {}.",
            crate::listed::listed(names, "names", "NAMES_SHOWN", NAMES_SHOWN, "%who")
        ),
    };
    format!(
        "<ipython_state>\nYour IPython kernel persisted through compaction; its remaining variables, imports, and helpers are still available.{detail}\n</ipython_state>"
    )
}

/// Where a revived state comes from: the age of its save, and the end of the kernel before it when
/// nobody asked for that end.
pub(crate) fn provenance(died: Option<&str>, saved_at: Option<std::time::SystemTime>) -> String {
    let age = (saved_at.and_then(|at| at.elapsed().ok())).map_or_else(
        || "at an unknown time".to_owned(),
        |age| {
            let ms = u64::try_from(age.as_millis()).unwrap_or(u64::MAX);
            yi_types::settle_screen::ago(0, ms)
        },
    );
    match died {
        Some(died) => format!(
            "Your IPython kernel is a new one: {died}. Its state was saved {age}; what changed after that save is lost."
        ),
        None => format!("Your IPython kernel state was saved {age}."),
    }
}

/// What a save that failed is told as, by the next cell of the kernel that could not be saved.
pub(crate) fn failed_save_note(why: &str) -> String {
    format!(
        "[This kernel's state is not being saved: {why}. If it ends, what changed since its last save is lost]"
    )
}

fn unsaved_path(save: &std::path::Path) -> std::path::PathBuf {
    save.with_extension("unsaved")
}

/// Left beside the save, since the process that ends a kernel may not be the one that starts the
/// next.
pub(crate) fn leave_unsaved(save: &std::path::Path, why: &str) {
    let _the_age_of_the_save_still_says_it = std::fs::write(unsaved_path(save), why);
}

pub(crate) fn take_unsaved(save: &std::path::Path) -> Option<String> {
    let path = unsaved_path(save);
    let why = std::fs::read_to_string(&path).ok()?;
    let _told_twice_at_worst = std::fs::remove_file(&path);
    Some(format!(
        "[The kernel before this one ended without its last save: {why}. What changed after the save before it is lost]"
    ))
}

pub fn restore_notice_text(restore: &yi_types::kernel::KernelRestoreResult, from: &str) -> String {
    let mut lines = vec!["<ipython_state_restored>".to_owned()];
    lines.extend(Some(from.to_owned()).filter(|from| !from.is_empty()));
    if restore.restored.is_empty() {
        lines.push(
            "That state could not be revived; the kernel is starting fresh, so re-create any variables, imports, or loaded data you need.".to_owned(),
        );
    } else {
        lines.push(format!(
            "These names are available again: {}.",
            crate::listed::listed(
                &restore.restored,
                "restored names",
                "RESTORE_NAMES_SHOWN",
                RESTORE_NAMES_SHOWN,
                "%who"
            )
        ));
    }
    if !restore.failed.is_empty() {
        let names: Vec<String> = restore
            .failed
            .iter()
            .map(|failure| failure.name.clone())
            .collect();
        let next = yi_kernel::snapshot::RESTORE_FAILURES_VAR;
        lines.push(format!(
            "These could not be restored and must be recreated if needed: {}. Why each failed: {next}.",
            crate::listed::listed(
                &names,
                "names not revived",
                "RESTORE_FAILED_SHOWN",
                RESTORE_FAILED_SHOWN,
                next
            )
        ));
    }
    lines.push("</ipython_state_restored>".to_owned());
    lines.join("\n")
}

pub const SURFACE_CODE: &str = r#"
def _yi_surface():
    import inspect
    rows = []
    for name in getattr(rlm, "__all__", []):
        obj = getattr(rlm, name, None)
        if inspect.isclass(obj) or not callable(obj):
            continue
        try:
            sig = inspect.signature(obj)
        except (TypeError, ValueError):
            continue
        empty = inspect.Parameter.empty
        params = [p.replace(annotation=empty) for p in sig.parameters.values()]
        sig = sig.replace(parameters=params, return_annotation=empty)
        rows.append(("await " if inspect.iscoroutinefunction(obj) else "") + f"rlm.{name}{sig}")
    print("\n".join(rows))
_yi_surface()
del _yi_surface
"#;

const OFFERED_BY_RLM: &[&str] = &[
    "run", "send", "request", "wait", "result", "bash", "fetch", "put", "get",
];
const OFFERED_BY_YI: &[&str] = &["Plan", "Todo", "Run", "fork_join"];

pub fn surface_line() -> String {
    format!(
        "rlm: {} · yi: {} · help(rlm.<name>) and help(yi) are exact",
        OFFERED_BY_RLM.join(", "),
        OFFERED_BY_YI.join(", ")
    )
}

pub fn surface_note(table: &str) -> String {
    format!("[rlm, shown once per session; help(rlm.<name>) is exact]\n{table}")
}

pub fn restart_note(lost: Option<&[String]>) -> String {
    match lost {
        None => "[IPython kernel was restarted; in-memory state was lost]".to_owned(),
        Some([]) => {
            "[IPython kernel was restarted; every name it held is defined again]".to_owned()
        }
        Some(names) => format!(
            "[IPython kernel was restarted; {} names lost: {}. Define them again before use]",
            names.len(),
            names.join(", ")
        ),
    }
}

/// Renames a save that `fault`, its blobs with it, and says so: the next boot starts empty and
/// writes its own.
pub(crate) fn set_save_aside(save: &std::path::Path, fault: &str) -> Result<String, String> {
    let named = |n: u32| save.with_extension(format!("unreadable-{n}.dill"));
    let aside = (1..).map(named).find(|path| !path.exists());
    let aside = aside.ok_or("no free name to set the kernel's save aside")?;
    let blobs = yi_kernel::snapshot::blobs_dir_for;
    std::fs::rename(save, &aside).map_err(|error| format!("{}: {error}", save.display()))?;
    let _a_save_with_no_blobs_has_no_folder = std::fs::rename(blobs(save), blobs(&aside));
    Ok(format!(
        "[This session's saved kernel state {fault}, so the kernel started empty. The save was kept at {}]",
        aside.display()
    ))
}

pub type BootFn = dyn Fn(Option<&str>) + Send + Sync;

pub(crate) struct Booting(Option<Arc<BootFn>>, Arc<()>);

impl Booting {
    pub(crate) fn new(report: Option<Arc<BootFn>>) -> Self {
        if let Some(report) = &report {
            report(Some("starting the kernel"));
        }
        Self(report, Arc::new(()))
    }

    /// Invariant: a line after this boot ended (a later restart's) closes the wait it opens.
    pub(crate) fn progress(&self) -> Arc<dyn Fn(&str) + Send + Sync> {
        let report = self.0.clone();
        let booting = Arc::downgrade(&self.1);
        Arc::new(move |message: &str| match &report {
            Some(report) => {
                report(Some(message));
                if booting.strong_count() == 0 {
                    report(None);
                }
            }
            None => eprintln!("{message}"),
        })
    }
}

impl Drop for Booting {
    fn drop(&mut self) {
        if let Some(report) = &self.0 {
            report(None);
        }
    }
}

/// The kernel's python, built before a contained boot names the venv in its profile.
pub(crate) async fn venv_python(
    home: &std::path::Path,
    progress: Arc<dyn Fn(&str) + Send + Sync>,
) -> Result<std::path::PathBuf, String> {
    let options = crate::kernel_doctor::doctor_options(home, Box::new(move |line| progress(line)));
    tokio::task::spawn_blocking(move || yi_kernel::bootstrap::ensure_kernel_python(&options))
        .await
        .map_err(|error| format!("bootstrap task failed: {error}"))?
}

/// Incident: a prewarm run before the store attached booted with no snapshot, so the daemon's
/// first cell disposed it and booted a second kernel.
pub(crate) fn prewarm_on_attach(
    session: &crate::AgentSession,
    service: &Arc<crate::kernel::KernelService>,
) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let mut warm = Some(Arc::clone(service));
    session.on_attach(move |_, _, _, _| {
        if let Some(warm) = warm.take() {
            runtime.spawn(async move { warm.prewarm().await });
        }
    });
}

/// Invariant: under Landlock access(2) still calls a read-only home writable, so IPython never
/// takes its temp fallback and dies making `~/.ipython`; it gets the kernel's own dir.
pub(crate) fn contained_env(
    own: &std::path::Path,
    sandbox: Option<&yi_tools::Sandbox>,
    state: Option<&std::path::Path>,
) -> Vec<(String, String)> {
    let Some(sandbox) = sandbox.filter(|_| cfg!(target_os = "linux")) else {
        return Vec::new();
    };
    let ipython = own.join("ipython").to_string_lossy().into_owned();
    let mut env = vec![("IPYTHONDIR".to_owned(), ipython)];
    env.extend(kernel_tmp(sandbox, state).map(|dir| ("TMPDIR".to_owned(), dir)));
    env
}

/// Invariant: Landlock grants a temp root holding a denied store (a home under it) only as its
/// children, so a kernel there keeps temp files in its session state, which a restart keeps.
fn kernel_tmp(sandbox: &yi_tools::Sandbox, state: Option<&std::path::Path>) -> Option<String> {
    if sandbox.grants_temp() {
        return None;
    }
    let dir = state?.join("tmp");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Dies with the working row stuck on a restart's line: the first boot's close had fired,
    /// and a later start reported through the same progress with nothing to close it.
    #[test]
    fn a_line_after_the_boot_ended_closes_its_own_wait() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let report: Arc<BootFn> = Arc::new(move |step: Option<&str>| {
            sink.lock().expect("sink").push(step.map(str::to_owned));
        });
        let booting = Booting::new(Some(report));
        let progress = booting.progress();
        progress("rebuilding kernel venv");
        drop(booting);
        progress("rebuilding kernel venv");
        let seen = seen.lock().expect("seen").clone();
        assert_eq!(seen.last(), Some(&None), "{seen:?}");
        assert_eq!(
            seen.iter().filter(|step| step.is_none()).count(),
            2,
            "{seen:?}"
        );
    }

    /// `help(rlm)` renders the whole package; the note has to send the model to help on one name.
    #[test]
    fn the_note_points_at_help_on_one_name() -> Result<(), Box<dyn std::error::Error>> {
        let note = surface_note("rlm.bash(command)");
        let line = surface_line();
        for text in [&note, &line] {
            assert!(text.contains("help(rlm.<name>)"), "{text}");
            assert!(
                !text.contains("help(rlm)"),
                "help(rlm) renders the whole package: {text}"
            );
        }
        Ok(())
    }
}
