//! A launch wall held in every working copy of its repository (apex/yi#2589).

use std::path::{Path, PathBuf};

use super::{Launched, Wall, real};

impl Wall {
    /// This launch wall held in every working copy of each repository its entries lie in, read
    /// off the disk now, so a lane slot or fork tree made since launch is walled (#2589).
    #[must_use]
    pub(crate) fn everywhere(self, pool: Option<&(PathBuf, Vec<PathBuf>)>) -> Self {
        if !self.binding() {
            return self;
        }
        match self.clone().in_every_copy(pool) {
            Ok(wall) => wall,
            Err(why) => Self {
                binding: Launched(
                    self.binding.0.clone(),
                    self.binding.1.clone(),
                    Some(why.into()),
                    self.binding.3.clone(),
                ),
                ..self
            },
        }
    }

    /// The entries a copy is mapped from: the launch's own, a child's with its parents', so a
    /// call maps a few entries rather than every copy mapped before.
    pub(super) fn mapped_from(&self) -> [Vec<PathBuf>; 2] {
        match (&self.binding.3, &self.binding.1) {
            (Some(from), _) => from.as_ref().clone(),
            (None, Some(given)) => [given.0.clone(), given.1.clone()],
            (None, None) => [self.deny_write.clone(), self.deny_read.clone()],
        }
    }

    /// Why this wall's copies could not be listed, which refuses every call it gates.
    pub(crate) fn unlisted(&self) -> Option<&str> {
        self.binding.2.as_deref().map(String::as_str)
    }

    /// Each entry, as the launch gave it when journaled, mapped into every working copy of its
    /// repository and into a lane pool's slot folders, made or not, where `pool` names it.
    pub(super) fn in_every_copy(
        mut self,
        pool: Option<&(PathBuf, Vec<PathBuf>)>,
    ) -> Result<Self, String> {
        let whole = self.binding() && self.unjudged().is_none();
        let given = self.mapped_from();
        let mut repos: Vec<Vec<PathBuf>> = Vec::new();
        let mut mapped: [Vec<PathBuf>; 2] = [Vec::new(), Vec::new()];
        for (side, list) in given.iter().enumerate() {
            for entry in list {
                // Incident: each entry listed the worktrees again, 146 copies in all per call.
                let mut hit = placed(&repos, entry);
                if hit.is_none() {
                    let entry = real(entry);
                    if let Some((common, copies)) = yi_permission::worktrees(&entry)? {
                        let ours = |(repo, _): &&(PathBuf, Vec<PathBuf>)| {
                            real(&repo.join(".git")) == common
                        };
                        let slots = pool
                            .filter(ours)
                            .into_iter()
                            .flat_map(|(_, slots)| slots.clone());
                        repos.push(copies.into_iter().chain(slots).collect());
                    }
                    hit = placed(&repos, &entry);
                }
                if let (Some((copies, rel)), Some(out)) = (hit, mapped.get_mut(side)) {
                    out.extend(copies.iter().map(|copy| copy.join(&rel)));
                }
            }
        }
        let [write, read] = mapped;
        for (list, more) in [(&mut self.deny_write, write), (&mut self.deny_read, read)] {
            let mut seen: std::collections::HashSet<PathBuf> = list.iter().cloned().collect();
            list.extend(more.into_iter().filter(|path| seen.insert(path.clone())));
        }
        if whole {
            let judged = Some(std::sync::Arc::new(self.deny_read.clone()));
            self.binding = Launched(judged, self.binding.1.clone(), None, self.binding.3.clone());
        }
        Ok(self)
    }

    /// [`Wall::fence`] after [`Wall::everywhere`], asking `pool` for the lane slots only when
    /// this is a launch wall, so an unwalled start runs no git for it.
    pub(crate) fn fence_at(
        &self,
        profile: &mut yi_tools::Sandbox,
        pool: impl FnOnce() -> Option<(PathBuf, Vec<PathBuf>)>,
    ) -> Result<(), String> {
        let pool = self.binding().then(pool).flatten();
        self.clone().everywhere(pool.as_ref()).fence(profile)
    }

    /// Adds this wall's entries to a contained command's profile; refused, adding nothing, for a
    /// wall whose copies could not be listed, whose profile would hold only part of it.
    pub(crate) fn fence(&self, profile: &mut yi_tools::Sandbox) -> Result<(), String> {
        if let Some(why) = self.unlisted() {
            return Err(format!(
                "the launch wall holds in every working copy of this repository, and git's list of them could not be read ({why}), so this command is refused rather than run under part of it"
            ));
        }
        profile.deny_write.extend_from_slice(&self.deny_write);
        profile.walled.extend_from_slice(&self.deny_write);
        profile.deny_read.extend_from_slice(&self.deny_read);
        Ok(())
    }
}

/// A session's wall and scope put into a profile as each use builds it, so a list that could
/// not be read refuses that use and the next use reads it again.
pub(crate) type Fence =
    std::sync::Arc<dyn Fn(&mut yi_tools::Sandbox) -> Result<(), String> + Send + Sync>;

/// The [`Fence`] of a session working in `cwd` with lanes under `home`, `slots` of them.
pub(crate) fn session_fence(
    wall: Wall,
    broker: Option<std::sync::Arc<crate::permission::PermissionBroker>>,
    (home, cwd, slots): (PathBuf, PathBuf, u8),
) -> Fence {
    std::sync::Arc::new(move |profile| {
        let pool = || crate::lane::slot_folders(&home, &cwd, slots);
        wall.fence_at(profile, pool)?;
        *profile = crate::permission::rescoped(broker.as_deref(), profile.clone(), &cwd)?;
        Ok(())
    })
}

/// The copies of the known repository holding `entry`, and its path under the deepest one, so a
/// worktree nested inside the checkout places it from its own top.
fn placed<'a>(repos: &'a [Vec<PathBuf>], entry: &Path) -> Option<(&'a [PathBuf], PathBuf)> {
    let under = repos.iter().flat_map(|copies| {
        let rel = |copy: &PathBuf| entry.strip_prefix(copy).ok().map(Path::to_path_buf);
        copies
            .iter()
            .filter_map(rel)
            .map(move |rel| (copies.as_slice(), rel))
    });
    under.min_by_key(|(_, rel)| rel.components().count())
}

#[cfg(test)]
mod tests {
    use super::super::Wall;
    use std::path::{Path, PathBuf};

    fn git(at: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
        let who = ["-c", "user.name=t", "-c", "user.email=t@t"];
        Ok(crate::lane::git(at, &[&who[..], args].concat())?)
    }

    fn covers(grants: &[PathBuf], path: &Path) -> bool {
        grants.iter().any(|grant| path.starts_with(grant))
    }

    /// Dies with a launch wall's copies read once at launch, on the forge's layout (the home and
    /// the repository inside the temp folder): a fork tree added since, and a lane slot not yet
    /// made, went unwalled for the tools and for the profile a contained command runs under.
    #[test]
    fn a_launch_wall_names_every_copy_as_the_disk_stands() -> Result<(), Box<dyn std::error::Error>>
    {
        let made = std::env::temp_dir().join(format!("yi-wall-every-{}", std::process::id()));
        let repo = made.join("run/project");
        std::fs::create_dir_all(&repo)?;
        let (repo, home) = (repo.canonicalize()?, made.canonicalize()?.join("run/home"));
        git(&repo, &["init", "-q", "-b", "main"])?;
        std::fs::write(repo.join("deploy.yml"), "kept\n")?;
        git(&repo, &["add", "deploy.yml"])?;
        git(&repo, &["commit", "-qm", "deploy"])?;
        let (lanes, kid) = (home.join(".yi/lanes/pool"), home.join(".yi/forks/kid"));
        let add = |tree: &Path, branch: &str| {
            let at = tree.display().to_string();
            git(&repo, &["worktree", "add", "-q", "-b", branch, &at])
        };
        add(&lanes.join("0"), "t/0")?;
        let given = serde_json::json!({"deny_read": ["secrets.env"], "deny_write": ["deploy.yml"]});
        let given = given.as_object().cloned().unwrap_or_default();
        let wall = Wall::from_kwargs(&given, &repo)?.launched()?;
        let launched = wall.deny_write.contains(&lanes.join("0/deploy.yml"));
        add(&kid, "t/kid")?;
        let pool = (repo.clone(), vec![lanes.join("0"), lanes.join("1")]);
        let now = wall.clone().everywhere(Some(&pool));
        let unbound = Wall::from_kwargs(&given, &repo)?;
        let still = unbound.clone().everywhere(Some(&pool)) == unbound;
        let mut profile = yi_tools::Sandbox::for_workspace(&repo, &home, None);
        profile.writable.push(made.canonicalize()?);
        now.fence(&mut profile)?;
        let (writes, reads) = (profile.write_grants(None), profile.read_grants(None));
        std::fs::remove_dir_all(&made)?;
        assert!(
            launched,
            "the launch missed a slot it could see: {:?}",
            wall.deny_write
        );
        for tree in [&kid, &lanes.join("1")] {
            assert!(
                now.deny_read.contains(&tree.join("secrets.env")),
                "{:?}",
                now.deny_read
            );
            assert!(
                now.deny_write.contains(&tree.join("deploy.yml")),
                "{:?}",
                now.deny_write
            );
        }
        assert!(!wall.deny_write.contains(&kid.join("deploy.yml")));
        assert!(still, "a wall no launch set was mapped");
        assert!(!covers(&writes, &kid.join("deploy.yml")), "{writes:?}");
        assert!(!covers(&reads, &kid.join("secrets.env")), "{reads:?}");
        // Invariant: on Linux a folder holding a walled copy is granted child by child, so
        // the existing file stays writable and a new direct child of the fork tree does not.
        assert!(covers(&writes, &kid.join(".git")), "{writes:?}");
        assert!(!covers(&writes, &kid.join("new.txt")), "{writes:?}");
        Ok(())
    }

    /// Dies with an unreadable worktree list judged as a short one: a walled session whose
    /// repository's list breaks mid-run gated calls and built profiles against part of it, and a
    /// launch against it started; both are refused, naming the list.
    #[test]
    fn an_unreadable_worktree_list_refuses_the_launch_and_every_call()
    -> Result<(), Box<dyn std::error::Error>> {
        let made = std::env::temp_dir().join(format!("yi-wall-unlisted-{}", std::process::id()));
        let repo = made.join("project");
        std::fs::create_dir_all(&repo)?;
        let repo = repo.canonicalize()?;
        git(&repo, &["init", "-q", "-b", "main"])?;
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"])?;
        let tree = made.join("w").display().to_string();
        git(&repo, &["worktree", "add", "-q", "--detach", &tree])?;
        let given = serde_json::json!({"deny_read": ["secrets.env"]});
        let given = given.as_object().cloned().unwrap_or_default();
        let wall = Wall::from_kwargs(&given, &repo)?.launched()?;
        let gitdir = repo.join(".git/worktrees/w/gitdir");
        std::fs::remove_file(&gitdir)?;
        std::fs::create_dir(&gitdir)?;
        let now = wall.clone().everywhere(None);
        let lift = super::super::table::LAUNCHED;
        let gated = now.table.gate("read", "read", &now, lift);
        let fenced = now.fence(&mut yi_tools::Sandbox::for_workspace(&repo, &made, None));
        let relaunched = Wall::from_kwargs(&given, &repo)?.launched().map(|_| ());
        std::fs::remove_dir_all(&made)?;
        assert!(
            gated.is_some_and(|why| why.contains("could not be read")),
            "the call was gated against part of the list"
        );
        assert!(
            fenced.is_err(),
            "a profile was built against part of the list"
        );
        let refused = relaunched
            .err()
            .map(|why| why.to_string())
            .unwrap_or_default();
        assert!(refused.contains("could not be read"), "{refused}");
        Ok(())
    }

    /// Dies with two bare repositories in one folder grouped as one: the second's copies were
    /// never listed, so its entry went unwalled in its other worktree.
    #[test]
    fn two_bare_repositories_in_one_folder_keep_their_own_copies()
    -> Result<(), Box<dyn std::error::Error>> {
        let made = std::env::temp_dir().join(format!("yi-wall-bare-{}", std::process::id()));
        std::fs::create_dir_all(&made)?;
        let made = made.canonicalize()?;
        let mut trees = Vec::new();
        for name in ["a", "b"] {
            let seed = made.join(format!("seed-{name}"));
            std::fs::create_dir_all(&seed)?;
            git(&seed, &["init", "-q", "-b", "main"])?;
            git(&seed, &["commit", "-q", "--allow-empty", "-m", "first"])?;
            let bare = made.join(format!("{name}.git")).display().to_string();
            git(
                &made,
                &["clone", "-q", "--bare", &seed.display().to_string(), &bare],
            )?;
            for copy in [1, 2] {
                let at = made.join(format!("{name}{copy}"));
                git(
                    Path::new(&bare),
                    &[
                        "worktree",
                        "add",
                        "-q",
                        "--detach",
                        &at.display().to_string(),
                    ],
                )?;
                trees.push(at);
            }
        }
        let given = serde_json::json!({"deny_write": [trees[0].join("x"), trees[2].join("x")]});
        let given = given.as_object().cloned().unwrap_or_default();
        let wall = Wall::from_kwargs(&given, &made)?.launched()?;
        std::fs::remove_dir_all(&made)?;
        for tree in &trees {
            assert!(
                wall.deny_write.contains(&tree.join("x")),
                "{}: {:?}",
                tree.display(),
                wall.deny_write
            );
        }
        Ok(())
    }

    /// Dies with a list unreadable as the session is wired turning its profile into none for the
    /// session's life: spec checks ran unconfined and the kernel named a missing sandbox. Each use
    /// now refuses naming the list, and the next use, once it reads, is fenced.
    #[test]
    fn a_fence_that_cannot_be_built_refuses_each_use_and_holds_once_it_can()
    -> Result<(), Box<dyn std::error::Error>> {
        let made = std::env::temp_dir().join(format!("yi-wall-refence-{}", std::process::id()));
        let repo = made.join("project");
        std::fs::create_dir_all(&repo)?;
        let (made, repo) = (made.canonicalize()?, repo.canonicalize()?);
        git(&repo, &["init", "-q", "-b", "main"])?;
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"])?;
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                &made.join("w").display().to_string(),
            ],
        )?;
        let given = serde_json::json!({"deny_read": ["secrets.env"]});
        let wall = Wall::from_kwargs(given.as_object().ok_or("object")?, &repo)?.launched()?;
        let fence = super::session_fence(wall, None, (made.join("home"), repo.clone(), 1));
        let gitdir = repo.join(".git/worktrees/w/gitdir");
        let kept = std::fs::read_to_string(&gitdir)?;
        std::fs::remove_file(&gitdir)?;
        std::fs::create_dir(&gitdir)?;
        let base = yi_tools::Sandbox::for_workspace(&repo, &made.join("home"), None);
        let options = crate::kernel::KernelServiceOptions {
            cwd: repo.clone(),
            home: made.join("home"),
            session_dir: None,
            family_dir: None,
            host: std::sync::Arc::new(crate::kernel::HostRegistry::default()),
            on_restore: None,
            on_boot: None,
            sandbox: Some(base),
            snapshot_key: None,
            per_session_state: false,
            cell_ceiling: None,
        };
        let kernel = crate::kernel::KernelService::new(options).with_fence(fence);
        let refused = kernel.profile().err().unwrap_or_default();
        let landed = made.join("ran");
        let check =
            yi_types::spec::CheckCommand::try_from(format!("touch {}", landed.display()).as_str())?;
        let kind = yi_types::spec::RunKind::Run;
        let timeout = std::time::Duration::from_secs(30);
        let run = crate::spec::run::run_check(&check, &repo, timeout, kind, Err(&refused), None);
        std::fs::remove_dir_all(&gitdir)?;
        std::fs::write(&gitdir, kept)?;
        let fenced = kernel.profile()?.ok_or("no profile")?;
        let ran = landed.exists();
        std::fs::remove_dir_all(&made)?;
        assert!(
            refused.contains("could not be read") && refused.contains("gitdir"),
            "{refused}"
        );
        let named = matches!(&run.outcome, yi_types::spec::Outcome::NotRun(yi_types::spec::NotRun::Spawn { error }) if *error == refused);
        assert!(named && !ran, "the check ran unfenced: {:?}", run.outcome);
        assert!(
            fenced.deny_read.contains(&made.join("w/secrets.env")),
            "{:?}",
            fenced.deny_read
        );
        Ok(())
    }
}
