//! Invariant: what a host has running is a file each whose lock it holds, so one whose lock is free
//! is of a host that is gone, and another Yi ends what it names.

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use super::tree::{Row, Tree, members, process_table, stop_all};

/// How far macOS's whole seconds may be from the clock a program was started by. Linux says the
/// very tick, which is asked of the program itself.
const DRIFT: u64 = if cfg!(target_os = "linux") { 0 } else { 2 };
/// A row a command left to its session, which no host's end ends.
const LEFT: &str = "left-";

/// Invariant: no contained command writes here, as a row names a program that a Yi ends.
fn folder(home: &Path) -> PathBuf {
    home.join(".yi/runs")
}

/// What a program is started after, for [`note`].
#[expect(
    clippy::disallowed_methods,
    reason = "a program's start is judged by the clock that both it and a later host can read"
)]
pub fn now() -> SystemTime {
    SystemTime::now()
}

/// Which start of the system its programs were counted from. Invariant: no time of Linux's own clock
/// is asked, since that moves when the clock is set and what still runs would be taken for others.
#[cfg(target_os = "linux")]
fn boot() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default()
}

/// On macOS the time itself is told, as it was when the program began.
#[cfg(not(target_os = "linux"))]
fn boot() -> String {
    String::new()
}

/// A program as a row has it: its number, its group, and its [`Row::began`], at the earliest and
/// at the latest.
struct Noted {
    pid: u32,
    group: u32,
    from: u64,
    to: u64,
}

impl Noted {
    fn of(row: &Row) -> Self {
        Self {
            pid: row.pid,
            group: row.group,
            from: row.began,
            to: row.began,
        }
    }

    fn read(said: &Value) -> Option<Self> {
        let number = |key| said.get(key).and_then(Value::as_u64);
        Some(Self {
            pid: u32::try_from(number("pid")?).ok()?,
            group: u32::try_from(number("group")?).ok()?,
            from: number("from")?,
            to: number("to")?,
        })
    }

    fn said(&self) -> Value {
        json!({"pid": self.pid, "group": self.group, "from": self.from, "to": self.to})
    }

    /// Whether `row` is this program, and not one given its number since.
    fn is(&self, row: &Row) -> bool {
        (row.pid, row.group) == (self.pid, self.group)
            && row.began.saturating_add(DRIFT) >= self.from
            && row.began <= self.to.saturating_add(DRIFT)
    }
}

/// What a row says of a command: `board` is the family it leaves its group to, if any.
fn said_of(kind: &str, board: Option<&Path>, programs: &[Noted]) -> Value {
    let programs: Vec<Value> = programs.iter().map(Noted::said).collect();
    let mut said = json!({"kind": kind, "boot": boot(), "programs": programs});
    if let (Some(said), Some(board)) = (said.as_object_mut(), board) {
        said.insert("board".to_owned(), json!(board));
    }
    said
}

/// Leaves `rows` to the family whose `board` this is: they live on, and [`close`] ends them.
fn leave(folder: &Path, kind: &str, board: &Path, rows: &[Row]) -> Option<()> {
    let left: Vec<Noted> = rows.iter().map(Noted::of).collect();
    write(folder, LEFT, &said_of(kind, Some(board), &left)).map(drop)
}

/// A row that stands for as long as this does.
#[derive(Debug)]
pub struct Run {
    row: PathBuf,
    /// Held, which is what tells every other host that this one lives.
    _lock: File,
    /// The group whose end ends the row, when it leads one.
    group: Option<u32>,
    board: Option<PathBuf>,
    kind: &'static str,
}

impl Run {
    /// Gives the row up where its end failed: the next [`reap`] tries again.
    pub fn give_up(mut self) {
        self.row = PathBuf::new();
    }

    /// A folder that goes when the row does.
    pub fn folder(&self) -> PathBuf {
        self.row.with_extension("d")
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let Some(folder) = self.row.parent() else {
            return;
        };
        if let (Some(board), Some(group)) = (&self.board, self.group)
            && let Ok(left) = members(group)
            && !left.is_empty()
        {
            let _none_is_noted = leave(folder, self.kind, board, &left);
        }
        remove(&self.row);
    }
}

fn remove(row: &Path) {
    let _none_is_usual = std::fs::remove_dir_all(row.with_extension("d"));
    let _gone_already = std::fs::remove_file(row);
}

/// A new row that says `said`, its lock held. A host that was killed may have left rows with this
/// one's number, and those are not written over.
fn write(folder: &Path, prefix: &str, said: &Value) -> Option<(PathBuf, File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let host = std::process::id();
    let mut made = false;
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let row = folder.join(format!("{prefix}{host}-{n}"));
        match File::create_new(&row) {
            Ok(mut file) => {
                // Invariant: locked before a word is in it, and a row with none is left alone.
                let written = file.lock();
                let written = written.and_then(|()| file.write_all(said.to_string().as_bytes()));
                if written.is_err() {
                    remove(&row);
                    return None;
                }
                return Some((row, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !made => {
                crate::spill::private_dir(folder).ok()?;
                made = true;
            }
            // Inside a box nothing can be written here, and its host has the row of all of it.
            Err(_) => return None,
        }
    }
}

#[cfg(target_os = "linux")]
fn begun(pid: u32, _since: SystemTime) -> Option<(u64, u64)> {
    super::tree::stat(pid).map(|(_, row)| (row.began, row.began))
}

/// Not asked here, as macOS answers that with a program of its own, in up to half a second.
#[cfg(not(target_os = "linux"))]
fn begun(_pid: u32, since: SystemTime) -> Option<(u64, u64)> {
    let secs = |at: SystemTime| at.duration_since(std::time::UNIX_EPOCH).ok();
    Some((secs(since)?.as_secs(), secs(now())?.as_secs()))
}

/// Notes the program `pid`, started after `since`, until the answer is dropped. What its group
/// still runs then, or once this host is gone, is left to the family whose `board` this is.
#[cfg(unix)]
fn note(
    home: &Path,
    kind: &'static str,
    (pid, since): (u32, SystemTime),
    board: Option<&Path>,
) -> Option<Run> {
    let own = rustix::process::Pid::from_raw(i32::try_from(pid).ok()?);
    let group = rustix::process::getpgid(own).ok();
    let group = group.map_or(pid, |group| group.as_raw_nonzero().get().unsigned_abs());
    let (from, to) = begun(pid, since)?;
    let noted = Noted {
        pid,
        group,
        from,
        to,
    };
    let (row, lock) = write(&folder(home), "", &said_of(kind, board, &[noted]))?;
    Some(Run {
        row,
        _lock: lock,
        group: (group == pid).then_some(group),
        board: board.map(Path::to_path_buf),
        kind,
    })
}

/// Notes the program `pid` under the home that this host was started with.
#[cfg(unix)]
pub fn started(kind: &'static str, pid: u32, since: SystemTime) -> Option<Run> {
    note(&crate::plugin::home()?, kind, (pid, since), None)
}

/// [`started`] for a command, whose group outlives it where it has a `board` to be left to.
#[cfg(unix)]
pub(crate) fn command(pid: u32, since: SystemTime, board: Option<&Path>) -> Option<Run> {
    note(&crate::plugin::home()?, "command", (pid, since), board)
}

/// The row that stands for this host as long as it lives, by its name, for what it leaves on the
/// disk to name: [`host_lives`] tells whether its lock is held still.
pub fn host(home: &Path) -> Option<String> {
    static HOSTS: Mutex<Vec<(PathBuf, Run)>> = Mutex::new(Vec::new());
    let mut hosts = HOSTS.lock().ok()?;
    if !hosts.iter().any(|(of, _)| of == home) {
        hosts.push((home.to_path_buf(), hold(home, "host", None)?));
    }
    let (_, run) = hosts.iter().find(|(of, _)| of == home)?;
    Some(run.row.file_name()?.to_str()?.to_owned())
}

/// Whether the host whose row is `name` lives. Invariant: never told by when a file of its was
/// written, which a clock set forward makes older than the host itself.
pub fn host_lives(home: &Path, name: &str) -> bool {
    File::open(folder(home).join(name)).is_ok_and(|row| row.try_lock().is_err())
}

/// Notes what is no program of this system: a container by its id, or only a [`Run::folder`].
pub fn hold(home: &Path, kind: &'static str, container: Option<&str>) -> Option<Run> {
    let said = match container {
        Some(id) => json!({"kind": kind, "container": id}),
        None => json!({"kind": kind, "programs": []}),
    };
    let (row, lock) = write(&folder(home), "", &said)?;
    Some(Run {
        row,
        _lock: lock,
        group: None,
        board: None,
        kind,
    })
}

fn rows(home: &Path) -> Vec<PathBuf> {
    let listed = std::fs::read_dir(folder(home)).into_iter().flatten();
    let rows = listed.flatten().map(|entry| entry.path());
    rows.filter(|row| row.extension().is_none()).collect()
}

fn is_left(row: &Path) -> bool {
    let name = row.file_name().and_then(|name| name.to_str());
    name.is_some_and(|name| name.starts_with(LEFT))
}

/// What the row says, and its lock; nothing when its host lives or it cannot be read. One left to
/// a session has no host, so its lock is not asked for: two that look at once both see it.
fn taken(row: &Path) -> Option<(File, Value)> {
    let mut file = File::open(row).ok()?;
    if !is_left(row) {
        file.try_lock().ok()?;
    }
    let mut said = String::new();
    file.read_to_string(&mut said).ok()?;
    Some((file, serde_json::from_str(&said).ok()?))
}

/// Nothing when one of them cannot be read, and then the row is left alone. None at all when the
/// system has started again since.
fn programs(said: &Value) -> Option<Vec<Noted>> {
    let programs = said.get("programs")?.as_array()?;
    let counted = said.get("boot").and_then(Value::as_str).unwrap_or_default();
    if counted != boot() {
        return Some(Vec::new());
    }
    programs.iter().map(Noted::read).collect()
}

/// What `table` still has of `noted`, or of the group they led once all of them are gone: a group
/// with members keeps its number from any other, so a program that has it says they are strangers.
#[cfg(unix)]
fn running(noted: &[Noted], left: bool, table: &[Row]) -> Vec<Row> {
    let found = |is: &dyn Fn(&Row) -> bool| -> Vec<Row> {
        table.iter().filter(|row| is(row)).cloned().collect()
    };
    let exact = found(&|row| noted.iter().any(|noted| noted.is(row)));
    let Some(led) = (noted.iter().min_by_key(|noted| noted.from))
        .filter(|noted| exact.is_empty() && (left || noted.pid == noted.group))
    else {
        return exact;
    };
    if table.iter().any(|row| row.pid == led.group) {
        return Vec::new();
    }
    found(&|row| row.group == led.group && row.began.saturating_add(DRIFT) >= led.from)
}

/// Ends what each host that is gone had running, and says what that was. What a live one has, what
/// a session has yet to close, and a program that only has the number of one noted stay.
#[cfg(unix)]
pub fn reap(home: &Path) -> Vec<String> {
    let all: Vec<_> = (rows(home).into_iter())
        .filter_map(|row| taken(&row).map(|(lock, said)| (row, lock, said)))
        .collect();
    if all.is_empty() {
        return Vec::new();
    }
    // Nothing is judged by a table that could not be read: the next look ends it.
    let Ok(table) = process_table() else {
        return Vec::new();
    };
    // A folder alone goes last, as what wrote in it may be ended here.
    let bare = |said: &Value| programs(said).is_some_and(|programs| programs.is_empty());
    let (bare, all): (Vec<_>, Vec<_>) = all.into_iter().partition(|(.., said)| bare(said));
    let ended = std::thread::scope(|scope| {
        let ends: Vec<_> = (all.iter())
            .map(|(row, _lock, said)| scope.spawn(|| end_row(row, said, &table)))
            .collect();
        ends.into_iter().map(|end| end.join()).collect::<Vec<_>>()
    });
    for (row, ..) in &bare {
        remove(row);
    }
    ended.into_iter().flatten().flatten().collect()
}

/// Waits until the rows of the host `pid` are free, which is a moment after its pipes are.
pub fn settle(home: &Path, pid: u32) {
    const WAIT: Duration = Duration::from_secs(5);
    let its = format!("{pid}-");
    let named = |row: &PathBuf| {
        let name = row.file_name().and_then(|name| name.to_str());
        name.is_some_and(|name| name.starts_with(&its))
    };
    let begun = std::time::Instant::now();
    while begun.elapsed() < WAIT {
        let locked = |row| File::open(row).is_ok_and(|file| file.try_lock().is_err());
        if !rows(home).into_iter().filter(named).any(locked) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Ends what the commands of the family whose `board` this is left running, a `nohup` server say:
/// a person closed or deleted its session.
#[cfg(unix)]
pub fn close(home: &Path, board: &Path) -> Vec<String> {
    let mut ended = Vec::new();
    for row in rows(home).iter().filter(|row| is_left(row)) {
        let Some((_lock, said)) = taken(row) else {
            continue;
        };
        if self::board(&said) == Some(board)
            && let Ok(table) = process_table()
        {
            ended.extend(end_programs(row, &said, &table));
        }
    }
    ended
}

#[cfg(unix)]
fn end_row(row: &Path, said: &Value, table: &[Row]) -> Option<String> {
    if let Some(id) = said.get("container").and_then(Value::as_str) {
        remove_container(id).ok()?;
        remove(row);
        return Some(format!("container {id}"));
    }
    let (noted, left) = (programs(said)?, is_left(row));
    let found = running(&noted, left, table);
    if left && !found.is_empty() {
        return None;
    }
    // The command is over, so what its group still runs is its session's, as if its host lived.
    let over = !found.iter().any(|row| noted.iter().any(|one| one.is(row)));
    if let (Some(board), true, false) = (board(said), over, found.is_empty()) {
        leave(row.parent()?, kind(said), board, &found)?;
        remove(row);
        return None;
    }
    end_programs(row, said, table)
}

fn board(said: &Value) -> Option<&Path> {
    said.get("board").and_then(Value::as_str).map(Path::new)
}

fn kind(said: &Value) -> &str {
    let kind = said.get("kind").and_then(Value::as_str);
    kind.unwrap_or("program")
}

/// Asks docker for its end; one that is gone already is as good.
pub fn remove_container(id: &str) -> Result<(), String> {
    const LIMIT: Duration = Duration::from_secs(30);
    let mut docker = super::command("docker");
    docker.args(["rm", "-f", id]);
    let said = super::run_captured_until(docker, None, None, LIMIT, super::OUTPUT_CAP)?;
    let gone = said.exit_code == Some(0) || said.stderr.contains("No such container");
    gone.then_some(())
        .ok_or_else(|| format!("docker rm -f {id}: {}", said.stderr.trim()))
}

/// Ends the programs of `row` that `table` still has, each with its group where it leads or led
/// one, and all below them.
#[cfg(unix)]
fn end_programs(row: &Path, said: &Value, table: &[Row]) -> Option<String> {
    let (noted, left) = (programs(said)?, is_left(row));
    let found = running(&noted, left, table);
    let Some(first) = found.first() else {
        remove(row);
        return None;
    };
    // A kernel is in its host's group, which a row with one program that is no leader says.
    let led = left || noted.iter().any(|noted| noted.pid == noted.group);
    let group = led.then_some(first.group);
    let pids: Vec<String> = found.iter().map(|row| row.pid.to_string()).collect();
    let tree = Tree::found(group, found, table);
    // A Yi that a noted command started is not the one to end that command.
    if tree.has(std::process::id()) {
        return None;
    }
    stop_all(tree, || ()).ok()?;
    remove(row);
    Some(format!("{} {}", kind(said), pids.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt as _;
    use std::process::{Child, Command};

    type Fallible = Result<(), Box<dyn std::error::Error>>;

    /// A home of its own, and programs that end by themselves in 20 s whatever becomes of a test.
    struct Home(crate::scratch::Scratch, Vec<Child>);

    impl Home {
        fn new(name: &str) -> Result<Self, Box<dyn std::error::Error>> {
            let home = crate::scratch::Scratch::new(&format!("yi-runs-{name}"))?;
            Ok(Self(home, Vec::new()))
        }

        fn shell(&self, script: &str) -> Command {
            let mut shell = crate::command("/bin/sh");
            shell.args(["-c", script]).current_dir(&*self.0);
            shell
        }

        fn start(&mut self, command: &mut Command) -> std::io::Result<(u32, SystemTime)> {
            let since = now();
            let child = command.spawn()?;
            let pid = child.id();
            self.1.push(child);
            Ok((pid, since))
        }

        /// The number a script wrote to `name`, once it is there.
        fn said(&self, name: &str) -> Result<u32, Box<dyn std::error::Error>> {
            let begun = std::time::Instant::now();
            loop {
                let said = std::fs::read_to_string(self.0.join(name)).unwrap_or_default();
                if let Some(pid) = said.strip_suffix('\n') {
                    return Ok(pid.parse()?);
                }
                if begun.elapsed() > Duration::from_secs(10) {
                    return Err(format!("nothing was written to {name}").into());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn rows(&self) -> usize {
            rows(&self.0).len()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            for child in &mut self.1 {
                let _gone_already = child.kill();
                let _reaped = child.wait();
            }
        }
    }

    fn runs(pid: u32) -> bool {
        process_table().is_ok_and(|table| table.iter().any(|row| row.pid == pid))
    }

    /// Whether `pid` is over within three seconds.
    fn over(pid: u32) -> bool {
        (0..60).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            !runs(pid)
        })
    }

    /// Dies with what a killed host had running left to run, and with a program of someone else's
    /// ended that was given a number the host had noted: by when it began, by its group, or by
    /// which start of the system it began after.
    #[test]
    fn only_what_a_dead_host_noted_is_ended() -> Fallible {
        let mut home = Home::new("dead")?;
        let at = home.0.to_path_buf();
        let mut shell = home.shell("sleep 20 & echo $! > below; wait");
        let (command, since) = home.start(shell.process_group(0))?;
        let noted = note(&at, "command", (command, since), None).ok_or("no row")?;
        let below = home.said("below")?;

        let mut late = home.shell("exec sleep 20");
        let (reused, _) = home.start(late.process_group(0))?;
        let mut other = home.shell("exec sleep 20");
        let (regrouped, _) = home.start(other.process_group(0))?;
        let mut third = home.shell("exec sleep 20");
        let (booted, _) = home.start(third.process_group(0))?;
        let table = process_table()?;
        let seen = |pid| table.iter().find(|row| row.pid == pid).map(Noted::of);
        for (pid, group, earlier, boot) in [
            (reused, reused, 3_600, None),
            (regrouped, command, 0, None),
            (booted, booted, 0, Some("another")),
        ] {
            let mut row = seen(pid).ok_or("not in the table")?;
            row.group = group;
            row.from = row.from.saturating_sub(earlier);
            row.to = row.from;
            let mut said = said_of("command", None, &[row]);
            if let Some(boot) = boot {
                said["boot"] = json!(boot);
            }
            drop(write(&folder(&at), "", &said).ok_or("no row")?);
        }

        assert_eq!(reap(&at), [""; 0], "the host that noted it lives");
        assert!(runs(command) && runs(below));
        noted.give_up();
        assert_eq!(reap(&at), [format!("command {command}")]);
        assert_eq!([over(command), over(below)], [true, true]);
        assert_eq!([reused, regrouped, booted].map(runs), [true; 3]);
        assert_eq!(home.rows(), 0);
        Ok(())
    }

    /// Dies with a contained command, in whatever folder, able to write the number of a program
    /// that Yi then ends.
    #[test]
    fn no_contained_command_writes_where_programs_are_noted() {
        let home = Path::new("/home/user");
        for cwd in [home, &home.join("work"), &home.join(".yi/lanes/a")] {
            let session = home.join(".yi/sessions/a");
            let sandbox = crate::Sandbox::for_workspace(cwd, home, Some(&session));
            let row = folder(home).join("7-1");
            assert!(sandbox.denies_write(&row), "{} in {cwd:?}", row.display());
        }
    }

    /// Dies with a row ended, or removed, that cannot be read: what it names is not known.
    #[test]
    fn a_row_that_cannot_be_read_is_left_alone() -> Fallible {
        let mut home = Home::new("torn")?;
        let at = home.0.to_path_buf();
        let mut shell = home.shell("exec sleep 20");
        let (pid, since) = home.start(shell.process_group(0))?;
        let noted = note(&at, "command", (pid, since), None).ok_or("no row")?;
        let said = std::fs::read_to_string(&noted.row)?;
        let torn: String = said.chars().take(said.len() / 2).collect();
        std::fs::write(&noted.row, torn)?;
        noted.give_up();
        assert_eq!(reap(&at), [""; 0]);
        assert!(runs(pid));
        assert_eq!(home.rows(), 1);
        Ok(())
    }

    /// Dies with a `nohup` server ended when its command, or its host, is over, or left to run once
    /// its session is closed; and with another session's ended for it.
    #[test]
    fn what_a_command_leaves_ends_with_its_session() -> Fallible {
        let mut home = Home::new("left")?;
        let at = home.0.to_path_buf();
        let (board, other) = (at.join("family/a"), at.join("family/b"));
        let mut shell = home.shell("nohup sleep 20 >/dev/null 2>&1 & echo $! > server");
        let (command, since) = home.start(shell.process_group(0))?;
        let noted = note(&at, "command", (command, since), Some(&board)).ok_or("no row")?;
        let server = home.said("server")?;
        home.1.pop().ok_or("no shell")?.wait()?;
        drop(noted);
        assert_eq!(reap(&at), [""; 0]);
        assert_eq!(close(&at, &other), [""; 0]);
        assert!(runs(server));
        assert_eq!(close(&at, &board), [format!("command {server}")]);
        assert!(over(server));
        assert_eq!(home.rows(), 0);
        Ok(())
    }

    /// Dies with a kernel's own group, which is its host's, ended with it, and with what it started
    /// left to run.
    #[test]
    fn a_program_in_its_hosts_group_ends_without_it() -> Fallible {
        let mut home = Home::new("kernel")?;
        let at = home.0.to_path_buf();
        let (beside, _) = home.start(&mut home.shell("exec sleep 20"))?;
        let mut shell = home.shell("sleep 20 & echo $! > below; wait");
        let (kernel, since) = home.start(&mut shell)?;
        let below = home.said("below")?;
        note(&at, "kernel", (kernel, since), None)
            .ok_or("no row")?
            .give_up();
        assert_eq!(reap(&at), [format!("kernel {kernel}")]);
        assert_eq!([over(kernel), over(below)], [true, true]);
        assert!(runs(beside));
        Ok(())
    }

    /// Dies with what a command had started left to run, and forgotten, where the command was over
    /// when its host was killed; or with what it leaves to its session ended before that is closed.
    #[test]
    fn what_a_command_that_is_over_had_started_is_still_its_rows() -> Fallible {
        let mut home = Home::new("over")?;
        let at = home.0.to_path_buf();
        let board = at.join("family/a");
        for (name, board) in [("none", None), ("session", Some(&*board))] {
            let mut shell = home.shell(&format!("sleep 20 & echo $! > {name}"));
            let (command, since) = home.start(shell.process_group(0))?;
            let noted = note(&at, "command", (command, since), board);
            let noted = noted.ok_or("no row")?;
            let below = home.said(name)?;
            home.1.pop().ok_or("no shell")?.wait()?;
            noted.give_up();
            let Some(board) = board else {
                assert_eq!(reap(&at), [format!("command {below}")]);
                assert!(over(below));
                continue;
            };
            assert_eq!(reap(&at), [""; 0]);
            assert_eq!((runs(below), home.rows()), (true, 1));
            assert_eq!(close(&at, board), [format!("command {below}")]);
            assert!(over(below));
        }
        assert_eq!(home.rows(), 0);
        Ok(())
    }

    /// Dies with a closed session's server left to run because another Yi was ending what a dead
    /// host had running just then.
    #[test]
    fn a_session_closes_while_another_yi_ends_a_dead_hosts_programs() -> Fallible {
        let mut home = Home::new("both")?;
        let at = home.0.to_path_buf();
        let board = at.join("family/a");
        let mut shell = home.shell("nohup sleep 20 >/dev/null 2>&1 & echo $! > server");
        let (command, since) = home.start(shell.process_group(0))?;
        let noted = note(&at, "command", (command, since), Some(&board));
        let noted = noted.ok_or("no row")?;
        let server = home.said("server")?;
        home.1.pop().ok_or("no shell")?.wait()?;
        drop(noted);

        let deaf =
            "trap 'echo 1 > asked' TERM; echo 1 > up; for i in $(seq 100); do sleep 0.1; done";
        let mut shell = home.shell(deaf);
        let (deaf, since) = home.start(shell.process_group(0))?;
        let noted = note(&at, "command", (deaf, since), None);
        home.said("up")?;
        noted.ok_or("no row")?.give_up();
        let reaped =
            std::thread::scope(|scope| -> Result<Vec<String>, Box<dyn std::error::Error>> {
                let reaps = scope.spawn(|| reap(&at));
                home.said("asked")?;
                assert!(runs(deaf), "the other Yi is not busy any more");
                assert_eq!(close(&at, &board), [format!("command {server}")]);
                Ok(reaps.join().map_err(|_| "the reap panicked")?)
            })?;
        assert_eq!(reaped, [format!("command {deaf}")]);
        assert!(over(server));
        Ok(())
    }
}
