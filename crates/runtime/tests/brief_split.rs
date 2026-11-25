//! The split notice: the spawn that puts a new brief past `family.split` in flight is told a
//! supervisor exists; briefs that differ only in their partition are one.

use crate::scratch::Scratch;

use std::error::Error;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use yi_kernel::client::HostHandlers;

type TestResult = Result<(), Box<dyn Error>>;

const LINE: &str = "[5 different briefs in flight, past family.split 4: a supervisor can take one area and brief its own children, rlm.run(brief, role=\"supervisor\", partition=[...]); children that differ only in what they read are one brief with a different partition each]";

/// A parent whose every child holds its turn open on a sleep, so each stays in flight.
fn held(
    tag: &str,
    depth: u8,
    max_depth: u8,
) -> Result<(Scratch, crate::support::Family), Box<dyn Error>> {
    let dir = Scratch::new(tag)?;
    let cwd = dir.join("ws");
    std::fs::create_dir_all(&cwd)?;
    for n in 0..3 {
        std::fs::write(cwd.join(format!("f{n}.txt")), format!("file {n}\n"))?;
    }
    let store = crate::support::memory_store(tag);
    let hold = Some("sleep 120");
    let family = crate::support::family_with_slots(
        dir.to_path_buf(),
        cwd.clone(),
        store,
        hold,
        2,
        depth,
        max_depth,
    );
    let resolver = yi_runtime::fetch::Resolver::new(cwd, yi_runtime::Wall::default());
    family.host.set_resolver(Arc::new(resolver));
    Ok((dir, family))
}

/// The `next` line of the reply to one `rlm.run`, sent as the kernel sends it.
async fn run(
    family: &crate::support::Family,
    prompt: &str,
    kwargs: Value,
) -> Result<String, String> {
    let mut registry = yi_runtime::HostRegistry::default();
    family.host.register(&mut registry);
    let payload = json!({"prompt": prompt, "kwargs": kwargs});
    let payload: Map<String, Value> = payload.as_object().cloned().unwrap_or_default();
    let reply = registry
        .dispatch("rlm.run", payload)
        .ok_or("no rlm.run")?
        .await?;
    Ok(reply["next"].as_str().unwrap_or_default().to_owned())
}

/// Ends every child when the test does, passed or failed, so no test waits out a sleep.
struct Release<'a>(&'a crate::support::Family);

impl Drop for Release<'_> {
    fn drop(&mut self) {
        for child in self.0.host.children_view() {
            let _already_gone = self.0.host.delete(&child.update.name);
        }
    }
}

fn told(family: &crate::support::Family) -> Vec<String> {
    let notices = family.notices.lock().map(|notices| notices.clone());
    let mut lines = notices.unwrap_or_default();
    lines.retain(|line| line.contains("different briefs"));
    lines
}

#[tokio::test(flavor = "multi_thread")]
async fn the_fifth_different_brief_in_flight_draws_the_line_and_the_fourth_does_not() -> TestResult
{
    let (_dir, family) = held("yi-split-fifth", 0, 1)?;
    let _release = Release(&family);
    for n in 1..=4 {
        if n == 4 {
            // The fourth answers at once, so its record stays and its run does not.
            family.queue(vec![crate::support::priced_reply("mapped", 0.0)])?;
        }
        let next = run(
            &family,
            &format!("Map area {n}."),
            json!({"name": format!("a{n}")}),
        )
        .await?;
        assert!(!next.contains("different briefs"), "{n}: {next}");
    }
    assert!(
        family.reaches("a4", "finished").await,
        "the fourth never ended"
    );
    let next = run(
        &family,
        "Take the storage area.",
        json!({"role": "supervisor"}),
    )
    .await?;
    assert!(
        !next.contains("different briefs"),
        "a supervisor is the remedy, never a count: {next}"
    );
    let next = run(&family, "Map area 5.", json!({"name": "a5"})).await?;
    assert!(
        !next.contains("different briefs"),
        "a finished child is not in flight: {next}"
    );
    assert_eq!(told(&family), Vec::<String>::new());

    let next = run(&family, "Map area 6.", json!({"name": "a6"})).await?;
    assert_eq!(
        next.lines().next(),
        Some(LINE),
        "the reply to the spawn that crossed it"
    );
    assert_eq!(
        told(&family),
        [LINE],
        "and in the parent's transcript, once"
    );
    let again = json!({"name": "a6-again", "role": "reader", "tools": null});
    let next = run(&family, "Map area 6.", again).await?;
    assert!(
        !next.contains("different briefs"),
        "a bare call and a spelled-out reader are one brief, already in flight: {next}"
    );
    assert_eq!(told(&family).len(), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn forty_children_that_differ_only_in_partition_are_one_brief() -> TestResult {
    let (_dir, family) = held("yi-split-forty", 0, 1)?;
    let _release = Release(&family);
    for n in 0..40 {
        let part =
            json!({"name": format!("f{n}"), "partition": [format!("local://f{}.txt", n % 3)]});
        let next = run(&family, "Apply the rename rule to this file.", part).await?;
        assert!(!next.contains("different briefs"), "{n}: {next}");
    }
    for n in 1..=3 {
        let next = run(
            &family,
            &format!("Map area {n}."),
            json!({"name": format!("a{n}")}),
        )
        .await?;
        assert!(
            !next.contains("different briefs"),
            "forty and {n} are {} briefs: {next}",
            n + 1
        );
    }
    let next = run(&family, "Map area 4.", json!({"name": "a4"})).await?;
    assert_eq!(next.lines().next(), Some(LINE));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parent_that_could_seat_no_supervisor_is_told_nothing() -> TestResult {
    let (_dir, family) = held("yi-split-depth", 1, 2)?;
    let _release = Release(&family);
    for n in 1..=6 {
        let next = run(
            &family,
            &format!("Map area {n}."),
            json!({"name": format!("a{n}")}),
        )
        .await?;
        assert!(!next.contains("different briefs"), "{n}: {next}");
    }
    assert_eq!(told(&family), Vec::<String>::new());
    Ok(())
}
