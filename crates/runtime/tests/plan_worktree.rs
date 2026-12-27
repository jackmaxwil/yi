//! A worktree acceptance runs its checks once per tree: an integration whose merged tree is the
//! candidate's own takes the candidate's verdict, and one the parent moved is checked again.

use std::error::Error;

use yi_types::plan::doc::TodoState;

use crate::worktree::{Shape, bench, git};

/// How many times the contract's check ran for one child's submit and done.
fn runs(name: &str, shape: Shape) -> Result<usize, Box<dyn Error>> {
    let scratch = crate::scratch::Scratch::new(&format!("yi-plan-worktree-{name}"))?;
    let log = scratch.join("runs.log");
    let check = format!("echo run >> {}", log.display());
    let bench = bench(name, &["only"], 4, &check, shape)?;
    bench.submit("only")?;
    bench.done("only")?;
    assert!(matches!(bench.state("only")?, TodoState::Done { .. }));
    Ok(std::fs::read_to_string(&log)?.lines().count())
}

/// Dies with the integration check run whatever the tree: a parent that did not move merges to
/// the candidate's own tree, and its check ran a second time on the same bytes.
#[test]
fn an_unmoved_parent_takes_the_candidates_verdict() -> Result<(), Box<dyn Error>> {
    assert_eq!(runs("unmoved", Shape::Unmoved)?, 1);
    Ok(())
}

/// Dies with the verdict reused on a commit match alone: a parent moved by an unrelated commit
/// merges to a tree no check has seen, so the integration is checked.
#[test]
fn a_moved_parent_checks_the_merged_tree() -> Result<(), Box<dyn Error>> {
    assert_eq!(runs("moved", Shape::Moved)?, 2);
    Ok(())
}

/// Dies with the reuse blind to reproducibility: a checker that reads outside the snapshot is
/// no function of the tree, so the same tree is checked again at integration.
#[test]
fn a_check_reading_outside_the_snapshot_runs_again() -> Result<(), Box<dyn Error>> {
    assert_eq!(runs("outside", Shape::ReadsOutside)?, 2);
    Ok(())
}

/// Dies with the reuse blind to the product: the candidate read its output in its own checkout
/// and a parent serving none reads no product, so the integration's verdict is its own.
#[test]
fn an_integration_reading_another_product_runs_again() -> Result<(), Box<dyn Error>> {
    assert_eq!(runs("unserved", Shape::Unserved)?, 2);
    Ok(())
}

/// Dies with a child's work landed on the parent and its todo never accepted: the reap refuses a
/// child whose branch holds commits its head lacks, and it ran only after the parent had moved.
#[test]
fn a_child_whose_branch_parted_is_refused_before_the_parent_moves() -> Result<(), Box<dyn Error>> {
    let bench = bench("parted", &["only"], 4, "true", Shape::Unmoved)?;
    bench.submit("only")?;
    let at = |name: &str| git(&bench.parent, &["rev-parse", name]);
    let (head, work) = (at("HEAD")?, at("yi/child-only")?);
    let mut other = vec!["commit-tree", "-p", &head, "-m", "another"];
    let tree = format!("{head}^{{tree}}");
    other.push(&tree);
    let other = git(&bench.parent, &other)?;
    git(&bench.parent, &["branch", "-qf", "yi/child-only", &other])?;
    let refused = bench.done("only").err().ok_or("accepted")?.to_string();
    assert!(refused.contains("merge yi/child-only"), "{refused}");
    assert_eq!(at("HEAD")?, head, "the parent's checkout moved");
    assert!(matches!(bench.state("only")?, TodoState::Running { .. }));

    git(&bench.parent, &["branch", "-qf", "yi/child-only", &work])?;
    bench.done("only")?;
    assert!(matches!(bench.state("only")?, TodoState::Done { .. }));
    Ok(())
}
