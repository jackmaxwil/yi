//! The commits on a folder's HEAD, newest first, a page at a time: a `commit:<sha>` row each with
//! its subject, unix seconds and file count, an opened one's patch beside them.

use std::collections::BTreeMap;
use std::path::Path;

use yd_core::feed::Commit;
use yd_core::row::{Row, Value};

use super::{cut, git};

/// Commits a page lists: the host's `_yi/commits` pages by the same count.
pub const PAGE: usize = 50;

/// What a Changes source keeps of its commits between reads: how many pages it was asked for
/// and the patches of the commits opened.
#[derive(Debug, Clone)]
pub struct Commits {
    pub pages: usize,
    pub patches: BTreeMap<String, String>,
}

impl Default for Commits {
    fn default() -> Self {
        Self {
            pages: 1,
            patches: BTreeMap::new(),
        }
    }
}

impl Commits {
    /// The rows of `listed` with the patches opened, and a `commits` row whose `more` says
    /// older commits remain.
    pub fn rows(&self, listed: &[Commit], more: bool) -> Vec<Row> {
        let row = |c: &Commit| {
            let row = Row::new(["commit:", &c.sha].concat())
                .text("subject", &c.subject)
                .text("at", c.at.to_string())
                .text("files", c.files.to_string())
                .cell("ahead", Value::Flag(c.ahead));
            match self.patches.get(&c.sha) {
                Some(patch) => row.text("patch", cut(patch.clone())),
                None => row,
            }
        };
        let mut rows: Vec<Row> = listed.iter().map(row).collect();
        rows.push(Row::new("commits").cell("more", Value::Flag(more)));
        rows
    }
}

/// A commit as the host's `_yi/commits` lists it.
pub fn of_host(row: &yi_types::lane::CommitRow) -> Commit {
    Commit {
        sha: row.sha.clone(),
        subject: row.subject.clone(),
        at: row.at,
        files: row.files.len(),
        patch: None,
        ahead: row.ahead,
    }
}

/// The newest `pages` pages of commits on `root`'s HEAD, and whether older ones remain.
pub fn log(root: &Path, pages: usize) -> Option<(Vec<Commit>, bool)> {
    let shown = PAGE.saturating_mul(pages);
    let count = format!("-n{}", shown.saturating_add(1));
    let format = "--format=%x1e%h%x1f%ct%x1f%s";
    let out = git(
        root,
        &["log", "--no-color", format, "--name-only", &count],
        b"",
    )
    .ok()?;
    let text = String::from_utf8_lossy(&out);
    let mut listed: Vec<Commit> = text.split('\x1e').filter_map(parse).collect();
    let more = listed.len() > shown;
    listed.truncate(shown);
    let range = super::base(root).map(|base| yi_types::lane::sides_range(&base));
    let sides = range.and_then(|range| git(root, &["rev-list", "--left-right", &range], b"").ok());
    let (ahead, _) = sides
        .map(|out| yi_types::lane::sides_of(&String::from_utf8_lossy(&out)))
        .unwrap_or_default();
    for commit in &mut listed {
        commit.ahead = ahead.iter().any(|full| full.starts_with(&commit.sha));
    }
    Some((listed, more))
}

/// One `log` record: `sha␟seconds␟subject`, then a line per file it changed.
fn parse(record: &str) -> Option<Commit> {
    let (head, files) = record.split_once('\n').unwrap_or((record, ""));
    let mut parts = head.split('\x1f');
    let (sha, at, subject) = (parts.next()?, parts.next()?, parts.next()?);
    Some(Commit {
        sha: sha.to_owned(),
        subject: subject.to_owned(),
        at: at.trim().parse().ok()?,
        files: files.lines().filter(|line| !line.is_empty()).count(),
        patch: None,
        ahead: false,
    })
}

/// The patch commit `sha` made in `root`; None for a name that is not a hash.
pub fn patch(root: &Path, sha: &str) -> Option<String> {
    if sha.is_empty() || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let out = git(root, &["show", "--no-color", "--format=", sha], b"").ok()?;
    Some(String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;
    use crate::fs::tests::{scratch, sh};

    /// Dies with a Changes that drops a page's last commit, offers Show more past the oldest, or
    /// runs git on a name that is not a hash.
    #[test]
    fn a_page_past_fifty_offers_more_and_a_name_not_a_hash_opens_nothing()
    -> Result<(), Box<dyn Error>> {
        let at = scratch("commits-page")?;
        sh(&at, &["init", "-q"])?;
        sh(&at, &["config", "user.name", "t"])?;
        sh(&at, &["config", "user.email", "t@t"])?;
        for n in 0..=PAGE {
            if n == PAGE {
                let full = log(&at, 1).map(|(listed, more)| (listed.len(), more));
                assert_eq!(full, Some((PAGE, false)), "exactly a page has no more");
            }
            std::fs::write(at.join("n.txt"), n.to_string())?;
            sh(&at, &["add", "-A"])?;
            sh(&at, &["commit", "-qm", &format!("c{n}")])?;
        }
        let (first, more) = log(&at, 1).ok_or("no log")?;
        assert_eq!((first.len(), more), (PAGE, true));
        let newest = first.first().ok_or("no commit")?;
        assert_eq!(
            (newest.subject.clone(), newest.files),
            (format!("c{PAGE}"), 1)
        );
        let (all, more) = log(&at, 2).ok_or("no log")?;
        assert_eq!((all.len(), more), (PAGE.saturating_add(1), false));
        let opened = patch(&at, &newest.sha).ok_or("no patch")?;
        assert!(opened.contains(&format!("+{PAGE}")), "{opened}");
        assert_eq!(patch(&at, "HEAD"), None);
        Ok(())
    }

    /// Dies with main's own commits marked as a checkout's: only those on its branch past main
    /// are ahead, which Changes lists as the chat's.
    #[test]
    fn only_a_branchs_commits_past_main_are_ahead() -> Result<(), Box<dyn Error>> {
        let at = scratch("commits-ahead")?;
        sh(&at, &["init", "-q", "-b", "main"])?;
        sh(&at, &["config", "user.name", "t"])?;
        sh(&at, &["config", "user.email", "t@t"])?;
        for (n, words) in ["on main", "branch", "lane work"].iter().enumerate() {
            if n == 1 {
                sh(&at, &["switch", "-qc", "yi/lane"])?;
                continue;
            }
            std::fs::write(at.join("n.txt"), words)?;
            sh(&at, &["add", "-A"])?;
            sh(&at, &["commit", "-qm", words])?;
        }
        let (listed, _) = log(&at, 1).ok_or("no log")?;
        let marked: Vec<(&str, bool)> = listed
            .iter()
            .map(|c| (c.subject.as_str(), c.ahead))
            .collect();
        assert_eq!(marked, [("lane work", true), ("on main", false)]);
        Ok(())
    }
}
