use thiserror::Error;
use yi_types::permission::{RuleDecision, RuleKind, SessionPermissionRule, SessionPermissionState};

pub const SCHEMA_VERSION: u8 = 2;
pub const MAX_RULES: usize = 1024;
pub const MAX_IDENTITY_BYTES: usize = 4096;

#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum RuleStateError {
    #[error("invalid permission state: {0}")]
    Invalid(&'static str),
    #[error("permission identity is empty or exceeds {MAX_IDENTITY_BYTES} bytes")]
    InvalidIdentity,
    #[error("session rule cap ({MAX_RULES}) reached")]
    CapReached,
}

/// Each field as `<byte length>:<field>\n` after the version tag, so no field runs into the next.
pub(crate) fn identity(fields: &[&str]) -> String {
    ["yi-permission-state-v2"]
        .iter()
        .chain(fields)
        .map(|field| format!("{}:{field}\n", field.len()))
        .collect()
}

pub fn canonical_command_identity(command: &str, cwd: &str) -> String {
    identity(&["command", command, cwd])
}

pub fn canonical_tool_identity(tool_name: &str, arguments_json: &str) -> String {
    identity(&[tool_name, arguments_json])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigRuleAction {
    Allow,
    Deny,
    Ask,
}

/// Configured pattern rule (design §8). Precedence over session rules is
/// enforced in decide(): configured deny > session rule > session grant.
#[derive(Debug, Clone)]
pub struct ConfigRule {
    pub tool: String,
    pub pattern: PathGlob,
    pub action: ConfigRuleAction,
}

impl ConfigRule {
    pub fn new(tool: &str, pattern: &str, action: ConfigRuleAction) -> Result<Self, String> {
        Ok(Self {
            tool: tool.to_owned(),
            pattern: PathGlob::new(pattern)?,
            action,
        })
    }

    pub fn matches(&self, tool_name: &str, subject: &str) -> bool {
        (self.tool == "*" || self.tool == tool_name) && self.pattern.is_match(subject)
    }
}

/// Compiled once and asked many times: a rule's `paths:` is parsed at discovery.
#[derive(Debug, Clone)]
pub struct PathGlob(globset::GlobMatcher);

impl PathGlob {
    pub fn new(pattern: &str) -> Result<Self, String> {
        Ok(Self(
            globset::GlobBuilder::new(pattern)
                .literal_separator(false)
                .build()
                .map_err(|error| format!("invalid permission pattern {pattern:?}: {error}"))?
                .compile_matcher(),
        ))
    }

    pub fn is_match(&self, subject: &str) -> bool {
        self.0.is_match(subject)
    }

    pub fn glob(&self) -> &globset::Glob {
        self.0.glob()
    }
}

/// Session rule state over the yi-types wire shape, matched on each rule's `canonical`.
#[derive(Default)]
pub struct SessionRules {
    state: SessionPermissionState,
}

impl SessionRules {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load(state: SessionPermissionState) -> Result<Self, RuleStateError> {
        validate(&state)?;
        Ok(Self { state })
    }

    pub fn state(&self) -> &SessionPermissionState {
        &self.state
    }

    pub fn decision_for(&self, kind: RuleKind, canonical: &str) -> Option<RuleDecision> {
        self.state
            .rules
            .iter()
            .find(|rule| rule.kind == kind && rule.canonical == canonical)
            .map(|rule| rule.decision)
    }

    pub fn insert(
        &mut self,
        kind: RuleKind,
        canonical: &str,
        display_identity: &str,
        decision: RuleDecision,
    ) -> Result<(), RuleStateError> {
        if canonical.is_empty() || canonical.len() > MAX_IDENTITY_BYTES {
            return Err(RuleStateError::InvalidIdentity);
        }
        if let Some(position) = self
            .state
            .rules
            .iter()
            .position(|rule| rule.kind == kind && rule.canonical == canonical)
        {
            let generation = self.state.next_generation;
            self.state.next_generation = generation.saturating_add(1);
            if let Some(rule) = self.state.rules.get_mut(position) {
                rule.decision = decision;
                rule.generation = generation;
                rule.display_identity = display_identity.to_owned();
            }
            return Ok(());
        }
        if self.state.rules.len() >= MAX_RULES {
            return Err(RuleStateError::CapReached);
        }
        let id = self.state.next_generation;
        self.state.next_generation = id.saturating_add(1);
        self.state.rules.push(SessionPermissionRule {
            id,
            kind,
            canonical: canonical.to_owned(),
            display_identity: display_identity.to_owned(),
            decision,
            generation: id,
        });
        Ok(())
    }
}

fn validate(state: &SessionPermissionState) -> Result<(), RuleStateError> {
    if state.version != SCHEMA_VERSION {
        return Err(RuleStateError::Invalid("unsupported schema version"));
    }
    if state.next_generation == 0 {
        return Err(RuleStateError::Invalid("next_generation must be positive"));
    }
    if state.rules.len() > MAX_RULES {
        return Err(RuleStateError::Invalid("rule count exceeds cap"));
    }
    for (index, rule) in state.rules.iter().enumerate() {
        if rule.id == 0
            || rule.generation == 0
            || rule.id > rule.generation
            || rule.id >= state.next_generation
            || rule.generation >= state.next_generation
            || rule.canonical.is_empty()
            || rule.canonical.len() > MAX_IDENTITY_BYTES
            || rule.display_identity.is_empty()
        {
            return Err(RuleStateError::Invalid("rule field out of bounds"));
        }
        for prior in &state.rules[..index] {
            if prior.id == rule.id || (prior.kind == rule.kind && prior.canonical == rule.canonical)
            {
                return Err(RuleStateError::Invalid("duplicate rule id or key"));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub kind: RuleKind,
    pub canonical: String,
    pub label: String,
}

/// "Always" on a widened retry: later contained runs may write under `dir`. It keeps no command
/// rule, so the commands themselves stay contained.
pub fn write_grant(dir: &std::path::Path) -> Grant {
    Grant {
        kind: RuleKind::Command,
        canonical: identity(&["write", &dir.to_string_lossy()]),
        label: format!("contained writes under {}", dir.display()),
    }
}

/// "Always" on a contained command's network: its later runs reach `domain` unasked.
pub fn egress_grant(domain: &yi_types::egress::Domain) -> Grant {
    Grant {
        kind: RuleKind::Command,
        canonical: identity(&["egress", domain.as_str()]),
        label: format!("contained network to {domain}"),
    }
}

/// The one field a command rule's identity carries after `tag`. Only a command rule is one: an
/// exact `write` call's identity starts the same way and carries the call's arguments.
pub(crate) fn tagged<'a>(rule: &'a SessionPermissionRule, tag: &str) -> Option<&'a str> {
    let canonical = (rule.kind == RuleKind::Command).then_some(rule.canonical.as_str())?;
    let (length, field) = canonical.strip_prefix(&identity(&[tag]))?.split_once(':')?;
    let field = field.strip_suffix('\n')?;
    (length.parse() == Ok(field.len())).then_some(field)
}

/// The directory a [`write_grant`] names.
pub fn write_grant_dir(rule: &SessionPermissionRule) -> Option<std::path::PathBuf> {
    tagged(rule, "write").map(Into::into)
}

/// Whether a rule keeps one exact command, the only kind a pathless refusal lets leave the
/// sandbox (the session pass of D331).
pub fn is_exact_command(rule: &SessionPermissionRule) -> bool {
    rule.kind == RuleKind::Command && rule.canonical.starts_with(&identity(&["command"]))
}

fn exact_call(call: &crate::ToolCall<'_>) -> Grant {
    Grant {
        kind: call.rule_kind,
        canonical: call.canonical.to_owned(),
        label: match call.command {
            Some(_) => "this exact command",
            None => "this exact call",
        }
        .to_owned(),
    }
}

/// The answers "always allow" can mean for this call: Ask mode keeps exact allows only.
pub fn grants(call: &crate::ToolCall<'_>, _context: &crate::CatastrophicContext) -> Vec<Grant> {
    if call.command.is_some_and(crate::desktop::drives) {
        return Vec::new();
    }
    vec![exact_call(call)]
}
