use std::path::Path;

use yi_lsp::model::{Ask, Spot, TrustProfile};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Hover,
    Definition,
    References,
    Diagnostics,
    CodeActions,
    Rename,
    Servers,
}

impl Operation {
    pub fn as_str(self) -> &'static str {
        match self {
            Operation::Hover => "hover",
            Operation::Definition => "definition",
            Operation::References => "references",
            Operation::Diagnostics => "diagnostics",
            Operation::CodeActions => "codeActions",
            Operation::Rename => "rename",
            Operation::Servers => "servers",
        }
    }

    pub(super) fn ask(self, spot: &Spot, new_name: Option<&str>) -> Ask {
        match self {
            Operation::Hover => Ask::Hover(spot.clone()),
            Operation::Definition => Ask::Definition(spot.clone()),
            Operation::References => Ask::References(spot.clone()),
            Operation::Diagnostics => Ask::Hints(spot.path.clone()),
            Operation::CodeActions => Ask::Fixes(spot.clone()),
            Operation::Servers => Ask::Hints(spot.path.clone()),
            Operation::Rename => Ask::Rename {
                spot: spot.clone(),
                new_name: new_name.unwrap_or_default().to_owned(),
            },
        }
    }
}

pub fn resolve_provider(
    config: Option<&yi_types::config::LspConfig>,
    home: &Path,
) -> yi_types::config::LspProvider {
    let found = yi_tools::plugin::PLUGINS
        .iter()
        .find(|plugin| plugin.name == "ripwire")
        .and_then(|plugin| plugin.found(home))
        .is_some();
    provider_with_ripwire(config, found)
}

fn provider_with_ripwire(
    config: Option<&yi_types::config::LspConfig>,
    found: bool,
) -> yi_types::config::LspProvider {
    config
        .and_then(|config| config.provider)
        .unwrap_or(match found {
            true => yi_types::config::LspProvider::Ripwire,
            false => yi_types::config::LspProvider::Auto,
        })
}

pub fn trust_profile(config: Option<&yi_types::config::LspConfig>) -> TrustProfile {
    match config
        .and_then(|config| config.trust)
        .unwrap_or(yi_types::config::LspTrust::Restricted)
    {
        yi_types::config::LspTrust::Restricted => TrustProfile::Restricted,
        yi_types::config::LspTrust::Convenient => TrustProfile::Convenient,
    }
}

pub fn tool_enabled(config: Option<&yi_types::config::LspConfig>, home: &Path) -> bool {
    config.and_then(|config| config.enabled).unwrap_or(false)
        && resolve_provider(config, home) != yi_types::config::LspProvider::Ripwire
}

#[cfg(test)]
mod tests {
    use yi_types::config::{LspConfig, LspProvider};

    #[test]
    fn an_unset_provider_preserves_an_installed_ripwire_otherwise_uses_auto() {
        assert_eq!(
            super::provider_with_ripwire(None, true),
            LspProvider::Ripwire
        );
        assert_eq!(super::provider_with_ripwire(None, false), LspProvider::Auto);
        let configured = LspConfig {
            provider: Some(LspProvider::Lsp),
            ..LspConfig::default()
        };
        assert_eq!(
            super::provider_with_ripwire(Some(&configured), true),
            LspProvider::Lsp
        );
    }
}
