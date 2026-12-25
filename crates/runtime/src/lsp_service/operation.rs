use yi_lsp::model::TrustProfile;
use yi_types::config::{LspConfig, LspProvider, LspTrust};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Hover,
    Definition,
    References,
    Diagnostics,
    CodeActions,
    Rename,
    Servers,
    Completion,
    Signature,
    Format,
    Outline,
    Symbols,
    Resolve,
    Hints,
}

impl Operation {
    pub const ALL: [Self; 14] = [
        Self::Hover,
        Self::Definition,
        Self::References,
        Self::Diagnostics,
        Self::CodeActions,
        Self::Rename,
        Self::Servers,
        Self::Completion,
        Self::Signature,
        Self::Format,
        Self::Outline,
        Self::Symbols,
        Self::Resolve,
        Self::Hints,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hover => "hover",
            Self::Definition => "definition",
            Self::References => "references",
            Self::Diagnostics => "diagnostics",
            Self::CodeActions => "codeActions",
            Self::Rename => "rename",
            Self::Servers => "servers",
            Self::Completion => "completion",
            Self::Signature => "signature",
            Self::Format => "format",
            Self::Outline => "outline",
            Self::Symbols => "symbols",
            Self::Resolve => "resolve",
            Self::Hints => "hints",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.as_str() == name)
    }

    /// Asked by the `lsp` tool too; the rest are a screen's.
    pub fn for_model(self) -> bool {
        matches!(
            self,
            Self::Hover
                | Self::Definition
                | Self::References
                | Self::Diagnostics
                | Self::CodeActions
                | Self::Rename
                | Self::Servers
        )
    }

    /// An answer from a server that has read half the project would be wrong, not just short.
    pub(super) fn whole(self) -> bool {
        matches!(
            self,
            Self::References | Self::Diagnostics | Self::Rename | Self::Symbols
        )
    }
}

pub fn resolve_provider(config: Option<&LspConfig>) -> LspProvider {
    config
        .and_then(|config| config.provider)
        .unwrap_or(LspProvider::Ripwire)
}

pub fn trust_profile(config: Option<&LspConfig>) -> TrustProfile {
    match config.and_then(|config| config.trust) {
        Some(LspTrust::Convenient) => TrustProfile::Convenient,
        Some(LspTrust::Restricted) | None => TrustProfile::Restricted,
    }
}

/// The model's `lsp` tool: off unless asked for, and not offered to the model while off.
pub fn tool_enabled(config: Option<&LspConfig>) -> bool {
    config.and_then(|config| config.enabled).unwrap_or(false)
        && resolve_provider(config) == LspProvider::Lsp
}

/// The apps' language help: on unless switched off.
pub fn apps_enabled(config: Option<&LspConfig>) -> bool {
    config.and_then(|config| config.apps).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_models_tool_is_opt_in_and_the_apps_are_opt_out() {
        assert_eq!(resolve_provider(None), LspProvider::Ripwire);
        assert!(!tool_enabled(None));
        assert!(apps_enabled(None));
        let set = |enabled, provider, apps| LspConfig {
            enabled,
            provider,
            apps,
            ..LspConfig::default()
        };
        assert!(!tool_enabled(Some(&set(Some(true), None, None))));
        assert!(!tool_enabled(Some(&set(
            None,
            Some(LspProvider::Lsp),
            None
        ))));
        let on = set(Some(true), Some(LspProvider::Lsp), Some(false));
        assert!(tool_enabled(Some(&on)));
        assert!(!apps_enabled(Some(&on)));
    }
}
