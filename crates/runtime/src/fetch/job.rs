use yi_tools::jobs::{JobId, JobState, Outcome, registry};
use yi_types::acp::AcpJobOutput;
use yi_types::url::Url;

use super::{FetchError, Resolver};

pub fn job_output(job: u64, since: u64) -> Option<AcpJobOutput> {
    let jobs = registry();
    let report = jobs.report(JobId(job))?;
    let chunk = jobs.output_since(JobId(job), since).ok()?;
    let (done, exit_code) = match report.state {
        JobState::Running => (false, None),
        JobState::Settled(Outcome::Exited { code }) => (true, code),
        JobState::Settled(Outcome::Killed) => (true, None),
    };
    Some(AcpJobOutput {
        command: report.command,
        text: chunk.text,
        next: chunk.next,
        dropped: chunk.dropped,
        done,
        exit_code,
    })
}

impl Resolver {
    pub(super) fn resolve_job(&self, url: &Url) -> Result<(String, String), FetchError> {
        let id = url.path().trim_matches('/');
        let job = id.parse().map_err(|_| FetchError::BadAddress {
            url: url.to_string(),
            detail: "a job address is job://<id>, the number bash gave the job".to_owned(),
        })?;
        let output = job_output(job, 0).ok_or_else(|| FetchError::NotFound {
            url: url.to_string(),
            what: format!("job {job} in this session's process"),
        })?;
        let state = match (output.done, output.exit_code) {
            (false, _) => "running".to_owned(),
            (true, Some(code)) => format!("exited {code}"),
            (true, None) => "killed".to_owned(),
        };
        let mut text = format!("job {job} · {} · {state}\n", output.command);
        if output.dropped > 0 {
            text.push_str(&format!(
                "[… {} earlier bytes not kept (OUTPUT_CAP {} bytes a job); the rest follows]\n",
                output.dropped,
                yi_tools::OUTPUT_CAP
            ));
        }
        text.push_str(&output.text);
        Ok((text, format!("job {job}")))
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    fn run(command: &str) -> Result<JobId, Box<dyn Error>> {
        let never: yi_tools::CancelFlag = Arc::new(|| false);
        let id = yi_tools::jobs::spawn_job(command, &std::env::temp_dir(), &never, None, None)?;
        registry().wait_settled(Some(id), Duration::from_secs(20));
        Ok(id)
    }

    fn read(address: &str) -> Result<String, Box<dyn Error>> {
        let resolver = Resolver::new(std::env::temp_dir(), crate::Wall::default());
        Ok(resolver.fetch(&address.parse()?)?.text)
    }

    /// Dies with a job unreadable by address, told running once settled, or cut without its row.
    #[test]
    fn a_job_reads_back_by_its_address_naming_what_it_ran_and_what_was_cut()
    -> Result<(), Box<dyn Error>> {
        let small = run("printf 'one\\ntwo\\n'; exit 3")?;
        let text = read(&format!("job://{}", small.0))?;
        assert_eq!(
            text,
            format!(
                "job {} · printf 'one\\ntwo\\n'; exit 3 · exited 3\none\ntwo\n",
                small.0
            )
        );
        let past = yi_tools::OUTPUT_CAP + 1;
        let big = run(&format!("head -c {past} /dev/zero | tr '\\0' x"))?;
        let text = read(&format!("job://{}", big.0))?;
        let cut = format!(
            "[… 1 earlier bytes not kept (OUTPUT_CAP {} bytes a job); the rest follows]",
            yi_tools::OUTPUT_CAP
        );
        assert!(text.contains(&cut), "{:.200}", text);
        let missing = read("job://999999").map_err(|error| error.to_string());
        assert!(missing.is_err_and(|error| error.contains("not found")));
        Ok(())
    }
}
