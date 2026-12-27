//! `log://worker`, `docker://containers` and `service://yi`: what this machine is running, read
//! as any address is, so a client with no disk of this host's can show it.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use yi_types::url::{Scheme, Url};

use super::{DOCS, FAMILY, FetchError, JOB, Page, Resolver, TREE};

pub(super) const LOG: &str = "log";
pub(super) const DOCKER: &str = "docker";
pub(super) const SERVICE: &str = "service";
const DEBUG: &str = "debug";

/// The schemes the resolver serves beyond [`Scheme`]'s own: Yi's stores and this machine's own
/// facts, which name no host.
pub(crate) const OWN_SCHEMES: [&str; 7] = [FAMILY, TREE, DOCS, LOG, DOCKER, SERVICE, DEBUG];

/// Whether `scheme` is one [`Resolver::machine`] answers: a job, the debugger or a fact
/// of this machine.
pub(super) fn serves(scheme: &str) -> bool {
    [JOB, LOG, DOCKER, SERVICE, DEBUG].contains(&scheme)
}

/// Invariant: the log, containers and services are a paired client's `_yi/read` alone, never the
/// model's `read`: no byte cap, wall rule or skill stands behind them for the agent.
pub(super) fn model(url: &Url) -> Result<&Url, FetchError> {
    match url.scheme() {
        Scheme::External(scheme) if [LOG, DOCKER, SERVICE].contains(&scheme.as_str()) => {
            Err(FetchError::Denied {
                url: url.to_string(),
                refusal: "served to a paired client only: a far client's `_yi/read` shows the host's log, containers and services in its panes, and the model's `read` does not open them".to_owned(),
            })
        }
        _ => Ok(url),
    }
}

/// Bytes an unpaged `log://worker` keeps from the end of the file.
pub const LOG_TAIL: usize = 64 * 1024;
/// Bytes one paged read of the log returns, whatever `limit` asked.
pub const LOG_PAGE: usize = 1 << 20;
/// Bytes a `docker://` or `service://` list keeps, rows and newlines.
pub const LIST_BYTES: usize = 51_200;
/// Containers `docker://containers` lists.
pub const MAX_CONTAINERS: usize = 500;
/// Services `service://yi` lists.
pub const MAX_SERVICES: usize = 200;
/// Bytes of one command's output kept.
const OUTPUT_CAP: usize = 8 << 20;
const TIMEOUT: Duration = Duration::from_secs(10);
const LOG_FILE: &str = ".yi/daemon.worker.log";

type Served = (String, String, Option<usize>);

fn named(url: &Url, only: &str, what: &str) -> Result<(), FetchError> {
    match url.path().trim_matches('/') == only {
        true => Ok(()),
        false => Err(FetchError::BadAddress {
            url: url.to_string(),
            detail: format!("{what} is {}://{only}", url.scheme()),
        }),
    }
}

/// `bytes` less a character the end cuts in two, so a page never ends inside one and the next
/// never starts on a continuation byte, whatever else the file holds.
fn whole(bytes: &[u8]) -> &[u8] {
    let n = bytes.len();
    for back in 1..=n.min(3) {
        let Some(byte) = n.checked_sub(back).and_then(|at| bytes.get(at)) else {
            break;
        };
        if byte & 0xC0 == 0x80 {
            continue;
        }
        let width = match byte {
            0xF0.. => 4,
            0xE0.. => 3,
            0xC0.. => 2,
            _ => 1,
        };
        return if width > back {
            bytes.get(..n.saturating_sub(back)).unwrap_or(bytes)
        } else {
            bytes
        };
    }
    bytes
}

/// Where an unpaged tail starts and how much it reads: the last [`LOG_TAIL`] bytes of the `total`
/// the header names, never more, so a log that grew meanwhile is read from the header's size on.
fn tail_window(total: u64) -> (u64, usize) {
    let start = total.saturating_sub(LOG_TAIL as u64);
    (
        start,
        usize::try_from(total.saturating_sub(start)).unwrap_or(LOG_TAIL),
    )
}

/// `bytes` as text of the same length: an invalid byte is `?`, so a client that adds the text's
/// length to its place in the file stays on the byte the host read to.
fn same_length(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Err(error) = std::str::from_utf8(rest) {
        let (good, bad) = rest.split_at(error.valid_up_to());
        out.push_str(std::str::from_utf8(good).unwrap_or_default());
        let skip = error.error_len().unwrap_or(bad.len());
        out.extend(std::iter::repeat_n('?', skip));
        rest = bad.get(skip..).unwrap_or_default();
    }
    out.push_str(std::str::from_utf8(rest).unwrap_or_default());
    out
}

impl Resolver {
    /// This session's paused program: the whole of it, or the variable the address names.
    pub(super) fn resolve_debug(&self, url: &Url) -> Result<(String, String), FetchError> {
        let by = "the debugger".to_owned();
        let Some(debug) = self.job_owner.and_then(crate::debug::held) else {
            let text = "nothing is being debugged in this session; the user starts a program in the debugger of their app";
            return Ok((text.to_owned(), by));
        };
        let page = debug.page(url.path());
        let text = page.map_err(|what| FetchError::NotFound {
            url: url.to_string(),
            what,
        })?;
        Ok((text, by))
    }

    /// A job's output, the paused program, the host's log, its containers or its services, paged
    /// as any text is.
    pub(super) fn machine(
        &self,
        url: &Url,
        scheme: &str,
        page: Option<Page>,
    ) -> Result<Served, FetchError> {
        let (text, by) = match scheme {
            LOG => return self.resolve_log(url, page),
            DOCKER => self.resolve_docker(url)?,
            SERVICE => self.resolve_service(url)?,
            DEBUG => self.resolve_debug(url)?,
            _ => self.resolve_job(url)?,
        };
        Ok(match page.map(|page| page.bytes(&text)) {
            Some((text, next)) => (text, by, next),
            None => (text, by, None),
        })
    }

    /// The worker's log: its last [`LOG_TAIL`] bytes under a header naming the file's size, or
    /// from an `offset` in bytes, at most [`LOG_PAGE`] a read. Only the default socket's log.
    pub(super) fn resolve_log(&self, url: &Url, page: Option<Page>) -> Result<Served, FetchError> {
        named(url, "worker", "the worker's log")?;
        let path = self.home().join(LOG_FILE);
        let gate = yi_permission::ReadGate::new(&yi_permission::CatastrophicContext::detect(
            self.workspace(),
        ));
        let walls = self.wall().deny_read;
        let judged = gate
            .judge_read(&path, &walls)
            .and_then(|()| super::regular(&path));
        let mut file = (judged.and_then(|()| gate.open(&path, &walls)))
            .map_err(|error| super::opened_error(url, &path, error))?;
        let backend = |error: std::io::Error| FetchError::Backend {
            url: url.to_string(),
            message: error.to_string(),
        };
        let total = file.metadata().map_err(backend)?.len();
        log_of(url, page, &path, &mut file, total)
    }

    pub(super) fn resolve_docker(&self, url: &Url) -> Result<(String, String), FetchError> {
        named(url, "containers", "the host's containers")?;
        let row = r#"{"ID":{{json .ID}},"Names":{{json .Names}},"Image":{{json .Image}},"State":{{json .State}},"Status":{{json .Status}},"Ports":{{json .Ports}}}"#;
        let ran = run("docker", &["ps", "-a", "--format", row]);
        let next = "`docker ps -a` in bash lists them all";
        let text = rows(
            ran,
            ("docker", "containers", "MAX_CONTAINERS", MAX_CONTAINERS),
            next,
            |_| true,
        );
        Ok((text, "host-docker".to_owned()))
    }

    pub(super) fn resolve_service(&self, url: &Url) -> Result<(String, String), FetchError> {
        named(url, "yi", "the host's Yi services")?;
        let ran = run("launchctl", &["list"]);
        let next = "`launchctl list` in bash lists them all";
        let keep = |line: &str| {
            let label = line.rsplit('\t').next().unwrap_or_default();
            label.starts_with("com.yi.") || label.starts_with("yi.")
        };
        let text = rows(
            ran,
            ("launchctl", "services", "MAX_SERVICES", MAX_SERVICES),
            next,
            keep,
        );
        // Invariant: the daemon serving this read runs whether or not launchd started it, so it
        // leads the list in `launchctl list`'s own columns, the one row no plist names.
        Ok((
            lead_with_daemon(daemon_pid(), &text),
            "host-services".to_owned(),
        ))
    }
}

static DAEMON: OnceLock<u32> = OnceLock::new();

/// The `yi serve` this process works under, else this process: a session's worker is a child
/// of the daemon, and a read served outside one is served by Yi itself. Asked once per process.
fn daemon_pid() -> u32 {
    *DAEMON.get_or_init(|| {
        let named = std::env::var(yi_types::SERVED_WORKER_VAR).ok();
        let parent = std::os::unix::process::parent_id();
        daemon_of(named.as_deref(), parent, std::process::id())
    })
}

/// `parent` when the daemon the served-worker variable names is it, else `this`.
fn daemon_of(named: Option<&str>, parent: u32, this: u32) -> u32 {
    let served = is_served_worker(named, parent).then_some(parent);
    served.unwrap_or(this)
}

pub fn is_served_worker(named: Option<&str>, parent: u32) -> bool {
    named.and_then(|pid| pid.parse::<u32>().ok()) == Some(parent)
}

/// `text` led by the daemon's row, unless launchd already lists that pid.
fn lead_with_daemon(daemon: u32, text: &str) -> String {
    let pid = daemon.to_string();
    if text
        .lines()
        .any(|line| line.split('\t').next() == Some(pid.as_str()))
    {
        return text.to_owned();
    }
    format!("{pid}\t0\tyi.serve\n{text}")
}

/// The worker's log as `total` bytes long: a tail or a page of `file`. `total` is what the header
/// names, so a file that grew since is read no further than it.
fn log_of(
    url: &Url,
    page: Option<Page>,
    path: &Path,
    file: &mut std::fs::File,
    total: u64,
) -> Result<Served, FetchError> {
    let backend = |error: std::io::Error| FetchError::Backend {
        url: url.to_string(),
        message: error.to_string(),
    };
    let asked = page.map(|page| page.limit);
    if page.is_some_and(|page| u64::try_from(page.offset).unwrap_or(u64::MAX) > total) {
        let said = format!(
            "[… log restarted: {total} bytes now, fewer than the offset asked · read {url} for its tail]"
        );
        return Ok((said, "worker-log".to_owned(), None));
    }
    let (start, take) = match page {
        Some(page) => (
            u64::try_from(page.offset).unwrap_or(u64::MAX),
            page.limit.min(LOG_PAGE),
        ),
        None => tail_window(total),
    };
    // An unpaged tail reads one byte early, so it can tell a cut at a line start from one inside.
    let from = if page.is_some() {
        start
    } else {
        start.saturating_sub(1)
    };
    let mut bytes = Vec::new();
    (file.seek(SeekFrom::Start(from)))
        .and_then(|_| {
            file.by_ref()
                .take(take as u64 + (start - from))
                .read_to_end(&mut bytes)
        })
        .map_err(backend)?;
    // Invariant: a page moves on, so a limit under one character's width reads that
    // character whole, up to three bytes past the limit.
    while whole(&bytes).is_empty() && bytes.len() < 4 {
        if file
            .by_ref()
            .take(1)
            .read_to_end(&mut bytes)
            .map_err(backend)?
            == 0
        {
            break;
        }
    }
    let kept = whole(&bytes);
    let mut text = same_length(kept);
    let end = from.saturating_add(kept.len() as u64);
    let next = (end < total).then(|| usize::try_from(end).unwrap_or(usize::MAX));
    if page.is_some() {
        if let (Some(asked), Some(next)) = (asked.filter(|asked| *asked > LOG_PAGE), next) {
            text.push_str(&format!(
                "\n[… {} bytes read · LOG_PAGE cap {LOG_PAGE} bytes a read, {asked} asked · read {url} with offset={} for the rest]",
                kept.len(),
                next.saturating_add(1)
            ));
        }
        return Ok((text, "worker-log".to_owned(), next));
    }
    let cut = start > 0;
    // Whole lines only: the one the cut lands in, or the byte before a clean cut, goes. A tail
    // that is one line has none to keep, so it is shown from inside that line instead.
    let mut inside = false;
    if cut {
        match text.find('\n').map(|at| at.saturating_add(1)) {
            Some(from) if from < text.len() => drop(text.drain(..from)),
            _ => {
                inside = true;
                text.drain(..text.chars().next().map_or(0, char::len_utf8));
            }
        }
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(LOG_FILE);
    let mut shown = format!("log worker · {name} · {total} bytes\n");
    if cut {
        shown.push_str(&format!(
            "[… last {} of {total} bytes shown{} · unpaged log cap {LOG_TAIL} bytes · read {url} with offset=1 and limit to page from the start]\n",
            text.len(),
            if inside { ", the end of one long line" } else { "" }
        ));
    }
    shown.push_str(&text);
    Ok((shown, "worker-log".to_owned(), None))
}

struct Ran {
    stdout: String,
    stderr: String,
    /// The exit status; none for a command stopped on its timeout or a signal.
    code: Option<i32>,
    /// Whether this side stopped it for running past [`TIMEOUT`].
    stopped: bool,
    /// Bytes kept over bytes the command wrote, when its output was cut at [`OUTPUT_CAP`].
    cut: Option<(usize, usize)>,
}

/// Where Docker Desktop and Homebrew put `docker` when a daemon started by launchd has a PATH
/// that holds neither. Desktop's `docker` source keeps the same list (separate workspaces).
const DOCKER_AT: [&str; 3] = [
    "/usr/local/bin/docker",
    "/opt/homebrew/bin/docker",
    "/Applications/Docker.app/Contents/Resources/bin/docker",
];

/// The first of `paths` that exists.
fn first_existing<'a>(paths: &[&'a str]) -> Option<&'a str> {
    paths.iter().copied().find(|path| Path::new(path).exists())
}

/// The `docker` locations to try when it is not on the PATH, and none for any other program.
fn fixed_for(program: &str) -> &'static [&'static str] {
    if program == "docker" { &DOCKER_AT } else { &[] }
}

fn run(program: &str, args: &[&str]) -> Result<Ran, String> {
    run_in(program, args, fixed_for(program))
}

/// `program` on the PATH, else the first of `fixed` that exists.
fn run_in(program: &str, args: &[&str], fixed: &[&str]) -> Result<Ran, String> {
    let here = Path::new(".");
    let command = yi_tools::host_command(program, here)
        .or_else(|error| {
            let found = first_existing(fixed);
            found.map_or(Err(error), |path| yi_tools::host_command(path, here))
        })
        .map_err(|_| match fixed.is_empty() {
            false => format!("{program} was not found on the daemon's PATH or at {}, so there is nothing to list", fixed.join(", ")),
            true => format!("{program} is not on this host (a Mac has it, a Linux host does not), so its Yi services are not listed here"),
        })?;
    let mut command = command;
    command.args(args);
    let done = yi_tools::run_captured_until(command, None, None, TIMEOUT, OUTPUT_CAP)
        .map_err(|error| format!("{program} could not be run on this host: {error}"))?;
    Ok(Ran {
        code: done.exit_code,
        stopped: done.cancelled,
        stdout: done.stdout,
        stderr: done.stderr,
        cut: done.cut.filter(|_| done.stdout_cut),
    })
}

/// The rows of `ran`'s output that `keep` takes, at most `cap` and [`LIST_BYTES`], then a `[…]`
/// row for every cut; a command that gave nothing is one such row, saying why.
fn rows(
    ran: Result<Ran, String>,
    (program, noun, cap_name, cap): (&str, &str, &str, usize),
    next: &str,
    keep: impl Fn(&str) -> bool,
) -> String {
    let ran = match ran {
        Ok(ran) if ran.code == Some(0) => ran,
        Ok(ran) => {
            let said = ran.stderr.lines().find(|line| !line.trim().is_empty());
            let why = match (said, ran.code) {
                (Some(said), _) => {
                    let said = said.trim();
                    let more = said.chars().count().saturating_sub(160);
                    let cut = if more > 0 {
                        format!(" […+{more} characters, cap 160]")
                    } else {
                        String::new()
                    };
                    format!(
                        "did not answer on this host: {}{cut}",
                        said.chars().take(160).collect::<String>()
                    )
                }
                (None, Some(code)) => {
                    format!("failed on this host: it exited {code} and said nothing")
                }
                (None, None) if ran.stopped => {
                    format!("did not answer on this host within {TIMEOUT:?} and was stopped")
                }
                (None, None) => "was killed by a signal on this host".to_owned(),
            };
            return format!("[… {program} {why}]");
        }
        Err(why) => return format!("[… {why}]"),
    };
    let mut lines: Vec<&str> = ran
        .stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if ran.cut.is_some() {
        lines.pop();
    }
    lines.retain(|line| keep(line));
    let total = lines.len();
    let (mut kept, mut bytes) = (0, 0_usize);
    for line in lines.iter().take(cap) {
        let next = bytes
            .saturating_add(line.len())
            .saturating_add(usize::from(kept > 0));
        if next > LIST_BYTES {
            break;
        }
        (kept, bytes) = (kept + 1, next);
    }
    let mut text = lines
        .iter()
        .take(kept)
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    let mut notice = |row: String| {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&row);
    };
    if total > kept {
        let by = if kept < cap {
            format!("LIST_BYTES {LIST_BYTES} bytes")
        } else {
            format!("{cap_name} {cap}")
        };
        notice(format!(
            "[… {kept} of {total} {noun} listed · {by} · {next}]"
        ));
    }
    if let Some((kept, got)) = ran.cut {
        notice(format!(
            "[… {program}'s output was cut: {kept} of {got} bytes kept · OUTPUT_CAP {OUTPUT_CAP} bytes · {next}]"
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;
    use crate::scratch::Scratch;
    use crate::wall::Wall;

    type Check = Result<(), Box<dyn Error>>;

    fn host(log: &str) -> Result<(Scratch, Resolver), Box<dyn Error>> {
        host_of(log.as_bytes())
    }

    fn host_of(log: &[u8]) -> Result<(Scratch, Resolver), Box<dyn Error>> {
        let home = Scratch::new("yi-fetch-host")?;
        std::fs::create_dir_all(home.join(".yi"))?;
        std::fs::write(home.join(LOG_FILE), log)?;
        let resolver =
            Resolver::new(home.to_path_buf(), Wall::default()).with_home(home.to_path_buf());
        Ok((home, resolver))
    }

    fn log(
        resolver: &Resolver,
        offset: Option<usize>,
        limit: usize,
    ) -> Result<Served, Box<dyn Error>> {
        let url: Url = "log://worker".parse()?;
        let page = offset.map(|offset| Page { offset, limit });
        Ok(resolver.resolve_log(&url, page)?)
    }

    /// Dies with a cap that cuts without saying so, or a notice that is there at the cap itself.
    #[test]
    fn the_log_is_cut_loudly_one_byte_past_its_tail_cap_and_not_at_it() -> Check {
        let line = format!("{}\n", "x".repeat(63));
        let at_cap = line.repeat(LOG_TAIL / line.len());
        assert_eq!(at_cap.len(), LOG_TAIL);
        let (_home, resolver) = host(&at_cap)?;
        let (text, _, next) = log(&resolver, None, 0)?;
        assert_eq!(
            text,
            format!("log worker · daemon.worker.log · {LOG_TAIL} bytes\n{at_cap}")
        );
        assert_eq!(next, None);

        let (_home, resolver) = host(&format!("a{at_cap}"))?;
        let (text, _, _) = log(&resolver, None, 0)?;
        let total = LOG_TAIL + 1;
        let cut = format!(
            "[… last {} of {total} bytes shown · unpaged log cap {LOG_TAIL} bytes · read log://worker with offset=1 and limit to page from the start]",
            LOG_TAIL + 1 - (line.len() + 1)
        );
        assert!(text.lines().nth(1) == Some(&cut), "{:.300}", text);
        Ok(())
    }

    /// Dies with a follower that loses a line at a page end, or a page that ends inside a
    /// character and reads as garbage.
    #[test]
    fn pages_follow_the_file_by_bytes_and_end_on_whole_characters() -> Check {
        let body = "héllo wörld\n".repeat(40);
        let (_home, resolver) = host(&body)?;
        let (mut got, mut at) = (String::new(), 0);
        loop {
            let (text, _, next) = log(&resolver, Some(at), 3)?;
            got.push_str(&text);
            match next {
                Some(next) => {
                    assert!(next > at, "a page must move on");
                    at = next;
                }
                None => break,
            }
        }
        assert_eq!(got, body);
        let (one, _, next) = log(&resolver, Some(1), 1)?;
        assert_eq!(
            (one.as_str(), next),
            ("é", Some(3)),
            "a limit under a character reads it whole"
        );
        let (past, _, next) = log(&resolver, Some(body.len()), 7)?;
        assert_eq!(
            (past.as_str(), next),
            ("", None),
            "an offset at the end reads nothing"
        );
        Ok(())
    }

    #[test]
    fn a_page_asks_no_more_than_the_page_cap() -> Check {
        let (_home, resolver) = host(&"y".repeat(LOG_PAGE + 1))?;
        let (text, _, next) = log(&resolver, Some(0), LOG_PAGE + 1)?;
        let row = format!(
            "[… {LOG_PAGE} bytes read · LOG_PAGE cap {LOG_PAGE} bytes a read, {} asked · read log://worker with offset={} for the rest]",
            LOG_PAGE + 1,
            LOG_PAGE + 1
        );
        assert_eq!(
            (text, next),
            (format!("{}\n{row}", "y".repeat(LOG_PAGE)), Some(LOG_PAGE))
        );
        let (exact, _, next) = log(&resolver, Some(0), LOG_PAGE)?;
        assert_eq!(
            (exact.len(), next),
            (LOG_PAGE, Some(LOG_PAGE)),
            "no row at the cap"
        );
        Ok(())
    }

    /// Dies with a client that cannot tell its log was replaced: an offset past the end says so.
    #[test]
    fn an_offset_past_a_shorter_log_says_it_restarted() -> Check {
        let (_home, resolver) = host("fresh\n")?;
        let (at_end, _, _) = log(&resolver, Some(6), 10)?;
        assert_eq!(
            at_end, "",
            "an offset at the end is a log that has not grown"
        );
        let (said, _, next) = log(&resolver, Some(7), 10)?;
        assert_eq!(
            (said.as_str(), next),
            (
                "[… log restarted: 6 bytes now, fewer than the offset asked · read log://worker for its tail]",
                None
            )
        );
        Ok(())
    }

    /// Dies with a tail whose last 64 KiB is one line ending the file: it showed no text at all.
    #[test]
    fn a_tail_that_is_one_long_line_with_its_newline_is_still_shown() -> Check {
        let (_home, resolver) = host(&format!("{}\n", "a".repeat(69_999)))?;
        let (text, _, _) = log(&resolver, None, 0)?;
        let body = text.splitn(3, '\n').nth(2).ok_or("no body")?;
        assert_eq!(body, format!("{}\n", "a".repeat(65_535)));
        Ok(())
    }

    /// Dies with a tail that shows `last 0 of N bytes` and no text when its last 64 KiB is one line.
    #[test]
    fn a_tail_that_is_one_long_line_is_shown_from_inside_it() -> Check {
        let (_home, resolver) = host(&"a".repeat(70_000))?;
        let (text, _, _) = log(&resolver, None, 0)?;
        let (head, rest) = text.split_once('\n').ok_or("no header")?;
        assert_eq!(head, "log worker · daemon.worker.log · 70000 bytes");
        let (row, body) = rest.split_once('\n').ok_or("no row")?;
        assert_eq!(
            row,
            "[… last 65536 of 70000 bytes shown, the end of one long line · unpaged log cap 65536 bytes · read log://worker with offset=1 and limit to page from the start]"
        );
        assert_eq!(body, "a".repeat(65_536));
        Ok(())
    }

    /// Dies with a page that starts on a continuation byte: a file holding an invalid byte
    /// defeated the check that trims a character the page end cuts in two.
    #[test]
    fn a_page_ends_before_a_cut_character_even_when_the_file_has_an_invalid_byte() -> Check {
        let (_home, resolver) = host_of(b"ab\xff\xc3\xa9cd")?;
        let (first, _, next) = log(&resolver, Some(0), 4)?;
        assert_eq!((first.as_str(), next), ("ab?", Some(3)));
        let (rest, _, next) = log(&resolver, Some(3), 4)?;
        assert_eq!((rest.as_str(), next), ("\u{e9}cd", None));
        let (all, _, _) = log(&resolver, Some(0), 100)?;
        assert_eq!(
            all.len(),
            7,
            "the text is as long as the bytes it came from: {all:?}"
        );
        Ok(())
    }

    /// Dies with the model's own `read` opening the host's log, containers or services, which are
    /// a paired client's panes and carry no cap, wall rule or skill for the agent.
    #[test]
    fn the_models_read_of_a_hosts_fact_is_refused_and_a_job_is_not() -> Check {
        let (_home, resolver) = host("one\n")?;
        for address in ["log://worker", "docker://containers", "service://yi"] {
            let said = resolver
                .fetch(&address.parse()?)
                .err()
                .ok_or(address)?
                .to_string();
            assert!(
                said.contains("served to a paired client only"),
                "{address}: {said}"
            );
        }
        let job = resolver
            .fetch(&"job://999999".parse()?)
            .err()
            .ok_or("a job")?;
        assert!(job.to_string().contains("not found"), "{job}");
        Ok(())
    }

    #[test]
    fn another_address_is_refused_naming_the_one_that_reads() -> Check {
        let (_home, resolver) = host("")?;
        let url: Url = "log://daemon".parse()?;
        let said = resolver
            .resolve_log(&url, None)
            .err()
            .ok_or("served")?
            .to_string();
        assert!(said.contains("the worker's log is log://worker"), "{said}");
        Ok(())
    }

    fn ran(stdout: &str) -> Ran {
        Ran {
            stdout: stdout.to_owned(),
            stderr: String::new(),
            code: Some(0),
            stopped: false,
            cut: None,
        }
    }

    fn done(stdout: &str) -> Result<Ran, String> {
        Ok(ran(stdout))
    }

    const BOXES: (&str, &str, &str, usize) =
        ("docker", "containers", "MAX_CONTAINERS", MAX_CONTAINERS);

    /// Dies with a list that drops its 501st container without a row, or a row at the 500th.
    #[test]
    fn containers_are_cut_loudly_one_past_their_cap_and_not_at_it() {
        let boxes = |n: usize| {
            (0..n)
                .map(|i| format!("{{\"Names\":\"c{i}\"}}\n"))
                .collect::<String>()
        };
        let at = rows(done(&boxes(MAX_CONTAINERS)), BOXES, "next", |_| true);
        assert_eq!(at.lines().count(), MAX_CONTAINERS);
        let past = rows(done(&boxes(MAX_CONTAINERS + 1)), BOXES, "go on", |_| true);
        assert_eq!(past.lines().count(), MAX_CONTAINERS + 1);
        assert_eq!(
            past.lines().last(),
            Some("[… 500 of 501 containers listed · MAX_CONTAINERS 500 · go on]")
        );
    }

    /// Dies with a list over 50 KiB (366 KB of Compose rows was measured), or a cut that does not
    /// name the byte cap: eight-byte rows make 51,200 bytes with their newlines at 5,689 of them.
    #[test]
    fn a_list_is_cut_in_bytes_one_row_past_the_cap_and_not_at_it() {
        let big = ("docker", "containers", "MAX_CONTAINERS", 10_000);
        let rows_of = |n: usize| "abcdefgh\n".repeat(n);
        let at = rows(done(&rows_of(5_689)), big, "go on", |_| true);
        assert_eq!((at.len(), at.lines().count()), (LIST_BYTES, 5_689));
        let past = rows(done(&rows_of(5_690)), big, "go on", |_| true);
        assert_eq!(
            past.lines().last(),
            Some("[… 5689 of 5690 containers listed · LIST_BYTES 51200 bytes · go on]")
        );
    }

    /// Dies with a command killed by a signal called a timeout, or a timeout called a signal.
    #[test]
    fn a_stopped_command_and_a_killed_one_are_told_apart() {
        let said = |stopped| {
            let gone = Ran {
                code: None,
                stopped,
                ..ran("")
            };
            rows(Ok(gone), BOXES, "", |_| true)
        };
        assert_eq!(
            said(true),
            "[… docker did not answer on this host within 10s and was stopped]"
        );
        assert_eq!(
            said(false),
            "[… docker was killed by a signal on this host]"
        );
    }

    #[test]
    fn a_long_error_line_says_it_was_cut() {
        let long = Ran {
            code: Some(1),
            stderr: "x".repeat(170),
            ..ran("")
        };
        let said = rows(Ok(long), BOXES, "", |_| true);
        assert_eq!(
            said,
            format!(
                "[… docker did not answer on this host: {} […+10 characters, cap 160]]",
                "x".repeat(160)
            )
        );
    }

    /// Dies with `fixed_for` naming no path for `docker` (the wiring `run` hands `run_in`), or
    /// some for another program. `run_in`'s own fallback is the test above, with a scratch script.
    #[test]
    fn only_docker_is_tried_at_fixed_paths() {
        assert_eq!(fixed_for("docker"), DOCKER_AT);
        assert!(fixed_for("docker").contains(&"/usr/local/bin/docker"));
        assert!(fixed_for("launchctl").is_empty());
    }

    #[test]
    fn a_tail_window_is_the_log_and_no_more() {
        assert_eq!(tail_window(100), (0, 100));
        assert_eq!(tail_window(LOG_TAIL as u64 + 5), (5, LOG_TAIL));
    }

    /// Dies with `docker` called missing under launchd, whose PATH lacks the folder it lives in.
    #[test]
    fn a_program_is_found_at_a_fixed_path_when_it_is_not_on_the_path() -> Check {
        let dir = Scratch::new("yi-fetch-fixed")?;
        let there = dir.join("docker");
        std::fs::write(&there, "")?;
        let (gone, here) = ("/no/such/docker", there.to_string_lossy().into_owned());
        assert_eq!(first_existing(&[gone, &here]), Some(here.as_str()));
        assert_eq!(first_existing(&[gone]), None);
        Ok(())
    }

    fn script(dir: &Scratch, name: &str, body: &str) -> Result<String, Box<dyn Error>> {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n"))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// Dies with the fixed-path retry deleted from `run`: the Containers pane would say docker
    /// is not installed on a Mac whose daemon's PATH holds no folder `docker` lives in.
    #[test]
    fn a_program_off_the_path_is_run_from_the_fixed_path_and_listed() -> Check {
        let dir = Scratch::new("yi-fetch-run-fixed")?;
        let at = script(&dir, "docker", "echo '{\"Names\":\"web\"}'")?;
        let ran = run_in("yi-b18-no-such-docker", &[], &[&at])?;
        assert_eq!(
            (ran.code, ran.stdout.as_str()),
            (Some(0), "{\"Names\":\"web\"}\n")
        );
        let missing = run_in("yi-b18-no-such-docker", &[], &["/no/such/docker"]).err();
        assert!(missing.is_some_and(|said| said.contains("/no/such/docker")));
        Ok(())
    }

    /// Dies with a chatty stderr that costs a list its last row behind a false cut notice: the
    /// command's streams are merged into one `cut`, and only stdout's counts.
    #[test]
    fn nine_megabytes_of_stderr_do_not_cut_a_whole_list() -> Check {
        let dir = Scratch::new("yi-fetch-run-chatty")?;
        let at = script(
            &dir,
            "docker",
            "echo a; echo b; head -c 9000000 /dev/zero >&2",
        )?;
        let ran = run_in("yi-b18-no-such-docker", &[], &[&at])?;
        assert!(
            ran.cut.is_none(),
            "stderr's cut is not the list's: {:?}",
            ran.cut
        );
        let text = rows(Ok(ran), BOXES, "go on", |_| true);
        assert_eq!(text, "a\nb");
        Ok(())
    }

    /// Dies with a tail read past the size its header names: a log that grew since the size was
    /// taken is read no further than that size, so the client's next page starts where it ended.
    #[test]
    fn a_tail_stops_at_the_size_it_names_when_the_log_has_grown() -> Check {
        let (home, _resolver) = host(&"x".repeat(100))?;
        let path = home.join(LOG_FILE);
        let mut file = std::fs::File::open(&path)?;
        let url: Url = "log://worker".parse()?;
        let (text, _, _) = log_of(&url, None, &path, &mut file, 60)?;
        assert_eq!(
            text,
            format!(
                "log worker · daemon.worker.log · 60 bytes\n{}",
                "x".repeat(60)
            )
        );
        Ok(())
    }

    #[test]
    fn a_command_that_failed_with_no_message_says_how() {
        let said = |code| {
            let failed = Ran { code, ..ran("") };
            rows(Ok(failed), BOXES, "", |_| true)
        };
        assert_eq!(
            said(Some(3)),
            "[… docker failed on this host: it exited 3 and said nothing]"
        );
    }

    #[test]
    fn a_host_with_no_docker_answers_one_row_that_says_so() {
        let missing = rows(
            Err("docker is not installed on this host".to_owned()),
            BOXES,
            "",
            |_| true,
        );
        assert_eq!(missing, "[… docker is not installed on this host]");
        let stopped = Ran {
            stdout: String::new(),
            stderr: "Cannot connect to the Docker daemon at unix:///x\nIs it running?\n".to_owned(),
            code: Some(1),
            stopped: false,
            cut: None,
        };
        let said = rows(Ok(stopped), BOXES, "", |_| true);
        assert_eq!(
            said,
            "[… docker did not answer on this host: Cannot connect to the Docker daemon at unix:///x]"
        );
    }

    #[test]
    fn only_yi_services_are_listed_and_an_output_cut_at_its_cap_says_so() -> Check {
        let list =
            "123\t0\tcom.yi.daemon\n-\t78\tyi.forge-runner\n-\t0\tcom.apple.x\n-\t0\tcom.yis";
        let text = rows(
            done(list),
            ("launchctl", "services", "MAX_SERVICES", MAX_SERVICES),
            "",
            |line| {
                line.rsplit('\t')
                    .next()
                    .is_some_and(|l| l.starts_with("com.yi.") || l.starts_with("yi."))
            },
        );
        assert_eq!(text, "123\t0\tcom.yi.daemon\n-\t78\tyi.forge-runner");
        let cut = Ran {
            cut: Some((8, 20)),
            ..ran("a\nb\npart")
        };
        let text = rows(Ok(cut), BOXES, "go on", |_| true);
        assert!(
            text.ends_with(&format!(
                "[… docker's output was cut: 8 of 20 bytes kept · OUTPUT_CAP {OUTPUT_CAP} bytes · go on]"
            )),
            "{text}"
        );
        assert!(!text.contains("part"), "a half line is not a row");
        Ok(())
    }

    #[test]
    fn the_daemon_row_is_not_listed_twice_when_launchd_lists_its_pid() {
        let listed = "42\t0\tyi.serve\n41\t0\tcom.yi.other";
        assert_eq!(lead_with_daemon(42, listed), listed);
        assert_eq!(
            lead_with_daemon(7, listed),
            "7\t0\tyi.serve\n42\t0\tyi.serve\n41\t0\tcom.yi.other"
        );
    }

    #[test]
    fn a_served_worker_names_its_daemon_and_any_other_parent_is_not() {
        assert_eq!(daemon_of(Some("42"), 42, 7), 42);
        assert_eq!(daemon_of(Some("41"), 42, 7), 7);
        assert_eq!(daemon_of(Some("junk"), 42, 7), 7);
        assert_eq!(daemon_of(None, 42, 7), 7);
    }
}
