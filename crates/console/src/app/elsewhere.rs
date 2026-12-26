//! A chat started somewhere else: the palette's `in <path>` lists the project's worktrees, the
//! known projects, and any folder of the machine the sessions run on.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use yi_types::workspace::{FOLDERS_METHOD, FoldersParams, FoldersResult};

use crate::client::Outbound;
use crate::layout::PaneId;
use crate::model::Mode;

use super::App;
use super::kind::RequestKind;
use super::navigator::PaletteEntry;

/// What the palette's query opens with to pick a place.
pub(crate) const IN: &str = "in ";

/// The worktrees' heading: a chat started in one works on its files, in no lane of its own.
const AS_THEY_STAND: &str = "worktrees, as they stand";

/// One place the palette offers, or a row that only tells.
pub struct Place {
    pub(crate) section: &'static str,
    pub(crate) label: String,
    pub(super) go: Go,
}

pub(super) enum Go {
    Start {
        root: String,
        here: bool,
    },
    Project(String),
    /// The query to go on with; a telling row's is the one it was drawn for.
    Look(String),
}

/// What the open palette has read of the places: gone when it closes, so the next one reads anew.
#[derive(Default)]
pub(crate) struct Places {
    trees: Option<Vec<Tree>>,
    /// The folder asked for, as it was typed, and what the host said of it.
    asked: Option<(String, Option<Result<FoldersResult, String>>)>,
}

struct Tree {
    path: String,
    branch: String,
    /// The project folder itself, not a checkout linked to it.
    main: bool,
}

/// A chat's own lane, by its branch and by the pool it is taken from: another chat holds it, or is
/// handed it next, so it is not one to start in.
const LANE: &str = "yi/";
const POOL: &str = "/.yi/lanes/";

/// A repository's checkouts, the main one first, read from git's own files: the console never
/// starts a program.
fn trees(root: &Path) -> Vec<Tree> {
    let Some(at) = root
        .ancestors()
        .map(|dir| dir.join(".git"))
        .find(|git| git.exists())
    else {
        return Vec::new();
    };
    let read = |path: PathBuf| std::fs::read_to_string(path).unwrap_or_default();
    // A linked checkout's `.git` is a file naming its own admin directory, which names the shared one.
    let shared = if at.is_dir() {
        at
    } else {
        let named = read(at.clone());
        let named = named.trim().strip_prefix("gitdir: ").unwrap_or_default();
        let admin = at.parent().unwrap_or(root).join(named);
        let common = read(admin.join("commondir"));
        std::fs::canonicalize(admin.join(common.trim())).unwrap_or(admin)
    };
    let tree = |dir: &Path, head: &Path, main: bool| {
        let head = read(head.join("HEAD"));
        let branch = match head.trim().strip_prefix("ref: refs/heads/") {
            Some(branch) => branch.to_owned(),
            None => format!(
                "detached at {}",
                head.trim().chars().take(8).collect::<String>()
            ),
        };
        let path = dir.display().to_string();
        dir.is_dir().then_some(Tree { path, branch, main })
    };
    let main = (shared.file_name().is_some_and(|name| name == ".git"))
        .then(|| tree(shared.parent()?, &shared, true));
    let linked = std::fs::read_dir(shared.join("worktrees"))
        .into_iter()
        .flatten();
    let mut linked: Vec<Tree> = linked
        .filter_map(|entry| {
            let admin = entry.ok()?.path();
            let git = admin.join(read(admin.join("gitdir")).trim());
            tree(git.parent()?, &admin, false)
        })
        .filter(|tree| !tree.branch.starts_with(LANE) && !tree.path.contains(POOL))
        .collect();
    linked.sort_by(|one, other| one.path.cmp(&other.path));
    main.flatten().into_iter().chain(linked).collect()
}

/// A typed path up to its last slash, and what follows it; none for a word that is no path.
fn split(typed: &str) -> Option<(&str, &str)> {
    let path = typed.starts_with('/') || typed.starts_with("~/");
    let at = typed.rfind('/').filter(|_| path)?.saturating_add(1);
    typed.get(..at).zip(typed.get(at..))
}

impl App {
    /// Runs each tick: an open palette that picks a place reads what its query needs, once.
    pub(super) fn tick_places(&mut self, outbound: &Outbound) {
        let typed = match &self.state.mode {
            Mode::Navigator { query, .. } => query.strip_prefix(IN).map(str::to_owned),
            _ => {
                self.places = Places::default();
                None
            }
        };
        let Some(typed) = typed else { return };
        if self.places.trees.is_none() {
            let root = self.state.root.clone();
            let session = self.state.focused_session();
            let root = session.map_or(root, |session| self.root_of(&session));
            let here = self.joined().is_none();
            self.places.trees = Some(if here {
                trees(Path::new(&root))
            } else {
                Vec::new()
            });
            self.dirty = true;
        }
        let Some((dir, _)) = split(&typed) else {
            return;
        };
        if (self.places.asked.as_ref()).is_some_and(|(asked, _)| asked == dir) {
            return;
        }
        self.places.asked = Some((dir.to_owned(), None));
        let home = self.state.home.clone().filter(|_| self.joined().is_none());
        let path = (dir != "~/").then(|| yi_types::expand_tilde(dir, home.as_deref()));
        let params = json!(FoldersParams { path });
        let kind = RequestKind::Folders(dir.to_owned());
        self.send_request(outbound, kind, FOLDERS_METHOD, params);
    }

    pub(super) fn absorb_folders(&mut self, dir: &str, reply: &Value) {
        if let Some((asked, listed)) = &mut self.places.asked
            && asked == dir
        {
            let said = |why: Option<&str>| why.unwrap_or("the host did not answer").to_owned();
            *listed = Some(match reply.get("result").cloned() {
                Some(result) => serde_json::from_value(result).map_err(|why| why.to_string()),
                None => Err(said(
                    reply.pointer("/error/message").and_then(Value::as_str),
                )),
            });
            self.dirty = true;
        }
    }

    /// The palette's rows for `typed`, the query past [`IN`].
    pub(super) fn places(&self, typed: &str) -> Vec<PaletteEntry> {
        let rows = match split(typed) {
            Some((dir, rest)) => self.folders(typed, dir, rest),
            None => self.known(typed.trim()),
        };
        rows.into_iter().map(PaletteEntry::Place).collect()
    }

    fn known(&self, typed: &str) -> Vec<Place> {
        let needle = typed.to_lowercase();
        let trees = self.places.trees.iter().flatten().map(|tree| Place {
            section: AS_THEY_STAND,
            label: format!(
                "{}, in {}{}",
                tree.branch,
                crate::render::short_path(&tree.path),
                if tree.main {
                    ", the project folder itself"
                } else {
                    ""
                }
            ),
            go: Go::Start {
                root: tree.path.clone(),
                here: true,
            },
        });
        let roots = crate::sidebar::project_roots(&self.state).into_iter();
        let projects = roots.map(|root| Place {
            section: "projects",
            label: root.clone(),
            go: Go::Project(root),
        });
        let mut rows: Vec<Place> = trees
            .chain(projects)
            .filter(|place| place.label.to_lowercase().contains(&needle))
            .collect();
        if let Some(host) = self.joined() {
            rows.push(Place {
                section: AS_THEY_STAND,
                label: format!("[the worktrees on {host} are not listed here; choose a folder]"),
                go: Go::Look(format!("{IN}{typed}")),
            });
        }
        rows.push(Place {
            section: "folders",
            label: "Choose a folder…".to_owned(),
            go: Go::Look(format!("{IN}~/")),
        });
        rows
    }

    fn folders(&self, typed: &str, dir: &str, rest: &str) -> Vec<Place> {
        let tell = |label: String| Place {
            section: "folders",
            label,
            go: Go::Look(format!("{IN}{typed}")),
        };
        let answer = self.places.asked.as_ref().filter(|(asked, _)| asked == dir);
        let listed = match answer.and_then(|(_, listed)| listed.as_ref()) {
            None => return vec![tell(format!("reading {dir}…"))],
            Some(Err(why)) => return vec![tell(why.clone())],
            Some(Ok(listed)) => listed,
        };
        let at = listed.path.trim_end_matches('/');
        // Invariant: a project is told apart by its path's text, so one slash more would be another.
        let root = if at.is_empty() { "/" } else { at };
        let needle = rest.to_lowercase();
        let start = rest.is_empty().then(|| Place {
            section: "folders",
            label: format!("Start a chat in {}", crate::render::short_path(root)),
            go: Go::Start {
                root: root.to_owned(),
                here: false,
            },
        });
        let inside = (listed.folders.iter())
            .filter(|name| name.to_lowercase().contains(&needle))
            .map(|name| Place {
                section: "folders",
                label: format!("{name}/"),
                go: Go::Look(format!("{IN}{at}/{name}/")),
            });
        let mut rows: Vec<Place> = start.into_iter().chain(inside).collect();
        if rows.is_empty() {
            rows.push(tell(format!("no folder here is called {rest}")));
        }
        if let Some(more) = listed.more {
            let kept = listed.folders.len();
            let all = u64::try_from(kept).unwrap_or(u64::MAX).saturating_add(more);
            rows.push(tell(format!(
                "[… {kept} of {all} folders: the host lists {kept} at most; type the path]"
            )));
        }
        rows
    }

    pub(super) fn go(&mut self, outbound: &Outbound, go: Go) {
        let (root, here) = match go {
            Go::Look(query) => return self.open_navigator(&query),
            Go::Project(root) => {
                if let Some(pane) = self.state.focused_pane_id() {
                    self.new_session_into(outbound, pane, root);
                }
                return;
            }
            Go::Start { root, here } => (root, here),
        };
        let mut params = json!({"cwd": root, "_meta": {"yi": {"shows": true}}});
        if here && let Some(yi) = params.pointer_mut("/_meta/yi") {
            *yi = json!({"shows": true, "launch": {"here": true}});
        }
        if let Some(pane) = self.state.focused_pane_id() {
            self.new_session_with(outbound, pane, root, params);
        }
    }

    pub(crate) fn new_session_into(&mut self, outbound: &Outbound, pane_id: PaneId, root: String) {
        let params = self.new_session_params(&root);
        self.new_session_with(outbound, pane_id, root, params);
    }

    fn new_session_with(&mut self, out: &Outbound, pane_id: PaneId, root: String, params: Value) {
        if !self.connected() {
            self.note("not connected");
            return;
        }
        self.state.focus_panes();
        yi_types::trace::opened();
        let kind = RequestKind::NewSession(pane_id, root);
        self.send_request(out, kind, "session/new", params);
    }
}
