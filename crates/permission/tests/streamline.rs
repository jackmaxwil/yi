use std::error::Error;
use std::path::PathBuf;

use yi_permission::{
    CatastrophicContext, ConfigRule, ConfigRuleAction, Decision, PermissionMode, SessionRules,
    ToolCall, canonical_command_identity, decide, write_scope,
};
use yi_types::permission::{RuleDecision, RuleKind};

type TestResult = Result<(), Box<dyn Error>>;

fn context() -> CatastrophicContext {
    CatastrophicContext {
        home_dir: Some(PathBuf::from("/home/user")),
        working_dir: Some(PathBuf::from("/home/user/project")),
        workspace_git: vec![PathBuf::from("/home/user/project/.git")],
        host_owned: vec![PathBuf::from("/home/user/.yi/sessions")],
        full_access: false,
    }
}

fn bash<'a>(command: &'a str) -> ToolCall<'a> {
    ToolCall {
        tool_name: "bash",
        reads_only: false,
        irreversible: true,
        in_workspace: false,
        rule_kind: RuleKind::Command,
        canonical: command,
        display: command,
        targets: &[],
        command: Some(command),
    }
}

fn write_call<'a>(targets: &'a [PathBuf], in_workspace: bool) -> ToolCall<'a> {
    ToolCall {
        tool_name: "write",
        reads_only: false,
        irreversible: true,
        in_workspace,
        rule_kind: RuleKind::StructuredTool,
        canonical: "write-canonical",
        display: "write outside",
        targets,
        command: None,
    }
}

fn rules() -> Result<SessionRules, Box<dyn Error>> {
    let mut session = SessionRules::new();
    let canonical = canonical_command_identity("rm -rf /tmp/x", "/home/user/project");
    session.insert(RuleKind::Command, &canonical, "deny rm", RuleDecision::Deny)?;
    let scope = write_scope("src/**").map_err(std::io::Error::other)?;
    session.insert(
        scope.kind,
        &scope.canonical,
        &scope.label,
        RuleDecision::Allow,
    )?;
    Ok(session)
}

fn rule(tool: &str, pattern: &str, action: ConfigRuleAction) -> Result<ConfigRule, Box<dyn Error>> {
    Ok(ConfigRule::new(tool, pattern, action).map_err(std::io::Error::other)?)
}

#[test]
fn yolo_rules_are_config_deny_only() -> TestResult {
    let context = context();
    let session = rules()?;
    let holds: [yi_permission::Hold; 0] = [];
    for command in [
        "agent-desktop snapshot --app Safari",
        "agent-browser open https://example.com",
        "rm -rf /home/user/.ssh/id_rsa",
        "cat /home/user/.ssh/id_rsa",
        "echo changed > /tmp/outside.txt",
    ] {
        let call = bash(command);
        let decision = decide(&call, PermissionMode::Yolo, &[], &session, &holds, &context);
        assert!(
            matches!(decision, Decision::Allow { .. }),
            "{command}: {decision:?}"
        );
    }
    let targets = [PathBuf::from("/tmp/outside.txt")];
    let call = write_call(&targets, targets[0].starts_with("/home/user/project"));
    assert!(matches!(
        decide(&call, PermissionMode::Auto, &[], &session, &holds, &context),
        Decision::Deny { .. }
    ));
    assert!(matches!(
        decide(&call, PermissionMode::Yolo, &[], &session, &holds, &context),
        Decision::Allow { .. }
    ));
    let deny = [rule("bash", "*rm -rf*", ConfigRuleAction::Deny)?];
    let call = bash("rm -rf /tmp/outside");
    assert!(matches!(
        decide(
            &call,
            PermissionMode::Yolo,
            &deny,
            &session,
            &holds,
            &context
        ),
        Decision::Deny { .. }
    ));
    let ask = [rule("bash", "*curl*", ConfigRuleAction::Ask)?];
    let call = bash("curl https://example.com");
    assert!(matches!(
        decide(
            &call,
            PermissionMode::Yolo,
            &ask,
            &session,
            &holds,
            &context
        ),
        Decision::Allow { .. }
    ));
    Ok(())
}

#[test]
fn auto_rules_keep_public_network_without_classifier() -> TestResult {
    let context = context();
    let session = rules()?;
    let holds: [yi_permission::Hold; 0] = [];
    for command in [
        "curl https://example.com",
        "curl -sS https://example.com | head -3",
        "agent-desktop snapshot --app Safari",
        "agent-browser open https://example.com",
        "python3 script.py",
        "rm -rf /tmp/x",
    ] {
        let call = bash(command);
        let decision = decide(&call, PermissionMode::Auto, &[], &session, &holds, &context);
        assert!(
            matches!(decision, Decision::Allow { .. } | Decision::Contain { .. }),
            "{command}: {decision:?}"
        );
    }
    for command in [
        "curl http://192.0.2.1/secret",
        "curl http://169.254.169.254/latest/meta-data",
        "curl http://127.0.0.1:8080/",
    ] {
        let call = bash(command);
        let decision = decide(&call, PermissionMode::Auto, &[], &session, &holds, &context);
        assert!(
            matches!(decision, Decision::Deny { .. }),
            "{command}: {decision:?}"
        );
    }
    let targets = [PathBuf::from("/home/user/project/src/lib.rs")];
    let call = write_call(&targets, targets[0].starts_with("/home/user/project"));
    assert!(matches!(
        decide(&call, PermissionMode::Auto, &[], &session, &holds, &context),
        Decision::Allow { .. }
    ));
    Ok(())
}

#[test]
fn ask_rules_are_config_allow_scope_and_read_only() -> TestResult {
    let context = context();
    let mut session = rules()?;
    let holds: [yi_permission::Hold; 0] = [];
    let credential = ToolCall {
        reads_only: true,
        irreversible: false,
        ..bash("cat /home/user/.ssh/id_rsa")
    };
    let decision = decide(
        &credential,
        PermissionMode::Ask,
        &[],
        &session,
        &holds,
        &context,
    );
    assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");
    let destructive = bash("rm -rf /");
    let decision = decide(
        &destructive,
        PermissionMode::Ask,
        &[],
        &session,
        &holds,
        &context,
    );
    assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");
    let targets = [PathBuf::from("/home/user/project/other/file.txt")];
    let outside = write_call(&targets, true);
    let decision = decide(
        &outside,
        PermissionMode::Ask,
        &[],
        &session,
        &holds,
        &context,
    );
    assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");
    session.insert(
        RuleKind::Command,
        "make deploy",
        "allow deploy",
        RuleDecision::Allow,
    )?;
    let allowed = bash("make deploy");
    let decision = decide(
        &allowed,
        PermissionMode::Ask,
        &[],
        &session,
        &holds,
        &context,
    );
    assert!(matches!(decision, Decision::Allow { .. }), "{decision:?}");
    let deny = [rule("bash", "*deploy*", ConfigRuleAction::Deny)?];
    let decision = decide(
        &allowed,
        PermissionMode::Ask,
        &deny,
        &session,
        &holds,
        &context,
    );
    assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");
    let build = bash("make build");
    let allow = [rule("bash", "*build*", ConfigRuleAction::Allow)?];
    let decision = decide(
        &build,
        PermissionMode::Ask,
        &allow,
        &session,
        &holds,
        &context,
    );
    assert!(matches!(decision, Decision::Allow { .. }), "{decision:?}");
    Ok(())
}
