//! Where a push goes, and the push: always to the branch of the same name, never by force.

use std::path::Path;
use std::sync::Arc;

use yi_types::commit::{CommitResult, PushParams, PushTo};

use super::make::{Run, refused, so_far, told};
use super::{Repo, asked};

/// What a branch's config names to push to.
enum Place {
    Remote,
    Address,
    /// Neither one of the project's remotes nor an address.
    Unknown,
}

/// An address without the name and key it may hold: it is shown, and git prints none either.
fn shown(address: &str) -> String {
    let parts = address.split_once("://").and_then(|(scheme, rest)| {
        let host = rest.split('/').next()?;
        let (key, _) = host.rsplit_once('@')?;
        Some(format!(
            "{scheme}://{}",
            rest.strip_prefix(key)?.strip_prefix('@')?
        ))
    });
    parts.unwrap_or_else(|| address.to_owned())
}

pub(super) fn branch(repo: &Repo) -> Option<String> {
    asked(&repo.top, &["symbolic-ref", "-q", "--short", "HEAD"])
}

/// Where a push of `branch` goes, and the name git is given for it: what its config names, and
/// only with nothing named `origin` or the first remote.
pub(super) fn push_to(repo: &Repo, branch: &str) -> Option<(PushTo, String)> {
    where_to(repo, branch).map(|(to, name, _)| (to, name))
}

fn where_to(repo: &Repo, branch: &str) -> Option<(PushTo, String, Place)> {
    let top = &repo.top;
    let remotes = asked(top, &["remote"]).unwrap_or_default();
    let known = |name: &str| remotes.lines().any(|remote| remote == name);
    let named = [
        format!("branch.{branch}.pushRemote"),
        "remote.pushDefault".to_owned(),
        format!("branch.{branch}.remote"),
    ];
    let config = |key: &String| {
        let value = asked(top, &["config", "--get", key])?;
        // A branch that follows one of this folder's own names no place to push to.
        (value != ".").then_some(value)
    };
    let name = (named.iter().find_map(config))
        .or_else(|| Some("origin".to_owned()).filter(|name| known(name)))
        .or_else(|| remotes.lines().next().map(str::to_owned))?;
    let place = match known(&name) {
        true => Place::Remote,
        false if name.contains([':', '/']) => Place::Address,
        false => Place::Unknown,
    };
    let there = format!("refs/remotes/{name}/{branch}");
    let held = asked(top, &["rev-parse", "-q", "--verify", &there]).is_some();
    let (all, range) = (format!("--remotes={name}"), format!("{there}..HEAD"));
    let count = match place {
        Place::Remote if held => vec![range.as_str()],
        Place::Remote => vec!["HEAD", "--not", &all],
        Place::Address | Place::Unknown => vec!["HEAD", "--not", "--remotes"],
    };
    let count = asked(top, &[&["rev-list", "--count"], &count[..]].concat());
    let head = format!("refs/remotes/{name}/HEAD");
    let head = asked(top, &["symbolic-ref", "-q", &head]);
    let to = PushTo {
        remote: shown(&name),
        branch: branch.to_owned(),
        new: matches!(place, Place::Remote) && !held,
        // A remote that never said which branch is its main one may mean this one.
        main: matches!(branch, "main" | "master") || head.is_none_or(|head| head == there),
        ahead: count.and_then(|n| n.parse().ok()).unwrap_or(0),
        ..PushTo::default()
    };
    Some((to, name, place))
}

/// Pushes the branch to the one of its own name, never by force. To the project's main branch, or
/// what may be it, only once `asked.confirm` names it.
pub fn push(root: &Path, asked: &PushParams, run: &Arc<Run>) -> CommitResult {
    pushed_or_not(root, asked, run).unwrap_or_else(refused)
}

fn pushed_or_not(root: &Path, ask: &PushParams, run: &Arc<Run>) -> Result<CommitResult, String> {
    let repo = Repo::of(root)?;
    repo.still_on(ask.branch.as_deref())?;
    let on = branch(&repo).ok_or("This folder is on no branch, so there is nothing to push.")?;
    let (to, name, place) = where_to(&repo, &on).ok_or("This project has no remote to push to.")?;
    if matches!(place, Place::Unknown) {
        return Err(format!(
            "This branch is set to push to {name}, which is not one of this project's remotes. Nothing was pushed."
        ));
    }
    if to.main && ask.confirm.as_deref() != Some(&on) {
        return Ok(CommitResult {
            confirm: Some(on),
            ..CommitResult::default()
        });
    }
    let spec = format!("refs/heads/{on}:refs/heads/{on}");
    let push = crate::lane::land::push_args(&[], &name, &spec);
    let ran = told(&repo.top, run, &[], &push)?;
    let (output, there) = (so_far(&run.live), to.name());
    if ran.code == Some(0) {
        let follows = asked(
            &repo.top,
            &["config", "--get", &format!("branch.{on}.merge")],
        );
        if follows.is_none() && matches!(place, Place::Remote) {
            // Its own git, so that the config it writes is told from one a hook wrote.
            let upstream = format!("--set-upstream-to={name}/{on}");
            let follow = ["branch", &upstream, &on];
            let _the_push_stands = crate::lane::hostgit::git(&repo.top, &follow);
        }
        return Ok(CommitResult {
            pushed: Some(there),
            output,
            note: ran.changed,
            ..CommitResult::default()
        });
    }
    let why = if ran.stopped {
        format!("Stopped. {there} may or may not have the commits; look again.")
    } else if output.contains("[rejected]") {
        format!("{there} has commits this folder lacks. Nothing was pushed; bring them in first.")
    } else {
        "Nothing was pushed: git or one of its hooks refused.".to_owned()
    };
    Ok(CommitResult {
        output,
        note: ran.changed,
        ..refused(why)
    })
}
