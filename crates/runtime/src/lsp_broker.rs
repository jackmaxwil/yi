use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_lsp::model::TrustProfile;
use yi_types::config::{LspConfig, LspServerConfig};

use crate::lsp_service::LspService;

static SHARED: OnceLock<Mutex<LspBroker>> = OnceLock::new();

#[derive(PartialEq)]
struct Key {
    root: PathBuf,
    home: PathBuf,
    trust: TrustProfile,
    multi: bool,
    max_servers: usize,
    servers: Option<Vec<LspServerConfig>>,
}

struct Entry {
    service: Arc<Mutex<LspService>>,
    last_used: Instant,
}

struct View {
    root: PathBuf,
    trust: TrustProfile,
    multi: bool,
    idle: Duration,
    service: Arc<Mutex<LspService>>,
}

pub struct LspBroker {
    entries: Vec<(Key, Entry)>,
    capacity: usize,
}

impl Default for LspBroker {
    fn default() -> Self {
        Self::with_capacity(16)
    }
}

pub fn shared() -> &'static Mutex<LspBroker> {
    SHARED.get_or_init(|| Mutex::new(LspBroker::default()))
}

pub fn saved_views(root: &Path) -> Result<Value, String> {
    let entries = shared()
        .lock()
        .map(|broker| broker.matching(root))
        .map_err(|_| "language broker lock failed".to_owned())?;
    Ok(render(entries))
}

impl LspBroker {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: Vec::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn get(
        &mut self,
        root: &Path,
        config: Option<&LspConfig>,
        home: &Path,
    ) -> Result<Arc<Mutex<LspService>>, String> {
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        let trust = crate::lsp_service::trust_profile(config);
        let multi = config
            .and_then(|config| config.multi_server)
            .unwrap_or(false);
        let max_servers = config.and_then(|config| config.max_servers).unwrap_or(8);
        let key = Key {
            root,
            home: home.to_path_buf(),
            trust,
            multi,
            max_servers,
            servers: config.and_then(|config| config.servers.clone()),
        };
        if let Some(index) = self.entries.iter().position(|(held, _)| held == &key) {
            let entry = &mut self
                .entries
                .get_mut(index)
                .ok_or("language broker entry disappeared")?
                .1;
            entry.last_used = Instant::now();
            return Ok(Arc::clone(&entry.service));
        }
        if self.entries.len() >= self.capacity
            && let Some(oldest) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, (_, entry))| entry.last_used)
                .map(|(index, _)| index)
            && self.entries.get(oldest).is_some()
        {
            self.entries.remove(oldest);
        }
        let mut service = LspService::new();
        service.set_admission(home, max_servers);
        service.set_languages_result(crate::lsp_config::language_refs(config));
        service.set_trust(trust);
        service.set_multi_server(multi, home, max_servers);
        let service = Arc::new(Mutex::new(service));
        self.entries.push((
            key,
            Entry {
                service: Arc::clone(&service),
                last_used: Instant::now(),
            },
        ));
        Ok(service)
    }

    fn matching(&self, root: &Path) -> Vec<View> {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        self.entries
            .iter()
            .filter(|(key, _)| key.root == root)
            .map(|(key, entry)| View {
                root: key.root.clone(),
                trust: key.trust,
                multi: key.multi,
                idle: entry.last_used.elapsed(),
                service: Arc::clone(&entry.service),
            })
            .collect()
    }

    pub fn views(&self, root: &Path) -> Value {
        render(self.matching(root))
    }
}

fn render(entries: Vec<View>) -> Value {
    Value::Array(
        entries
            .into_iter()
            .map(|entry| {
                let status = entry.service.try_lock().map(|service| service.status());
                json!({
                    "root": entry.root,
                    "multiServer": entry.multi,
                    "trust": match entry.trust {
                        TrustProfile::Restricted => "restricted",
                        TrustProfile::Convenient => "convenient",
                    },
                    "status": status.unwrap_or_else(|_| json!({"error": "language service is busy or its lock failed"})),
                    "idleMs": entry.idle.as_millis(),
                })
            })
            .collect(),
    )
}
