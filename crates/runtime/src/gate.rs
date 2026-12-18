use std::path::Path;

use crate::permission::CallOutcome;
use serde_json::{Value, json};
use yi_permission::{
    CatastrophicContext, Class, Decision, Parsed, PermissionMode, RecoverableBy, SessionRules,
    ToolCall, canonical_command_identity, classify, decide, parse,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub argv: Vec<String>,
    pub class: Class,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub command: String,
    pub mode: PermissionMode,
    pub decision: Decision,
    pub segments: Vec<Segment>,
    pub unparsed: bool,
    pub sandboxed: bool,
    pub network: &'static str,
}

impl Report {
    pub fn outcome(&self) -> &'static str {
        match self.decision {
            Decision::Allow { .. } => "allow",
            Decision::Contain { .. } => "contain",
            Decision::Deny { .. } => "deny",
            Decision::Ask { .. } => "ask",
        }
    }

    /// Contained counts as running: the sandbox is what stands in for the
    /// question, and `explain` has already downgraded it where none exists.
    pub fn allowed(&self) -> bool {
        match self.mode {
            PermissionMode::Auto => {
                matches!(
                    self.decision,
                    Decision::Allow { .. } | Decision::Contain { .. }
                )
            }
            PermissionMode::Ask | PermissionMode::Yolo => matches!(
                self.decision,
                Decision::Allow { .. } | Decision::Contain { .. }
            ),
            PermissionMode::NoClip => matches!(self.decision, Decision::Allow { .. }),
        }
    }

    pub fn reason(&self) -> String {
        Self::reason_of(&self.decision)
    }

    pub fn reason_of(decision: &Decision) -> String {
        match decision {
            Decision::Allow { reason }
            | Decision::Contain { reason }
            | Decision::Deny { reason, .. } => reason.clone(),
            Decision::Ask { description, .. } => description.clone(),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "command": self.command,
            "mode": mode_label(self.mode),
            "policy": policy_label(self.mode),
            "image": image_label(),
            "decision": self.outcome(),
            "reason": self.reason(),
            "sandboxed": self.sandboxed,
            "network": self.network,
            "unparsed": self.unparsed,
            "segments": self.segments.iter().map(|segment| json!({
                "argv": segment.argv,
                "class": class_label(segment.class),
            })).collect::<Vec<Value>>(),
        })
    }
}

pub fn policy_label(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Ask => "approval=ask filesystem=contained network=off deny=configuration",
        PermissionMode::Auto => {
            "approval=never filesystem=contained-or-direct network=public deny=configuration"
        }
        PermissionMode::Yolo => {
            "approval=never filesystem=unconfined network=open deny=configuration"
        }
        PermissionMode::NoClip => "approval=never filesystem=unconfined network=open deny=home",
    }
}

pub fn image_label() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub(crate) const MODEL_REMEDIES: &str = "Split the command, keep the writes inside the working tree, or ask the user to approve this call.";

/// Holds compile down (plan section 7.6): a child with no interactive surface cannot ask, so
/// its `Ask` is a deny naming the hazard; an attached one's stands on its family's broker.
pub fn compile_ask(decision: Decision, attached: bool) -> Decision {
    match decision {
        Decision::Ask { description, .. } if !attached => Decision::Deny {
            reason: format!(
                "Permission required but no interactive surface is available. {description} {MODEL_REMEDIES}"
            ),
            recoverable_by: RecoverableBy::Operator,
            remedy: "Ask the operator to approve this call or change the configured policy."
                .to_owned(),
        },
        Decision::Allow { .. } | Decision::Contain { .. } | Decision::Deny { .. } => decision,
        Decision::Ask { .. } => decision,
    }
}

/// A refused call's retry with no one to ask: what runs it, which is never an allow rule.
pub(crate) fn headless_refusal(
    sandbox: Option<&yi_tools::Sandbox>,
    refusal: &yi_tools::SandboxRefusal,
) -> String {
    const HEAD: &str = "Permission required but no interactive surface is available: the sandbox refused this command's last contained run";
    match refusal {
        yi_tools::SandboxRefusal::Path(path) => {
            let dir = path.parent().unwrap_or(path);
            let (widen, remedies) = match crate::permission::protected(sandbox, dir) {
                true => (
                    format!("`{}` is protected, so no approval widens it", dir.display()),
                    "Split the command or keep the writes inside the working tree.",
                ),
                false => (
                    format!("an interactive run asks to widen it by `{}`", dir.display()),
                    MODEL_REMEDIES,
                ),
            };
            format!(
                "{HEAD} writing `{}`, and {widen}. {remedies} For a build, set CARGO_TARGET_DIR under the working tree.",
                path.display()
            )
        }
        yi_tools::SandboxRefusal::Scopes(_) => format!(
            "{HEAD}, naming no path (a nested sandbox, or the network past loopback), and only an interactive approval runs it outside the sandbox. {MODEL_REMEDIES}"
        ),
    }
}

/// The one framing every walled session's refusal of a bash call shares.
fn wall_denial(body: &str) -> String {
    format!(
        "Denied by the reviewer wall: {body}. Read only what the wall leaves open, and report what you could not check."
    )
}

/// A walled session's retry near a store or `~/.yi`: run outside, it would read what its wall hides.
pub(crate) fn walled_refusal(path: &std::path::Path) -> String {
    wall_denial(&format!(
        "the sandbox refused this command's last contained run at `{}`, and a walled session never runs it outside the sandbox",
        path.display()
    ))
}

/// A scoped session's retry of a write its scope refused: no approval opens a scope (#2587).
pub(crate) fn scope_refusal(path: &std::path::Path) -> String {
    format!(
        "Denied by the write scope: the sandbox refused this command's last contained run at `{}`, outside this session's write scope, which no rule or approval opens. Leave it unchanged and say in your answer what the fix needs there.",
        path.display()
    )
}

/// A walled or scoped session's call that would leave a sandbox that exists (#1001, #2583).
pub(crate) fn walled_host_refusal(why: &str) -> String {
    format!(
        "Denied by the wall: this command would run outside the sandbox ({why}). This session has a wall or a write scope, so its commands never leave the sandbox, whatever an allow rule or an approval says. Do the work inside the sandbox, or report what you could not do."
    )
}

/// Invariant: a rule or an approval never takes a walled or scoped session's call out of the
/// sandbox; it runs there, the wall's network entries held by the egress proxy (#2583).
pub(crate) fn held_inside(why: &str) -> String {
    format!(
        "it runs inside the sandbox though it needs {why}, since this session has a wall or a write scope and no rule or approval runs its commands outside; whatever the sandbox and the wall refuse stays refused"
    )
}

/// A walled session's command that runs outside the sandbox, naming a walled root (#1001).
pub(crate) fn outside_sandbox_refusal(root: &std::path::Path) -> String {
    wall_denial(&format!(
        "this command runs outside the sandbox and names `{}` or a directory above it, which hold other sessions' transcripts and output",
        root.display()
    ))
}

/// Invariant: a walled kernel boots only under a profile. With no Seatbelt (Linux), it and its
/// `bash()` jobs would meet no wall, and only bash has a container path (#1001).
pub(crate) const WALLED_KERNEL_UNCONFINED: &str = "ipython is unavailable to a walled session here: with no Seatbelt sandbox (macOS only), its kernel would run unconfined and no wall would hold in a cell. Use read, grep and bash, which the wall checks at each call.";

/// An allowed compound, part of which must leave the sandbox, with no one to ask.
pub(crate) fn headless_split(why: &str) -> String {
    format!(
        "Permission required but no interactive surface is available: part of this command must run outside the sandbox ({why}) and would take the rest with it. {MODEL_REMEDIES}"
    )
}

/// A headless refusal gains an exact `permissions.allow` entry when its display names one call.
/// A pathless non-bash display would allow every call, so it names interactive approval instead.
pub(crate) fn named_rule(
    mut outcome: CallOutcome,
    headless: bool,
    (tool, display): (&str, &str),
) -> CallOutcome {
    if headless {
        let said = std::mem::take(&mut outcome.reason);
        outcome.reason = match display == tool && tool != "bash" {
            true => format!(
                "{said} No single allow rule names only this call, so only the user in an interactive run can approve it."
            ),
            false => {
                let entry = Value::String(format!("{tool} {}", globset::escape(display)));
                format!(
                    "{said} The user can allow exactly this call with the permissions.allow entry {entry} in ~/.yi/config.json."
                )
            }
        };
    }
    outcome
}

pub fn mode_label(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Ask => "ask",
        PermissionMode::Auto => "auto",
        PermissionMode::Yolo => "yolo",
        PermissionMode::NoClip => "noclip",
    }
}

pub fn class_label(class: Class) -> &'static str {
    match class {
        Class::Safe => "safe",
        Class::Destructive => "destructive",
        Class::Egress => "egress",
        Class::Unknown => "unknown",
    }
}

/// What the broker would answer for this command in a fresh session: the same `decide()` the
/// tool seam calls, without session rules or holds, which a dry run cannot have.
pub fn explain(command: &str, mode: PermissionMode, cwd: &Path) -> Report {
    let (segments, unparsed) = match parse(command) {
        Parsed::Segments(segments) => (
            segments
                .into_iter()
                .map(|argv| Segment {
                    class: classify(&argv),
                    argv,
                })
                .collect(),
            false,
        ),
        Parsed::Unparsed => (Vec::new(), true),
    };
    let canonical = canonical_command_identity(command, &cwd.to_string_lossy());
    let call = ToolCall {
        tool_name: "bash",
        reads_only: false,
        irreversible: bash_irreversible(command, cwd),
        in_workspace: false,
        rule_kind: yi_types::permission::RuleKind::Command,
        canonical: &canonical,
        display: command,
        targets: &[],
        command: Some(command),
    };
    let context = CatastrophicContext::detect(cwd);
    let decision = decide(&call, mode, &[], &SessionRules::new(), &[], &context);
    let decision = match (mode, decision) {
        (PermissionMode::Auto, Decision::Ask { description, .. }) => Decision::Contain {
            reason: description,
        },
        (PermissionMode::Auto, Decision::Contain { reason }) if !yi_tools::Sandbox::available() => {
            Decision::Allow {
                reason: format!("{reason}; no sandbox exists, auto ran it directly"),
            }
        }
        (_, decision) => decision,
    };
    let sandboxed = match decision {
        Decision::Contain { .. } => yi_tools::Sandbox::available(),
        Decision::Allow { .. } => {
            yi_tools::Sandbox::available()
                && mode == PermissionMode::Ask
                && crate::permission::leaves_sandbox(command, &context).is_none()
        }
        Decision::Ask { .. } | Decision::Deny { .. } => false,
    };
    Report {
        command: command.to_owned(),
        mode,
        decision,
        segments,
        unparsed,
        sandboxed,
        network: yi_permission::network_policy(mode).as_str(),
    }
}

/// The bash tool screens its own read-only verbs, so the dry run asks the tool
/// rather than guessing what the seam would pass.
fn bash_irreversible(command: &str, cwd: &Path) -> bool {
    let mut input = serde_json::Map::new();
    input.insert("command".to_owned(), Value::String(command.to_owned()));
    crate::builtin_tools()
        .iter()
        .find(|tool| tool.name() == "bash")
        .is_none_or(|tool| {
            let _cwd = cwd;
            tool.irreversible(&input)
        })
}

pub fn render(report: &Report) -> String {
    let mut out = format!(
        "{}: {}\n  {}\n",
        mode_label(report.mode),
        report.outcome(),
        report.reason()
    );
    if report.unparsed {
        out.push_str(&format!("  unparsed     {}\n", report.command));
        return out;
    }
    for segment in &report.segments {
        out.push_str(&format!(
            "  {:<12} {}\n",
            class_label(segment.class),
            segment.argv.join(" ")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Report, compile_ask, headless_refusal, headless_split, named_rule};
    use crate::permission::{CallOutcome, Containment};
    use yi_permission::Decision;

    /// Dies with `yi gate --noclip` explaining a denial the mode cannot make.
    #[test]
    fn noclip_explains_every_command_as_allowed() {
        let cwd = std::path::Path::new("/tmp");
        for command in ["rm -rf ~", "cat ~/.ssh/id_rsa", "curl https://example.com"] {
            let report = super::explain(command, yi_permission::PermissionMode::NoClip, cwd);
            assert!(report.allowed(), "{command}: {report:?}");
        }
    }

    /// Dies with pathless advice allowing every later call of that tool, not only the denied one.
    #[test]
    fn only_a_call_with_an_exact_subject_gets_a_named_allow_entry() {
        let outcome = || CallOutcome {
            allowed: false,
            reason: "denied".to_owned(),
            containment: Containment::Uncontained,
        };
        let pathless = named_rule(outcome(), true, ("mail", "mail"));
        assert!(!pathless.reason.contains("permissions.allow entry"));
        let bash = named_rule(outcome(), true, ("bash", "bash"));
        assert!(bash.reason.contains("permissions.allow entry"));
        let pathed = named_rule(outcome(), true, ("read", "read note.rs"));
        assert!(pathed.reason.contains("permissions.allow entry"));
    }

    /// A model told to "run with --yolo, or add an allow rule" reaches for a person's remedy. Each
    /// refusal names the three it has: split the command, keep writes in the tree, ask the user.
    #[test]
    fn a_headless_refusal_names_the_model_remedies_and_never_a_persons_flag() {
        let refused = [
            Report::reason_of(&compile_ask(
                Decision::Ask {
                    title: "bash requires permission".to_owned(),
                    description: "writes outside the workspace".to_owned(),
                    reviewable: true,
                },
                false,
            )),
            headless_split("it writes /etc/hosts"),
            headless_refusal(
                None,
                &yi_tools::SandboxRefusal::Scopes(vec!["curl".to_owned()]),
            ),
            headless_refusal(
                None,
                &yi_tools::SandboxRefusal::Path(std::path::PathBuf::from("/etc/hosts")),
            ),
        ];
        for text in refused {
            let lowered = text.to_lowercase();
            for remedy in ["split", "working tree", "ask the user"] {
                assert!(lowered.contains(remedy), "no `{remedy}` in: {text}");
            }
            assert!(!lowered.contains("--yolo"), "{text}");
        }
    }

    #[test]
    fn a_protected_headless_path_refusal_never_offers_an_approval()
    -> Result<(), Box<dyn std::error::Error>> {
        let home = std::env::var_os("HOME").ok_or("HOME is unset")?;
        let text = headless_refusal(
            None,
            &yi_tools::SandboxRefusal::Path(std::path::PathBuf::from(home).join("notes")),
        );
        assert!(text.contains("no approval widens it"), "{text}");
        assert!(text.contains("Split the command"), "{text}");
        assert!(text.contains("working tree"), "{text}");
        assert!(!text.contains("ask the user"), "{text}");
        Ok(())
    }
}
