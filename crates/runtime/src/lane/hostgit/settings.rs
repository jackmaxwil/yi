//! The one way the host changes the settings every worktree of a repository shares. Incident: gits
//! that wrote them told no other Yi, and the two put each other's back without end.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use super::{LaneError, PLUMBING_CAP, captured, git, whole};
use crate::lane::{BranchName, Pool, Sha};

/// Keeps a fetch from making origin's `HEAD` itself, as git does from 2.48 on.
pub(crate) const NO_HEAD: &str = "remote.origin.followRemoteHEAD=never";

fn words(args: &[&str], output: String) -> LaneError {
    LaneError::Git {
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        exit_code: None,
        output,
    }
}

/// Where the verb of `args` is, git's own options passed by.
fn verb_at(args: &[&str]) -> Option<usize> {
    let mut at = 0;
    loop {
        at += match *args.get(at)? {
            "-c" | "-C" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env" => 2,
            word if word.starts_with('-') => 1,
            _verb => return Some(at),
        };
    }
}

/// Runs `args` told to stay out of a repository inside this one, whose settings an agent writes.
/// Incident: a `.gitmodules` beat the setting that says so, and a look ran a filter of that one.
pub(crate) fn give(command: &mut Command, args: &[impl AsRef<OsStr>]) {
    const LOOK_IN: [&str; 4] = ["diff", "status", "diff-index", "diff-files"];
    // Past the verb a word may be a name that is not text.
    let words: Vec<&str> = (args.iter())
        .map(|word| word.as_ref().to_str().unwrap_or_default())
        .collect();
    let verb = verb_at(&words).filter(|at| words.get(*at).is_some_and(|v| LOOK_IN.contains(v)));
    let (before, after) = args.split_at(verb.map_or(0, |at| at.saturating_add(1)));
    command.args(before);
    if verb.is_some() {
        command.arg("--ignore-submodules=dirty");
    }
    command.args(after);
}

/// Whether git itself writes the shared settings for `args`: its config, or origin's `HEAD`.
fn writes(args: &[&str]) -> bool {
    let Some([verb, rest @ ..]) = verb_at(args).and_then(|at| args.get(at..)) else {
        return false;
    };
    let is_flag = |word: &&&str| word.starts_with('-');
    let has = |any: &[&str]| {
        let mut flags = rest.iter().filter(is_flag);
        flags.any(|flag| any.contains(&flag.split('=').next().unwrap_or_default()))
    };
    let named: Vec<&str> = rest.iter().filter(|word| !is_flag(word)).copied().collect();
    let first = named.first().copied();
    match *verb {
        "config" => {
            let reads = [
                "--get",
                "--get-all",
                "--get-regexp",
                "--get-urlmatch",
                "--list",
                "-l",
            ];
            !has(&reads)
                && (named.len() != 1 || has(&["--unset", "--unset-all", "--remove-section"]))
        }
        "branch" => {
            let gone = has(&[
                "-d", "-D", "--delete", "-m", "-M", "--move", "-c", "-C", "--copy",
            ]);
            let set = has(&[
                "-u",
                "--set-upstream-to",
                "--unset-upstream",
                "--edit-description",
                "-t",
                "--track",
            ]);
            let made = !has(&["--no-track", "--list", "-l"]);
            gone || set || made && named.get(1).is_some_and(followed)
        }
        "remote" => !matches!(first, None | Some("get-url" | "show")),
        "fetch" => has(&["--set-upstream"]) || (named.len() < 2 && !args.contains(&NO_HEAD)),
        "push" => has(&["-u", "--set-upstream"]),
        "symbolic-ref" => named.len() > 1 || has(&["-d", "--delete"]),
        "submodule" | "sparse-checkout" | "pull" => true,
        "checkout" | "switch" | "worktree" => {
            let made = rest
                .iter()
                .position(|w| ["-b", "-B", "-c", "-C"].contains(w));
            let after = made.and_then(|at| rest.get(at + 1..)).unwrap_or_default();
            let mut after = after.iter().filter(|word| !is_flag(word));
            // Past the new branch, and for a worktree its folder.
            let start = after.nth(if *verb == "worktree" { 2 } else { 1 });
            has(&["-t", "--track"]) || !has(&["--no-track"]) && start.is_some_and(followed)
        }
        _ => false,
    }
}

/// Whether a branch made from `start` may follow it: not from a commit's id, or the one checked out.
fn followed(start: &&str) -> bool {
    *start != "HEAD" && Sha::parse(start).is_none()
}

/// Refuses a git that would write the shared settings and tell no other Yi.
pub(crate) fn allowed(args: &[&str]) -> Result<(), String> {
    match writes(args) {
        true => Err(format!(
            "git {}: Yi writes the settings of a repository itself, so no git here may",
            args.join(" ")
        )),
        false => Ok(()),
    }
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn head_of(branch: &str) -> String {
    format!("[branch {}]", quoted(branch))
}

/// `config` with each line of the section `head` as `each` leaves it; None where that is the same.
fn lines(config: &[u8], head: &str, mut each: impl FnMut(&[u8]) -> Vec<u8>) -> Option<Vec<u8>> {
    let mut its = false;
    let mut out = Vec::with_capacity(config.len());
    for line in config.split_inclusive(|byte| *byte == b'\n') {
        let bare = line.trim_ascii();
        if bare.starts_with(b"[") {
            its = bare == head.as_bytes();
        }
        match its {
            true => out.extend(each(line)),
            false => out.extend(line),
        }
    }
    (out != config).then_some(out)
}

/// `config` with these keys of the section `head` set and its other lines kept; None where they
/// were. A value is in quotes, as `#` begins a comment there and may be in a name.
fn set(config: &[u8], head: &str, keys: &[(&str, &str)]) -> Option<Vec<u8>> {
    let mut block = format!("{head}\n");
    for (key, value) in keys {
        block.push_str(&format!("\t{key} = {}\n", quoted(value)));
    }
    let is_set = |line: &[u8]| {
        let line = String::from_utf8_lossy(line);
        let key = line.split(['=', ' ', '\t']).find(|word| !word.is_empty());
        key.is_some_and(|key| {
            keys.iter()
                .any(|(set, _)| set.eq_ignore_ascii_case(key.trim()))
        })
    };
    let mut there = false;
    let now = lines(config, head, |line| {
        match (line.trim_ascii().starts_with(b"["), there) {
            (true, false) => {
                there = true;
                block.clone().into_bytes()
            }
            (false, _) if is_set(line) => Vec::new(),
            _ => line.to_vec(),
        }
    });
    if there {
        return now;
    }
    let ended = config.is_empty() || config.ends_with(b"\n");
    let end: &[u8] = if ended { b"" } else { b"\n" };
    Some([config, end, block.as_bytes()].concat())
}

/// Rewrites `leaf` of the git dir all worktrees of `at` share, noted for this home's other Yis.
fn rewrites(
    home: &Path,
    at: &Path,
    leaf: &str,
    change: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
) -> Result<(), String> {
    let common = yi_permission::git_dirs(at).pop();
    let common = common.and_then(|common| common.canonicalize().ok());
    let common = common.ok_or_else(|| format!("{} is in no repository", at.display()))?;
    yi_tools::host_writes(home, &common.join(leaf), change)
}

/// Sets `keys` of the section `head` in the settings of the repository `at` is in.
pub(crate) fn sets(
    home: &Path,
    at: &Path,
    head: &str,
    keys: &[(&str, &str)],
) -> Result<(), String> {
    rewrites(home, at, "config", |config| set(config, head, keys))
}

/// Makes `branch` follow the one of its own name on `remote`, as `git push -u` does.
pub(crate) fn follow(
    home: &Path,
    at: &Path,
    remote: &str,
    branch: &str,
    rebase: Option<&str>,
) -> Result<(), String> {
    let merge = format!("refs/heads/{branch}");
    let mut keys = vec![("remote", remote), ("merge", &*merge)];
    if matches!(rebase, Some("always" | "remote")) {
        keys.push(("rebase", "true"));
    }
    sets(home, at, &head_of(branch), &keys)
}

/// Runs the git of `args` once what it does to the settings is done here, so it finds nothing left
/// to change there; undone where git refuses.
fn after(
    (home, at): (&Path, &Path),
    args: &[&str],
    deadline: Option<Instant>,
    change: impl Fn(&[u8]) -> Option<Vec<u8>>,
) -> Result<String, LaneError> {
    let config = yi_permission::git_dirs(at).pop().unwrap_or_default();
    let config = std::fs::read(config.join("config")).unwrap_or_default();
    let mut made = None;
    // Most branches have no section, and then nobody waits for the lock.
    if change(&config).is_some() {
        rewrites(home, at, "config", |was| {
            let now = change(was)?;
            made = Some((was.to_vec(), now.clone()));
            Some(now)
        })
        .map_err(|why| words(args, why))?;
    }
    let ran = captured(at, args, &[], deadline, PLUMBING_CAP);
    let ran = ran.and_then(|ran| whole(ran, args, PLUMBING_CAP));
    if let (Err(_), Some((was, now))) = (&ran, made) {
        let _git_says_why = rewrites(home, at, "config", |text| (text == now).then_some(was));
    }
    ran
}

impl Pool {
    /// Deletes the branch `name` by `how`, git's `-D` or `-d`, and what the settings say of it.
    pub(crate) fn drop_branch(
        &self,
        how: &str,
        name: &str,
        deadline: Option<Instant>,
    ) -> Result<(), LaneError> {
        let gone = |config: &[u8]| lines(config, &head_of(name), |_| Vec::new());
        let args = ["branch", "-q", how, name];
        after((self.home(), self.repo()), &args, deadline, gone).map(drop)
    }

    /// Deletes the branch of a discarded lane, or says why it is still there.
    pub(crate) fn drop_left(&self, name: &str) -> Option<String> {
        let refused = self.drop_branch("-D", name, None).err()?;
        let there = format!("refs/heads/{name}");
        git(self.repo(), &["rev-parse", "-q", "--verify", &there]).ok()?;
        Some(refused.to_string().trim().to_owned())
    }

    /// Gives the branch checked out in `tree` another name, and what the settings say of it.
    pub(crate) fn rename_branch(&self, tree: &Path, was: &str, now: &str) -> Result<(), LaneError> {
        let named = format!("{}\n", head_of(now)).into_bytes();
        let moved = |config: &[u8]| {
            lines(config, &head_of(was), |line| {
                match line.trim_ascii().starts_with(b"[") {
                    true => named.clone(),
                    false => line.to_vec(),
                }
            })
        };
        let args = ["branch", "-q", "-m", now];
        after((self.home(), tree), &args, None, moved).map(drop)
    }

    /// What `git push -u` leaves; a branch that is on origin alone follows nothing.
    pub(crate) fn pushed(&self, branch: &BranchName) -> Result<(), String> {
        if !(self.branch_exists(branch)).map_err(|error| error.to_string())? {
            return Ok(());
        }
        let rebase = git(self.repo(), &["config", "--get", "branch.autoSetupRebase"]).ok();
        let rebase = rebase.as_deref().map(str::trim);
        follow(self.home(), self.repo(), "origin", branch.as_str(), rebase)
    }

    /// Checks `branch` out in `tree`. Git would make one that is gone from origin's, and write what it
    /// follows itself; this makes it first, following nothing.
    pub(crate) fn check_out(&self, tree: &Path, branch: &str) -> Result<(), LaneError> {
        let far = format!("origin/{branch}");
        let _it_is_there = git(self.repo(), &["branch", "--no-track", branch, &far]);
        // Incident: a stop after a chat's branch went and before its slot's record was cleared left
        // it locked out. The branch went because `main` had it, so it begins again where it stood.
        let _it_is_there = git(tree, &["branch", "--no-track", branch]);
        git(tree, &["checkout", "-q", branch]).map(drop)
    }

    /// What `git remote set-head origin --auto` does.
    pub(crate) fn ask_head(&self) -> Result<(), LaneError> {
        let args = ["ls-remote", "--symref", "origin", "HEAD"];
        let said = git(self.repo(), &args)?;
        let head = said.lines().find_map(|line| {
            let name = line.strip_prefix("ref: refs/heads/")?;
            name.strip_suffix("\tHEAD")
        });
        let Some(name) = head else { return Ok(()) };
        let there = format!("refs/remotes/origin/{name}");
        git(self.repo(), &["rev-parse", "-q", "--verify", &there])
            .map_err(|_| words(&args, format!("its main branch {name} was not fetched")))?;
        let common = yi_permission::git_dirs(self.repo())
            .pop()
            .unwrap_or_default();
        let head = "refs/remotes/origin/HEAD";
        // No ref is a file there, so no Yi seals one, and git may write it.
        if common.join("reftable").exists() {
            let args = ["symbolic-ref", head, &there];
            return captured(self.repo(), &args, &[], None, PLUMBING_CAP).map(drop);
        }
        // Gone once every branch of origin is packed.
        let dir = common.join("refs/remotes/origin");
        std::fs::create_dir_all(&dir).map_err(super::super::io_error(&dir))?;
        let now = format!("ref: {there}\n").into_bytes();
        rewrites(self.home(), self.repo(), head, |was| {
            (was != now).then_some(now)
        })
        .map_err(|why| words(&args, why))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{by_hand, capture_named, git_fed};
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    struct Site(std::path::PathBuf);

    impl Drop for Site {
        fn drop(&mut self) {
            let _scratch = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Site {
        /// `near`, whose `main` and `läne` follow `far`'s; `läne` alone has a commit of its own.
        fn new(name: &str) -> Result<Self, Box<dyn std::error::Error>> {
            let at = std::env::temp_dir().join(format!("yi-set-{name}-{}", std::process::id()));
            let _left_before = std::fs::remove_dir_all(&at);
            std::fs::create_dir_all(at.join("far"))?;
            std::fs::create_dir_all(at.join("near"))?;
            let site = Self(at.canonicalize()?);
            let (far, near) = (site.0.join("far"), site.0.join("near"));
            let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
            let made = ["commit", "-q", "--allow-empty", "-m", "1"];
            let made = [&who[..], &made[..]].concat();
            by_hand(&far, &["init", "-q", "-b", "main"])?;
            by_hand(&far, &made)?;
            by_hand(&far, &["branch", "läne"])?;
            by_hand(&near, &["init", "-q", "-b", "main"])?;
            // What a person may have chosen, which the host's git leaves alone.
            by_hand(&near, &["config", "worktree.useRelativePaths", "true"])?;
            by_hand(&near, &["config", "branch.autoSetupMerge", "always"])?;
            by_hand(&near, &["remote", "add", "origin", &far.to_string_lossy()])?;
            by_hand(&near, &["-c", NO_HEAD, "fetch", "-q", "origin"])?;
            by_hand(&near, &["checkout", "-q", "-b", "läne", "origin/läne"])?;
            by_hand(&near, &made)?;
            by_hand(&near, &["checkout", "-q", "-B", "main", "origin/main"])?;
            Ok(site)
        }

        fn near(&self) -> std::path::PathBuf {
            self.0.join("near")
        }

        fn read(&self, leaf: &str) -> String {
            std::fs::read_to_string(self.near().join(".git").join(leaf)).unwrap_or_default()
        }

        fn pool(&self) -> Result<Pool, LaneError> {
            Pool::open(&self.0.join("home"), &self.near(), 1)
        }
    }

    /// Dies when a new git of the host's writes the shared settings by itself, which every other Yi
    /// puts back, or when one that writes nothing is refused: git itself says which is which.
    #[test]
    fn a_git_that_writes_the_shared_settings_is_refused_and_no_other() -> TestResult {
        let site = Site::new("which")?;
        let near = site.near();
        let head = by_hand(&near, &["rev-parse", "main"])?;
        let (head, tree) = (head.trim(), site.0.join("tree"));
        let tree = &*tree.to_string_lossy();
        let kept = ["config", HEAD].map(|leaf| site.read(leaf));
        let whole = site.0.join("whole");
        copied(&near, &whole)?;
        let (mut wrote, mut left) = (0, 0);
        for args in [
            &["config", "yi.x", "1"][..],
            &["config", "--local", "yi.x", "1"],
            &["config", "--unset", "branch.läne.merge"],
            &[
                "--git-dir",
                ".git",
                "--work-tree",
                ".",
                "config",
                "yi.x",
                "1",
            ],
            &["--namespace", "n", "-C", ".", "config", "yi.x", "1"],
            &["--config-env", "a.b=PATH", "config", "yi.x", "1"],
            &["--git-dir", "config", "status"],
            &["branch", "new", "HEAD"],
            &["config", "user.name"],
            &["config", "--get", "branch.läne.merge"],
            &["config", "--local", "--list"],
            &["branch", "-q", "-d", "läne"],
            &["branch", "-q", "-D", "läne"],
            &["branch", "-q", "-m", "läne", "new"],
            &["branch", "--set-upstream-to=origin/läne", "main"],
            &["branch", "--set-upstream-to", "origin/läne", "main"],
            &["branch", "-u", "origin/läne", "main"],
            &["branch", "--unset-upstream", "läne"],
            &["branch", "new", "origin/läne"],
            &["branch", "--no-track", "new", "origin/läne"],
            &["branch", "--list", "läne", "main"],
            &["branch", "new"],
            &["checkout", "-q", "-b", "new", "origin/läne"],
            &["checkout", "-q", "-B", "new", head],
            &["checkout", "-q", "läne"],
            &["switch", "-q", "-c", "new", "--track", "origin/läne"],
            &["worktree", "add", "-q", "-b", "new", tree, "origin/läne"],
            &["worktree", "add", "-q", "-b", "new", tree, head],
            &["remote", "add", "other", "/nowhere"],
            &["remote", "set-url", "origin", "/nowhere"],
            &["remote", "set-head", "origin", "--auto"],
            &["remote", "get-url", "origin"],
            &["remote"],
            &["symbolic-ref", HEAD, "refs/remotes/origin/main"],
            &["symbolic-ref", "-q", "HEAD"],
            &["push", "-q", "-u", "origin", "main:new"],
            &["push", "-q", "origin", "läne:new"],
            &["-c", NO_HEAD, "fetch", "-q", "--prune", "origin"],
            &["fetch", "-q", "origin", "main"],
            &["status", "--porcelain"],
            &["add", "-u"],
            &["ls-files", "-u", "--", "x"],
            &["read-tree", "--reset", "-u", "HEAD"],
            &["checkout", "-q", "-b", "new"],
            &["-c", "a.b=c", "worktree", "add", "-q", "-b", "new", tree],
            &[
                "worktree", "add", "-q", "--lock", "--reason", "a b", "-B", "new", tree, head,
            ],
            &["worktree", "add", "-q", tree, "läne"],
            &["branch", "--track", "new", "main"],
        ] {
            let _some_change_nothing = by_hand(&near, args);
            let changed = ["config", HEAD].map(|leaf| site.read(leaf)) != kept;
            // Refused by its flag alone: `-d` keeps this one, as it is not merged.
            let asked = args.contains(&"-d");
            assert_eq!(writes(args), changed || asked, "{args:?}");
            assert_eq!(
                git(&near, args).is_err_and(refused),
                writes(args),
                "{args:?}"
            );
            wrote += u32::from(changed);
            left += u32::from(!changed);
            let _it_was_not_made = std::fs::remove_dir_all(tree);
            std::fs::remove_dir_all(&near)?;
            copied(&whole, &near)?;
        }
        assert!(wrote > 15 && left > 10, "{wrote} {left}");
        // Every other way to a git asks the same.
        let args = ["config", "yi.x", "1"];
        let long = std::time::Duration::from_secs(9);
        assert!(git_fed(&near, &args, "", None).is_err_and(refused));
        let doors = [
            capture_named(&near, "git", "git", &args, long, PLUMBING_CAP, None).err(),
            crate::workspace::git(&near, &args).err(),
        ];
        for (door, said) in doors.into_iter().enumerate() {
            let said = said.unwrap_or_default();
            assert!(said.contains(REFUSED), "door {door}: {said}");
        }
        // Older gits leave origin's `HEAD` alone here.
        assert!(writes(&["fetch", "-q", "--prune", "origin"]));
        Ok(())
    }

    const HEAD: &str = "refs/remotes/origin/HEAD";
    const REFUSED: &str = "Yi writes the settings";

    fn refused(error: LaneError) -> bool {
        error.to_string().contains(REFUSED)
    }

    fn copied(from: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::create_dir(to)?;
        for entry in std::fs::read_dir(from)? {
            let (from, to) = (entry?.path(), to);
            let to = to.join(from.file_name().unwrap_or_default());
            match from.is_dir() {
                true => copied(&from, &to)?,
                false => drop(std::fs::copy(&from, &to)?),
            }
        }
        Ok(())
    }

    /// Dies when a dropped branch leaves its section, or one git kept has lost it; when a renamed
    /// one no longer follows what it did; or when one made again from origin's follows it.
    #[test]
    fn a_branch_takes_what_the_settings_say_of_it_along() -> TestResult {
        let site = Site::new("branch")?;
        let (near, pool) = (site.near(), site.pool()?);
        let merge = |name: &str| {
            let key = format!("branch.{name}.merge");
            by_hand(&near, &["config", "--get-all", &key]).ok()
        };
        let far = Some("refs/heads/läne\n".to_owned());
        let before = site.read("config");
        assert!(
            pool.drop_branch("-d", "läne", None).is_err(),
            "it was not merged"
        );
        assert_eq!(site.read("config"), before);
        by_hand(&near, &["config", "branch.läne.pushRemote", "elsewhere"])?;
        by_hand(&near, &["checkout", "-q", "läne"])?;
        pool.rename_branch(&near, "läne", "yi/neü")?;
        assert_eq!((merge("läne"), merge("yi/neü")), (None, far));
        follow(pool.home(), &near, "origin", "yi/neü", Some("always"))?;
        let set = site.read("config");
        assert_eq!(merge("yi/neü"), Some("refs/heads/yi/neü\n".to_owned()));
        assert!(set.contains("pushRemote = elsewhere"), "{set}");
        follow(pool.home(), &near, "origin", "yi/neü", Some("always"))?;
        assert_eq!(site.read("config"), set);
        let odd = "o\"dd";
        by_hand(&near, &["branch", "--no-track", odd])?;
        follow(pool.home(), &near, "origin", odd, None)?;
        assert_eq!(merge(odd), Some("refs/heads/o\"dd\n".to_owned()));
        by_hand(&near, &["checkout", "-q", "main"])?;
        for name in [odd, "yi/neü"] {
            pool.drop_branch("-D", name, None)?;
            assert_eq!(merge(name), None);
        }
        let left = site.read("config");
        assert!(
            left.contains("[branch \"main\"]") && !left.contains("elsewhere"),
            "{left}"
        );
        pool.check_out(&near, "läne")?;
        let at = by_hand(&near, &["rev-parse", "HEAD", "origin/läne"])?;
        let at: Vec<&str> = at.lines().collect();
        assert!(matches!(at[..], [ours, theirs] if ours == theirs), "{at:?}");
        assert_eq!(site.read("config"), left);
        Ok(())
    }

    /// Dies when a lane's landing is pushed and does not follow what it was pushed to, or is not sent.
    #[test]
    fn a_landing_is_pushed_and_followed() -> TestResult {
        let site = Site::new("landing")?;
        let pool = site.pool()?;
        let lane = pool.claim("s-land", crate::lane::ClaimBase::Main)?;
        crate::lane::land::send(&lane)?;
        let name = lane.branch().as_str();
        let far = by_hand(&site.0.join("far"), &["rev-parse", name])?;
        assert_eq!(far, by_hand(lane.path(), &["rev-parse", "HEAD"])?);
        let ours = site.read("config");
        assert!(ours.contains(&head_of(name)), "{ours}");
        let ask = |key: &str| {
            by_hand(
                lane.path(),
                &["config", "--get", &format!("branch.{name}.{key}")],
            )
        };
        let set = (ask("remote")?, ask("merge")?);
        by_hand(lane.path(), &["push", "-q", "-u", "origin", name])?;
        assert_eq!(set, (ask("remote")?, ask("merge")?));
        Ok(())
    }

    /// Dies when what Yi writes for origin's `HEAD` is not what git does, a first one or another;
    /// or when a branch origin names that was never fetched is written there.
    #[test]
    fn origins_head_is_written_as_git_writes_it() -> TestResult {
        let site = Site::new("head")?;
        let (near, pool) = (site.near(), site.pool()?);
        for name in ["main", "läne"] {
            by_hand(&site.0.join("far"), &["checkout", "-q", name])?;
            pool.ask_head()?;
            let ours = site.read(HEAD);
            by_hand(&near, &["symbolic-ref", "-d", HEAD])?;
            by_hand(&near, &["remote", "set-head", "origin", "--auto"])?;
            assert_eq!(ours, site.read(HEAD));
            assert!(ours.contains(name), "{ours}");
        }
        by_hand(&site.0.join("far"), &["checkout", "-q", "-b", "unseen"])?;
        let alone = "+refs/heads/main:refs/remotes/origin/main";
        by_hand(&near, &["config", "remote.origin.fetch", alone])?;
        let lane = pool.claim("s-head", crate::lane::ClaimBase::Main)?;
        let long = std::time::Duration::from_secs(30);
        let lane = crate::lane::remote::GitLane::open(lane.path(), long).ok_or("no lane")?;
        let rows = lane.refresh("git fetch");
        assert!(
            matches!(&rows[..], [row] if row.contains("unseen was not fetched")),
            "{rows:?}"
        );
        assert!(site.read(HEAD).ends_with("/läne\n"));
        Ok(())
    }

    /// Dies when origin's `HEAD` stays what it was in a repository that keeps no ref as a file.
    #[test]
    fn origins_head_moves_in_a_reftable_too() -> TestResult {
        let site = Site::new("reftable")?;
        let (far, near) = (site.0.join("far"), site.0.join("tables"));
        std::fs::create_dir_all(&near)?;
        // Git is older than 2.45 where this is refused, and has none.
        if by_hand(&near, &["init", "-q", "--ref-format=reftable"]).is_err() {
            return Ok(());
        }
        by_hand(&near, &["remote", "add", "origin", &far.to_string_lossy()])?;
        by_hand(&near, &["-c", NO_HEAD, "fetch", "-q", "origin"])?;
        let pool = Pool::open(&site.0.join("home"), &near, 1)?;
        for name in ["main", "läne"] {
            by_hand(&far, &["checkout", "-q", name])?;
            pool.ask_head()?;
            let set = by_hand(&near, &["symbolic-ref", HEAD])?;
            assert_eq!(set, format!("refs/remotes/origin/{name}\n"));
        }
        Ok(())
    }
}
