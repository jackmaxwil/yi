//! What writes a folder somebody works in: one at a time for a folder, ended by nobody but a
//! person, and what a git that ended early left there.

use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use yi_types::edits::EditsKind;
use yi_types::text::plural;

use super::{LaneError, PLUMBING_CAP, git};
use crate::commit::{changed_since, let_write, put_right, surely};

/// How long a git asked to stop has to take its lock file away before it is killed.
const GRACE: Duration = Duration::from_secs(2);

/// How long a press waits for a folder another writes. Incident: of thirty replaces made two at a
/// time in one folder, fifteen were refused for a merge that was not there.
const WAIT: Duration = Duration::from_secs(3);

const PAUSE: Duration = Duration::from_millis(20);

/// Files named where a git stopped part way; the list on disk has them all.
const NAMED: usize = 10;

/// What a git is about to write: the commit it brings in, and each path with whether it is new.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Incoming {
    goal: String,
    paths: Vec<(bool, String)>,
}

impl Incoming {
    pub(crate) fn goal(&self) -> &str {
        &self.goal
    }

    /// Kept in the lock file after git's pid, so any host can say what a git was at.
    fn note(&self) -> String {
        let paths = self.paths.iter();
        let paths = paths.map(|(new, path)| format!("\0{}{path}", if *new { 'A' } else { 'M' }));
        [self.goal.clone()].into_iter().chain(paths).collect()
    }

    fn read(kept: &str) -> Option<(u32, Self)> {
        let mut fields = kept.split('\0');
        let pid = fields.next()?.parse().ok()?;
        let goal = fields.next()?.to_owned();
        let path = |field: &str| {
            let new = field.strip_prefix('A');
            Some((new.is_some(), new.or(field.strip_prefix('M'))?.to_owned()))
        };
        let paths = fields.filter_map(path).collect();
        Some((pid, Self { goal, paths }))
    }
}

/// What holds a folder, by the word its lock file has for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum By {
    Merge,
    Commit,
    Push,
    Replace,
    PutBack,
    Rename,
    Fix,
    Format,
    /// What puts one of these back, or a kind this Yi does not know.
    Change,
    /// A Yi that writes no word there, or one this one does not know.
    Other,
}

impl By {
    const NAMED: [Self; 9] = [
        Self::Merge,
        Self::Commit,
        Self::Push,
        Self::Replace,
        Self::PutBack,
        Self::Rename,
        Self::Fix,
        Self::Format,
        Self::Change,
    ];

    /// What a set of edits asked for as `what` holds the folder for; a replace names nothing.
    pub(crate) fn of(what: Option<&EditsKind>) -> Self {
        match what {
            None => Self::Replace,
            Some(EditsKind::Rename) => Self::Rename,
            Some(EditsKind::Fix) => Self::Fix,
            Some(EditsKind::Format) => Self::Format,
            Some(EditsKind::Undo | EditsKind::Other(_)) => Self::Change,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Commit => "commit",
            Self::Push => "push",
            Self::Replace => "replace",
            Self::PutBack => "put back",
            Self::Rename => "rename",
            Self::Fix => "fix",
            Self::Format => "format",
            Self::Change => "change",
            Self::Other => "",
        }
    }

    fn read(kept: &str) -> Self {
        let git = Incoming::read(kept).map(|_| Self::Merge);
        let mut named = Self::NAMED.into_iter();
        git.or_else(|| named.find(|by| by.word() == kept))
            .unwrap_or(Self::Other)
    }

    pub(crate) fn runs_in(self, at: &Path) -> String {
        match self {
            Self::Other => format!("Another Yi is at work in {}.", at.display()),
            by => format!("A {} is running in {}.", by.word(), at.display()),
        }
    }
}

/// The right to write the folder `at`, for as long as this or a git run with it lives.
pub(crate) struct Held {
    at: PathBuf,
    file: PathBuf,
    lock: File,
    /// How many put-back settings this process had logged before the folder was asked for.
    before: usize,
}

impl Drop for Held {
    /// Incident: a daemon that a merge driver left had git's stdin, and with it the folder's lock.
    fn drop(&mut self) {
        let _goes_with_the_file_then = self.lock.unlock();
    }
}

fn lock_of(home: &Path, at: &Path) -> (PathBuf, PathBuf) {
    let at = at.canonicalize().unwrap_or_else(|_| at.to_path_buf());
    let name = yi_types::draft::hash(at.as_os_str().as_encoded_bytes());
    let dir = crate::draft::drafts_dir(home).with_file_name("merges");
    (dir.join(name).with_extension("lock"), at)
}

/// The folder once it is let go, or what still holds it. Incident: a second press of Merge ran
/// beside the first, and its index said that the 400 files just brought in were deleted.
pub(crate) fn hold(home: &Path, at: &Path, by: By) -> Result<Result<Held, By>, String> {
    hold_while(home, at, by, |_| true)
}

/// [`hold`], telling `waits` what has the folder at each try; it gives up once that says no.
pub(crate) fn hold_while(
    home: &Path,
    at: &Path,
    by: By,
    mut waits: impl FnMut(By) -> bool,
) -> Result<Result<Held, By>, String> {
    let (begun, before) = (Instant::now(), yi_tools::restored_since(0).len());
    loop {
        if let Some(held) = take(home, at, by, before)? {
            return Ok(Ok(held));
        }
        let kept = std::fs::read_to_string(lock_of(home, at).0).unwrap_or_default();
        // A git writes for as long as it needs, so a second merge that meets one is told at once.
        let twice = by == By::Merge && Incoming::read(&kept).is_some();
        let has = By::read(&kept);
        if twice || begun.elapsed() > WAIT || !waits(has) {
            return Ok(Err(has));
        }
        std::thread::sleep(PAUSE);
    }
}

fn locked(file: &Path) -> Result<Option<File>, String> {
    let lock = yi_session::try_lock_file(file);
    let lock = lock.map_err(|error| format!("{} is not reachable: {error}", file.display()))?;
    Ok(lock.ok())
}

/// None while another holds the folder.
fn take(home: &Path, at: &Path, by: By, before: usize) -> Result<Option<Held>, String> {
    let (file, at) = lock_of(home, at);
    let Some(lock) = locked(&file)? else {
        return Ok(None);
    };
    let held = Held {
        at,
        file,
        lock,
        before,
    };
    held.says(by).map_err(|error| error.to_string())?;
    if by == By::Merge {
        put_right(&held.at);
    }
    Ok(Some(held))
}

/// What holds the folder now, for a mere look at it. Incident: a look that took the folder to find
/// out refused 11 of 750 commits.
pub(crate) fn holder(home: &Path, at: &Path) -> Result<Option<By>, String> {
    let (file, _) = lock_of(home, at);
    if locked(&file)?.is_some() {
        return Ok(None);
    }
    let read = || std::fs::read_to_string(&file).unwrap_or_default();
    let mut kept = read();
    if kept.is_empty() {
        // Its holder may not have said yet what it does.
        std::thread::sleep(PAUSE);
        kept = read();
    }
    Ok(Some(By::read(&kept)))
}

/// Ends the git that writes `at`, whoever began it, and takes the folder; with what that git was
/// at when there was one.
pub(crate) fn stop(home: &Path, at: &Path) -> Result<(Held, Option<Incoming>), String> {
    let (file, _) = lock_of(home, at);
    let before = yi_tools::restored_since(0).len();
    let mut asked: Option<(Instant, Incoming)> = None;
    loop {
        if let Some(held) = take(home, at, By::Merge, before)? {
            return Ok((held, asked.map(|(_, was)| was)));
        }
        // Invariant: a pid in the file is that of the git that holds the lock.
        let kept = std::fs::read_to_string(&file).unwrap_or_default();
        // Its own Stop ends it, and puts the folder in order as it goes.
        if let by @ (By::Commit | By::Push) = By::read(&kept) {
            return Err(by.runs_in(at));
        }
        if let Some((pid, was)) = Incoming::read(&kept) {
            let signal = match &asked {
                None => Some(yi_tools::Signal::Term),
                Some((since, _)) => (since.elapsed() > GRACE).then_some(yi_tools::Signal::Kill),
            };
            if let Some(signal) = signal {
                let _gone_already = yi_tools::group_signal(signal, pid);
                asked = Some((Instant::now(), was));
            }
        }
        std::thread::sleep(PAUSE);
    }
}

fn listed(text: &str) -> impl Iterator<Item = &str> {
    text.split('\0').filter(|field| !field.is_empty())
}

impl Held {
    /// Over what a host that died left there: a stop would take its pid for this holder's git.
    fn says(&self, by: By) -> std::io::Result<()> {
        use std::io::{Seek as _, Write as _};
        self.lock.set_len(0)?;
        (&self.lock).rewind()?;
        (&self.lock).write_all(by.word().as_bytes())
    }

    /// The settings of this repository that were put back since the folder was taken, in words.
    pub(crate) fn put_back(&self) -> Option<String> {
        changed_since(&self.at, self.before)
    }

    fn git(&self, args: &[&str]) -> Result<String, LaneError> {
        git(&self.at, args)
    }

    /// What bringing in `goal`, the two sides of `diff`, writes; or why it would write over
    /// something git does not keep, which git itself does with a file it is told to ignore.
    pub(crate) fn incoming(&self, goal: &str, diff: &[&str]) -> Result<Incoming, String> {
        let failed = |error: LaneError| error.to_string();
        let names = ["diff", "--name-status", "--no-renames", "-z"];
        let rows = self.git(&[&names[..], diff].concat()).map_err(failed)?;
        let changed = self.changed().map_err(failed)?;
        let mut fields = listed(&rows);
        let mut paths = Vec::new();
        while let Some((letter, path)) = fields.next().zip(fields.next()) {
            paths.push((letter == "A", path.to_owned()));
        }
        // In small letters, as a file renamed to other capitals is on disk by both names on a Mac.
        let tracked = paths.iter().filter(|(new, _)| !new);
        let tracked: HashSet<String> = tracked.map(|(_, path)| path.to_lowercase()).collect();
        for (new, path) in &paths {
            if !new && changed.contains(path) {
                return Err(format!(
                    "{path} has changes that are not committed. Commit them first."
                ));
            }
            if let Some(name) = new.then(|| self.in_the_way(path, &tracked)).flatten() {
                return Err(format!(
                    "{name} is in {} but not in git, and a file of that name comes in. Move it away first.",
                    self.at.display()
                ));
            }
        }
        let goal = goal.to_owned();
        Ok(Incoming { goal, paths })
    }

    /// What stands where the new file `path` goes, or where a folder on the way to it does.
    fn in_the_way(&self, path: &str, tracked: &HashSet<String>) -> Option<String> {
        let kind = |path: &Path| std::fs::symlink_metadata(self.at.join(path)).ok();
        if kind(Path::new(path)).is_some_and(|found| found.is_dir()) {
            let others = ["--literal-pathspecs", "ls-files", "--others", "-z", "--"];
            let others = self.git(&[&others[..], &[path]].concat()).ok()?;
            return listed(&others).next().map(str::to_owned);
        }
        let above = Path::new(path).ancestors().filter_map(Path::to_str);
        let mut above =
            above.filter(|name| !name.is_empty() && !tracked.contains(&name.to_lowercase()));
        let stands = |name: &&str| kind(Path::new(name)).is_some_and(|found| !found.is_dir());
        above.find(stands).map(str::to_owned)
    }

    fn changed(&self) -> Result<HashSet<String>, LaneError> {
        let names = self.git(&["diff", "--name-only", "-z", "HEAD"])?;
        Ok(listed(&names).map(str::to_owned).collect())
    }

    fn begun(&self, goal: &str) -> bool {
        let begun = surely(|| self.git(&["rev-parse", "-q", "--verify", "MERGE_HEAD"]));
        begun.is_ok_and(|begun| begun.is_ok_and(|begun| begun.trim() == goal))
    }

    /// Whether the folder's branch has the commit `goal`. A git stopped once it had made that
    /// commit still says a merge is under way, so that is ended too.
    pub(crate) fn done(&self, goal: &str) -> bool {
        let args = ["merge-base", "--is-ancestor", goal, "HEAD"];
        // Incident: a merge that was made read as undone where a setting changed as it ran.
        let done = surely(|| self.git(&args)).is_ok_and(|done| done.is_ok());
        if done && self.begun(goal) {
            let _the_next_merge_says_so = self.git(&["merge", "--quit"]);
        }
        done
    }

    /// Runs a git that writes the folder, to its end; or git's words. Incident: a clock ended a
    /// merge between two files.
    pub(crate) fn run(&self, incoming: &Incoming, args: &[&str]) -> Result<(), String> {
        let mut command = let_write(&self.at, self.before, || {
            yi_tools::host_command("git", &self.at)
        })?;
        command.current_dir(&self.at).args(args);
        let ran = yi_tools::run_locked(command, &self.lock, &incoming.note(), PLUMBING_CAP);
        let _a_pid_that_is_gone = self.says(By::Merge);
        let why = match ran {
            Ok(ran) if ran.exit_code == Some(0) => return Ok(()),
            // Stopped once it was done.
            Ok(_) if self.done(&incoming.goal) => return Ok(()),
            Ok(ran) => format!("{}{}", ran.stdout, ran.stderr),
            Err(why) => why,
        };
        Err(why.trim().to_owned())
    }

    /// What a git that did not finish left of `incoming`, and a way back that takes only that.
    /// Incident: the way back once named was a stash of everything, the person's notes with it.
    pub(crate) fn left(&self, incoming: &Incoming, why: &str) -> String {
        if self.begun(&incoming.goal) {
            let _seen_below = self.git(&["merge", "--abort"]);
        }
        let changed = self.changed();
        let there = |(new, path): &&(bool, String)| {
            let changed = changed
                .as_ref()
                .map_or(true, |changed| changed.contains(path));
            match new {
                true => std::fs::symlink_metadata(self.at.join(path)).is_ok(),
                false => changed,
            }
        };
        let there = incoming.paths.iter().filter(there);
        let there: Vec<&str> = there.map(|(_, path)| path.as_str()).collect();
        let why = match why {
            "" => String::new(),
            why => format!(": {why}"),
        };
        if there.is_empty() {
            return format!(
                "Nothing was changed{}",
                if why.is_empty() { "." } else { &why }
            );
        }
        let (at, list) = (self.at.to_string_lossy(), self.file.with_extension("files"));
        let kept = std::fs::write(&list, there.join("\0"));
        let list = yi_tools::quoted(&list.to_string_lossy());
        let named = there.iter().take(NAMED).copied().collect::<Vec<_>>();
        let cut = (there.len() > NAMED).then(|| {
            format!(
                " […] {NAMED} of {} files, all of them in {list}.",
                there.len()
            )
        });
        let lock = self.git(&["rev-parse", "--git-path", "index.lock"]);
        let lock = lock.map(|lock| self.at.join(lock.trim())).ok();
        let lock = lock
            .filter(|lock| lock.is_file())
            .map(|lock| format!(" If no git runs there, delete {} first.", lock.display()));
        let back = match kept {
            Ok(()) => format!(
                " To take out only these: `git -C {} --literal-pathspecs stash push --all --pathspec-from-file={list} --pathspec-file-nul`.",
                yi_tools::quoted(&at)
            ),
            Err(_) => String::new(),
        };
        format!(
            "git stopped part way{why}. It left {} {} in {at}: {}.{}{}{back}",
            there.len(),
            plural(there.len(), "file"),
            named.join(", "),
            cut.unwrap_or_default(),
            lock.unwrap_or_default(),
        )
    }
}
