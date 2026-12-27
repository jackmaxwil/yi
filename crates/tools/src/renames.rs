//! What git says one change did with whole files: those it renamed and those it took away.

use std::path::Path;

/// What makes `git diff-tree` or `git diff-index` answer as [`Renames::from_text`] reads it.
pub const RENAMES_RAW: [&str; 4] = ["-r", "-M", "--raw", "-z"];

#[derive(Debug)]
struct Gone {
    path: String,
    /// Its content's id.
    id: String,
    /// Where it went on, and the id of what it holds there.
    became: Option<(String, String)>,
}

/// The files a change left without their old path, each with the one it became.
#[derive(Debug, Default)]
pub struct Renames(Vec<Gone>);

/// Where a file a change made came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The path it had, and the id of what it held there.
    Renamed(String, String),
    /// Files went away in the same change, and which of them it was cannot be told.
    Unsure,
    New,
}

impl Renames {
    #[must_use]
    pub fn from_text(raw: &str) -> Self {
        let mut fields = raw.split('\0');
        let mut gone = Vec::new();
        while let (Some(head), Some(path)) = (fields.next(), fields.next()) {
            let mut head = head.split(' ').skip(2);
            let (Some(id), Some(now), Some(status)) = (head.next(), head.next(), head.next())
            else {
                break;
            };
            let became = status.starts_with(['R', 'C']).then(|| fields.next());
            if status.starts_with(['R', 'D']) {
                gone.push(Gone {
                    path: path.to_owned(),
                    id: id.to_owned(),
                    became: (became.flatten()).map(|new| (new.to_owned(), now.to_owned())),
                });
            }
        }
        Self(gone)
    }

    /// Where the file at `path` came from. Invariant: of several with one content git names any,
    /// so the one whose path ends most like `path` is taken, and none where two do.
    #[must_use]
    pub fn origin(&self, path: &str) -> Origin {
        let is = |gone: &&Gone| gone.became.as_ref().is_some_and(|(new, _)| new == path);
        let git = self.0.iter().find(is);
        let Some(git) = git else {
            return match self.0.is_empty() {
                true => Origin::New,
                false => Origin::Unsure,
            };
        };
        let alike = |gone: &Gone| {
            let names = |path| Path::new(path).components().rev();
            let pairs = names(gone.path.as_str()).zip(names(path));
            pairs.take_while(|(old, new)| old == new).count()
        };
        let twins = || self.0.iter().filter(|gone| gone.id == git.id);
        let best = twins().map(alike).max().unwrap_or_default();
        let mut best = twins().filter(|gone| alike(gone) == best);
        match (best.next(), best.next()) {
            (Some(one), None) => Origin::Renamed(one.path.clone(), one.id.clone()),
            _ => Origin::Unsure,
        }
    }

    /// The id of what the file at `path` held once it went on under another one, if it did.
    #[must_use]
    pub fn left(&self, path: &str) -> Option<&str> {
        let mut gone = self.0.iter().filter(|gone| gone.path == path);
        gone.find_map(|gone| Some(&*gone.became.as_ref()?.1))
    }
}
