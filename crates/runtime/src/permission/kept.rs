//! Kept rules (#600 stage 2c): what an "always" keeps, journaled to the holder's own session,
//! replayed on `--continue` and copied down to a child, never up.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use yi_permission::SessionRules;
use yi_types::permission::{RuleDecision, RuleKind, SessionPermissionRule};

use super::{Journal, PermissionBroker};

impl PermissionBroker {
    /// A child's broker: the family's mode, holds, asker, and a copy of the kept
    /// rules its wall and `cwd` admit. What it keeps stays its own, so nothing flows back up.
    #[must_use]
    pub fn for_child(&self, wall: &crate::wall::Wall, cwd: &Path) -> Self {
        let mut rules = self.lock_rules().state().clone();
        // A pass names the directory it was kept in; a child elsewhere never ran it there.
        let elsewhere = cwd != self.cwd;
        rules.rules.retain(|rule| {
            self.admits(rule, wall) && !(elsewhere && yi_permission::is_exact_command(rule))
        });
        let mut child = Self {
            sandbox: self.sandbox.clone(),
            mode: Arc::clone(&self.mode),
            config_rules: self.config_rules.clone(),
            session_rules: Mutex::new(SessionRules::load(rules).unwrap_or_default()),
            holds: Arc::clone(&self.holds),
            journal: self.journal.clone(),
            approver: self.approver.clone(),
            prompts_close_on_settle: std::sync::atomic::AtomicBool::new(
                self.prompts_close_on_settle.load(Ordering::Relaxed),
            ),
            walled: self.walled || !wall.is_empty(),
            ..Self::new(
                self.mode(),
                self.cwd.clone(),
                Vec::new(),
                self.asker.clone(),
                self.events.clone(),
            )
        };
        // The `--session-dir` in use stays host-owned below the root too (D335, #971).
        child
            .context
            .host_owned
            .clone_from(&self.context.host_owned);
        // `sandbox.egress` is the person's own config, so a child's contained command meets it too.
        if let Some(egress) = self.egress.config.get() {
            let _first_wiring_wins = child.egress.config.set(egress.clone());
        }
        // `sandbox.hostRecipes` is the person's own config, so a child meets the same recipes too;
        // host_recipe's `kept_inside` arm is the one place a wall stops them.
        if let Some(recipes) = self.host_recipes.get() {
            let _first_wiring_wins = child.host_recipes.set(recipes.clone());
        }
        child
    }

    /// A write grant holds while its directory is neither protected nor walled; a pass, which
    /// runs outside every wall, never in a walled holder. Path rules meet D323 at each call.
    fn admits(&self, rule: &SessionPermissionRule, wall: &crate::wall::Wall) -> bool {
        if let Some(dir) = yi_permission::write_grant_dir(rule) {
            return self.sandbox.as_ref().is_some_and(|sandbox| {
                let mut walled = sandbox.clone();
                if wall.clone().everywhere(None).fence(&mut walled).is_err() {
                    return false;
                }
                // A directory swapped for a link since it was kept is judged where it leads.
                let real = dir.canonicalize().unwrap_or_else(|_| dir.clone());
                // The word `grant_write` accepted it with: a deny outranks the grant around it.
                !protected_from_grant(Some(&walled), &dir)
                    && !protected_from_grant(Some(&walled), &real)
            });
        }
        wall.is_empty() || !yi_permission::is_exact_command(rule)
    }

    /// `--continue`: the rules the session's ledger kept, re-checked against today's wall and
    /// credential list; a rule whose path is protected now is dropped, never widened.
    pub fn replay(&self, kept: Vec<SessionPermissionRule>, wall: &crate::wall::Wall) {
        let admitted: Vec<_> = kept
            .into_iter()
            .filter(|rule| self.admits(rule, wall))
            .collect();
        let mut rules = self.lock_rules();
        for rule in admitted {
            let _cap_is_soft = rules.insert(
                rule.kind,
                &rule.canonical,
                &rule.display_identity,
                rule.decision,
            );
        }
    }

    /// Each kept rule as `/permissions` lists it.
    pub fn kept_rules(&self) -> Vec<String> {
        (self.lock_rules().state().rules.iter())
            .map(|rule| rule.display_identity.clone())
            .collect()
    }

    /// Directories an "always" on a widened retry made writable to every later contained run.
    pub fn kept_writes(&self) -> Vec<PathBuf> {
        (self.lock_rules().state().rules.iter())
            .filter(|rule| rule.decision == RuleDecision::Allow)
            .filter_map(yi_permission::write_grant_dir)
            .collect()
    }

    pub(super) fn lock_rules(&self) -> std::sync::MutexGuard<'_, SessionRules> {
        self.session_rules
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The session store in use, when `--session-dir` moved it from `~/.yi/sessions`: no
    /// contained write and no write tool reaches the ledger kept rules replay from.
    #[must_use]
    pub fn with_session_store(mut self, dir: &Path) -> Self {
        self.context.host_owned.push(dir.to_path_buf());
        if let Some(sandbox) = &mut self.sandbox {
            sandbox.host_owned.push(dir.to_path_buf());
        }
        self
    }

    /// Invariant: where Seatbelt exists, a walled holder's call never runs unconfined, unless the
    /// user chose yolo: outside, its text would be its only wall, and text is bypassable (#1001).
    pub(crate) fn confines_walled(&self) -> bool {
        self.walled && self.sandbox.is_some() && self.mode() != crate::PermissionMode::Yolo
    }

    /// Whether a call this broker runs is confined: a profile exists and the user chose no yolo.
    pub(crate) fn contains(&self) -> bool {
        self.sandbox.is_some() && self.mode() != crate::PermissionMode::Yolo
    }

    /// Invariant: a holder with a wall or a write scope never runs a call outside a sandbox that
    /// exists, whatever a rule or an approval says: outside, neither holds (#2583).
    pub(super) fn kept_inside(&self) -> bool {
        (self.walled || self.launched || self.holds_scope()) && self.contains()
    }

    pub(crate) fn holds_scope(&self) -> bool {
        !self.scope_globs().is_empty()
    }

    pub(crate) fn scope_globs(&self) -> Vec<String> {
        (self.lock_rules().state().rules.iter())
            .filter_map(yi_permission::scope_glob)
            .map(str::to_owned)
            .collect()
    }

    /// `profile` held to this holder's write scope, its globs rooted at `tree`, the folder the
    /// holder works in, and at its place in every other copy of the repository (#2587, #2589).
    pub(crate) fn scoped(
        &self,
        profile: yi_tools::Sandbox,
        tree: &Path,
    ) -> Result<yi_tools::Sandbox, String> {
        let globs = self.scope_globs();
        let held = profile.scoped(tree, &globs);
        if globs.is_empty() {
            return Ok(held);
        }
        // Invariant: a scope that cannot be held in every copy refuses, never holds one copy.
        let copies = yi_permission::same_place(tree).map_err(|why| {
            format!("this run's write scope holds in every working copy of the repository, and git's list of them could not be read ({why}), so this command is refused rather than run under part of it")
        })?;
        Ok(copies
            .iter()
            .fold(held, |held, copy| held.scoped(copy, &globs)))
    }

    /// Refused unasked, what no contained run serves a held holder: a walled child's host need, a
    /// credential store or a desktop or browser driver, a pathless refusal's retry, a protected dir.
    pub(super) fn walled_retry(
        &self,
        command: Option<&str>,
        refusal: Option<&yi_tools::SandboxRefusal>,
    ) -> Option<String> {
        let confined = command.filter(|_| self.kept_inside());
        let host = match self.confines_walled() {
            true => confined
                .and_then(|text| super::leaves_sandbox(text, &self.context))
                .map(|(why, _)| why),
            false => confined.and_then(|text| self.host_only(text)),
        };
        if let Some(why) = host {
            return Some(crate::gate::walled_host_refusal(why));
        }
        if let (Some(_), Some(yi_tools::SandboxRefusal::Scopes(_))) = (confined, refusal) {
            return Some(crate::gate::walled_host_refusal(
                "its last contained run was refused",
            ));
        }
        let (true, Some(sandbox), Some(yi_tools::SandboxRefusal::Path(path))) =
            (self.walled || self.kept_inside(), &self.sandbox, refusal)
        else {
            return None;
        };
        // A fork tree's scope is rooted at that tree, which a child's broker does not hold as cwd.
        let tree = (path.ancestors()).find(|dir| dir.join(".git").exists());
        let tree = tree.filter(|top| !self.cwd.starts_with(top));
        let scoped = |tree: &Path| self.scoped(sandbox.clone(), tree);
        let refuses = |tree: &Path| !scoped(tree).is_ok_and(|held| !held.scope_refuses(path));
        if refuses(&self.cwd) || tree.is_some_and(refuses) {
            return Some(crate::gate::scope_refusal(path));
        }
        let dir = path.parent().unwrap_or(path);
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        protected(Some(sandbox), &dir).then(|| crate::gate::walled_refusal(path))
    }

    /// What no contained run can serve: a credential store the profile denies, or a program that
    /// drives this machine's desktop or browser. Anything else a held holder runs contained.
    fn host_only(&self, command: &str) -> Option<&'static str> {
        let drives = (yi_permission::command_segments(command).iter())
            .filter_map(|argv| yi_permission::host_need(argv))
            .find(|why| matches!(*why, "desktop control" | "browser control"));
        drives.or_else(|| {
            yi_permission::command_reads_credentials(command, &self.context)
                .map(|_| "credential stores")
        })
    }

    /// Makes `dir` writable to every contained run, as an "always" on a widened retry would, but
    /// never journaled (it runs before the session store attaches): `--continue` names it again.
    pub fn grant_write(&self, dir: &Path) -> Result<(), String> {
        let real = dir
            .canonicalize()
            .map_err(|error| format!("{}: {error}", dir.display()))?;
        let holds = self.sandbox.as_ref().is_some_and(|sandbox| {
            sandbox
                .writable
                .iter()
                .any(|root| root == &real || root.canonicalize().is_ok_and(|root| root == real))
        });
        if holds {
            return Ok(());
        }
        if self.sandbox.is_none() {
            return Ok(());
        }
        if protected_from_grant(self.sandbox.as_ref(), &real) {
            return Err(format!(
                "{} is protected and cannot be granted",
                real.display()
            ));
        }
        let grant = yi_permission::write_grant(&real);
        self.keep_grant(
            Some(&grant),
            RuleKind::Command,
            &grant.canonical,
            "--allow-write",
        );
        Ok(())
    }

    /// Confines this holder's writes inside its tree, and its children's, to `glob` and any other
    /// scope. The run's own, so unlike a grant it is never journaled: `--continue` opens unscoped.
    pub fn grant_scope(&self, glob: &str) -> Result<(), String> {
        let scope = yi_permission::write_scope(glob)?;
        let kept = (self.lock_rules()).insert(
            scope.kind,
            &scope.canonical,
            &scope.label,
            RuleDecision::Allow,
        );
        kept.map_err(|error| error.to_string())
    }

    /// The session store in use, when `--session-dir` moved it from `~/.yi/sessions`.
    pub fn session_stores(&self) -> &[PathBuf] {
        &self.context.host_owned
    }

    /// A session switch (`/new`, rpc `switch_session` or `fork`): the next session replays its own.
    pub fn forget_rules(&self) {
        *self.lock_rules() = SessionRules::new();
        if let Ok(mut failures) = self.contained_failures.lock() {
            failures.clear();
        }
    }

    pub fn set_rule_journal(&self, journal: Journal<SessionPermissionRule>) {
        let _first_wiring_wins = self.rule_journal.set(journal);
    }

    pub(super) fn keep_grant(
        &self,
        grant: Option<&yi_permission::Grant>,
        kind: RuleKind,
        canonical: &str,
        display: &str,
    ) {
        // Invariant: a desktop command with no grant offered keeps nothing, even on "always".
        if grant.is_none() && kind == RuleKind::Command && yi_permission::drives(display) {
            return;
        }
        // An exact call's label names no call, so the listing adds the call it keeps.
        let (kind, canonical, label) = match grant {
            Some(grant) if grant.canonical != canonical => {
                (grant.kind, grant.canonical.as_str(), grant.label.clone())
            }
            Some(grant) => (grant.kind, canonical, format!("{}: {display}", grant.label)),
            None => (kind, canonical, display.to_owned()),
        };
        let kept = {
            let mut rules = self.lock_rules();
            let _cap_is_soft = rules.insert(kind, canonical, &label, RuleDecision::Allow);
            (rules.state().rules.iter())
                .find(|rule| rule.kind == kind && rule.canonical == canonical)
                .cloned()
        };
        if let Some(rule) = kept
            && let Some(journal) = self.rule_journal.get()
        {
            journal(rule);
        }
    }
}

/// `profile` held to `broker`'s write scope at `tree` as it stands now, any scope it held before
/// dropped; with no broker, as it is.
pub(crate) fn rescoped(
    broker: Option<&PermissionBroker>,
    profile: yi_tools::Sandbox,
    tree: &Path,
) -> Result<yi_tools::Sandbox, String> {
    match broker {
        Some(broker) => broker.scoped(
            yi_tools::Sandbox {
                scope: None,
                ..profile
            },
            tree,
        ),
        None => Ok(profile),
    }
}

/// A kernel `bash()` job's profile from the boot one, built as the job starts: the scope taken
/// again, so a folder made since opens and one swapped for a link does not, plus grants kept since.
pub(crate) fn job_sandbox(
    broker: Option<&PermissionBroker>,
    boot: yi_tools::Sandbox,
    tree: &Path,
) -> Result<yi_tools::Sandbox, String> {
    let mut profile = rescoped(broker, boot, tree)?;
    (profile.writable).extend(broker.iter().flat_map(|broker| broker.kept_writes()));
    Ok(profile)
}

/// Never widened, even through a link: `$HOME`, `~/.yi` (harness, MCP store, config, sessions,
/// daemon socket), a credential store, or a git path the host runs.
fn never_widened(sandbox: Option<&yi_tools::Sandbox>) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let yi = home.iter().map(|home| home.join(".yi"));
    let sandboxed = (sandbox.into_iter()).flat_map(|sandbox| {
        sandbox
            .deny_read
            .iter()
            .chain(&sandbox.deny_write)
            .chain(&sandbox.host_owned)
            .chain(sandbox.sealed.iter().map(|sealed| &sealed.denied))
            .cloned()
            .collect::<Vec<_>>()
    });
    yi.chain(sandboxed).collect()
}

/// A lane's profile leaves the common git dir out, so a grant at, around or inside it would hand
/// back the refs it took away; a main checkout's git dir is a writable root already, module dirs with it.
fn holds_a_closed_git_dir(sandbox: &yi_tools::Sandbox, dir: &Path) -> bool {
    let gits: Vec<&Path> = (sandbox.sealed.iter())
        .filter_map(|sealed| sealed.denied.parent())
        .collect();
    (gits.iter()).any(|git| {
        // A scratch root every profile carries grants no git dir: only a root at or below a git
        // dir this profile knows writes it whole.
        let open = (sandbox.writable.iter()).any(|root| {
            root.as_path() == *git || (**git).starts_with(root) && gits.contains(&root.as_path())
        });
        !open && (git.starts_with(dir) || dir.starts_with(git))
    })
}

fn above_home(dir: &Path) -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.is_some_and(|home| {
        home.starts_with(dir) || home.canonicalize().is_ok_and(|real| real.starts_with(dir))
    })
}

fn is_home(dir: &Path) -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.is_some_and(|home| dir == home || home.canonicalize().is_ok_and(|real| dir == real))
}

/// A refusal asks from both sides, because the gate judges the refused file's parent: an approval
/// for `<trunk>/.git/config` widens the run by `<trunk>/.git`.
pub(crate) fn protected(sandbox: Option<&yi_tools::Sandbox>, dir: &Path) -> bool {
    is_home(dir)
        || (sandbox.into_iter()).any(|sandbox| holds_a_closed_git_dir(sandbox, dir))
        || never_widened(sandbox).iter().any(|guarded| {
            let real = guarded.canonicalize().unwrap_or_else(|_| guarded.clone());
            // Invariant: a `.git` pointer guards itself; granting the tree around it opens no
            // store, and the deny still outranks the grant.
            let pointer = guarded.file_name() == Some(".git".as_ref()) && !guarded.is_dir();
            [guarded, &real]
                .iter()
                .any(|guarded| dir.starts_with(guarded) || (!pointer && guarded.starts_with(dir)))
        })
}

/// A grant asks only at or below: a deny outranks the grant around it. Invariant: `$HOME` and
/// `~/.yi` carry no deny, so a directory above them is refused, or `--allow-write /` opens all home.
pub(crate) fn protected_from_grant(sandbox: Option<&yi_tools::Sandbox>, dir: &Path) -> bool {
    // With no profile nothing is contained, so no grant widens anything and none is refused.
    (sandbox.is_some() && (is_home(dir) || above_home(dir)))
        || (sandbox.into_iter()).any(|sandbox| holds_a_closed_git_dir(sandbox, dir))
        || never_widened(sandbox).iter().any(|guarded| {
            let real = guarded.canonicalize().unwrap_or_else(|_| guarded.clone());
            dir.starts_with(guarded) || dir.starts_with(&real)
        })
}

#[cfg(test)]
mod tests {
    use super::{job_sandbox, protected, protected_from_grant};
    use std::path::{Path, PathBuf};

    fn profile(tree: &str) -> yi_tools::Sandbox {
        yi_tools::Sandbox::for_workspace(Path::new(tree), Path::new("/nonexistent-home"), None)
    }

    /// Dies with a `.git` that is no directory guarding every directory above it: `--allow-write`
    /// on a parent of a non-repository cwd exited 2 naming protection that was not real.
    #[test]
    fn a_pointer_guards_itself_and_not_the_trees_above_it() {
        let sandbox = profile("/nonexistent-tree/sub");
        assert!(!protected(Some(&sandbox), Path::new("/nonexistent-tree")));
        assert!(!protected(
            Some(&sandbox),
            Path::new("/nonexistent-tree/sub")
        ));
        assert!(protected(
            Some(&sandbox),
            &PathBuf::from("/nonexistent-tree/sub/.git/x")
        ));
    }

    /// A lane-shaped profile: a worktree whose `.git` is a pointer into a common dir's admin dir.
    fn lane_profile(root: &Path) -> Option<yi_tools::Sandbox> {
        let common = root.join("common");
        let admin = common.join("worktrees/lane");
        std::fs::create_dir_all(&admin).ok()?;
        std::fs::write(admin.join("HEAD"), "ref: refs/heads/yi/s-one\n").ok()?;
        std::fs::write(admin.join("commondir"), "../..\n").ok()?;
        std::fs::write(common.join("HEAD"), "ref: refs/heads/main\n").ok()?;
        let lane = root.join("lane");
        std::fs::create_dir_all(&lane).ok()?;
        std::fs::write(lane.join(".git"), format!("gitdir: {}\n", admin.display())).ok()?;
        Some(yi_tools::Sandbox::for_workspace(
            &lane,
            &root.join("home"),
            None,
        ))
    }

    /// Dies with the closed-git-dir arm untested on `protected`: a refusal under a lane's common
    /// git dir is then offered as an approval, and the widening hands back the refs it took away.
    #[test]
    fn a_lanes_common_git_dir_is_protected() {
        let root = std::env::temp_dir().join(format!("yi-kept-lane-{}", std::process::id()));
        let Some(sandbox) = lane_profile(&root) else {
            return;
        };
        let common = root.join("common");
        assert!(
            protected(Some(&sandbox), &common.join("refs/heads/main")),
            "a path inside the closed common dir is protected"
        );
        assert!(
            protected(Some(&sandbox), &common),
            "and so is the directory that holds it"
        );
        assert!(
            !protected(Some(&sandbox), &root.join("lane")),
            "the lane's own worktree is not"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Dies with a grant judged from both sides: `--allow-write .` in a checkout exited 2 naming
    /// protection that was not real, while the deny outranks any grant there anyway.
    #[test]
    fn a_grant_of_the_tree_around_a_denial_is_taken() {
        let sandbox = yi_tools::Sandbox {
            writable: vec![PathBuf::from("/repo")],
            deny_read: Vec::new(),
            deny_write: vec![PathBuf::from("/repo/.git/config")],
            sealed: Vec::new(),
            host_owned: Vec::new(),
            spared: Vec::new(),
            walled: Vec::new(),
            scope: None,
            loopback: None,
        };
        assert!(
            protected(Some(&sandbox), Path::new("/repo")),
            "a refusal names the tree an approval would widen"
        );
        assert!(!protected_from_grant(Some(&sandbox), Path::new("/repo")));
        assert!(protected_from_grant(
            Some(&sandbox),
            Path::new("/repo/.git/config")
        ));
    }

    /// Dies with a kernel's `bash()` job held to the scope as the kernel booted: a folder the
    /// scope names made since stayed shut, and one swapped for a link to the tree stayed open.
    #[test]
    fn a_job_takes_the_scope_as_the_tree_stands_when_it_starts()
    -> Result<(), Box<dyn std::error::Error>> {
        let made = std::env::temp_dir().join(format!("yi-job-scope-{}", std::process::id()));
        std::fs::create_dir_all(&made)?;
        let tree = made.canonicalize()?;
        let events = tokio::sync::broadcast::channel(4).0;
        let broker = super::PermissionBroker::new(
            crate::PermissionMode::Auto,
            tree.clone(),
            Vec::new(),
            None,
            events,
        );
        broker.grant_scope("docs/**")?;
        let fresh = yi_tools::Sandbox::for_workspace(&tree, &tree.join("home"), None);
        let boot = job_sandbox(Some(&broker), fresh, &tree)?;
        std::fs::create_dir_all(tree.join("docs"))?;
        let job = job_sandbox(Some(&broker), boot.clone(), &tree)?;
        let opened =
            boot.scope_refuses(&tree.join("docs/x")) && !job.scope_refuses(&tree.join("docs/x"));
        std::fs::remove_dir(tree.join("docs"))?;
        std::os::unix::fs::symlink(".", tree.join("docs"))?;
        let linked = job_sandbox(Some(&broker), job.clone(), &tree)?;
        let shut = linked.scope_refuses(&tree.join("x"));
        std::fs::remove_dir_all(&tree)?;
        assert!(
            opened,
            "a folder made since the boot stayed shut to the next job"
        );
        assert!(
            shut,
            "a scope folder swapped for a link still opened the tree to the next job"
        );
        Ok(())
    }

    /// Dies with a kept write grant judged against the wall as launched: a grant inside a
    /// worktree made after launch, under a folder the wall closes there, was still admitted.
    #[test]
    fn a_kept_grant_in_a_worktree_made_after_launch_meets_the_wall_there()
    -> Result<(), Box<dyn std::error::Error>> {
        let made = std::env::temp_dir().join(format!("yi-kept-copy-{}", std::process::id()));
        let repo = made.join("project");
        std::fs::create_dir_all(repo.join("deploy"))?;
        let (made, repo) = (made.canonicalize()?, repo.canonicalize()?);
        let git = |args: &[&str]| {
            let who = ["-c", "user.name=t", "-c", "user.email=t@t"];
            crate::lane::git(&repo, &[&who[..], args].concat())
        };
        std::fs::write(repo.join("deploy/keep"), "k\n")?;
        git(&["init", "-q", "-b", "main"])?;
        git(&["add", "deploy"])?;
        git(&["commit", "-qm", "first"])?;
        let given = serde_json::json!({"deny_write": ["deploy"]});
        let wall = crate::wall::Wall::from_kwargs(given.as_object().ok_or("object")?, &repo)?;
        let wall = wall.launched()?;
        let later = made.join("later");
        git(&[
            "worktree",
            "add",
            "-q",
            "--detach",
            &later.display().to_string(),
        ])?;
        let grant = yi_permission::write_grant(&later.join("deploy"));
        let rule = serde_json::json!({
            "id": 1, "kind": "command", "canonical": grant.canonical,
            "displayIdentity": grant.label, "decision": "allow", "generation": 1
        });
        let rule: yi_types::permission::SessionPermissionRule = serde_json::from_value(rule)?;
        let sandbox = yi_tools::Sandbox::for_workspace(&repo, &made.join("home"), None);
        let events = tokio::sync::broadcast::channel(4).0;
        let broker = super::PermissionBroker::new(
            crate::PermissionMode::Auto,
            repo.clone(),
            Vec::new(),
            None,
            events,
        )
        .with_sandbox(Some(sandbox));
        let admitted = broker.admits(&rule, &wall);
        let open = broker.admits(&rule, &crate::wall::Wall::default());
        std::fs::remove_dir_all(&made)?;
        assert!(
            !admitted,
            "a grant the wall closes in a later worktree was kept"
        );
        assert!(open, "with no wall the grant holds");
        Ok(())
    }

    /// Dies with a scope-only run whose copies list cannot be read giving a kernel `bash()` job
    /// the scope at its own tree alone: the job then wrote, in another copy, what the scope refuses.
    #[test]
    fn a_kernel_job_under_a_scope_it_cannot_hold_everywhere_is_refused()
    -> Result<(), Box<dyn std::error::Error>> {
        let made = std::env::temp_dir().join(format!("yi-kept-scope-{}", std::process::id()));
        let repo = made.join("project");
        std::fs::create_dir_all(&repo)?;
        let (made, repo) = (made.canonicalize()?, repo.canonicalize()?);
        let git = |args: &[&str]| {
            let who = ["-c", "user.name=t", "-c", "user.email=t@t"];
            crate::lane::git(&repo, &[&who[..], args].concat())
        };
        git(&["init", "-q", "-b", "main"])?;
        git(&["commit", "-q", "--allow-empty", "-m", "first"])?;
        git(&[
            "worktree",
            "add",
            "-q",
            "--detach",
            &made.join("w").display().to_string(),
        ])?;
        let gitdir = repo.join(".git/worktrees/w/gitdir");
        std::fs::remove_file(&gitdir)?;
        std::fs::create_dir(&gitdir)?;
        let sandbox = yi_tools::Sandbox::for_workspace(&repo, &made.join("home"), None);
        let events = tokio::sync::broadcast::channel(4).0;
        let broker = super::PermissionBroker::new(
            crate::PermissionMode::Auto,
            repo.clone(),
            Vec::new(),
            None,
            events,
        )
        .with_sandbox(Some(sandbox.clone()));
        broker.grant_scope("src/**")?;
        let job = job_sandbox(Some(&broker), sandbox, &repo);
        std::fs::remove_dir_all(&made)?;
        let why = job.err().unwrap_or_default();
        assert!(
            why.contains("could not be read") && why.contains("refused"),
            "{why}"
        );
        Ok(())
    }

    #[test]
    fn yolo_runs_a_compound_that_leaves_the_sandbox_outside()
    -> Result<(), Box<dyn std::error::Error>> {
        let made = std::env::temp_dir().join(format!("yi-yolo-sandbox-{}", std::process::id()));
        std::fs::create_dir_all(&made)?;
        let cwd = made.canonicalize()?;
        let sandbox = yi_tools::Sandbox::for_workspace(&cwd, &made.join("home"), None);
        let events = tokio::sync::broadcast::channel(4).0;
        let broker = super::PermissionBroker::new(
            crate::PermissionMode::Yolo,
            cwd,
            Vec::new(),
            None,
            events,
        )
        .with_sandbox(Some(sandbox));
        let outcome = broker.allowed_outcome(
            Some("curl -s https://example.com && echo ok"),
            None,
            false,
            "allowed by yolo mode".to_owned(),
        )?;
        std::fs::remove_dir_all(&made)?;
        assert_eq!(
            outcome.containment,
            crate::permission::Containment::Uncontained
        );
        Ok(())
    }
}
