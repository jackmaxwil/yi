use crate::user_config::{config, configured_mode, configured_model};
use crate::{debug, stats};
use yi_types::model::{Effort, UnknownEffort};

#[derive(Clone)]
#[cfg_attr(
    not(feature = "tui"),
    expect(dead_code, reason = "the drive flags feed the TUI only")
)]
pub(crate) struct Args {
    pub(crate) command: String,
    pub(crate) help: bool,
    pub(crate) flags: Vec<String>,
    pub(crate) model: String,
    pub(crate) system: String,
    pub(crate) thinking: Option<Effort>,
    /// `--model` was named on the command line, so it outranks a resumed one.
    pub(crate) model_pinned: bool,
    pub(crate) thinking_pinned: bool,
    pub(crate) json: bool,
    pub(crate) no_deltas: bool,
    pub(crate) no_tools: bool,
    pub(crate) mode: yi_runtime::PermissionMode,
    pub(crate) mode_pinned: bool,
    pub(crate) allow_write: Vec<String>,
    pub(crate) narrowing: Vec<(String, String)>,
    pub(crate) session_dir: Option<String>,
    pub(crate) cwd: Option<String>,
    pub(crate) here: bool,
    pub(crate) fix: bool,
    /// `worker replace --binary`: the built binary the root serves from now on.
    pub(crate) binary: Option<String>,
    /// `worker replace --if-running`: no daemon is a success, not an error.
    pub(crate) if_running: bool,
    pub(crate) socket: Option<String>,
    pub(crate) headless: bool,
    pub(crate) solo: bool,
    pub(crate) keys: Option<String>,
    pub(crate) control: Option<String>,
    pub(crate) frames: Option<String>,
    pub(crate) faux: Option<String>,
    pub(crate) record: Option<String>,
    pub(crate) snap: Option<String>,
    /// `--size COLSxROWS`: the headless screen, 80x24 when absent.
    pub(crate) size: Option<(u16, u16)>,
    /// An eval harness launched this run: `YI_LEVERS` is read, and nothing else (D220).
    pub(crate) eval: bool,
    pub(crate) deadline: Option<u64>,
    pub(crate) resume: Resume,
    pub(crate) schema: Option<String>,
    /// `yi ask --check CMD`, repeatable: probed at startup, then re-prompted until each exits 0;
    /// with no prompt the probe is the whole run.
    pub(crate) check: Vec<String>,
    pub(crate) stats: stats::Query,
    /// `--role` after `yi models recommend`.
    pub(crate) role: Option<String>,
    pub(crate) prompt: String,
}

/// Which session file `yi ask` writes to (§17.1 `--continue` / `--session`).
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Resume {
    Fresh,
    Leaf,
    Named(String),
}

impl Resume {
    fn from_flags(session: Option<String>, continue_leaf: bool) -> Self {
        match (session, continue_leaf) {
            (Some(id), _) => Self::Named(id),
            (None, true) => Self::Leaf,
            (None, false) => Self::Fresh,
        }
    }
}

impl Args {
    pub(crate) fn narrowed<'a>(&'a self, flag: &'a str) -> impl Iterator<Item = &'a str> {
        (self.narrowing.iter())
            .filter(move |(given, _)| given == flag)
            .map(|(_, value)| value.as_str())
    }

    /// Invariant: an absolute path in the person's checkout is walled in a lane's copy too.
    pub(crate) fn wall(
        &self,
        checkout: &std::path::Path,
        work: &std::path::Path,
    ) -> Result<yi_runtime::Wall, crate::Refused> {
        let lane = |given: &str| {
            let inside = std::path::Path::new(given).strip_prefix(checkout).ok();
            let copy = inside
                .filter(|_| work != checkout)
                .map(|inside| work.join(inside));
            std::iter::once(given.to_owned()).chain(copy.map(|copy| copy.display().to_string()))
        };
        let words = [
            ("deny_write", "deny-write"),
            ("deny_read", "deny-read"),
            ("deny_url", "deny-url"),
        ]
        .map(|(key, flag)| {
            let given = self.narrowed(flag);
            let given: Vec<String> = match key {
                "deny_url" => given.map(str::to_owned).collect(),
                _ => given.flat_map(lane).collect(),
            };
            (key.to_owned(), given.into())
        });
        yi_runtime::Wall::from_kwargs(&words.into_iter().collect(), work).map_err(|reason| {
            crate::Refused {
                code: 2,
                reason,
                class: yi_types::telemetry::ErrorClass::RefusalConfig,
            }
        })
    }
}

pub(crate) fn parse_args() -> Result<Args, lexopt::Error> {
    parse_from(std::env::args_os())
}

pub(super) fn parse_from(
    argv: impl IntoIterator<Item = impl Into<std::ffi::OsString>>,
) -> Result<Args, lexopt::Error> {
    use lexopt::prelude::*;
    let mut command = String::new();
    let mut help = false;
    let mut given = Vec::new();
    let mut model = None;
    let mut system = String::new();
    let mut thinking = None;
    let mut json = false;
    let mut no_deltas = false;
    let mut no_tools = false;
    let mut mode = None;
    let (mut allow_write, mut narrowing) = (Vec::new(), Vec::new());
    let (mut session_dir, mut cwd, mut here, mut fix) = (None, None, false, false);
    let (mut binary, mut if_running) = (None, false);
    let mut socket = None;
    let mut headless = false;
    let mut lanes = false;
    let mut solo = false;
    let mut keys = None;
    let mut control = None;
    let mut frames = None;
    let mut faux = None;
    let mut record = None;
    let mut snap = None;
    let mut size = None;
    let mut eval = false;
    let mut deadline = None;
    let mut continue_leaf = false;
    let mut session = None;
    let mut schema = None;
    let mut check = Vec::new();
    let mut stats_flags = stats::Flags::default();
    let mut role = None;
    let mut prompt_parts: Vec<String> = Vec::new();
    let mut parser = lexopt::Parser::from_iter(argv);
    while let Some(argument) = parser.next()? {
        if let Long(name) = argument {
            if crate::commands::find_flag(name).is_none() {
                return Err(argument.unexpected());
            }
            given.push(name.to_owned());
        }
        match argument {
            Long("help") | Short('h') => help = true,
            Long("version") => command = "version".to_owned(),
            Long("model") => model = Some(parser.value()?.string()?),
            Long("system") => system = parser.value()?.string()?,
            Long("thinking") => thinking = Some(parse_effort(&parser.value()?.string()?)?),
            Long("json") => json = true,
            Long("no-deltas") => no_deltas = true,
            Long("no-tools") => no_tools = true,
            Long("yolo") => mode = Some(yi_runtime::PermissionMode::Yolo),
            Long("auto") => mode = Some(yi_runtime::PermissionMode::Auto),
            Long("confirm") => mode = Some(yi_runtime::PermissionMode::Ask),
            Long("allow-write") => allow_write.push(parser.value()?.string()?),
            Long(flag @ ("scope" | "deny-write" | "deny-read" | "deny-url")) => {
                narrowing.push((flag.to_owned(), parser.value()?.string()?))
            }
            Long("session-dir") => session_dir = Some(parser.value()?.string()?),
            Long("cwd") => cwd = Some(parser.value()?.string()?),
            Long("here") => here = true,
            Long("fix") => fix = true,
            Long("binary") => binary = Some(parser.value()?.string()?),
            Long("if-running") => if_running = true,
            Long("socket") => socket = Some(parser.value()?.string()?),
            Long("headless") => headless = true,
            Long("lanes") => lanes = true,
            Long("solo") => solo = true,
            Long("keys") => keys = Some(parser.value()?.string()?),
            Long("control") => control = Some(parser.value()?.string()?),
            Long("frames") => frames = Some(parser.value()?.string()?),
            Long("faux") => faux = Some(parser.value()?.string()?),
            Long("record") => record = Some(parser.value()?.string()?),
            Long("snap") => snap = Some(parser.value()?.string()?),
            Long("size") => size = Some(parse_size(&parser.value()?.string()?)?),
            Long("eval") => eval = true,
            Long("deadline") => deadline = Some(parser.value()?.parse()?),
            Long("continue") => continue_leaf = true,
            Long("session") => session = Some(parser.value()?.string()?),
            Long("schema") => schema = Some(parser.value()?.string()?),
            Long("check") => check.push(parser.value()?.string()?),
            Long("since") if command == "stats" => {
                stats_flags.since = Some(parser.value()?.string()?)
            }
            Long("by") if command == "stats" => stats_flags.by = Some(parser.value()?.string()?),
            Long("top") if command == "stats" => stats_flags.top = Some(parser.value()?.string()?),
            Long("role") if command == "models" => role = Some(parser.value()?.string()?),
            Value(value) => {
                let value = value.string()?;
                if command.is_empty() {
                    command = value;
                } else {
                    prompt_parts.push(value);
                }
            }
            _ => return Err(argument.unexpected()),
        }
    }
    yi_browser::install_from_env(yi_runtime::rollup::now_ms().saturating_mul(1_000));
    yi_types::trace::init(debug::process_label(&command));
    // A drive is a harness: it claims no lane unless the scenario is about lanes.
    // A cassette run is a harness too: a claim would fetch origin (#943).
    let here = here || ((headless || faux.is_some()) && !lanes);
    let args = Args {
        command,
        help,
        flags: given,
        model_pinned: model.is_some(),
        model: model.or_else(configured_model).unwrap_or_default(),
        system,
        thinking_pinned: thinking.is_some(),
        thinking: thinking.or(config().thinking),
        json,
        no_deltas,
        no_tools,
        mode: mode.unwrap_or_else(configured_mode),
        mode_pinned: mode.is_some(),
        allow_write,
        narrowing,
        session_dir,
        cwd,
        here,
        fix,
        binary,
        if_running,
        socket,
        headless,
        solo,
        keys,
        control,
        frames,
        faux,
        record,
        snap,
        size,
        eval,
        deadline,
        resume: Resume::from_flags(session, continue_leaf),
        schema,
        check,
        stats: stats_flags.typed()?,
        role,
        prompt: prompt_parts.join(" "),
    };
    inert_flags(&args)?;
    Ok(args)
}

fn inert_flags(args: &Args) -> Result<(), lexopt::Error> {
    if !args.check.is_empty() && args.command != "ask" {
        return Err(lexopt::Error::Custom(
            "--check is `yi ask --check <command>`".into(),
        ));
    }
    // Drive-only flags are silently inert outside the headless loop, which
    // reads downstream as a capture that produced nothing.
    if !args.headless
        && let Some(flag) = [
            ("--keys", args.keys.is_some()),
            ("--frames", args.frames.is_some()),
            ("--record", args.record.is_some()),
            ("--snap", args.snap.is_some()),
            ("--size", args.size.is_some()),
        ]
        .into_iter()
        .find_map(|(name, present)| present.then_some(name))
    {
        return Err(lexopt::Error::Custom(
            format!("{flag} needs --headless").into(),
        ));
    }
    let not_a_prompt = args.command.is_empty() || crate::commands::find(&args.command).is_some();
    if args.no_deltas && (!args.json || (not_a_prompt && args.command != "ask")) {
        return Err(lexopt::Error::Custom(
            "--no-deltas needs `yi ask --json`".into(),
        ));
    }
    if let Some((flag, _)) = args.narrowing.first()
        && !matches!(args.command.as_str(), "ask" | "acp")
    {
        return Err(lexopt::Error::Custom(
            format!("--{flag} needs `yi ask` or `yi acp`").into(),
        ));
    }
    // The console, headless too, is a client of a daemon that never sees the cassette, and
    // `yi serve` does not hand it to its workers (#943).
    let daemon = matches!(args.command.as_str(), "console" | "serve")
        || (args.command.is_empty() && !args.solo);
    if args.faux.is_some() && daemon {
        return Err(lexopt::Error::Custom(
            "--faux runs in-process only: use `yi tui`, `yi ask`, `yi rpc` or `yi --solo`".into(),
        ));
    }
    if args.no_tools && args.command != "ask" {
        return Err(lexopt::Error::Custom("--no-tools needs `yi ask`".into()));
    }
    Ok(())
}

fn parse_effort(raw: &str) -> Result<Effort, lexopt::Error> {
    raw.parse()
        .map_err(|error: UnknownEffort| lexopt::Error::Custom(Box::new(error)))
}

/// `COLSxROWS` within 20..=1000 by 8..=500: the drive's own floor, and a screen that fits in memory.
fn parse_size(raw: &str) -> Result<(u16, u16), lexopt::Error> {
    raw.split_once('x')
        .and_then(|(cols, rows)| Some((cols.parse().ok()?, rows.parse().ok()?)))
        .filter(|(cols, rows)| (20..=1000).contains(cols) && (8..=500).contains(rows))
        .ok_or_else(|| {
            lexopt::Error::Custom(
                format!("--size wants COLSxROWS within 20..=1000 by 8..=500, not {raw}").into(),
            )
        })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    /// Dies when a lane run walls the person's checkout but not the lane copy the agent edits.
    #[test]
    fn an_absolute_deny_path_in_the_checkout_walls_the_lanes_copy_too() -> Result<(), String> {
        let argv = [
            "yi",
            "ask",
            "--deny-write",
            "/repo/secrets",
            "--deny-read",
            "/elsewhere/k",
        ];
        let args = super::parse_from(argv.into_iter().chain(["go"])).map_err(|e| e.to_string())?;
        let wall = args
            .wall(Path::new("/repo"), Path::new("/lanes/l1"))
            .map_err(|refused| refused.reason)?;
        assert_eq!(
            wall.deny_write,
            [
                PathBuf::from("/repo/secrets"),
                PathBuf::from("/lanes/l1/secrets")
            ]
        );
        assert_eq!(wall.deny_read, [PathBuf::from("/elsewhere/k")]);
        let here = args
            .wall(Path::new("/repo"), Path::new("/repo"))
            .map_err(|r| r.reason)?;
        assert_eq!(here.deny_write, [PathBuf::from("/repo/secrets")]);
        Ok(())
    }
}
