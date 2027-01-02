//! What starts a turn on an idle session from outside it: a finished job, and a kernel program
//! that outlived the cell that began it.

use std::sync::Arc;

use serde_json::{Map, Value};

use crate::args::Args;
use crate::session::AgentSession;

/// How much of a program's own summary rides its wake; the whole result stays in the kernel.
const SUMMARY_CAP: usize = 600;

/// A job this session started reports through its follow-up queue and wakes it when idle; the
/// loop ends with the session, so a retired child's job starts no paid turn in it.
pub(crate) fn wire_job_completions(session: &AgentSession) {
    let (report, owner, tasks) = (
        session.job_report_hook(),
        session.job_owner(),
        session.tasks(),
    );
    let gone = session.gone();
    let reports = crate::session::until(job_settled(), move || {
        let finished = yi_tools::jobs::registry().take_finished(owner);
        for done in &finished {
            let _settled_once = tasks.settle_job(done);
        }
        let (ids, texts): (Vec<_>, Vec<_>) = finished
            .into_iter()
            .map(|report| {
                let (job, headline, body) = (report.id, report.headline(), report.view());
                let text = yi_types::job::arrival_text(job.0, &report.attrs(), &headline, &body);
                let unread: crate::session::StillNews =
                    Arc::new(move || !yi_tools::jobs::registry().delivered(job));
                (job, (text, unread))
            })
            .unzip();
        let queued = report(texts);
        for id in ids {
            yi_tools::jobs::registry().mark_announced(id, queued);
        }
        if queued {
            std::ops::ControlFlow::Continue(None)
        } else {
            std::ops::ControlFlow::Break(())
        }
    });
    tokio::spawn(async move {
        tokio::select! {
            () = reports => {}
            () = gone => {}
        }
    });
}

/// One thread turns the job registry's settles into a wake the per-session loops can await.
fn job_settled() -> &'static tokio::sync::Notify {
    static SETTLED: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
    static BRIDGE: std::sync::Once = std::sync::Once::new();
    BRIDGE.call_once(|| {
        let bridge = std::thread::Builder::new().name("yi-job-settles".to_owned());
        let _spawned = bridge.spawn(|| {
            let mut seen = 0;
            loop {
                seen = yi_tools::jobs::registry().wait_settle(seen);
                SETTLED
                    .get_or_init(tokio::sync::Notify::new)
                    .notify_waiters();
            }
        });
    });
    SETTLED.get_or_init(tokio::sync::Notify::new)
}

/// `program.done`: a kernel program past its cell says it ended, and is announced as a finished
/// job is. The reply's `woke` is false once the session has retired.
pub(crate) fn register_program(session: &AgentSession, registry: &mut crate::kernel::HostRegistry) {
    let report = session.job_report_hook();
    registry.register("program.done", move |payload| {
        let report = Arc::clone(&report);
        Box::pin(async move {
            let name = payload.str_of("name").unwrap_or("program").to_owned();
            let said = payload.str_of("summary").unwrap_or_default();
            let kept: String = said.chars().take(SUMMARY_CAP).collect();
            let total = said.chars().count();
            let cut = if total > SUMMARY_CAP {
                let next = format!("await yi.recipes.result(\"{name}\")");
                format!("\n{}", yi_tools::cut_row(SUMMARY_CAP, total, "characters", "program.summary", SUMMARY_CAP, &next))
            } else {
                String::new()
            };
            let text = format!(
                "<async_result program=\"{name}\">{kept}{cut}\nIt ran past its cell and has ended; `await yi.recipes.result(\"{name}\")` in a cell returns what it came to.</async_result>"
            );
            let news: crate::session::StillNews = Arc::new(|| true);
            let mut reply = Map::new();
            reply.insert("woke".to_owned(), Value::Bool(report(vec![(text, news)])));
            Ok(reply)
        })
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use yi_ai::faux::{faux_assistant_message, faux_model, faux_text};
    use yi_kernel::client::HostHandlers;
    use yi_types::message::StopReason;

    use super::{SUMMARY_CAP, register_program};
    use crate::session::{AgentSession, SessionConfig};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Dies with a program's end that reaches no one: an idle session would sit on a finished
    /// recipe until a person typed something.
    #[tokio::test]
    async fn a_program_that_ends_wakes_an_idle_session_with_its_summary_cut_at_the_cap()
    -> TestResult {
        let provider = Arc::new(crate::provider::ProviderStream::new(None));
        provider.queue_faux(vec![faux_assistant_message(
            vec![faux_text("seen")],
            StopReason::Stop,
        )]);
        let config = SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        };
        let session = AgentSession::new(config, provider);
        let mut registry = crate::kernel::HostRegistry::default();
        register_program(&session, &mut registry);
        for (wakes, extra) in [(1, 0), (2, 1)] {
            let summary = "x".repeat(SUMMARY_CAP.saturating_add(extra));
            let payload = serde_json::json!({"name": "run1", "summary": summary});
            let payload = payload.as_object().cloned().ok_or("payload")?;
            let reply = registry
                .dispatch("program.done", payload)
                .ok_or("handler")?;
            assert_eq!(
                reply.await?.get("woke"),
                Some(&serde_json::Value::Bool(true))
            );
            let landed = async {
                while serde_json::to_string(&session.messages())
                    .is_ok_and(|said| said.matches("<async_result program").count() < wakes)
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), landed).await?;
            let said = serde_json::to_string(&session.messages())?;
            let past = SUMMARY_CAP.saturating_add(1);
            let row = format!("{SUMMARY_CAP} of {past} characters (program.summary {SUMMARY_CAP})");
            assert_eq!(said.contains(&row), extra == 1, "{said}");
            assert!(said.contains("yi.recipes.result"), "{said}");
        }
        tokio::time::timeout(Duration::from_secs(20), session.wait_idle()).await?;
        let said = serde_json::to_string(&session.messages())?;
        assert!(said.contains("seen"), "the wake bought a turn: {said}");
        Ok(())
    }
}
