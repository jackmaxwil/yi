//! `log://worker`, `docker://containers` and `service://yi`: what this machine is running, read
//! as any address is, so a client with no disk of this host's can show it.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use yi_types::url::Url;

use super::{DOCS, FAMILY, FetchError, JOB, Page, Resolver, TREE};

pub(super) const LOG: &str = "log";
pub(super) const DOCKER: &str = "docker";
pub(super) const SERVICE: &str = "service";

/// The schemes the resolver serves beyond [`yi_types::url::Scheme`]'s own: Yi's stores and this machine's own
/// facts, which name no host.
pub(crate) const OWN_SCHEMES: [&str; 6] = [FAMILY, TREE, DOCS, LOG, DOCKER, SERVICE];

/// Whether `scheme` is one [`Resolver::machine`] answers: a job or a fact of this machine.
pub(super) fn serves(scheme: &str) -> bool {
    [JOB, LOG, DOCKER, SERVICE].contains(&scheme)
}

/// Bytes an unpaged `log://worker` keeps from the end of the file.
pub const LOG_TAIL: usize = 64 * 1024;
/// Bytes one paged read of the log returns, whatever `limit` asked.
pub const LOG_PAGE: usize = 1 << 20;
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

/// `bytes` as text up to the last whole character, so a page never ends inside one.
fn whole(bytes: &[u8]) -> &[u8] {
    match std::str::from_utf8(bytes) {
        Err(error) if error.error_len().is_none() => {
            bytes.get(..error.valid_up_to()).unwrap_or(&[])
        }
        _ => bytes,
    }
}

impl Resolver {
    /// A job's output, the host's log, its containers or its services, paged as any text is.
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
            _ => self.resolve_job(url)?,
        };
        Ok(match page.map(|page| page.bytes(&text)) {
            Some((text, next)) => (text, by, next),
            None => (text, by, None),
        })
    }

    /// The worker's log: its last [`LOG_TAIL`] bytes under a header naming the file's size, or
    /// from an `offset` in bytes, at most [`LOG_PAGE`] a read, which a client follows by size.
    // ponytail: the default socket's log only; a daemon on another socket has its log elsewhere.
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
        let (start, take) = match page {
            Some(page) => (
                u64::try_from(page.offset).unwrap_or(u64::MAX),
                page.limit.min(LOG_PAGE),
            ),
            None => (total.saturating_sub(LOG_TAIL as u64), LOG_TAIL),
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
                (&mut file)
                    .take(take as u64 + (start - from))
                    .read_to_end(&mut bytes)
            })
            .map_err(backend)?;
        // Invariant: a page moves on, so a limit under one character's width reads that
        // character whole, up to three bytes past the limit.
        while whole(&bytes).is_empty() && bytes.len() < 4 {
            if (&mut file)
                .take(1)
                .read_to_end(&mut bytes)
                .map_err(backend)?
                == 0
            {
                break;
            }
        }
        let kept = whole(&bytes);
        let mut text = String::from_utf8_lossy(kept).into_owned();
        let end = from.saturating_add(kept.len() as u64);
        let next = (end < total).then(|| usize::try_from(end).unwrap_or(usize::MAX));
        if page.is_some() {
            return Ok((text, "worker-log".to_owned(), next));
        }
        let cut = start > 0;
        if cut {
            // Whole lines only: the one the cut lands in, or the byte before a clean cut, goes.
            let from = text
                .find('\n')
                .map_or(text.len(), |at| at.saturating_add(1));
            text.drain(..from);
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(LOG_FILE);
        let mut shown = format!("log worker · {name} · {total} bytes\n");
        if cut {
            shown.push_str(&format!(
                "[… last {} of {total} bytes shown · unpaged log cap {LOG_TAIL} bytes · read {url} with offset=1 and limit to page from the start]\n",
                text.len()
            ));
        }
        shown.push_str(&text);
        Ok((shown, "worker-log".to_owned(), None))
    }

    pub(super) fn resolve_docker(&self, url: &Url) -> Result<(String, String), FetchError> {
        named(url, "containers", "the host's containers")?;
        let ran = run("docker", &["ps", "-a", "--format", "{{json .}}"]);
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
        Ok((text, "host-services".to_owned()))
    }
}

struct Ran {
    stdout: String,
    stderr: String,
    ok: bool,
    cut: bool,
}

fn run(program: &str, args: &[&str]) -> Result<Ran, String> {
    let command = yi_tools::host_command(program, Path::new(".")).map_err(|_| {
        format!("{program} is not installed on this host, so there is nothing to list")
    })?;
    let mut command = command;
    command.args(args);
    let done = yi_tools::run_captured_until(command, None, None, TIMEOUT, OUTPUT_CAP)
        .map_err(|error| format!("{program} could not be run on this host: {error}"))?;
    Ok(Ran {
        ok: done.exit_code == Some(0),
        stdout: done.stdout,
        stderr: done.stderr,
        cut: done.truncated,
    })
}

/// One line per row of `ran`'s output that `keep` takes, at most `cap` of them, then a `[…]` row
/// for every cut. A command that gave nothing is one such row alone, saying why.
fn rows(
    ran: Result<Ran, String>,
    (program, noun, cap_name, cap): (&str, &str, &str, usize),
    next: &str,
    keep: impl Fn(&str) -> bool,
) -> String {
    let ran = match ran {
        Ok(ran) if ran.ok => ran,
        Ok(ran) => {
            let said = ran.stderr.lines().find(|line| !line.trim().is_empty());
            let why = said.map_or_else(
                || format!("it gave no answer within {TIMEOUT:?}"),
                |said| said.trim().chars().take(160).collect(),
            );
            return format!("[… {program} did not answer on this host: {why}]");
        }
        Err(why) => return format!("[… {why}]"),
    };
    let mut lines: Vec<&str> = ran
        .stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if ran.cut {
        lines.pop();
    }
    lines.retain(|line| keep(line));
    let total = lines.len();
    lines.truncate(cap);
    let kept = lines.len();
    let mut text = lines.join("\n");
    let mut notice = |row: String| {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&row);
    };
    if total > kept {
        notice(format!(
            "[… {kept} of {total} {noun} listed · {cap_name} {cap} · {next}]"
        ));
    }
    if ran.cut {
        notice(format!(
            "[… {program}'s output was cut at {OUTPUT_CAP} bytes (OUTPUT_CAP) · {next}]"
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
        assert_eq!((text.len(), next), (LOG_PAGE, Some(LOG_PAGE)));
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
            ok: true,
            cut: false,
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
            ok: false,
            cut: false,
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
            cut: true,
            ..ran("a\nb\npart")
        };
        let text = rows(Ok(cut), BOXES, "go on", |_| true);
        assert!(
            text.ends_with(&format!(
                "[… docker's output was cut at {OUTPUT_CAP} bytes (OUTPUT_CAP) · go on]"
            )),
            "{text}"
        );
        assert!(!text.contains("part"), "a half line is not a row");
        Ok(())
    }
}
