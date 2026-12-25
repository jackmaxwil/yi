//! Where a push goes, and the push: always to the branch of the same name, never by force.

use std::path::Path;
use std::sync::Arc;

use yi_types::commit::{CommitResult, PushParams, PushTo};

use super::make::{Run, refused, told};
use super::{Repo, asked};

/// `text` without the name, key and query `address` holds, wherever `text` repeats them.
pub(super) fn hidden(text: &str, address: &str) -> String {
    let (scheme, rest) = address.split_once("://").unwrap_or(("", address));
    let host = rest.split('/').next().unwrap_or_default();
    let user = host.rsplit_once('@').map_or("", |(user, _)| user);
    let web = scheme.to_ascii_lowercase().starts_with("http");
    let mut text = text.to_owned();
    // `git@` alone is every project's name for itself, and no key.
    if !user.is_empty() && (web || user.contains(':')) {
        text = text.replace(&format!("{user}@"), "…@");
    }
    let after = rest.strip_prefix(user).unwrap_or(rest);
    match after.split_once('?') {
        Some((_, query)) if !query.is_empty() => text.replace(&format!("?{query}"), "?…"),
        _ => text,
    }
}

pub(super) fn branch(repo: &Repo) -> Option<String> {
    asked(&repo.top, &["symbolic-ref", "-q", "--short", "HEAD"])
}

/// Where a push of `branch` goes: the remote its config names, and only with none named `origin`
/// or the first one. Or why it cannot go from here, with the command that sends it.
pub(super) fn where_to(repo: &Repo, branch: &str) -> Result<Option<PushTo>, String> {
    let top = &repo.top;
    let remotes = asked(top, &["remote"]).unwrap_or_default();
    let known = |name: &str| remotes.lines().any(|remote| remote == name);
    let config = |key: &str| asked(top, &["config", "--get", key]);
    let own = |key: &str| format!("branch.{branch}.{key}");
    let named = [
        own("pushRemote"),
        "remote.pushDefault".to_owned(),
        own("remote"),
    ];
    // A branch that follows one of this folder's own names no place to push to.
    let set = named.into_iter().find_map(|key| {
        let name = config(&key).filter(|name| name != ".")?;
        Some((key, name))
    });
    let follows = config(&own("merge"));
    let follows = follows
        .as_deref()
        .map(|merge| merge.strip_prefix("refs/heads/").unwrap_or(merge));
    let follows_on = |name: &str| {
        let there = config(&own("remote")).as_deref() == Some(name);
        follows.filter(|merge| there && *merge != branch)
    };
    if let Some((key, name)) = set.as_ref().filter(|(_, name)| !known(name)) {
        if !name.contains([':', '/']) {
            return Err(format!(
                "This branch is set to push to {name}, which is not one of this project's remotes."
            ));
        }
        let (key, to) = (yi_tools::quoted(key), follows_on(name).unwrap_or(branch));
        let to = yi_tools::quoted(&format!("HEAD:refs/heads/{to}"));
        return Err(format!(
            "This branch is set to push to {}, an address and not one of this project's remotes. `git push \"$(git config {key})\" {to}` in a terminal pushes it.",
            hidden(name, name)
        ));
    }
    let name = (set.map(|(_, name)| name))
        .or_else(|| Some("origin".to_owned()).filter(|name| known(name)))
        .or_else(|| remotes.lines().next().map(str::to_owned));
    let Some(name) = name else { return Ok(None) };
    let same = config("push.default").is_some_and(|how| how == "current" || how == "matching");
    if let Some(merge) = follows_on(&name).filter(|_| !same) {
        let (remote, to) = (
            yi_tools::quoted(&name),
            yi_tools::quoted(&format!("HEAD:{merge}")),
        );
        return Err(format!(
            "This branch follows {merge} on {name}, and git would not push it under its own name. In a terminal `git push {remote} {to}` adds to {merge}, and `git push -u {remote} HEAD` makes a branch of its own there."
        ));
    }
    let there = format!("refs/remotes/{name}/{branch}");
    let held = asked(top, &["rev-parse", "-q", "--verify", &there]).is_some();
    let (all, range) = (format!("--remotes={name}"), format!("{there}..HEAD"));
    let count = match held {
        true => vec![range.as_str()],
        false => vec!["HEAD", "--not", &all],
    };
    let count = asked(top, &[&["rev-list", "--count"], &count[..]].concat());
    let head = format!("refs/remotes/{name}/HEAD");
    let head = asked(top, &["symbolic-ref", "-q", &head]);
    Ok(Some(PushTo {
        remote: name,
        branch: branch.to_owned(),
        new: !held,
        // A remote that never said which branch is its main one may mean this one.
        main: matches!(branch, "main" | "master") || head.is_none_or(|head| head == there),
        ahead: count.and_then(|n| n.parse().ok()).unwrap_or(0),
        ..PushTo::default()
    }))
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
    let to = where_to(&repo, &on).map_err(|why| format!("{why} Nothing was pushed."))?;
    let to = to.ok_or("This project has no remote to push to.")?;
    let name = &to.remote;
    if to.main && ask.confirm.as_deref() != Some(&on) {
        return Ok(CommitResult {
            confirm: Some(on),
            ..CommitResult::default()
        });
    }
    let spec = format!("refs/heads/{on}:refs/heads/{on}");
    let push = crate::lane::land::push_args(&[], name, &spec);
    let addresses = asked(&repo.top, &["remote", "get-url", "--push", "--all", name]);
    let addresses = addresses.unwrap_or_default();
    let _one_run_is_one_push = (run.addresses).set(addresses.lines().map(str::to_owned).collect());
    let ran = told(&repo.top, run, &[], &push)?;
    let (output, there) = (run.printed(), to.name());
    if ran.code == Some(0) {
        let follows = asked(
            &repo.top,
            &["config", "--get", &format!("branch.{on}.merge")],
        );
        if follows.is_none() {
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
