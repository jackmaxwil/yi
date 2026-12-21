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
) -> yi_types::config::LspProvider {
    config
        .and_then(|config| config.provider)
        .unwrap_or(yi_types::config::LspProvider::Ripwire)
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

pub fn tool_enabled(config: Option<&yi_types::config::LspConfig>) -> bool {
    config.and_then(|config| config.enabled).unwrap_or(false)
        && resolve_provider(config) == yi_types::config::LspProvider::Lsp
}

#[cfg(test)]
mod tests {
    use yi_types::config::{LspConfig, LspProvider};

    #[test]
    fn an_unset_provider_preserves_legacy_behavior_and_lsp_is_explicit_opt_in() {
        assert_eq!(super::resolve_provider(None), LspProvider::Ripwire);
        let configured = LspConfig {
            provider: Some(LspProvider::Lsp),
            ..LspConfig::default()
        };
        assert_eq!(super::resolve_provider(Some(&configured)), LspProvider::Lsp);
        assert!(!super::tool_enabled(None));
        assert!(!super::tool_enabled(Some(&LspConfig {
            enabled: Some(true),
            provider: Some(LspProvider::Ripwire),
            ..LspConfig::default()
        })));
        assert!(super::tool_enabled(Some(&LspConfig {
            enabled: Some(true),
            provider: Some(LspProvider::Lsp),
            ..LspConfig::default()
        })));
    }
}
