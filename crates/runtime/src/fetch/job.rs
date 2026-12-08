use yi_tools::jobs::{JobId, JobOwner, JobState, Outcome, registry};
use yi_types::acp::AcpJobOutput;
use yi_types::url::Url;

use super::{FetchError, Resolver};

pub fn job_output(owner: JobOwner, job: u64, since: u64) -> Option<AcpJobOutput> {
    let jobs = registry();
    let report = jobs.report_for(JobId(job), Some(owner))?;
    let chunk = jobs.output_since_for(JobId(job), since, owner).ok()?;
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
        let output = self
            .job_owner
            .and_then(|owner| job_output(owner, job, 0))
            .ok_or_else(|| FetchError::NotFound {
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
    use std::time::Duration;

    use super::*;

    fn run(owner: JobOwner, command: &str) -> Result<JobId, Box<dyn Error>> {
        let mut context = yi_tools::ToolContext::new(std::env::temp_dir());
        context.job_owner = Some(owner);
        let run = yi_tools::jobs::run_or_background(
            command,
            &context,
            Some(Duration::ZERO),
            Duration::from_secs(20),
            None,
            None,
        )?;
        let yi_tools::jobs::Run::Backgrounded(id) = run else {
            return Err("job did not background".into());
        };
        registry().wait_settled(Some(id), Duration::from_secs(20));
        Ok(id)
    }

    fn read(owner: JobOwner, address: &str) -> Result<String, Box<dyn Error>> {
        let resolver =
            Resolver::new(std::env::temp_dir(), crate::Wall::default()).with_job_owner(owner);
        Ok(resolver.fetch(&address.parse()?)?.text)
    }

    /// Dies with a job unreadable by address, told running once settled, or cut without its row.
    #[test]
    fn a_job_reads_back_by_its_address_naming_what_it_ran_and_what_was_cut()
    -> Result<(), Box<dyn Error>> {
        let owner = JobOwner::mint();
        let small = run(owner, "printf 'one\\ntwo\\n'; exit 3")?;
        let text = read(owner, &format!("job://{}", small.0))?;
        assert_eq!(
            text,
            format!(
                "job {} · printf 'one\\ntwo\\n'; exit 3 · exited 3\none\ntwo\n",
                small.0
            )
        );
        let past = yi_tools::OUTPUT_CAP + 1;
        let big = run(owner, &format!("head -c {past} /dev/zero | tr '\\0' x"))?;
        let text = read(owner, &format!("job://{}", big.0))?;
        let cut = format!(
            "[… 1 earlier bytes not kept (OUTPUT_CAP {} bytes a job); the rest follows]",
            yi_tools::OUTPUT_CAP
        );
        assert!(text.contains(&cut), "{:.200}", text);
        let missing = read(owner, "job://999999").map_err(|error| error.to_string());
        assert!(missing.is_err_and(|error| error.contains("not found")));
        Ok(())
    }

    #[test]
    fn a_session_cannot_read_another_sessions_job() -> Result<(), Box<dyn Error>> {
        let owner = yi_tools::jobs::JobOwner::mint();
        let other = yi_tools::jobs::JobOwner::mint();
        let mut context = yi_tools::ToolContext::new(std::env::temp_dir());
        context.job_owner = Some(owner);
        let run = yi_tools::jobs::run_or_background(
            "printf 'private output'",
            &context,
            Some(Duration::ZERO),
            Duration::from_secs(20),
            None,
            None,
        )?;
        let yi_tools::jobs::Run::Backgrounded(id) = run else {
            return Err("job did not background".into());
        };
        registry().wait_settled(Some(id), Duration::from_secs(20));
        let resolver = |owner| {
            Resolver::new(std::env::temp_dir(), crate::Wall::default()).with_job_owner(owner)
        };
        let address = format!("job://{}", id.0).parse()?;
        assert!(
            resolver(owner)
                .fetch(&address)?
                .text
                .contains("private output")
        );
        assert!(matches!(
            resolver(other).fetch(&address),
            Err(FetchError::NotFound { .. })
        ));
        assert!(job_output(other, id.0, 0).is_none());
        assert_eq!(
            job_output(owner, id.0, 8).ok_or("missing output")?.text,
            "output"
        );
        assert!(matches!(
            Resolver::new(std::env::temp_dir(), crate::Wall::default()).fetch(&address),
            Err(FetchError::NotFound { .. })
        ));
        Ok(())
    }
}
