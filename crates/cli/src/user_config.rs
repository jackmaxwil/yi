//! The user's `config.json`: loaded strictly once before dispatch, and read again as each
//! session starts.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use yi_types::config::{ConfigMigration, UserConfig};

use crate::{Args, setup, update};

/// Yi has no built-in default model; the user's config carries it, either as
/// `"model"` or as the §5 `"models"` role table.
pub(crate) fn configured_model() -> Option<String> {
    let roles = configured_roles();
    if let Some(primary) = roles.primary {
        return Some(primary);
    }
    config().model.clone()
}

static CONFIG: std::sync::RwLock<Option<Arc<UserConfig>>> = std::sync::RwLock::new(None);
static HOME: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// The one config load, strict, before dispatch — a typo that reads as an unset default
/// is the failure nobody sees. It lives here because no fs or `$HOME` may reach yi-types.
pub(crate) fn load_config() -> Result<(), String> {
    let home = update::absolute_home()?;
    let home = HOME.get_or_init(|| home);
    setup::early();
    yi_runtime::set_catalog_cache_dir(home.join(".yi/catalog"));
    // Invariant: `yi update` probes a release with `--version`, a probe and not a start, so it
    // neither keeps the copy nor runs on it.
    let probe = std::env::args().nth(1).as_deref() == Some("--version");
    let (config, migrations) = match read_at(&yi_runtime::settings::config_path(home)) {
        Ok((loaded, Some(raw))) if !probe => {
            if let Err(error) = yi_runtime::settings::keep_last_good(home, &raw) {
                eprintln!("warning: {error}; the last good copy of the config was not kept");
            }
            loaded
        }
        Ok((loaded, _)) => loaded,
        Err(error) if probe => return Err(error),
        Err(error) => {
            let (loaded, text) = last_good(home, error)?;
            eprintln!("warning: {text}");
            *LAST_GOOD.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
            loaded
        }
    };
    for migration in migrations {
        eprintln!("warning: {migration}");
    }
    if let Some(providers) = yi_runtime::local::providers(config.providers.as_ref(), home) {
        yi_runtime::set_custom_providers(&providers);
    }
    set_config(config)
}

type Loaded = (UserConfig, Vec<ConfigMigration>);

static LAST_GOOD: Mutex<Option<String>> = Mutex::new(None);

/// Invariant: asked as a session opens, before its build reads the file again, so a file fixed
/// since this process started says nothing.
pub(crate) fn last_good_notice() -> Option<String> {
    let mut held = LAST_GOOD.lock().unwrap_or_else(PoisonError::into_inner);
    if held.is_some() && read_config(home()).is_ok() {
        *held = None;
    }
    held.clone()
}

pub(crate) fn health_notices() -> bool {
    let config = config();
    config.health.as_ref().and_then(|health| health.notice) != Some(false)
}

/// A settings file in trouble speaks first; the health line waits for the next session, and a
/// headless run leaves it for one a person sees.
pub(crate) fn start_notice(headless: bool) -> Option<String> {
    last_good_notice().or_else(|| {
        (!headless && health_notices())
            .then(|| yi_runtime::health::take_notice(home()))
            .flatten()
    })
}

/// The copy [`yi_runtime::settings::keep_last_good`] kept, and the line saying it is in use; with
/// no copy that loads, the file's own error, so the key it names still ends the start.
pub(crate) fn last_good(home: &Path, error: String) -> Result<(Loaded, String), String> {
    let shadow = yi_runtime::settings::last_good_path(home);
    let loaded = match read_at(&shadow) {
        Ok((loaded, Some(_))) => loaded,
        Ok((_, None)) => return Err(error),
        Err(bad) => {
            return Err(format!(
                "{error}; the last good copy does not load either: {bad}"
            ));
        }
    };
    let at = (std::fs::metadata(&shadow)
        .and_then(|meta| meta.modified())
        .ok())
    .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
    .and_then(|since| u64::try_from(since.as_millis()).ok())
    .map_or_else(
        || "an unknown time".to_owned(),
        yi_runtime::schedule::local_time,
    );
    let text = format!(
        "{error}; Yi is running on the last good copy, {} from {at}, and leaves the file as it is",
        shadow.display()
    );
    Ok((loaded, text))
}

/// Invariant: `home` is absolute; a relative one reads `<cwd>/.yi/config.json`, §17.1's project layer.
pub(crate) fn read_config(home: &Path) -> Result<Loaded, String> {
    read_at(&yi_runtime::settings::config_path(home)).map(|(loaded, _)| loaded)
}

pub(crate) fn read_at(path: &Path) -> Result<(Loaded, Option<String>), String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Default::default(), None));
        }
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let at = |why: String| format!("{}: {why}", path.display());
    let loaded = yi_types::config::parse(&raw).map_err(|error| at(unquoted(&error.to_string())))?;
    // Invariant: an entry `build_session` would refuse fails the load here, before it is kept.
    let allow = (loaded.0.permissions.as_ref()).and_then(|rules| rules.allow.as_deref());
    for (n, entry) in allow.unwrap_or_default().iter().enumerate() {
        let refused = |_| {
            at(format!(
                "permissions.allow entry {} is not a `TOOL PATTERN` rule",
                n + 1
            ))
        };
        crate::args::allow_rule("permissions.allow", entry).map_err(refused)?;
    }
    Ok((loaded, Some(raw)))
}

/// Invariant: no file value reaches the notice every client gets: a quoted or backticked one
/// becomes `…`, unless a backticked one names a field or a built-in provider.
fn unquoted(error: &str) -> String {
    const NAMED: [&str; 3] = ["unknown field ", "missing field ", "duplicate field "];
    let (mut out, mut open, mut escaped, mut keep) = (String::new(), None, false, false);
    let mut token = String::new();
    for c in error.chars() {
        match open {
            Some('"') if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(quote) if c == quote => {
                open = None;
                if quote == '`' && yi_types::config::is_builtin_provider(&token) {
                    out.pop();
                    out.push_str(&token);
                }
                token.clear();
                out.push(c);
            }
            Some(_) if keep => out.push(c),
            Some(_) => token.push(c),
            None if c == '"' || c == '`' => {
                let named = NAMED.iter().any(|name| out.ends_with(name));
                keep = c == '`' && (named || out.contains("expected"));
                out.push(c);
                if !keep {
                    out.push('…');
                }
                open = Some(c);
            }
            None => out.push(c),
        }
    }
    out
}

/// Invariant: nothing may read the config before this lands it, or the strict
/// load would be a no-op behind a default somebody else already installed.
pub(crate) fn set_config(loaded: UserConfig) -> Result<(), String> {
    let mut slot = CONFIG
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if slot.is_some() {
        return Err("config was already read before it was loaded".to_owned());
    }
    *slot = Some(Arc::new(loaded));
    Ok(())
}

pub(crate) fn config() -> Arc<UserConfig> {
    let read = CONFIG.read().ok().and_then(|slot| slot.clone());
    read.unwrap_or_else(|| {
        let mut slot = CONFIG
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        slot.get_or_insert_with(Arc::default).clone()
    })
}

/// Invariant: a session starts on the file as it is now, since the settings page saves it while
/// the worker that builds the next session runs; a file that no longer loads keeps the last.
pub(crate) fn reload_config() {
    match read_config(home()) {
        Ok((fresh, _)) => {
            *CONFIG
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(fresh));
        }
        Err(error) => eprintln!("warning: {error}; this session keeps the config read before"),
    }
}

pub(crate) fn configured_mode() -> yi_runtime::PermissionMode {
    match configured_mode_name() {
        Some(yi_types::config::ModeName::Ask) => yi_runtime::PermissionMode::Ask,
        Some(yi_types::config::ModeName::Yolo) => yi_runtime::PermissionMode::Yolo,
        Some(yi_types::config::ModeName::Auto) | None => yi_runtime::PermissionMode::Auto,
    }
}

/// Whether the config names a mode at all, so a console run can tell a started mode from the fallback.
pub(crate) fn configured_mode_name() -> Option<yi_types::config::ModeName> {
    config()
        .permissions
        .as_ref()
        .and_then(|permissions| permissions.mode)
}

/// The flags the command line did not pin, read again from the config [`reload_config`] left.
pub(crate) fn refreshed(args: &Args) -> Args {
    let mut args = args.clone();
    if !args.model_pinned {
        args.model = configured_model().unwrap_or_default();
    }
    if !args.thinking_pinned {
        args.thinking = config().thinking;
    }
    if !args.mode_pinned {
        args.mode = configured_mode();
    }
    args
}

/// Invariant: the HOME [`load_config`] checked; `doctor` reports it raw, `plugin` checks it itself.
pub(crate) fn home() -> &'static std::path::Path {
    HOME.get_or_init(|| std::env::var_os("HOME").map(Into::into).unwrap_or_default())
}

pub(crate) fn configured_roles() -> yi_types::config::ModelRoles {
    config().models.clone().unwrap_or_default()
}

/// Incident: a model that never passed `wait` held the turn for a whole `just check`.
/// Off where the run exits once idle (`yi ask`): nothing would hear the job finish.
pub(crate) fn configured_auto_background(exits_idle: bool) -> Option<std::time::Duration> {
    auto_background(
        config()
            .bash
            .as_ref()
            .and_then(|bash| bash.auto_background_ms),
        exits_idle,
    )
}

/// `[unattended, exits_idle]` for an ACP session: `yi acp --headless` builds each as headless
/// `yi ask` does, since nobody answers its questions and its client ends it.
pub(crate) fn acp_session_kind(headless: bool) -> [bool; 2] {
    [headless; 2]
}

fn auto_background(set: Option<u64>, exits_idle: bool) -> Option<std::time::Duration> {
    let millis = set.unwrap_or(if exits_idle { 0 } else { 60_000 });
    (millis > 0).then(|| std::time::Duration::from_millis(millis))
}

#[cfg(test)]
mod tests {
    #[test]
    fn unset_backgrounds_at_60s_unless_the_run_exits_idle_and_zero_opts_out() {
        let at = |set, exits_idle| super::auto_background(set, exits_idle).map(|d| d.as_secs());
        assert_eq!(at(None, false), Some(60));
        assert_eq!(at(None, true), None);
        assert_eq!(at(Some(0), false), None);
        assert_eq!(at(Some(5_000), true), Some(5));
    }

    /// Dies when a headless ACP session moves a long command to the background, which `yi ask` never does.
    #[test]
    fn a_headless_acp_session_never_backgrounds_a_command_and_a_plain_one_does_at_60s() {
        let at = |headless| {
            super::auto_background(None, super::acp_session_kind(headless)[1]).map(|d| d.as_secs())
        };
        assert_eq!((at(true), at(false)), (None, Some(60)));
        assert!(
            super::acp_session_kind(true)[0],
            "a headless ACP session is unattended"
        );
    }
}
