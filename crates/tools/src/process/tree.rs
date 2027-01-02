//! The programs a command started, as the system lists them, and how all of them are ended.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

#[cfg(unix)]
use rustix::process::{Pid, Signal};

use super::command;

/// Incident: a `git commit` killed outright at its time limit left `index.lock`, and three
/// sessions stopped for the user to remove it. A stop is asked for first; this long is waited.
const STOP_GRACE: Duration = Duration::from_secs(2);

/// Walk the descendants, ask all to stop, then kill what is left of the group and of each walked
/// program, and the shell: a live grandchild holds the capture pipes.
pub(super) fn kill_tree(child: &mut Child) -> Result<(), String> {
    // Walked before any signal, while a re-grouped child (GNU timeout's) still has its parent.
    // ponytail: one orphaned before that or between two looks escapes; a cgroup needs libc (§18.3).
    #[cfg(unix)]
    let tree = stop(child.id(), || drop(child.try_wait()));
    let shell = child
        .kill()
        .map_err(|error| format!("kill {}: {error}", child.id()));
    #[cfg(unix)]
    tree?;
    shell
}

/// Ends the group `root` and all below it; `reap` buries what the caller itself has started.
#[cfg(unix)]
fn stop(root: u32, reap: impl FnMut()) -> Result<(), String> {
    let mut tree = Tree::new(root);
    // What cannot be read now is read again in the grace, and at its end that is an error.
    let _read_again = tree.look(process_table);
    stop_all(tree, reap)
}

/// Asks all of `tree` to stop, and kills what has not in the grace.
#[cfg(unix)]
pub(super) fn stop_all(mut tree: Tree, reap: impl FnMut()) -> Result<(), String> {
    if stopped(&mut tree, reap) {
        Ok(())
    } else {
        end_tree(keeper(), tree, process_table)
    }
}

/// Waits until nothing of the group `root` runs, and stops what does after `grace`. Its leader
/// may be over; a program that has a group of its own by then is not waited for.
#[cfg(unix)]
pub fn end_group(root: u32, grace: Duration) -> Result<(), String> {
    let mut tree = Tree::new(root);
    let until = Instant::now().checked_add(grace);
    while tree.look(process_table).is_err() || tree.group {
        if until.is_none_or(|until| Instant::now() >= until) {
            return stop(root, || ());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Holds still each line of programs it is given, and kills them all at an empty line or when its
/// host is gone. Incident: a host killed between the two left a program stopped for good.
#[cfg(unix)]
const KEEPER: &str = r#"trap "" HUP INT TERM PIPE; all=
while read -r more && [ "$more" ]; do all="$all $more"; kill -STOP $more; echo; done
kill -KILL $all; exit 0"#;

#[cfg(unix)]
fn keeper() -> std::io::Result<Child> {
    use std::os::unix::process::CommandExt as _;
    let mut shell = command("/bin/sh");
    shell.args(["-c", KEEPER]).process_group(0);
    shell.stdin(Stdio::piped()).stdout(Stdio::piped());
    shell.stderr(Stdio::null()).spawn()
}

/// How long a stop goes on naming programs begun since its last look. A look takes 0.44 s at most.
#[cfg(unix)]
const HOLD: Duration = Duration::from_secs(3);

/// The one that holds programs still, until it cannot be told any more.
#[cfg(unix)]
struct Keeper {
    shell: Child,
    say: std::process::ChildStdin,
    said: std::io::BufReader<std::process::ChildStdout>,
}

#[cfg(unix)]
impl Keeper {
    fn of(mut shell: Child) -> Option<Self> {
        let (say, said) = (shell.stdin.take()?, shell.stdout.take()?);
        let said = std::io::BufReader::new(said);
        Some(Self { shell, say, said })
    }

    fn hold(&mut self, names: &str) -> Option<()> {
        writeln!(self.say, "{names}").ok()?;
        let heard = self.said.read_line(&mut String::new()).ok()?;
        (heard > 0).then_some(())
    }

    fn end(mut self) -> Option<()> {
        writeln!(self.say).ok()?;
        self.shell.wait().ok()?.success().then_some(())
    }
}

/// Incident: a runner deaf to the stop began its next test beside any look at what there was, so the
/// tree is held still first; and with the process table full no shell started to kill it.
#[cfg(unix)]
fn end_tree(
    keeper: std::io::Result<Child>,
    mut tree: Tree,
    mut read: impl FnMut() -> Result<Vec<Row>, String>,
) -> Result<(), String> {
    let mut keeper = keeper.ok().and_then(Keeper::of);
    let mut held: Vec<Row> = Vec::new();
    let mut looked = Ok(());
    let mut first = None;
    // Twice nothing new, as one list can miss a job; see `Tree::look`.
    let mut quiet = 0;
    while looked.is_ok() && quiet < 2 {
        looked = tree.look(&mut read);
        // Counted from here, as on a loaded machine the first list alone takes seconds.
        let since = *first.get_or_insert_with(Instant::now);
        let new = (tree.rows.iter()).filter(|row| !held.iter().any(|one| one.is(row)));
        let mut names: Vec<String> = new.map(|row| row.pid.to_string()).collect();
        // One that starts the next and ends is gone before it is named, so its group is named too.
        // While that has a member its number is given to no other program.
        let begun = !names.is_empty() && tree.group;
        if begun || (looked.is_err() && tree.group && group_runs(tree.root)) {
            names.push(format!("-{}", tree.root));
        }
        if names.is_empty() {
            quiet += 1;
            continue;
        }
        if looked.is_ok() && since.elapsed() >= HOLD {
            looked = Err(format!("programs were still being started after {HOLD:?}"));
        }
        quiet = 0;
        held.clone_from(&tree.rows);
        let told = keeper.as_mut().map(|keeper| keeper.hold(&names.join(" ")));
        if told.flatten().is_none() {
            keeper = None;
            kill_held(&tree, &held);
        }
    }
    if keeper.is_some_and(|keeper| keeper.end().is_none()) {
        kill_held(&tree, &held);
    }
    looked
}

/// By the system's own call, which needs no new process.
#[cfg(unix)]
fn kill_held(tree: &Tree, held: &[Row]) {
    if tree.group {
        let _gone_already = group_signal(Signal::Kill, tree.root);
    }
    pid_signal(Signal::Kill, held.iter().map(|row| row.pid));
}

/// Prints when the process `$p` began, as its system has it.
/// Invariant: Linux cuts a program's name at 15 bytes, inside a letter too, so it is read as bytes.
pub const BEGAN: &str = r#"s=$(LC_ALL=C sed 's/.*) //' "/proc/$p/stat" 2>/dev/null | cut -d' ' -f20); [ -n "$s" ] || s=$(LC_ALL=C TZ=UTC0 /bin/ps -o lstart= -p "$p" 2>/dev/null); echo $s"#;

/// A program by its number and when it began: once it is gone its number is given out again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pid: u32,
    began: String,
}

/// As [`Program::said`] reads it.
impl std::fmt::Display for Program {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}\n{}", self.pid, self.began)
    }
}

impl Program {
    /// Nothing for 0 and 1 too, whose groups are the caller's own and every process there is.
    pub fn new(pid: u32, began: &str) -> Option<Self> {
        let began = began.trim().to_owned();
        (pid > 1 && !began.is_empty()).then_some(Self { pid, began })
    }

    /// The one a script wrote down: its number on a line, and what [`BEGAN`] printed.
    pub fn said(said: &str) -> Option<Self> {
        let (pid, began) = said.split_once('\n')?;
        Self::new(pid.parse().ok()?, began)
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Whether it still runs: a zombie nobody reaps does not.
    #[cfg(unix)]
    pub fn runs(&self) -> bool {
        Self::of(self.pid).as_ref() == Some(self)
            && process_table().map_or(true, |table| table.iter().any(|row| row.pid == self.pid))
    }

    /// The program that has the number `pid` now.
    pub fn of(pid: u32) -> Option<Self> {
        let mut ask = command("sh");
        ask.args(["-c", BEGAN]).env("p", pid.to_string());
        let said = ask.stderr(Stdio::null()).output().ok()?.stdout;
        Self::new(pid, &String::from_utf8_lossy(&said))
    }

    /// Kills it, its group and all it started. What it left in its group keeps the number from
    /// every other program, so one that is gone has a group of its own or none.
    #[cfg(unix)]
    pub fn end(&self) {
        let now = Self::of(self.pid);
        if now.as_ref().is_some_and(|now| now != self) {
            return;
        }
        // Walked first: a killed program's children have another parent.
        let mut tree = descendants(self.pid).unwrap_or_default();
        tree.extend(now.map(|now| now.pid));
        let _not_a_leader = group_signal(Signal::Kill, self.pid);
        pid_signal(Signal::Kill, tree);
    }
}

/// What a program that leads no group of its own started, a kernel: kept from look to look, so
/// one whose parent has ended since is still found.
#[cfg(unix)]
#[derive(Default)]
pub struct Below(Vec<Row>);

#[cfg(unix)]
impl Below {
    /// Looks again below `root`, or below what is known already once `root` is gone.
    pub fn look(&mut self, root: Option<u32>) -> Result<(), String> {
        self.0 = self.of(&process_table()?, root);
        Ok(())
    }

    fn of(&self, table: &[Row], root: Option<u32>) -> Vec<Row> {
        let roots = |row: &Row| Some(row.pid) == root || self.0.iter().any(|one| one.is(row));
        let mut rows = grown(table, roots);
        rows.retain(|row| Some(row.pid) != root);
        rows
    }

    pub fn pids(&self) -> Vec<u32> {
        self.0.iter().map(|row| row.pid).collect()
    }

    /// Kills all of it, and looks again: one may have begun another beside the first look.
    pub fn end(&mut self, root: Option<u32>) {
        if root.is_none() && self.0.is_empty() {
            return;
        }
        for _look in 0..3 {
            let looked = self.look(root);
            if self.0.is_empty() {
                return;
            }
            pid_signal(Signal::Kill, self.pids());
            if looked.is_err() {
                return;
            }
        }
    }
}

/// The command lines of `pids`, as the system tells them; one that has ended is left out.
pub fn command_lines(pids: &[u32]) -> Vec<String> {
    #[cfg(target_os = "linux")]
    return (pids.iter())
        .filter_map(|pid| std::fs::read(format!("/proc/{pid}/cmdline")).ok())
        .map(|line| {
            let words = String::from_utf8_lossy(&line).replace('\0', " ");
            words.trim().to_owned()
        })
        .filter(|line| !line.is_empty())
        .collect();
    #[cfg(not(target_os = "linux"))]
    {
        if pids.is_empty() {
            return Vec::new();
        }
        let named: Vec<String> = pids.iter().map(u32::to_string).collect();
        let mut ask = command("/bin/ps");
        ask.args(["-ww", "-o", "args=", "-p", &named.join(",")]);
        let said = ask.stderr(Stdio::null()).output();
        let said = said.map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
        let lines = said.unwrap_or_default();
        (lines.lines().map(|line| line.trim().to_owned()))
            .filter(|line| !line.is_empty())
            .collect()
    }
}

/// True when all of `tree` is gone: it was asked to stop and given the grace. What it begins in
/// that joins `tree`, since one whose parent then ends cannot be found any more.
#[cfg(unix)]
fn stopped(tree: &mut Tree, mut reap: impl FnMut()) -> bool {
    if tree.group && group_signal(Signal::Term, tree.root).is_err() {
        return false;
    }
    let walked = tree.rows.iter().map(|row| row.pid);
    pid_signal(
        Signal::Term,
        walked.filter(|pid| !tree.group || *pid != tree.root),
    );
    let until = Instant::now().checked_add(STOP_GRACE);
    loop {
        // Reaped here: an exited shell left unreaped keeps its group signalable on Linux.
        reap();
        let looked = tree.look(process_table);
        if looked.is_ok() && tree.rows.is_empty() {
            return true;
        }
        if until.is_none_or(|until| Instant::now() >= until) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The programs a stop is for, as far as a look has found them.
#[cfg(unix)]
pub(super) struct Tree {
    root: u32,
    /// Whether the group `root` is the command's still: while it has a member its number is given
    /// to no other. Incident: a job begun and orphaned between two looks was taken for a stranger.
    group: bool,
    rows: Vec<Row>,
}

#[cfg(unix)]
impl Tree {
    /// `root` leads a group of its own, as every command that is run here does.
    fn new(root: u32) -> Self {
        Self {
            root,
            group: true,
            rows: Vec::new(),
        }
    }

    /// `rows`, the group they are of unless that is not the command's own, and all below them.
    pub(super) fn found(group: Option<u32>, rows: Vec<Row>, table: &[Row]) -> Self {
        let mut tree = Self {
            root: group.unwrap_or_default(),
            group: group.is_some(),
            rows,
        };
        tree.rows = tree.of(table);
        tree
    }

    pub(super) fn has(&self, pid: u32) -> bool {
        self.rows.iter().any(|row| row.pid == pid)
    }

    /// Keeps what still runs of it, its group and all below them, as `read` lists what runs.
    fn look(&mut self, mut read: impl FnMut() -> Result<Vec<Row>, String>) -> Result<(), String> {
        let mut rows = self.of(&read()?);
        let ours = |row: &Row| row.group == self.root;
        // Incident: Linux names all, then tells of each: a shell gone in between had begun a job
        // that was not named yet, and the group read as empty. So that is believed the second time.
        if rows.is_empty() || (self.group && !rows.iter().any(ours)) {
            rows = self.of(&read()?);
        }
        self.group &= rows.iter().any(ours);
        self.rows = rows;
        Ok(())
    }

    fn of(&self, table: &[Row]) -> Vec<Row> {
        grown(table, |row| {
            (self.group && row.group == self.root) || self.rows.iter().any(|one| one.is(row))
        })
    }
}

/// Every pid whose parent chain reaches `root`; a fork mid-walk is left to the group kill.
#[cfg(unix)]
pub fn descendants(root: u32) -> Result<Vec<u32>, String> {
    let tree = grown(&process_table()?, |row| row.pid == root);
    Ok(tree.iter().skip(1).map(|row| row.pid).collect())
}

/// One process of the system's table.
#[cfg(unix)]
#[derive(Clone)]
pub(super) struct Row {
    pub(super) pid: u32,
    parent: u32,
    pub(super) group: u32,
    /// A number that is higher the later it began: hundredths of a second since the system's own
    /// start on Linux, whole seconds since 1970 on macOS. Neither moves when the clock is set.
    pub(super) began: u64,
}

#[cfg(unix)]
impl Row {
    /// Whether `other` is this program, and not one given its number since.
    fn is(&self, other: &Self) -> bool {
        self.pid == other.pid && self.began == other.began
    }
}

/// The rows that are `roots`, and every one below any of them but those older than their parent:
/// a debugger is the parent of what it attached to. One begun in the same second as it is taken.
#[cfg(unix)]
fn grown(table: &[Row], roots: impl Fn(&Row) -> bool) -> Vec<Row> {
    // ponytail: linear scans over a table of hundreds; a HashSet if a tree reaches thousands.
    let mut tree: Vec<Row> = table.iter().filter(|row| roots(row)).cloned().collect();
    let mut next = 0;
    while let Some((parent, began)) = tree.get(next).map(|row| (row.pid, row.began)) {
        let below = |row: &&Row| row.parent == parent && row.began >= began;
        for row in table.iter().filter(below) {
            if !tree.iter().any(|one| one.pid == row.pid) {
                tree.push(row.clone());
            }
        }
        next += 1;
    }
    tree
}

/// What the system says of `pid`, and the letter of its state.
/// `/proc/<pid>/stat` comm may hold spaces and parens, and is cut at 15 bytes, inside a letter too.
#[cfg(target_os = "linux")]
pub(super) fn stat(pid: u32) -> Option<(String, Row)> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let stat = String::from_utf8_lossy(&stat);
    let (_, rest) = stat.rsplit_once(") ")?;
    let mut fields = rest.split_whitespace();
    let state = fields.next()?.to_owned();
    let (parent, group) = (fields.next()?.parse().ok()?, fields.next()?.parse().ok()?);
    let began = fields.nth(16)?.parse().ok()?;
    let row = Row {
        pid,
        parent,
        group,
        began,
    };
    Some((state, row))
}

/// Every visible process but the zombies: a container's pid 1 never reaps one, and it is gone.
#[cfg(target_os = "linux")]
pub(super) fn process_table() -> Result<Vec<Row>, String> {
    let entries = std::fs::read_dir("/proc").map_err(|error| format!("/proc: {error}"))?;
    let table: Vec<Row> = entries
        .flatten()
        .filter_map(|entry| stat(entry.file_name().to_str()?.parse().ok()?))
        .filter(|(state, _)| state != "Z")
        .map(|(_, row)| row)
        .collect();
    (!table.is_empty())
        .then_some(table)
        .ok_or_else(|| "/proc: no process listed".to_owned())
}

/// macOS has no `/proc`; ps(1) is on every macOS. Slim Linux images that lack
/// ps are the benchmark target, and those read `/proc` above.
#[cfg(all(unix, not(target_os = "linux")))]
pub(super) fn process_table() -> Result<Vec<Row>, String> {
    // The slowest answer seen took 0.44 s.
    const LIMIT: Duration = Duration::from_secs(5);
    let mut ask = command("/bin/ps");
    ask.args(["-eo", "pid=,ppid=,pgid=,stat=,lstart="]);
    // One clock and one spelling, so that the later is the higher number.
    ask.env("LC_ALL", "C").env("TZ", "UTC0");
    let said = listed(ask, LIMIT).map_err(|error| format!("/bin/ps: {error}"))?;
    let table: Vec<Row> = (said.lines())
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let mut number = || fields.next()?.parse().ok();
            let (pid, parent, group) = (number()?, number()?, number()?);
            let _runs = fields.next().filter(|state| !state.starts_with('Z'))?;
            let began = second(fields.collect::<Vec<_>>().as_slice())?;
            Some(Row {
                pid,
                parent,
                group,
                began,
            })
        })
        .collect();
    // Nobody at all is no answer: it would read as everything being gone.
    (!table.is_empty())
        .then_some(table)
        .ok_or_else(|| "/bin/ps: no process listed".to_owned())
}

/// `Sun Dec 27 14:46:37 2026` in seconds since 1970.
#[cfg(any(test, not(target_os = "linux")))]
fn second(lstart: &[&str]) -> Option<u64> {
    let [_, month, day, clock, year] = lstart else {
        return None;
    };
    let month = "JanFebMarAprMayJunJulAugSepOctNovDec".find(month)? / 3;
    let month = u64::try_from(month).ok()?.checked_add(1)?;
    let year = year.parse().ok().filter(|year| *year >= 1970)?;
    let day = day.parse().ok().filter(|day| *day >= 1)?;
    let clock = clock.split(':').map(|part| part.parse::<u64>().ok());
    let days = Some(days_from_civil(year, month, day));
    // Each part is that many of the one after it: hours of a day, minutes, seconds.
    (std::iter::once(days).chain(clock).zip([1, 24, 60, 60])).try_fold(0_u64, |all, (part, of)| {
        all.checked_mul(of)?.checked_add(part?)
    })
}

/// The days from 1970 to a date after it.
pub fn days_from_civil(year: u64, month: u64, day: u64) -> u64 {
    // Hinnant days-from-civil, valid for the post-1970 range Yi uses.
    let adjusted_year = if month <= 2 { year - 1 } else { year };
    let era = adjusted_year / 400;
    let yoe = adjusted_year % 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// What `ask` prints, or an error when its pipe is not at an end in `limit`.
#[cfg(any(test, not(target_os = "linux")))]
fn listed(mut ask: std::process::Command, limit: Duration) -> Result<String, String> {
    ask.stdin(Stdio::null()).stdout(Stdio::piped());
    let mut child = (ask.stderr(Stdio::null()).spawn()).map_err(|error| error.to_string())?;
    let mut pipe = child.stdout.take().ok_or("no pipe")?;
    let (say, said) = std::sync::mpsc::channel();
    let reading = std::thread::Builder::new().spawn(move || {
        let mut text = String::new();
        let read = std::io::Read::read_to_string(&mut pipe, &mut text);
        let _nobody_waits_now = say.send(read.map(|_| text));
    });
    if let Err(error) = reading {
        let _asked = child.kill();
        let _reaped = child.wait();
        return Err(error.to_string());
    }
    let Ok(text) = said.recv_timeout(limit) else {
        let _asked = child.kill();
        // One the system does not let go of is not waited for here.
        let _else_a_zombie = std::thread::Builder::new().spawn(move || child.wait());
        return Err(format!("no answer in {limit:?}"));
    };
    let status = child.wait().map_err(|error| error.to_string())?;
    let text = text.map_err(|error| error.to_string())?;
    status.success().then_some(text).ok_or(status.to_string())
}

/// Every running process named `name`, each with its working folder where that can be read.
#[cfg(target_os = "linux")]
pub fn cwds_of(name: &str) -> Result<Vec<(u32, Option<PathBuf>)>, String> {
    let entries = std::fs::read_dir("/proc").map_err(|error| format!("/proc: {error}"))?;
    Ok(entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let comm = std::fs::read_to_string(entry.path().join("comm")).ok()?;
            let cwd = std::fs::read_link(entry.path().join("cwd")).ok();
            // Incident: a container's pid 1 never reaps, and a defunct git has no folder to read.
            let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
            let defunct = stat
                .rsplit(')')
                .next()
                .is_some_and(|rest| rest.trim_start().starts_with('Z'));
            (comm.trim_end() == name && !defunct).then_some((pid, cwd))
        })
        .collect())
}

/// macOS has no `/proc`: ps(1) names the processes and lsof(8) their folders. A pid lsof leaves
/// out, gone or another user's, comes back with no folder.
#[cfg(all(unix, not(target_os = "linux")))]
pub fn cwds_of(name: &str) -> Result<Vec<(u32, Option<PathBuf>)>, String> {
    let read = |program: &str, args: &[&str]| {
        let run = command(program).args(args).stdin(Stdio::null()).output();
        run.map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .map_err(|error| format!("{program}: {error}"))
    };
    let listed = read("/bin/ps", &["-axo", "pid=,comm="])?;
    let pids: Vec<u32> = (listed.lines())
        .filter_map(|line| line.trim_start().split_once(' '))
        .filter(|(_, comm)| {
            std::path::Path::new(comm.trim())
                .file_name()
                .is_some_and(|base| base == name)
        })
        .filter_map(|(pid, _)| pid.parse().ok())
        .collect();
    if pids.is_empty() {
        return Ok(Vec::new());
    }
    let wanted = pids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    // Incident: lsof first closes every descriptor up to its limit, and under an unlimited one
    // that is two billion calls, so releasing a lane hung.
    let capped = "ulimit -n 1024; exec /usr/sbin/lsof -a -d cwd -Fn -p \"$1\"";
    let folders = read("/bin/sh", &["-c", capped, "sh", &wanted])?;
    let mut found = std::collections::HashMap::new();
    let mut pid = None;
    for line in folders.lines() {
        if let Some(id) = line.strip_prefix('p') {
            pid = id.parse::<u32>().ok();
        } else if let (Some(pid), Some(folder)) = (pid, line.strip_prefix('n')) {
            found.insert(pid, PathBuf::from(folder));
        }
    }
    Ok((pids.into_iter())
        .map(|pid| (pid, found.remove(&pid)))
        .collect())
}

/// Nothing for 0 and 1, which a signal takes for the caller's own group and for every process.
#[cfg(unix)]
fn numbered(pid: u32) -> Option<Pid> {
    let pid = i32::try_from(pid).ok().filter(|pid| *pid > 1)?;
    Pid::from_raw(pid)
}

/// A walked pid that is gone already takes none, and the others still do.
/// ponytail: a pid reused inside the walk-to-kill window, now the grace, takes the signal.
#[cfg(unix)]
fn pid_signal(signal: Signal, pids: impl IntoIterator<Item = u32>) {
    for pid in pids.into_iter().filter_map(numbered) {
        let _gone_already = rustix::process::kill_process(pid, signal);
    }
}

/// Whether no process has `pid`; one whose state cannot be read is there.
#[cfg(unix)]
pub(crate) fn is_gone(pid: u32) -> bool {
    use rustix::{io::Errno, process::test_kill_process};
    numbered(pid).is_some_and(|pid| test_kill_process(pid) == Err(Errno::SRCH))
}

/// Incident: slim images ship no `kill(1)`, and its dropped ENOENT left timed-out `python3`
/// jobs running.
#[cfg(unix)]
pub fn group_signal(signal: Signal, pgid: u32) -> Result<(), String> {
    let group = numbered(pgid).ok_or_else(|| format!("{pgid} is no command's group"))?;
    rustix::process::kill_process_group(group, signal)
        .map_err(|error| format!("kill {signal:?} -{pgid}: {error}"))
}

/// Whether the group `pgid` has a member that runs; true too when that cannot be told.
#[cfg(unix)]
pub fn group_runs(pgid: u32) -> bool {
    members(pgid).map_or(true, |rows| !rows.is_empty())
}

#[cfg(unix)]
pub(super) fn members(pgid: u32) -> Result<Vec<Row>, String> {
    use rustix::{io::Errno, process::test_kill_process_group};
    // Asked first, as the table costs a process: a zombie still counts here, and not there.
    if numbered(pgid).is_none_or(|group| test_kill_process_group(group) == Err(Errno::SRCH)) {
        return Ok(Vec::new());
    }
    let table = process_table()?;
    Ok(table.into_iter().filter(|row| row.group == pgid).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    type Fallible = Result<(), Box<dyn std::error::Error>>;

    /// Whether `child` is over within a second: a killed program ends when the system comes to it.
    fn over(child: &mut Child) -> bool {
        (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            child.try_wait().is_ok_and(|status| status.is_some())
        })
    }

    /// Dies with a program that goes on while the tree is looked at, or with one left stopped, or
    /// running, by a host that was killed before the end: its pipes close with it.
    #[test]
    fn what_is_held_still_is_killed_though_its_host_is_gone() -> Fallible {
        let mut deaf = command("sleep").arg("5").spawn()?;
        let mut keeper = keeper()?;
        let mut say = keeper.stdin.take().ok_or("no stdin")?;
        let mut said = std::io::BufReader::new(keeper.stdout.take().ok_or("no stdout")?);
        writeln!(say, "{}", deaf.id())?;
        said.read_line(&mut String::new())?;
        let state = || -> std::io::Result<String> {
            let mut look = command("sh");
            let ask = r#"cut -d' ' -f3 "/proc/$1/stat" 2>/dev/null || ps -o stat= -p "$1""#;
            look.args(["-c", ask, "sh", &deaf.id().to_string()]);
            Ok(String::from_utf8_lossy(&look.output()?.stdout)
                .trim()
                .to_owned())
        };
        // Told to stop, it does so when the system comes to it.
        let begun = Instant::now();
        while !state()?.starts_with('T') {
            let late = begun.elapsed() > Duration::from_secs(3);
            assert!(!late, "not held still: {}", state()?);
        }
        // Gone before it hears the next answer.
        writeln!(say, "{}", deaf.id())?;
        drop((said, say));
        let kept = keeper.wait()?;
        let ended = over(&mut deaf);
        let _none_is_left_by_this_test = deaf.kill();
        deaf.wait()?;
        assert!(kept.success(), "{kept}");
        assert!(ended, "it is left stopped");
        Ok(())
    }

    /// Dies with a program whose name Linux cut inside a letter left out of its parent's tree, so
    /// that a stop never ends it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_with_a_cut_name_is_in_the_table() -> Fallible {
        let name = std::fs::read("/proc/self/comm")?;
        std::fs::write("/proc/self/comm", "a) S 1 (日本語の道具")?;
        let table = process_table();
        let cut = std::fs::read("/proc/self/comm")?;
        std::fs::write("/proc/self/comm", name)?;
        assert!(std::str::from_utf8(&cut).is_err(), "{cut:?}");
        let own = std::process::id();
        assert!(table?.iter().any(|row| row.pid == own));
        Ok(())
    }

    fn row(pid: u32, parent: u32, group: u32, began: u64) -> Row {
        Row {
            pid,
            parent,
            group,
            began,
        }
    }

    /// One look, each read of it the next of `tables`, and the last for good.
    fn look(tree: &mut Tree, tables: &[&[Row]]) -> Result<(), String> {
        let mut next = tables.iter();
        tree.look(|| {
            let table = next.next().or(tables.last()).ok_or("no table")?;
            Ok(table.to_vec())
        })
    }

    /// Dies with a job left that a shell began and ended before while one list was read: its own
    /// row was gone by then, and the job's not there yet.
    #[test]
    fn a_group_that_reads_as_empty_is_read_once_more() -> Fallible {
        let other = row(101, 100, 101, 7001);
        for others in [vec![], vec![other]] {
            let with = |mine: Row| [others.clone(), vec![mine]].concat();
            let mut tree = Tree::new(100);
            look(&mut tree, &[&with(row(100, 50, 100, 7000))])?;
            let job = with(row(110, 1, 100, 7002));
            look(&mut tree, &[&others, &job])?;
            assert!(seen(&tree).contains(&110), "{:?}", seen(&tree));
        }
        Ok(())
    }

    fn seen(tree: &Tree) -> Vec<u32> {
        let mut pids: Vec<u32> = tree.rows.iter().map(|row| row.pid).collect();
        pids.sort_unstable();
        pids
    }

    /// Dies with a person's own program ended because the command ran a debugger that attached to
    /// it, or with a child spared that began in the same second as the command.
    #[test]
    fn what_a_debugger_attached_to_is_not_the_commands() -> Fallible {
        let mut tree = Tree::new(100);
        let table = [
            row(1, 0, 1, 0),
            row(100, 50, 100, 7000),
            row(101, 100, 101, 7000),
            // The debugger, what it started, and what it attached to with a child of that: begun
            // before the command, and after it but before the debugger.
            row(102, 100, 102, 7060),
            row(103, 102, 103, 7061),
            row(40, 102, 40, 6000),
            row(41, 40, 40, 7090),
            row(98, 102, 98, 7030),
            row(99, 98, 98, 7095),
        ];
        look(&mut tree, &[&table])?;
        assert_eq!(seen(&tree), [100, 101, 102, 103]);
        look(&mut tree, &[&table])?;
        assert_eq!(seen(&tree), [100, 101, 102, 103]);
        Ok(())
    }

    /// Dies with the group let go while it has a member nobody saw start, or with a stranger taken
    /// that was given the number of a group or of a program that is gone.
    #[test]
    fn a_group_is_the_commands_until_it_is_empty() -> Fallible {
        let mut tree = Tree::new(100);
        look(
            &mut tree,
            &[&[row(100, 50, 100, 7000), row(101, 100, 101, 7001)]],
        )?;
        // Its shell and the parent of 110 are over, and no look saw 110 begin.
        look(
            &mut tree,
            &[&[row(101, 1, 101, 7001), row(110, 1, 100, 7002)]],
        )?;
        assert_eq!(seen(&tree), [101, 110]);
        look(&mut tree, &[&[row(101, 1, 101, 7001)]])?;
        look(
            &mut tree,
            &[&[row(101, 1, 101, 7001), row(100, 1, 100, 7003)]],
        )?;
        assert_eq!(seen(&tree), [101]);
        look(&mut tree, &[&[row(101, 1, 101, 7009)]])?;
        assert_eq!(seen(&tree), [0_u32; 0]);
        Ok(())
    }

    /// Dies with a program left running, or held still for good, when the system does not say what
    /// runs: from the first look on, or from the second.
    #[test]
    fn all_is_ended_though_a_look_fails() -> Fallible {
        use std::os::unix::process::CommandExt as _;
        for answers in [0, 1] {
            let mut child = command("sleep").arg("5").process_group(0).spawn()?;
            let own = row(child.id(), std::process::id(), child.id(), 1);
            let mut looks = 0;
            let ended = end_tree(keeper(), Tree::new(child.id()), || {
                looks += 1;
                (looks <= answers)
                    .then(|| vec![own.clone()])
                    .ok_or_else(|| "no answer".to_owned())
            });
            let gone = over(&mut child);
            let _none_is_left_by_this_test = child.kill();
            child.wait()?;
            assert_eq!(ended, Err("no answer".to_owned()));
            assert!(gone, "after {answers} answers it is there still");
        }
        Ok(())
    }

    /// Dies with a tree left running when no program can be started: the group, and one below it
    /// that has a group of its own, by the last table that was read.
    #[test]
    fn a_tree_is_ended_though_no_shell_can_start() -> Fallible {
        use std::os::unix::process::CommandExt as _;
        for answers in [0, usize::MAX] {
            let mut child = command("sleep").arg("5").process_group(0).spawn()?;
            let mut apart = command("sleep").arg("5").process_group(0).spawn()?;
            let own = row(child.id(), std::process::id(), child.id(), 1);
            let below = row(apart.id(), child.id(), apart.id(), 1);
            let mut tree = Tree::new(child.id());
            look(&mut tree, &[&[own.clone(), below.clone()]])?;
            let mut looks = 0;
            let none = std::io::Error::from(std::io::ErrorKind::WouldBlock);
            let ended = end_tree(Err(none), tree, || {
                looks += 1;
                let rows = || vec![own.clone(), below.clone()];
                (looks <= answers).then(rows).ok_or("no ps".to_owned())
            });
            let gone = [over(&mut child), over(&mut apart)];
            for mut left in [child, apart] {
                let _none_is_left_by_this_test = left.kill();
                left.wait()?;
            }
            assert_eq!(gone, [true, true], "with {answers} answers: {ended:?}");
            assert_eq!(ended.is_ok(), answers > 0, "{ended:?}");
        }
        Ok(())
    }

    /// Dies with a job left that was missing from the list read once all others were held still.
    #[test]
    fn one_look_with_nothing_new_is_not_the_last() -> Fallible {
        use std::os::unix::process::CommandExt as _;
        let shell = command("sleep").arg("5").process_group(0).spawn()?;
        let mut job = command("sleep").arg("5").process_group(0).spawn()?;
        let root = row(shell.id(), std::process::id(), shell.id(), 1);
        let late = row(job.id(), 1, shell.id(), 1);
        let mut looks = 0;
        let ended = end_tree(keeper(), Tree::new(shell.id()), || {
            looks += 1;
            let rows = [root.clone(), late.clone()];
            Ok(rows
                .into_iter()
                .take(if looks < 3 { 1 } else { 2 })
                .collect())
        });
        let gone = over(&mut job);
        for mut child in [shell, job] {
            let _none_is_left_by_this_test = child.kill();
            child.wait()?;
        }
        assert_eq!(ended, Ok(()));
        assert!(gone, "the job still runs");
        Ok(())
    }

    /// Dies with a program left that began and ended its parent between two looks, or with a stop
    /// that goes on for as long as each look finds a program that is new, or that takes a slow first
    /// list for one.
    #[test]
    fn programs_that_each_start_the_next_are_ended() -> Fallible {
        use std::os::unix::process::CommandExt as _;
        let shell = command("sleep").arg("5").process_group(0).spawn()?;
        let group = i32::try_from(shell.id())?;
        let mut unseen = command("sleep").arg("5").process_group(group).spawn()?;
        let root = row(shell.id(), std::process::id(), shell.id(), 1);
        let mut slow = Some(HOLD);
        let ended = end_tree(keeper(), Tree::new(shell.id()), || {
            std::thread::sleep(slow.take().unwrap_or_default());
            Ok(vec![root.clone()])
        });
        let gone = over(&mut unseen);
        for mut child in [shell, unseen] {
            let _none_is_left_by_this_test = child.kill();
            child.wait()?;
        }
        assert_eq!(ended, Ok(()));
        assert!(gone, "the one no look saw still runs");

        // No system gives out these numbers, so nothing is told to stop.
        let (mut looks, begun) = (0, Instant::now());
        let ended = end_tree(keeper(), Tree::new(5_000_000), || {
            looks += 1;
            std::thread::sleep(Duration::from_millis(20));
            let new = row(5_000_000 + looks, 1, 5_000_000, u64::from(looks));
            (looks < 500)
                .then(|| vec![new])
                .ok_or_else(|| "without end".to_owned())
        });
        let said = ended.err().unwrap_or_default();
        assert!(
            said.contains("still being started"),
            "{said}, {:?}",
            begun.elapsed()
        );
        Ok(())
    }

    /// Dies when a stop waits for a `ps` that never answers.
    #[test]
    fn a_list_that_never_ends_is_not_waited_for() {
        let ask = |script: &str| {
            let mut shell = command("/bin/sh");
            shell.args(["-c", script]);
            listed(shell, Duration::from_secs(1))
        };
        assert_eq!(ask("echo 1"), Ok("1\n".to_owned()));
        let begun = Instant::now();
        assert_eq!(
            ask("echo 1; exec sleep 5"),
            Err("no answer in 1s".to_owned())
        );
        assert!(begun.elapsed() < Duration::from_secs(4));
    }

    /// Dies with a later start that reads as an earlier one, over the end of a month and a year.
    #[test]
    fn a_later_start_is_a_higher_number() {
        let starts = [
            "Mon Nov 30 23:59:59 2026",
            "Tue Dec  1 00:00:00 2026",
            "Thu Dec 31 09:10:11 2026",
            "Fri Jan  1 00:00:00 2027",
        ];
        let read = starts.map(|start| second(&start.split_whitespace().collect::<Vec<_>>()));
        assert!(
            read.iter().all(Option::is_some) && read.is_sorted(),
            "{read:?}"
        );
        // `date -u -r 1798761600` on macOS.
        assert_eq!(read.last(), Some(&Some(1_798_761_600)));
        assert_eq!(second(&["nobody"]), None);
    }
}
