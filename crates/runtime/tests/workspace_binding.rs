//! Which daemon a checkout joins: its stored binding, never a value derived from the repository.
use std::error::Error;
use std::path::Path;

use yi_runtime::workspace::{self, Checkout};
use yi_types::workspace::Home;

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

fn git(dir: &Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    let output = yi_tools::keyless_command("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Two clones of one repository with one origin: binding the first must not route the second.
#[test]
fn a_second_clone_stays_local_until_it_adopts_the_first_ones_id() -> TestResult {
    let dir = Scratch::new("yi-bind-clones")?;
    let (first, second, yi) = (dir.join("first"), dir.join("second"), dir.join("yi"));
    git(dir.as_ref(), &["init", "-q", "first"])?;
    git(
        &first,
        &["remote", "add", "origin", "https://example.invalid/yi.git"],
    )?;
    git(dir.as_ref(), &["clone", "-q", "first", "second"])?;
    git(
        &second,
        &[
            "remote",
            "set-url",
            "origin",
            "https://example.invalid/yi.git",
        ],
    )?;

    let id = workspace::bind(&Checkout::find(&first), Home::Host("forge".into()), &yi)?;
    assert_eq!(
        workspace::home(None, &first, &yi)?,
        Home::Host("forge".into())
    );
    assert_eq!(workspace::home(None, &second, &yi)?, Home::Local);
    assert_eq!(workspace::home(Some("local"), &first, &yi)?, Home::Local);

    Checkout::find(&second).store(&id)?;
    assert_eq!(
        workspace::home(None, &second, &yi)?,
        Home::Host("forge".into())
    );
    Ok(())
}

/// A lane is a linked worktree of the checkout: it is the same workspace, never a new one.
#[test]
fn a_linked_worktree_joins_the_home_of_its_checkout() -> TestResult {
    let dir = Scratch::new("yi-bind-lane")?;
    let (main, lane, yi) = (dir.join("main"), dir.join("lane"), dir.join("yi"));
    git(dir.as_ref(), &["init", "-q", "main"])?;
    git(
        &main,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "first",
        ],
    )?;
    git(
        &main,
        &["worktree", "add", "-q", lane.to_str().ok_or("path")?],
    )?;
    workspace::bind(&Checkout::find(&main), Home::Host("forge".into()), &yi)?;
    assert_eq!(
        workspace::home(None, &lane, &yi)?,
        Home::Host("forge".into())
    );
    Ok(())
}

/// A hand-typed id is not one Yi minted: the checkout reads as unbound and stays local.
#[test]
fn a_hand_edited_id_leaves_the_checkout_unbound() -> TestResult {
    let dir = Scratch::new("yi-bind-edited")?;
    let (repo, yi) = (dir.join("repo"), dir.join("yi"));
    git(dir.as_ref(), &["init", "-q", "repo"])?;
    let id = workspace::bind(&Checkout::find(&repo), Home::Host("forge".into()), &yi)?;
    let cut: String = id.as_str().chars().take(31).collect();
    git(&repo, &["config", "--local", "yi.workspace", &cut])?;
    assert_eq!(Checkout::find(&repo).stored()?, None);
    assert_eq!(workspace::home(None, &repo, &yi)?, Home::Local);
    Ok(())
}

/// Sixteen checkouts bound at once on one client: every binding survives the others' writes.
#[test]
fn binds_at_once_lose_no_binding() -> TestResult {
    let dir = Scratch::new("yi-bind-race")?;
    let yi = dir.join("yi");
    let checkouts: Vec<Checkout> = (0..16)
        .map(|n| {
            let path = dir.join(format!("plain-{n}"));
            std::fs::create_dir_all(&path).map(|()| Checkout::Dir(path))
        })
        .collect::<Result<_, _>>()?;
    let ids = std::thread::scope(|scope| {
        let handles: Vec<_> = (checkouts.iter())
            .map(|checkout| scope.spawn(|| workspace::bind(checkout, Home::Local, &yi)))
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .map_err(|_| "a bind thread panicked".to_owned())?
            })
            .collect::<Result<Vec<_>, String>>()
    })?;
    let bound = workspace::read_bindings(&yi)?;
    let placed = workspace::read_workspaces(&yi)?;
    for id in &ids {
        assert_eq!(bound.0.get(id), Some(&Home::Local), "binding for {id} lost");
        assert!(placed.0.contains_key(id), "checkout for {id} lost");
    }
    Ok(())
}

/// Dies with a host whose folder holds more than the cap answering with every name, or cutting
/// without saying how many it left out.
#[test]
fn a_folder_listing_stops_at_its_cap_and_counts_the_rest() -> TestResult {
    let dir = Scratch::new("yi-folders-cap")?;
    let at = dir.join("many");
    for n in 0..workspace::FOLDERS_CAP {
        std::fs::create_dir_all(at.join(format!("f{n:04}")))?;
    }
    let full = workspace::folders(&at)?;
    assert_eq!(
        (full.folders.len(), full.more),
        (workspace::FOLDERS_CAP, None)
    );
    std::fs::create_dir_all(at.join("f9999"))?;
    let over = workspace::folders(&at)?;
    assert_eq!(
        (over.folders.len(), over.more),
        (workspace::FOLDERS_CAP, Some(1))
    );
    assert_eq!(over.folders.last().map(String::as_str), Some("f0999"));
    Ok(())
}
