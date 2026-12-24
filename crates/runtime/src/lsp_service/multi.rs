use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use yi_lsp::model::Spot;

use super::{LspCancellation, LspService, Operation};

pub(super) struct Multi {
    services: BTreeMap<String, LspService>,
    home: PathBuf,
    max_servers: usize,
}

impl LspService {
    pub fn set_multi_server(&mut self, enabled: bool, home: &Path, max_servers: usize) {
        if !enabled {
            self.multi = None;
            return;
        }
        if self
            .multi
            .as_ref()
            .is_some_and(|multi| multi.home == home && multi.max_servers == max_servers)
        {
            return;
        }
        let services = self
            .languages
            .iter()
            .map(|language| {
                let name = language.server().to_owned();
                let service = LspService::with_language_refs(vec![language.clone()]);
                (name, service)
            })
            .collect();
        self.multi = Some(Multi {
            services,
            home: home.to_path_buf(),
            max_servers,
        });
        self.propagate_policy();
    }

    pub(super) fn propagate_policy(&mut self) {
        let Some(multi) = &mut self.multi else {
            return;
        };
        let home = multi.home.clone();
        let max = multi.max_servers;
        for service in multi.services.values_mut() {
            service.set_admission(&home, max);
            service.set_trust(self.trust);
        }
    }

    pub(super) fn group_execute(
        &mut self,
        operation: Operation,
        spot: &Spot,
        root: &Path,
        new_name: Option<&str>,
    ) -> Result<Value, String> {
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        self.root = Some(root.clone());
        let mut results = Vec::new();
        let extension = Path::new(&spot.path)
            .extension()
            .and_then(|ext| ext.to_str());
        for (name, service) in &mut self
            .multi
            .as_mut()
            .ok_or("multi-server routing is off")?
            .services
        {
            let applicable = service
                .languages
                .iter()
                .any(|language| extension.is_some_and(|ext| language.has_extension(ext)));
            if !applicable {
                continue;
            }
            let result = service.execute_named(operation, spot, &root, new_name);
            results.push(match result {
                Ok(value) => json!({"server": name, "result": value}),
                Err(why) => json!({"server": name, "error": why}),
            });
        }
        if results.is_empty() {
            return Err(format!(
                "no language server for {}",
                super::kind(&spot.path)
            ));
        }
        Ok(Value::Array(results))
    }

    pub(super) fn group_process_id(&self) -> Option<u32> {
        self.multi
            .as_ref()?
            .services
            .values()
            .find_map(LspService::process_id)
    }

    pub(super) fn group_status(&self) -> Value {
        let servers = self.multi.as_ref().map(|multi| {
            multi
                .services
                .iter()
                .map(|(name, service)| json!({"server": name, "status": service.status()}))
                .collect::<Vec<_>>()
        });
        json!({"servers": servers})
    }

    pub(super) fn group_provenance(&self) -> String {
        let root = self.root.as_ref().map_or_else(
            || "root=unbound".to_owned(),
            |root| format!("root={}", root.display()),
        );
        let count = self.multi.as_ref().map_or(0, |multi| multi.services.len());
        format!("server=multi generation=1 revision=snapshot {root} providers={count}")
    }

    pub(super) fn group_cancellation(&self) -> LspCancellation {
        let cancellations = self
            .multi
            .as_ref()
            .map(|multi| {
                multi
                    .services
                    .values()
                    .map(LspService::cancellation)
                    .collect()
            })
            .unwrap_or_default();
        LspCancellation::many(cancellations)
    }
}
