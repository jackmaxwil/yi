//! Where a push goes, and the push: always to the branch of the same name, never by force.

use std::path::Path;
use std::sync::Arc;

use yi_types::commit::{CommitResult, PushParams, PushTo};

use super::make::{Run, refused, told, with_put_back};
use super::{Repo, asked, common, steady, surely};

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
    if let Some((key, name)) = set.as_ref().filter(|(_, name)| !known(name)) {
        if !name.contains([':', '/']) {
            return Err(format!(
                "This branch is set to push to {name}, which is not one of this project's remotes."
            ));
        }
        let there = config(&own("remote")).as_ref() == Some(name);
        let to = follows.filter(|_| there).unwrap_or(branch);
        let key = yi_tools::quoted(key);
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

/// What `git push -u` writes for the branch `on`. In quotes, as `#` begins a comment there and
/// may be in a name.
fn follows(name: &str, on: &str, rebase: bool) -> String {
    let quoted = |text: &str| format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""));
    let (section, name) = (quoted(on), quoted(name));
    let merge = quoted(&format!("refs/heads/{on}"));
    let rebase = if rebase { "\trebase = true\n" } else { "" };
    format!("[branch {section}]\n\tremote = {name}\n\tmerge = {merge}\n{rebase}")
}

/// Makes the branch `on` follow the one it was pushed to, where it follows none; or why not.
fn follow(repo: &Repo, home: &Path, name: &str, on: &str) -> Result<(), String> {
    let config = |key: &str| surely(|| asked(&repo.top, &["config", "--get", key]));
    if config(&format!("branch.{on}.merge"))?.is_some() {
        return Ok(());
    }
    let rebase = config("branch.autoSetupRebase")?;
    let rebase = matches!(rebase.as_deref(), Some("always" | "remote"));
    let common = common(&repo.top).ok_or("the folder is gone")?;
    yi_tools::host_writes(home, &common.join("config"), |text| {
        let end: &[u8] = if text.ends_with(b"\n") || text.is_empty() {
            b""
        } else {
            b"\n"
        };
        Some([text, end, follows(name, on, rebase).as_bytes()].concat())
    })
}

/// Pushes the branch to the one of its own name, never by force. To the project's main branch, or
/// what may be it, only once `asked.confirm` names it.
pub fn push(root: &Path, asked: &PushParams, run: &Arc<Run>) -> CommitResult {
    let result = pushed_or_not(root, asked, run).unwrap_or_else(refused);
    with_put_back(root, run, result)
}

fn pushed_or_not(root: &Path, ask: &PushParams, run: &Arc<Run>) -> Result<CommitResult, String> {
    let repo = Repo::of(root)?;
    let unsent = |why: String| format!("{why} Nothing was pushed.");
    let on = repo.still_on(ask.branch.as_deref())?;
    let on = on.ok_or("This folder is on no branch, so there is nothing to push.")?;
    let to = steady(|| where_to(&repo, &on)).flatten().map_err(unsent)?;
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
    let addresses = ["remote", "get-url", "--push", "--all", name];
    let addresses = steady(|| asked(&repo.top, &addresses)).map_err(unsent)?;
    let addresses = addresses.unwrap_or_default();
    let _one_run_is_one_push = (run.addresses).set(addresses.lines().map(str::to_owned).collect());
    let ran = told(&repo.top, run, &[], &push)?;
    let (output, there) = (run.printed(), to.name());
    if ran.code == Some(0) {
        let unset = follow(&repo, &run.home, name, &on).err();
        return Ok(CommitResult {
            note: unset.map(|why| {
                format!("{there} has the commits, but what {on} follows was not set; the next push tries again. ({why})")
            }),
            pushed: Some(there),
            output,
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
        ..refused(why)
    })
}
