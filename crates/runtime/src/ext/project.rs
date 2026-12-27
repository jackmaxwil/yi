use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::{Effect, Event, EventMask, Extension, Rank, Slot, Trust};

const RESOURCE_DIRS: [&str; 4] = [".yi", ".agents", ".pi", ".claude"];

pub fn resource_roots(cwd: &Path, home: &Path, kind: &str) -> Vec<PathBuf> {
    let mut roots = Vec::with_capacity(RESOURCE_DIRS.len().saturating_mul(2));
    for dir in RESOURCE_DIRS {
        roots.push(cwd.join(dir).join(kind));
        if kind == "skills" && dir == ".yi" {
            roots.push(cwd.join(".ruler/skills"));
        }
    }
    for dir in RESOURCE_DIRS {
        roots.push(home.join(dir).join(kind));
    }
    roots
}

pub fn is_project_root(root: &Path, cwd: &Path, home: &Path) -> bool {
    root.starts_with(cwd) && cwd != home
}

/// Trust-on-first-use, pinned to the granted content: an edit after the grant reads as
/// untrusted until granted again, so a `git pull` cannot launder authority.
pub struct TrustGate {
    path: PathBuf,
}

impl TrustGate {
    pub fn new(home: &Path) -> Self {
        Self {
            path: home.join(".yi/trust.json"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn table(&self) -> Map<String, Value> {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default()
    }

    pub fn trust_of(&self, root: &Path, source: &str, content: &str) -> Trust {
        let table = self.table();
        let granted = table
            .get(&root.display().to_string())
            .and_then(Value::as_object)
            .and_then(|entries| entries.get(source))
            .and_then(Value::as_str);
        match granted {
            Some(hash) if hash == content_hash(content) => Trust::Granted,
            _ => Trust::Untrusted,
        }
    }

    pub fn grant(&self, root: &Path, sources: &[(String, String)]) -> Result<(), String> {
        self.update(|table| {
            let mut entry = Map::new();
            let kept = table
                .get(&root.display().to_string())
                .and_then(Value::as_object);
            for (source, hash) in kept
                .into_iter()
                .flatten()
                .filter(|(source, _)| source.starts_with("skill:") || *source == "languages")
            {
                entry.insert(source.clone(), hash.clone());
            }
            for (source, content) in sources {
                entry.insert(source.clone(), Value::String(content_hash(content)));
            }
            table.insert(root.display().to_string(), Value::Object(entry));
        })
    }

    pub fn revoke(&self, root: &Path) -> Result<(), String> {
        self.update(|table| {
            table.remove(&root.display().to_string());
        })
    }

    pub fn grant_skill(&self, root: &Path, name: &str, source: &str) -> Result<(), String> {
        self.keep(root, &format!("skill:{name}"), source)
    }

    /// One answer beside the others for `root`, in place of the last one to the same question.
    pub fn keep(&self, root: &Path, source: &str, answer: &str) -> Result<(), String> {
        let digest = content_hash(answer);
        self.update(|table| {
            let entry = (table.entry(root.display().to_string()))
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(map) = entry.as_object_mut() {
                map.insert(source.to_owned(), Value::String(digest.clone()));
            }
        })
    }

    pub fn revoke_skill(&self, root: &Path, name: &str) -> Result<(), String> {
        self.update(|table| {
            let root = root.display().to_string();
            if let Some(map) = table.get_mut(&root).and_then(Value::as_object_mut) {
                map.remove(&format!("skill:{name}"));
                if map.is_empty() {
                    table.remove(&root);
                }
            }
        })
    }

    pub fn trust_skill(&self, root: &Path, name: &str, source: &str) -> Trust {
        self.trust_of(root, &format!("skill:{name}"), source)
    }

    fn update(&self, mutate: impl FnOnce(&mut Map<String, Value>)) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let lock = (std::fs::OpenOptions::new())
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.path.with_extension("lock"))
            .map_err(|error| error.to_string())?;
        lock.lock().map_err(|error| error.to_string())?;
        let mut table = self.table();
        mutate(&mut table);
        write_table(&self.path, &table)
    }

    pub fn grants(&self) -> Vec<(String, usize)> {
        self.table()
            .iter()
            .map(|(root, entries)| {
                (
                    root.clone(),
                    entries.as_object().map_or(0, serde_json::Map::len),
                )
            })
            .collect()
    }
}

fn write_table(path: &Path, table: &Map<String, Value>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let body = serde_json::to_string_pretty(&Value::Object(table.clone()))
        .map_err(|error| error.to_string())?;
    let nonce = yi_session::now_ms();
    let temporary = path.with_extension(format!("tmp-{}-{nonce}", std::process::id()));
    std::fs::write(&temporary, body).map_err(|error| error.to_string())?;
    std::fs::rename(&temporary, path).map_err(|error| error.to_string())
}

pub use crate::fetch::content_hash;

pub use yi_tools::git_root;

pub struct ProjectResources {
    cwd: PathBuf,
    home: PathBuf,
    gate: TrustGate,
    budget: yi_context::Bytes,
    catalog: yi_context::Bytes,
    global_skills: Vec<String>,
    source: Option<String>,
    skills: Catalogs,
    loaded: std::collections::BTreeSet<PathBuf>,
}

enum Catalogs {
    Listed,
    Pointer(String),
    None,
}
impl ProjectResources {
    pub fn new(cwd: PathBuf, home: PathBuf) -> Self {
        let gate = TrustGate::new(&home);
        Self {
            cwd,
            home,
            gate,
            budget: yi_context::SourceBudgets::default().project_instructions,
            catalog: yi_context::SourceBudgets::default().skills_meta,
            global_skills: Vec::new(),
            source: None,
            skills: Catalogs::Listed,
            loaded: std::collections::BTreeSet::new(),
        }
    }

    #[must_use]
    pub fn with_pointer(mut self, pointer: String) -> Self {
        self.skills = Catalogs::Pointer(pointer);
        self
    }

    #[must_use]
    pub fn without_skills(mut self) -> Self {
        self.skills = Catalogs::None;
        self
    }

    pub fn with_global_skills(mut self, names: Vec<String>) -> Self {
        self.global_skills = names;
        self
    }

    #[must_use]
    pub fn with_source(mut self, line: Option<String>) -> Self {
        self.source = line;
        self
    }

    #[must_use]
    pub fn with_context_window(mut self, context_window: u64) -> Self {
        self.catalog = crate::skills::catalog_budget(context_window);
        self
    }

    pub fn instruction_files(cwd: &Path) -> Vec<PathBuf> {
        crate::harness::instruction_files(cwd)
    }

    fn instructions(&mut self, out: &mut Vec<Effect>) {
        self.attach_paths(Self::instruction_files(&self.cwd), out);
    }

    fn attach_paths(&mut self, paths: Vec<PathBuf>, out: &mut Vec<Effect>) {
        let root = git_root(&self.cwd).unwrap_or_else(|| self.cwd.clone());
        let mut seen: Vec<(String, usize)> = Vec::new();
        for path in paths {
            if !self.loaded.insert(path.clone()) {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            let source = display_source(&path, &root);
            let trust = match committed(&root, &path, &source) {
                true => Trust::Granted,
                false => self.gate.trust_of(&root, &source, &content),
            };
            let next = format!("read {source} in full");
            let effect = Effect::AttachExternal {
                text: yi_context::fit(&content, self.budget, &next).text,
                source,
                kind: "project",
                trust,
            };
            let hash = content_hash(&instruction_text(&content));
            match seen.iter().find(|(seen_hash, _)| *seen_hash == hash) {
                Some(&(_, at)) if trust == Trust::Granted => out[at] = effect,
                Some(_) => {}
                None => {
                    seen.push((hash, out.len()));
                    out.push(effect);
                }
            }
        }
    }

    fn catalogs(&self, out: &mut Vec<Effect>) {
        let (mut global, project) = crate::skills::discover_split(&self.cwd, &self.home);
        global.retain(|skill| listed(skill, &self.home, &self.global_skills));
        if let Some(catalog) = crate::skills::catalog_text(&global, self.catalog) {
            out.push(Effect::AttachFragment {
                slot: Slot::new(Rank::Catalog, "skills"),
                text: catalog.text,
            });
        }
        if let Some(line) = &self.source {
            out.push(Effect::AttachFragment {
                slot: Slot::new(Rank::Catalog, "source"),
                text: line.clone(),
            });
        }
        if project.is_empty() {
            return;
        }
        let root = git_root(&self.cwd).unwrap_or_else(|| self.cwd.clone());
        let Some(catalog) = crate::skills::catalog_text(&project, self.catalog) else {
            return;
        };
        let trust = self.gate.trust_of(&root, "skills", &catalog.text);
        out.push(Effect::AttachExternal {
            source: "project skills".to_owned(),
            kind: "project",
            trust,
            text: catalog.text,
        });
    }
}

pub fn listed(skill: &crate::skills::Skill, home: &Path, named: &[String]) -> bool {
    skill.path.starts_with(home.join(".yi/skills")) || named.contains(&skill.name)
}

/// Incident: a ruler generator header leaves a blank line behind, so a twin render without it
/// hashed apart and both files attached; a marker inside the body leaves the same pair.
fn instruction_text(content: &str) -> String {
    let is_comment = |line: &&str| {
        let line = line.trim();
        line.starts_with("<!--") && line.find("-->") == line.len().checked_sub(3)
    };
    let mut kept: Vec<&str> = content.lines().filter(|line| !is_comment(line)).collect();
    kept.dedup_by(|a, b| a.trim().is_empty() && b.trim().is_empty());
    match (
        kept.iter().position(|line| !line.trim().is_empty()),
        kept.iter().rposition(|line| !line.trim().is_empty()),
    ) {
        (Some(first), Some(last)) => kept[first..=last].join("\n"),
        _ => String::new(),
    }
}

pub(crate) fn committed(root: &Path, path: &Path, source: &str) -> bool {
    let path = path.to_string_lossy();
    let head = crate::lane::git(root, &["rev-parse", &format!("HEAD:{source}")]);
    let blob = crate::lane::git(root, &["hash-object", "--", &path]);
    matches!((head, blob), (Ok(head), Ok(blob)) if head.trim() == blob.trim())
}

pub fn contributions(cwd: &Path, home: &Path) -> Vec<(String, String)> {
    let root = git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    let mut found = Vec::new();
    for path in ProjectResources::instruction_files(cwd) {
        if let Ok(content) = std::fs::read_to_string(&path) {
            found.push((display_source(&path, &root), content));
        }
    }
    let (_, project) = crate::skills::discover_split(cwd, home);
    if let Some(catalog) =
        crate::skills::catalog_text(&project, yi_context::SourceBudgets::default().skills_meta)
    {
        found.push(("skills".to_owned(), catalog.text));
    }
    for (name, body) in pack_files(cwd) {
        found.push((format!("extensions/{name}"), body));
    }
    found
}

pub fn pack_files(root: &Path) -> Vec<(String, String)> {
    let dir = root.join(".yi/extensions");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    paths.sort();
    paths
        .iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            let body = std::fs::read_to_string(path).ok()?;
            Some((name, body))
        })
        .collect()
}

fn display_source(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

impl Extension for ProjectResources {
    fn name(&self) -> &'static str {
        "project-resources"
    }

    fn interests(&self) -> EventMask {
        EventMask::SESSION_START.with(EventMask::TOOL_CALL)
    }

    fn on(&mut self, event: &Event, out: &mut Vec<Effect>) {
        match event {
            Event::SessionStart { .. } => {
                self.instructions(out);
                match &self.skills {
                    Catalogs::Listed => self.catalogs(out),
                    Catalogs::Pointer(pointer) => out.push(Effect::AttachFragment {
                        slot: Slot::new(Rank::Catalog, "skills"),
                        text: pointer.clone(),
                    }),
                    Catalogs::None => {}
                }
            }
            Event::ToolCall {
                name,
                target: Some(path),
            } if matches!(name.as_str(), "read" | "edit" | "write" | "bash") => {
                let before = self.loaded.len();
                self.attach_paths(crate::harness::descendant_files(&self.cwd, path), out);
                if self.loaded.len() > before {
                    out.push(Effect::Remind {
                        text: crate::harness::reminder(&self.cwd, Some(path)),
                    });
                }
            }
            _ => {}
        }
    }
}
