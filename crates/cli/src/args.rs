use crate::user_config::{config, configured_mode, configured_mode_name, configured_model};
use crate::{debug, stats};
use yi_runtime::wall::table::Effect;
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
    /// `--yolo`, `--auto` or `--confirm`: the mode outranks a resumed session's own.
    pub(crate) mode_pinned: bool,
    /// A mode named on the command line or in `permissions.mode`: this run started in it.
    pub(crate) mode_explicit: bool,
    pub(crate) tls_host: Option<String>,
    pub(crate) allow_write: Vec<String>,
    pub(crate) scope: Vec<String>,
    /// `--deny-write`, `--deny-read`, `--deny-url`: the root's launch wall, flag and value.
    pub(crate) deny: Vec<(String, String)>,
    pub(crate) allow: Vec<String>,
    pub(crate) name: Option<String>,
    pub(crate) tokens: Option<u64>,
    /// What a reopen keeps from the session's journal.
    pub(crate) reopen: Reopen,
    pub(crate) session_dir: Option<String>,
    pub(crate) cwd: Option<String>,
    pub(crate) here: bool,
    /// `--isolation worktree`: a lane is claimed whatever `lanes.enabled` says, or the run refused.
    pub(crate) worktree: bool,
    /// `--isolation container:<image>`: a lane whose every command runs in a container of it.
    pub(crate) container: Option<yi_runtime::node::Image>,
    pub(crate) fix: bool,
    /// `worker replace --binary`: the built binary the root serves from now on.
    pub(crate) binary: Option<String>,
    /// `worker replace --if-running`: no daemon is a success, not an error.
    pub(crate) if_running: bool,
    /// `kill --force`: stop the daemon's workers at once, without the settle.
    pub(crate) force: bool,
    /// `kill --turn <session>`: cancel that session's turn alone, keeping it loaded.
    pub(crate) turn: Option<String>,
    /// `worker replace --accept-kernel-loss`: a kernel variable its snapshot cannot hold no
    /// longer holds the server upgrade back, and is lost.
    pub(crate) accept_kernel_loss: bool,
    /// `serve --adopt`: take over the listening socket passed as stdin.
    pub(crate) adopt: bool,
    pub(crate) socket: Option<String>,
    pub(crate) on: Option<String>,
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

impl Args {
    /// The root's launch wall: the flags read as `rlm.run` reads a child's, judged by
    /// [`yi_runtime::Wall::launched`], and mapped across the checkout and the lane it works in.
    pub(crate) fn wall(
        &self,
        checkout: &std::path::Path,
        work: &std::path::Path,
    ) -> Result<yi_runtime::Wall, crate::Refused> {
        let refused = |reason: String| crate::Refused {
            code: 2,
            reason: format!("the launch wall: {reason}"),
            class: yi_types::telemetry::ErrorClass::RefusalConfig,
        };
        let scope = self.repo_scope(checkout);
        if let (Some(image), false) = (&self.container, scope.is_empty()) {
            return Err(refused(format!(
                "--scope {} cannot hold with --isolation {}: a command in the container writes anywhere in its lane, and nothing there reads a scope; drop one",
                scope.join(", "),
                image.tag()
            )));
        }
        if self.deny.is_empty() && self.reopen.deny.is_empty() {
            self.reopen.note.iter().for_each(|note| eprintln!("{note}"));
            return Ok(yi_runtime::Wall::default().journaling(scope));
        }
        for (flag, value) in &self.deny {
            let key = flag.replace('-', "_");
            if !matches!(key.as_str(), "deny_write" | "deny_read" | "deny_url") {
                return Err(refused(format!(
                    "--{flag} is none of --deny-write, --deny-read, --deny-url"
                )));
            }
            if key != "deny_url" && value.contains(',') && !checkout.join(value).exists() {
                return Err(refused(format!(
                    "--{flag} {value}: no such path, and a comma does not separate entries; \
                     repeat --{flag} once per entry"
                )));
            }
        }
        let wall = yi_runtime::Wall::from_kwargs(&self.deny_words(), checkout).map_err(refused)?;
        // Invariant: copies line up by their place in the repository, never by the working
        // folder, and each copy is judged, since a lane's index holds its own bytes.
        let roots = [top(checkout), top(work)];
        let wall = wall.launched_across(&roots);
        let wall = wall.map_err(|why| refused(why.to_string()))?;
        if let Some(image) = &self.container {
            let (shown, effect) = (format!("--isolation {}", image.tag()), Effect::Container);
            let lift = "Nothing in a container enforces a deny word: drop the --deny flags or the container.";
            wall.table
                .effect(effect, &shown, &wall, lift)
                .map_err(refused)?;
        }
        self.reopen.note.iter().for_each(|note| eprintln!("{note}"));
        Ok(wall.journaling(scope))
    }

    /// The scope relative to the repository's top: as a reopen keeps it, else as typed in
    /// `checkout`, which may be a folder inside the repository.
    pub(crate) fn repo_scope(&self, checkout: &std::path::Path) -> Vec<String> {
        // Incident: `place` asks git twice, which every unscoped `yi ask` paid at startup.
        if let Some(held) = &self.reopen.scope {
            return held.clone();
        }
        let place = if self.scope.is_empty() {
            String::new()
        } else {
            place(checkout)
        };
        let typed = self.scope.iter().map(|glob| {
            let glob = glob.trim_start_matches("./");
            match place.is_empty() {
                true => glob.to_owned(),
                false => format!("{place}/{glob}"),
            }
        });
        typed.collect()
    }

    /// Grants the scope to the broker of a session working in `work`, each glob relative to
    /// `work`; a glob outside it is refused by name.
    pub(crate) fn grant_scope(
        &self,
        broker: &yi_runtime::PermissionBroker,
        checkout: &std::path::Path,
        work: &std::path::Path,
    ) -> Result<(), crate::Refused> {
        let refused = |reason: String| crate::Refused {
            code: 2,
            reason: format!("scope: {reason}"),
            class: yi_types::telemetry::ErrorClass::RefusalConfig,
        };
        self.scope_typed()?;
        let scope = self.repo_scope(checkout);
        let place = if scope.is_empty() {
            String::new()
        } else {
            place(work)
        };
        for glob in scope {
            let stem = glob.strip_suffix("/**").unwrap_or(&glob);
            let covers = glob == "**" || place == stem || place.starts_with(&format!("{stem}/"));
            let under = match place.is_empty() {
                true => Some(glob.as_str()),
                false if covers => Some("**"),
                false => glob.strip_prefix(&format!("{place}/")),
            };
            let under = under.ok_or_else(|| {
                format!("{glob} lies outside {place}, the folder this run works in; open it from the repository's top")
            });
            broker
                .grant_scope(under.map_err(refused)?)
                .map_err(refused)?;
        }
        Ok(())
    }

    pub(crate) fn scope_typed(&self) -> Result<(), crate::Refused> {
        // Incident: from a folder, `/abs/**` was re-based to `sub//abs/**` and journaled.
        let climbs = |glob: &&String| glob.split(['/', ',', '{', '}']).any(|part| part == "..");
        match (self.scope.iter()).find(|glob| glob.starts_with('/') || climbs(glob)) {
            Some(glob) => Err(crate::Refused {
                code: 2,
                reason: format!(
                    "scope: {glob:?} is not relative to the working directory, or climbs out of it with `..`"
                ),
                class: yi_types::telemetry::ErrorClass::RefusalConfig,
            }),
            None => Ok(()),
        }
    }

    pub(crate) fn admit(
        &self,
        words: Option<&yi_types::acp_method::AcpLaunchWords>,
    ) -> Result<yi_acp::Admitted, String> {
        let configured = (config().permissions.as_ref()).and_then(|p| p.allow.clone());
        let args = match words {
            Some(words) => self.with_words(words).map_err(|refused| refused.reason)?,
            None => self.clone(),
        };
        let cwd = crate::effective_cwd(&args);
        let said = |refused: crate::Refused| refused.reason;
        let wall = args.wall(&cwd, &cwd).map_err(said)?;
        // The process's own flags were judged at its launch; a scope of its own refuses at the build.
        if words.is_some() {
            (args.allow_rules(&configured.unwrap_or_default())).map_err(said)?;
            args.launch_name().map_err(said)?;
            args.scope_typed().map_err(said)?;
        }
        // A launcher's own `--deadline` is that launch's, never journaled; a session's words are,
        // and a word and the flag beside it hold as the smaller.
        let deadline_ms = (words.and_then(|words| words.deadline_s))
            .map(|secs| now_ms().saturating_add(secs.saturating_mul(1000)))
            .map(|at| self.reopen.deadline_at.map_or(at, |given| given.min(at)));
        let word = words.and_then(|words| words.tokens.map(|tokens| tokens.0));
        let tokens =
            (word.into_iter().chain(args.tokens).min()).map(yi_types::plan::doc::TokenBudget);
        let limits = (tokens.is_some() || deadline_ms.is_some()).then(|| {
            yi_types::permission::LaunchLimitsRecord {
                tokens,
                deadline_ms,
                extra: std::collections::BTreeMap::new(),
            }
        });
        let wall = yi_runtime::wall::launch_record_now(&wall);
        Ok(yi_acp::Admitted { wall, limits })
    }

    /// This `yi acp` process as its sessions' builds read it: served or not, when it started,
    /// and its `--deadline` as one instant, so a rebuild in it keeps the clock.
    pub(crate) fn acp_launch(&self) -> Self {
        let mut args = self.clone();
        let now = now_ms();
        args.reopen.served = yi_acp::daemon::served_worker();
        args.reopen.started = Some(now);
        args.reopen.deadline_at =
            (self.deadline).map(|secs| now.saturating_add(secs.saturating_mul(1000)));
        args
    }

    /// One daemon session's launch words over the worker's own flags, each as its flag reads.
    pub(crate) fn with_words(
        &self,
        words: &yi_types::acp_method::AcpLaunchWords,
    ) -> Result<Self, crate::Refused> {
        let refused = |reason: String| crate::Refused {
            code: 2,
            reason,
            class: yi_types::telemetry::ErrorClass::RefusalConfig,
        };
        let mut args = self.clone();
        // Invariant: words only narrow, so their scope must nest inside the process's own.
        args.scope = yi_runtime::wall::kept_scope(&self.scope, &words.scope).map_err(|_| {
            let (held, given) = (self.scope.join(", "), words.scope.join(", "));
            refused(format!("scope: {given} is not inside this worker's own --scope {held}; a session's words only narrow it"))
        })?;
        let walls = [
            ("deny-write", &words.deny_write),
            ("deny-read", &words.deny_read),
            ("deny-url", &words.deny_url),
        ];
        for (flag, values) in walls {
            (args.deny).extend(values.iter().map(|value| (flag.to_owned(), value.clone())));
        }
        args.allow.extend(words.allow.iter().cloned());
        args.name = words.name.clone().or(args.name);
        // The limits are journaled at `session/new` and every build reads them from there.
        if let Some(tokens) = words.tokens {
            parse_tokens(&tokens.0.to_string()).map_err(|e| refused(e.to_string()))?;
        }
        if words.deadline_s == Some(0) {
            return Err(refused(
                "deadline_s takes a number of seconds, 1 or more".to_owned(),
            ));
        }
        if let Some(system) = &words.system {
            args.system = system.clone();
        }
        if words.here || words.isolation.is_some() {
            let placed = where_to_work(words.isolation.clone(), words.here, false, false);
            let (here, worktree, image) = placed.map_err(|e| refused(e.to_string()))?;
            if let Some(image) = image {
                return Err(refused(format!(
                    "isolation {}: a daemon session takes no container; open a private session for it",
                    image.tag()
                )));
            }
            (args.here, args.worktree) = (here, worktree);
        }
        Ok(args)
    }

    /// Invariant: `yi ask` and `yi acp` reopen session `id` with the narrowing it journaled: its
    /// deny entries join the flags, judged again by [`Args::wall`], and its scope only narrows.
    pub(crate) fn kept(&self, id: Option<&str>) -> Result<Self, crate::Refused> {
        use yi_runtime::session_store::{SessionRepo, lock_session};
        use yi_runtime::wall::{flags, kept_scope, launch_record, unheld};
        let mut args = self.clone();
        if let Some(at) = self.reopen.deadline_at {
            args.deadline = Some(at.saturating_sub(now_ms()).div_ceil(1000));
        }
        let Some(Ok(store)) = id.map(|id| crate::session_repo(self).open(id)) else {
            return Ok(args);
        };
        let refused = |why: String| crate::Refused {
            code: 2,
            reason: format!("the launch wall: {why}"),
            class: yi_types::telemetry::ErrorClass::RefusalConfig,
        };
        let limited = keep_limits(&mut args, lock_session(&store).entries());
        limited.map_err(|why| crate::Refused {
            reason: format!("the launch limits: {why}"),
            ..refused(String::new())
        })?;
        let Some(record) = launch_record(lock_session(&store).entries()).map_err(refused)? else {
            return Ok(args);
        };
        if let Some(image) = &record.container {
            // Incident: a record edited to `--privileged` reached docker's flags on a reopen.
            let file = lock_session(&store)
                .file_path()
                .cloned()
                .unwrap_or_default();
            let image = yi_runtime::node::Image::from_record(image).map_err(|why| {
                format!("session file {} holds a container that is not an image ({why}), so it is refused rather than given to docker", file.display())
            });
            args.keep_container(image.map_err(refused)?)
                .map_err(refused)?;
        }
        let cwd = crate::effective_cwd(self);
        let mut given = yi_runtime::Wall::from_kwargs(&self.deny_words(), &cwd).unwrap_or_default();
        given.image.clone_from(&self.container);
        let typed = self.repo_scope(&cwd);
        let unheld = unheld(&record, &given.across(&[top(&cwd)]), &typed);
        args.reopen.scope = Some(kept_scope(&record.scope, &typed).map_err(refused)?);
        args.reopen.note = (!unheld.is_empty()).then(|| {
            let kept = flags(&unheld);
            format!(
                "note: this reopen keeps the session's narrowing its words did not name: {kept}"
            )
        });
        let walls =
            (unheld.into_iter()).filter(|(flag, _)| !matches!(*flag, "scope" | "isolation"));
        args.reopen.deny = walls
            .map(|(flag, value)| (flag.to_owned(), value))
            .collect();
        Ok(args)
    }

    /// Invariant: a session journaled in a container reopens in a container of that image; a
    /// reopen naming another place is refused, since the place is part of what was launched.
    fn keep_container(&mut self, image: yi_runtime::node::Image) -> Result<(), String> {
        let asked = match (
            &self.container,
            self.flags.iter().any(|flag| flag == "here"),
        ) {
            (Some(given), _) if *given == image => return Ok(()),
            (Some(other), _) => format!("--isolation {}", other.tag()),
            (None, true) => "--here".to_owned(),
            (None, false) if self.worktree => "--isolation worktree".to_owned(),
            (None, false) if self.flags.iter().any(|flag| flag == "isolation") => {
                "--isolation none".to_owned()
            }
            (None, false) => {
                (self.container, self.worktree, self.here) = (Some(image), true, false);
                return Ok(());
            }
        };
        Err(format!(
            "this session runs in --isolation {tag}, and this reopen asks for {asked}; a session keeps its place for its life: reopen it with --isolation {tag} or with no place",
            tag = image.tag()
        ))
    }

    /// The deny flags as `rlm.run`'s keyword map, unjudged.
    pub(crate) fn deny_words(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut words = serde_json::Map::new();
        for (flag, value) in self.deny.iter().chain(&self.reopen.deny) {
            let list =
                (words.entry(flag.replace('-', "_"))).or_insert_with(|| serde_json::json!([]));
            if let Some(list) = list.as_array_mut() {
                list.push(value.clone().into());
            }
        }
        words
    }
}

impl Args {
    pub(crate) fn allow_rules(
        &self,
        configured: &[String],
    ) -> Result<Vec<yi_runtime::ConfigRule>, crate::Refused> {
        (configured
            .iter()
            .map(|entry| allow_rule("permissions.allow", entry)))
        .chain(self.allow.iter().map(|entry| allow_rule("--allow", entry)))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|reason| crate::Refused {
            code: 2,
            reason,
            class: yi_types::telemetry::ErrorClass::RefusalConfig,
        })
    }

    /// Incident: a second session given a stored session's name made the name find neither.
    pub(crate) fn name_free(&self) -> Result<Option<String>, crate::Refused> {
        use yi_runtime::session_store::SessionRepo;
        let name = self.launch_name()?;
        let listed = name
            .as_ref()
            .map(|_| crate::session_repo(self).list().unwrap_or_default());
        let held =
            (listed.into_iter().flatten()).find(|row| row.name.is_some() && row.name == name);
        match held {
            Some(row) => Err(crate::Refused {
                code: 2,
                reason: format!(
                    "--name {:?} is already session {}'s; reopen it by that name, or give another",
                    row.name.unwrap_or_default(),
                    row.id
                ),
                class: yi_types::telemetry::ErrorClass::RefusalConfig,
            }),
            None => Ok(name),
        }
    }

    pub(crate) fn launch_name(&self) -> Result<Option<String>, crate::Refused> {
        (self.name.as_deref())
            .map(yi_runtime::title::launch_name)
            .transpose()
            .map_err(|reason| crate::Refused {
                code: 2,
                reason,
                class: yi_types::telemetry::ErrorClass::RefusalConfig,
            })
    }
}

/// Invariant: a build runs under the session's newest limits record, counted from it, unless a
/// launcher's own `--tokens` outranks a record of an earlier launch: then it counts this launch's.
fn keep_limits<'a>(
    args: &mut Args,
    entries: impl IntoIterator<Item = &'a yi_types::entry::Entry>,
) -> Result<(), String> {
    use yi_types::entry::{CustomRecord, Entry};
    use yi_types::message::AgentMessage;
    use yi_types::permission::LaunchLimitsRecord;
    let started = args.reopen.started;
    let own = |at: u64| started.is_some_and(|started| at >= started);
    let raised = args.tokens.filter(|_| !args.reopen.served);
    let (mut held, mut ours, mut spent, mut launched) = (None, false, 0u64, 0u64);
    for entry in entries {
        match entry {
            Entry::Custom {
                id,
                custom_type,
                data,
                timestamp,
                ..
            } if custom_type == LaunchLimitsRecord::TYPE => {
                let read =
                    serde_json::from_value::<LaunchLimitsRecord>(data.clone().unwrap_or_default());
                let record = read.map_err(|why| {
                    format!("this session holds a limits record that does not read (entry {id}: {why}), so it is refused rather than reopened without it")
                })?;
                if let Some(field) = record.extra.keys().next() {
                    return Err(format!(
                        "this session holds a limits record with a field this build does not know (`{field}`, entry {id}), so it is refused rather than reopened without it"
                    ));
                }
                if let Some(tokens) = record.tokens {
                    (held, ours, spent) = (Some(tokens.0), own(*timestamp), 0);
                }
                if let Some(at) =
                    (record.deadline_ms).filter(|_| args.reopen.served || own(*timestamp))
                {
                    let left = at.saturating_sub(now_ms()).div_ceil(1000);
                    args.deadline = Some(args.deadline.map_or(left, |given| given.min(left)));
                }
            }
            Entry::Message {
                message: AgentMessage::Assistant { usage, .. },
                timestamp,
                ..
            } => {
                spent = spent.saturating_add(usage.fresh());
                if own(*timestamp) {
                    launched = launched.saturating_add(usage.fresh());
                }
            }
            _ => {}
        }
    }
    (args.tokens, args.reopen.spent) = match (raised, held) {
        (Some(raised), _) if !ours => (Some(raised), launched),
        (_, Some(held)) => (Some(held), spent),
        (given, None) => (given, 0),
    };
    Ok(())
}

use yi_runtime::session_store::now_ms;

fn top(dir: &std::path::Path) -> std::path::PathBuf {
    yi_runtime::lane::tree::top(dir)
}

/// Where `dir` sits inside its repository, `/`-separated; empty at the top or outside one.
fn place(dir: &std::path::Path) -> String {
    let real = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let top = std::fs::canonicalize(top(dir)).unwrap_or_else(|_| top(dir));
    let inside = real.strip_prefix(&top).map(std::path::Path::to_path_buf);
    inside.unwrap_or_default().to_string_lossy().into_owned()
}

/// What a reopen keeps from the session's journal, and the launch it reopens in.
pub(crate) fn allow_rule(source: &str, entry: &str) -> Result<yi_runtime::ConfigRule, String> {
    let (tool, pattern) = (entry.split_once(' '))
        .ok_or_else(|| format!("{source}: {entry:?} is not `TOOL PATTERN`"))?;
    // Invariant: a config file keeps what it always accepted; the flag takes no blank edge.
    let blank = |part: &str| part.is_empty() || part.trim() != part;
    if source == "--allow" && (blank(tool) || blank(pattern)) {
        let said = "has a blank tool or pattern, or spaces around one, so it would match nothing";
        return Err(format!("{source}: {entry:?} {said}"));
    }
    yi_runtime::ConfigRule::new(tool, pattern, yi_runtime::ConfigRuleAction::Allow)
        .map_err(|reason| format!("{source}: {reason}"))
}

#[derive(Clone, Default)]
pub(crate) struct Reopen {
    /// Deny entries, one entry each, never read as a comma list.
    pub(crate) deny: Vec<(String, String)>,
    /// What the reopen kept that its words did not name, said once the wall is judged.
    pub(crate) note: Option<String>,
    /// The scope, relative to the repository's top as the journal holds it.
    pub(crate) scope: Option<Vec<String>>,
    /// The fresh tokens the stored replies spent under the journaled token limit.
    pub(crate) spent: u64,
    /// `--deadline` as the Unix millisecond this launch's clock runs out, so a rebuild in it
    /// keeps the clock; set once by `yi acp`.
    pub(crate) deadline_at: Option<u64>,
    /// A worker `yi serve` started: a session's journaled deadline holds in every rebuild, since
    /// no client asked for one; a launcher's reopen sets its own.
    pub(crate) served: bool,
    /// Unix milliseconds this `yi acp` started: a record or reply written since is this launch's.
    pub(crate) started: Option<u64>,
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

pub(crate) fn parse_args() -> Result<Args, lexopt::Error> {
    parse_from(std::env::args_os())
}

fn debug_flag(flag: String, value: String) -> [String; 2] {
    [format!("--{flag}"), value]
}

fn stats_flag(flag: String, value: String, flags: &mut stats::Flags) {
    match flag.as_str() {
        "by" => flags.by = Some(value),
        "top" => flags.top = Some(value),
        _ => flags.since = Some(value),
    }
}

fn prompt_value(command: &mut String, prompt_parts: &mut Vec<String>, value: String) {
    if command.is_empty() {
        *command = value;
    } else {
        prompt_parts.push(value);
    }
}

pub(super) fn parse_from(
    argv: impl IntoIterator<Item = impl Into<std::ffi::OsString>>,
) -> Result<Args, lexopt::Error> {
    use lexopt::prelude::*;
    let (mut command, mut help, mut here, mut given) = (String::new(), false, false, Vec::new());
    let (mut model, mut system, mut thinking, mut mode) = (None, String::new(), None, None);
    let (mut json, mut no_deltas, mut no_tools, mut tls_host) = (false, false, false, None);
    let (mut allow_write, mut scope, mut deny) = (Vec::new(), Vec::new(), Vec::new());
    let (mut allow, mut name, mut tokens, mut check) = (Vec::new(), None, None, Vec::new());
    let (mut session_dir, mut cwd, mut fix, mut force) = (None, None, false, false);
    let (mut binary, mut if_running, mut isolation, mut socket) = (None, false, None, None);
    let (mut headless, mut lanes, mut solo, mut adopt) = (false, false, false, false);
    let (mut keys, mut control, mut frames, mut faux) = (None, None, None, None);
    let (mut record, mut snap, mut size, mut session) = (None, None, None, None);
    let (mut eval, mut deadline, mut loss, mut continue_leaf) = (false, None, false, false);
    let (mut role, mut on, mut schema, mut turn) = (None, None, None, None);
    let mut stats_flags = stats::Flags::default();
    let mut prompt_parts: Vec<String> = Vec::new();
    let mut parser = lexopt::Parser::from_iter(argv);
    while let Some(argument) = parser.next()? {
        if let Long(name) = argument {
            // Invariant: --adopt and --carry are internal, a retiring server's to its successor. Each
            // build takes --carry without reading it: one that cannot restore unread input refuses it.
            if !matches!(name, "adopt" | "carry") && crate::commands::find_flag(name).is_none() {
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
            Long("tls-host") => tls_host = Some(parser.value()?.string()?),
            Long("yolo") => mode = Some(yi_runtime::PermissionMode::Yolo),
            Long("auto") => mode = Some(yi_runtime::PermissionMode::Auto),
            Long("confirm") => mode = Some(yi_runtime::PermissionMode::Ask),
            Long("allow") => allow.push(parser.value()?.string()?),
            Long("name") => name = Some(parser.value()?.string()?),
            Long("tokens") => tokens = Some(parse_tokens(&parser.value()?.string()?)?),
            Long("allow-write") => allow_write.push(parser.value()?.string()?),
            Long("scope") => scope.push(parser.value()?.string()?),
            Long(f) if f.starts_with("deny-") => deny.push((f.into(), parser.value()?.string()?)),
            Long("session-dir") => session_dir = Some(parser.value()?.string()?),
            Long("cwd") => cwd = Some(parser.value()?.string()?),
            Long("here") => here = true,
            Long("isolation") => isolation = Some(parser.value()?.string()?),
            Long("fix") => fix = true,
            Long("binary") => binary = Some(parser.value()?.string()?),
            Long("if-running") => if_running = true,
            Long("accept-kernel-loss") => loss = true,
            Long("force") => force = true,
            Long("turn") => turn = Some(parser.value()?.string()?),
            Long(flag @ ("adopt" | "carry" | "relay")) => adopt |= flag == "adopt",
            Long("socket") => socket = Some(parser.value()?.string()?),
            Long("on") => on = Some(parser.value()?.string()?),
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
            Long(flag @ ("by" | "top" | "since")) if command == "stats" => {
                stats_flag(flag.to_owned(), parser.value()?.string()?, &mut stats_flags)
            }
            Long(flag @ ("match" | "replay")) => {
                prompt_parts.extend(debug_flag(flag.to_owned(), parser.value()?.string()?))
            }
            Long("role") if command == "models" => role = Some(parser.value()?.string()?),
            Long("show") if command == "bind" => {}
            Value(value) => prompt_value(&mut command, &mut prompt_parts, value.string()?),
            _ => return Err(argument.unexpected()),
        }
    }
    yi_browser::install_from_env(yi_runtime::rollup::now_ms().saturating_mul(1_000));
    yi_types::trace::init(debug::process_label(&command));
    let (here, worktree, container) =
        where_to_work(isolation, here, lanes, headless || faux.is_some())?;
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
        mode_explicit: mode.is_some() || configured_mode_name().is_some(),
        tls_host,
        allow_write,
        scope,
        deny,
        allow,
        name,
        tokens,
        reopen: Reopen::default(),
        session_dir,
        cwd,
        here,
        worktree,
        container,
        fix,
        binary,
        if_running,
        accept_kernel_loss: loss,
        adopt,
        force,
        turn,
        socket,
        on,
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

/// `--isolation`, a child's `rlm.run` word given to a root, as `(here, worktree, image)`.
fn where_to_work(
    word: Option<String>,
    here: bool,
    lanes: bool,
    harness: bool,
) -> Result<(bool, bool, Option<yi_runtime::node::Image>), lexopt::Error> {
    let refused = |why: &str| {
        let word = word.as_deref().unwrap_or_default();
        Err(lexopt::Error::Custom(
            format!("--isolation {word}: {why}").into(),
        ))
    };
    match word.as_deref() {
        // A drive is a harness: it claims no lane unless the scenario is about lanes.
        // A cassette run is a harness too: a claim would fetch origin (#943).
        None => Ok((here || (harness && !lanes), false, None)),
        Some("worktree") if here => {
            refused("--here works in this directory and claims no lane; give one")
        }
        Some("worktree") => Ok((false, true, None)),
        Some("none") if lanes => {
            refused("--lanes claims a lane, and none works in this directory; give one")
        }
        Some("none") => Ok((true, false, None)),
        Some(tag) => match yi_runtime::node::image_of(tag) {
            None => refused("takes none, worktree, container:<image> or boxlite:<image>"),
            Some(Err(why)) => refused(&why),
            Some(Ok(_)) if here => refused(
                "a container runs over a lane, and --here works in this directory; give one",
            ),
            Some(Ok(image)) => Ok((false, true, Some(image))),
        },
    }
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
    if args.on.as_deref().is_some_and(|host| host != "local") {
        let console = args.command == "console" || (args.command.is_empty() && !args.solo);
        if !console {
            return Err(lexopt::Error::Custom(
                "--on joins a daemon from the console; the solo tui and other verbs run here"
                    .into(),
            ));
        }
    }
    if args.name.is_some() && args.resume != Resume::Fresh {
        return Err(lexopt::Error::Custom(
            "--name names a new session; it does not rename one --continue or --session reopens"
                .into(),
        ));
    }
    let not_a_prompt = args.command.is_empty() || crate::commands::find(&args.command).is_some();
    if args.no_deltas && (!args.json || (not_a_prompt && args.command != "ask")) {
        return Err(lexopt::Error::Custom(
            "--no-deltas needs `yi ask --json`".into(),
        ));
    }
    let root_words = [
        ("allow", !args.allow.is_empty()),
        ("name", args.name.is_some()),
        ("tokens", args.tokens.is_some()),
    ];
    let narrowed = (args.scope.iter().map(|_| "scope"))
        .chain(args.deny.iter().map(|(flag, _)| flag.as_str()))
        .chain(
            root_words
                .into_iter()
                .filter_map(|(flag, given)| given.then_some(flag)),
        )
        .chain(
            args.flags
                .iter()
                .map(String::as_str)
                .filter(|flag| *flag == "isolation"),
        );
    if let Some(key) = narrowed.into_iter().next()
        && !matches!(args.command.as_str(), "ask" | "acp")
    {
        return Err(lexopt::Error::Custom(
            format!("--{} needs `yi ask` or `yi acp`", key.replace('_', "-")).into(),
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

fn parse_tokens(raw: &str) -> Result<u64, lexopt::Error> {
    raw.parse()
        .ok()
        .filter(|tokens| *tokens >= 1)
        .ok_or_else(|| {
            lexopt::Error::Custom(
                format!("--tokens takes a whole number of tokens, 1 or more, not {raw}").into(),
            )
        })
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
