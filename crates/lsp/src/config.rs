use crate::model::{CustomLanguage, LanguageRef};
use crate::registry::LANGUAGES;

pub fn language_refs(
    config: Option<&yi_types::config::LspConfig>,
) -> Result<Vec<LanguageRef>, String> {
    let mut refs = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    if let Some(servers) = config.and_then(|config| config.servers.as_deref()) {
        if servers.len() > 32 {
            return Err(format!(
                "{} custom language servers; the limit is 32",
                servers.len()
            ));
        }
        for server in servers {
            if LANGUAGES
                .iter()
                .any(|builtin| builtin.server == server.name)
            {
                return Err(format!(
                    "custom language server {} duplicates a built-in",
                    server.name
                ));
            }
            for (field, value) in [
                ("name", &server.name),
                ("language", &server.language),
                ("id", &server.id),
                ("program", &server.program),
            ] {
                if value.trim().is_empty() {
                    return Err(format!("custom language server has an empty {field}"));
                }
            }
            if server.extensions.is_empty() || server.extensions.iter().any(|ext| ext.is_empty()) {
                return Err(format!(
                    "custom language server {} has an empty extension",
                    server.name
                ));
            }
            if !names.insert(server.name.clone()) {
                return Err(format!("duplicate custom language server {}", server.name));
            }
            let program = std::path::Path::new(&server.program);
            let mut known = LANGUAGES.iter();
            refs.push(LanguageRef::Custom(std::sync::Arc::new(CustomLanguage {
                server: server.name.clone(),
                language: server.language.clone(),
                id: server.id.clone(),
                quiescent: server.quiescent,
                saves: known.any(|known| known.saves && program.ends_with(known.program)),
                extensions: server.extensions.clone(),
                program: server.program.clone(),
                args: server.args.clone(),
                inherit: server.inherit.clone(),
                offline: server
                    .offline
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
                options: server.options.clone(),
                restricted_options: server.restricted_options.clone(),
                convenient_options: server.convenient_options.clone(),
            })));
        }
    }
    refs.extend(LANGUAGES.iter().map(LanguageRef::Builtin));
    Ok(refs)
}
