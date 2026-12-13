//! `yi __contain`: the process a contained command starts as on Linux. It restricts itself and
//! execs, so no `pre_exec` and no `unsafe`: a ruleset outlives exec, and only tightens.

/// Invariant: a soft limit is only ever raised, and `None` is unlimited, which nothing exceeds.
fn open_files_raise(soft: Option<u64>, hard: Option<u64>) -> Option<u64> {
    // ponytail: macOS's OPEN_MAX, past which it refuses a soft limit under an unlimited hard one.
    const OPEN_FILES: u64 = 10_240;
    let target = hard.map_or(OPEN_FILES, |hard| hard.min(OPEN_FILES));
    soft.is_some_and(|soft| soft < target).then_some(target)
}

/// Incident: a daemon worker at macOS's 256 failed every bash call with `Too many open files`.
fn raise_open_files() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    let limit = getrlimit(Resource::Nofile);
    if let Some(target) = open_files_raise(limit.current, limit.maximum) {
        let current = Some(target);
        let raised = Rlimit { current, ..limit };
        let _refused_leaves_it_as_it_was = setrlimit(Resource::Nofile, raised);
    }
}

/// Before anything else in `main`: the hidden verbs, and the wrapper every later spawn names.
pub fn early() {
    raise_open_files();
    // Incident: a command the model ran read the provider key in this process's /proc environ;
    // undumpable, its environ and mem are root's until an exec, which a child's own resets.
    #[cfg(target_os = "linux")]
    let _a_kernel_refusing_leaves_it_as_before =
        rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable);
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "__fds") {
        let args: Vec<std::ffi::OsString> = std::env::args_os().skip(2).collect();
        eprintln!("error: __fds: {}", yi_browser::exec_on_pipe_fds(&args));
        std::process::exit(1);
    }
    #[cfg(feature = "tui")]
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "__pty") {
        std::process::exit(yi_console::pty::shim(std::env::args_os().skip(2)));
    }
    #[cfg(target_os = "linux")]
    {
        let mut args = std::env::args_os().skip(1);
        if args.next().is_some_and(|arg| arg == "__contain") {
            std::process::exit(linux::run(args));
        }
        if let Ok(exe) = std::env::current_exe() {
            yi_runtime::set_sandbox_wrapper(exe);
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {

    use std::ffi::OsString;
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;

    use landlock::{
        ABI, Access, AccessFs, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus,
        path_beneath_rules,
    };

    /// Exit code for "the sandbox did not apply", as a shell's for a command it could not run.
    const NOT_CONTAINED: i32 = 126;

    #[derive(Debug, Default, PartialEq, Eq)]
    struct Plan {
        probe: bool,
        read: Vec<PathBuf>,
        write: Vec<PathBuf>,
        argv: Vec<OsString>,
    }

    fn parse(args: impl Iterator<Item = OsString>) -> Result<Plan, String> {
        let mut plan = Plan::default();
        let mut args = args;
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--probe") => plan.probe = true,
                Some("--read") => plan
                    .read
                    .push(args.next().ok_or("--read needs a path")?.into()),
                Some("--write") => plan
                    .write
                    .push(args.next().ok_or("--write needs a path")?.into()),
                Some("--") => {
                    plan.argv = args.collect();
                    return Ok(plan);
                }
                _ => return Err(format!("unknown argument {}", arg.to_string_lossy())),
            }
        }
        if plan.probe {
            return Ok(plan);
        }
        Err("no command after --".to_owned())
    }

    /// Network stays open: Landlock's port rules would break the loopback test servers a build starts.
    fn restrict(read: &[PathBuf], write: &[PathBuf]) -> Result<(), String> {
        let abi = ABI::V3;
        let reason = |error: landlock::RulesetError| error.to_string();
        let status = Ruleset::default()
            .handle_access(AccessFs::from_all(abi))
            .map_err(reason)?
            .create()
            .map_err(reason)?
            .add_rules(path_beneath_rules(read, AccessFs::from_read(abi)))
            .map_err(reason)?
            .add_rules(path_beneath_rules(write, AccessFs::from_all(abi)))
            .map_err(reason)?
            .restrict_self()
            .map_err(reason)?;
        enforced(status.ruleset)
    }

    /// Invariant: partial counts as not contained. Below ABI 3 the crate drops the truncate right
    /// with no error, and a contained process could then empty a file it may only read.
    fn enforced(status: RulesetStatus) -> Result<(), String> {
        match status {
            RulesetStatus::FullyEnforced => Ok(()),
            RulesetStatus::PartiallyEnforced => {
                Err("this kernel enforces only part of Landlock ABI 3".to_owned())
            }
            RulesetStatus::NotEnforced => {
                Err("this kernel enforces no Landlock ruleset".to_owned())
            }
        }
    }

    /// Never returns on success. Every failure names itself and exits, so nothing runs uncontained.
    pub fn run(args: impl Iterator<Item = OsString>) -> i32 {
        let fail = |why: &str| {
            eprintln!("yi __contain: {why}");
            NOT_CONTAINED
        };
        let plan = match parse(args) {
            Ok(plan) => plan,
            Err(why) => return fail(&why),
        };
        if let Err(why) = restrict(&plan.read, &plan.write) {
            return fail(&why);
        }
        if plan.probe {
            return 0;
        }
        let Some((program, rest)) = plan.argv.split_first() else {
            return fail("no command after --");
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "the exec replaces this process with the contained command"
        )]
        let error = std::process::Command::new(program).args(rest).exec();
        fail(&format!("{}: {error}", program.to_string_lossy()))
    }

    #[cfg(test)]
    mod tests {
        use super::{RulesetStatus, enforced};

        /// Dies with partial counted as contained: a kernel below ABI 3 passes the probe, and
        /// every contained command there can truncate what it was only allowed to read.
        #[test]
        fn only_a_full_ruleset_counts_as_contained() {
            assert_eq!(enforced(RulesetStatus::FullyEnforced), Ok(()));
            assert!(enforced(RulesetStatus::PartiallyEnforced).is_err());
            assert!(enforced(RulesetStatus::NotEnforced).is_err());
        }
    }
}

#[cfg(test)]
mod open_files_tests {
    use super::open_files_raise;

    #[test]
    fn a_soft_limit_is_never_lowered() {
        assert_eq!(open_files_raise(None, None), None);
        assert_eq!(open_files_raise(Some(20_000), None), None);
        assert_eq!(open_files_raise(Some(256), None), Some(10_240));
        assert_eq!(open_files_raise(Some(256), Some(4_096)), Some(4_096));
    }
}
