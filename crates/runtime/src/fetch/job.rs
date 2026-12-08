use yi_tools::jobs::{JobId, JobOwner, JobState, Outcome, registry};
use yi_types::acp::AcpJobOutput;
use yi_types::url::Url;

use super::{FetchError, Resolver};

pub fn job_output(job: u64, since: u64, owner: Option<JobOwner>) -> Option<AcpJobOutput> {
    let jobs = registry();
    let report = jobs.report_for(JobId(job), owner)?;
    let chunk = jobs.output_since_for(JobId(job), owner, since).ok()?;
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
        let output = job_output(job, 0, self.job_owner).ok_or_else(|| FetchError::NotFound {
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

    fn run(command: &str) -> Result<JobId, Box<dyn Error>> {
        let context = yi_tools::ToolContext::new(std::env::temp_dir());
        let run = yi_tools::run_or_background(
            command,
            &context,
            Some(Duration::ZERO),
            Duration::from_secs(20),
            None,
            None,
        )?;
        let yi_tools::Run::Backgrounded(id) = run else {
            return Err("the command did not become a job".into());
        };
        registry().wait_settled(Some(id), Duration::from_secs(20));
        Ok(id)
    }

    fn read(address: &str, owner: JobOwner) -> Result<String, Box<dyn Error>> {
        let resolver =
            Resolver::new(std::env::temp_dir(), crate::Wall::default()).with_job_owner(owner);
        Ok(resolver.fetch(&address.parse()?)?.text)
    }

    #[test]
    fn job_output_refuses_other_owners() -> Result<(), Box<dyn Error>> {
        let owner = JobOwner::mint();
        let id = run("sleep 1; printf private", owner)?;
        let address = format!("job://{}", id.0);
        let other = JobOwner::mint();
        let resolver = Resolver::new(std::env::temp_dir(), crate::Wall::default());
        assert!(
            resolver.fetch(&address.parse()?).is_err(),
            "a resolver without an owner read another session's job"
        );
        assert!(
            read(&address, other).is_err(),
            "another session read the job address"
        );
        assert!(read(&address, owner)?.contains("private"));
        assert!(
            job_output(id.0, 0, other).is_none(),
            "another session read job output"
        );
        let output = job_output(id.0, 0, owner).ok_or("the owner could not read its job")?;
        assert_eq!(output.text, "private");
        assert_eq!(
            job_output(id.0, output.next, owner)
                .ok_or("the next slice")?
                .text,
            ""
        );
        Ok(())
    }

    /// Dies with a job unreadable by address, told running once settled, or cut without its row.
    #[test]
    fn a_job_reads_back_by_its_address_naming_what_it_ran_and_what_was_cut()
    -> Result<(), Box<dyn Error>> {
        let owner = JobOwner::mint();
        let small = run("sleep 1; printf 'one\\ntwo\\n'; exit 3", owner)?;
        let text = read(&format!("job://{}", small.0), owner)?;
        assert_eq!(
            text,
            format!(
                "job {} · sleep 1; printf 'one\\ntwo\\n'; exit 3 · exited 3\none\ntwo\n",
                small.0
            )
        );
        let past = yi_tools::OUTPUT_CAP + 1;
        let big = run(
            &format!("sleep 1; head -c {past} /dev/zero | tr '\\0' x"),
            owner,
        )?;
        let text = read(&format!("job://{}", big.0), owner)?;
        let cut = format!(
            "[… 1 earlier bytes not kept (OUTPUT_CAP {} bytes a job); the rest follows]",
            yi_tools::OUTPUT_CAP
        );
        assert!(text.contains(&cut), "{:.200}", text);
        let missing = read("job://999999", owner).map_err(|error| error.to_string());
        assert!(missing.is_err_and(|error| error.contains("not found")));
        Ok(())
    }
    #[test]
    fn a_job_address_does_not_reveal_another_sessions_output() -> Result<(), Box<dyn Error>> {
        let mut context = yi_tools::ToolContext::new(std::env::temp_dir());
        context.job_owner = Some(yi_tools::jobs::JobOwner::mint());
        let run = yi_tools::run_or_background(
            "printf 'private job output'",
            &context,
            Some(Duration::ZERO),
            Duration::from_secs(20),
            None,
            None,
        )?;
        let yi_tools::Run::Backgrounded(id) = run else {
            return Err("the command did not become a job".into());
        };
        registry().wait_settled(Some(id), Duration::from_secs(20));
        let address = format!("job://{}", id.0);
        let leaked = read(&address);
        let owner = context.job_owner.ok_or("no owner")?;
        let own = Resolver::new(std::env::temp_dir(), crate::Wall::default()).with_job_owner(owner);
        let other = Resolver::new(std::env::temp_dir(), crate::Wall::default())
            .with_job_owner(JobOwner::mint());
        assert!(
            own.fetch(&address.parse()?)?
                .text
                .contains("private job output")
        );
        assert!(other.fetch(&address.parse()?).is_err());
        assert!(job_output(id.0, 0, Some(JobOwner::mint())).is_none());
        let output = job_output(id.0, 0, Some(owner)).ok_or("owner cannot read job")?;
        assert_eq!(output.text, "private job output");
        assert!(
            job_output(id.0, output.next, Some(owner)).is_some_and(|next| next.text.is_empty())
        );
        assert!(leaked.is_err(), "another session read {leaked:?}");
        Ok(())
    }
}
