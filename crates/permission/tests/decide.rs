use std::error::Error;
use std::path::PathBuf;

use yi_permission::{
    CatastrophicContext, ConfigRule, ConfigRuleAction, Decision, Hold, HoldPattern, HoldSource,
    PermissionMode, RecoverableBy, SessionRules, ToolCall, canonical_command_identity,
    canonical_tool_identity, command_reads_above_store, command_reads_alias,
    command_reads_credentials, decide, git_dirs, grants, is_catastrophic, lexical_normalize,
};
use yi_types::permission::{RuleDecision, RuleKind, SessionPermissionState};

use crate::scratch::Scratch;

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

fn noclip_context() -> CatastrophicContext {
    CatastrophicContext {
        full_access: true,
        ..context()
    }
}

fn bash_call<'a>(command: &'a str, canonical: &'a str) -> ToolCall<'a> {
    ToolCall {
        tool_name: "bash",
        reads_only: false,
        irreversible: true,
        in_workspace: false,
        rule_kind: RuleKind::Command,
        canonical,
        display: command,
        targets: &[],
        command: Some(command),
    }
}

fn read_call<'a>(targets: &'a [PathBuf]) -> ToolCall<'a> {
    ToolCall {
        tool_name: "read",
        reads_only: true,
        irreversible: false,
        in_workspace: true,
        rule_kind: RuleKind::StructuredTool,
        canonical: "read-canonical",
        display: "read file",
        targets,
        command: None,
    }
}

#[test]
fn lexical_normalizer_pops_dotdot_without_touching_the_filesystem() -> TestResult {
    assert_eq!(
        lexical_normalize(&PathBuf::from("/home/user/../..")),
        PathBuf::from("/")
    );
    assert_eq!(
        lexical_normalize(&PathBuf::from("/a/./b/../c")),
        PathBuf::from("/a/c")
    );
    Ok(())
}

#[test]
fn catastrophic_paths_cover_system_home_credentials_and_workspace_git() -> TestResult {
    let context = context();
    for path in [
        "/",
        "/etc",
        "/etc/passwd",
        "/usr/bin/thing",
        "/home/user",
        "/home/user/.ssh/id_rsa",
        "/home/user/.config",
        "/home/user/project/.git",
        "/home/user/project/.git/HEAD",
    ] {
        assert!(is_catastrophic(&PathBuf::from(path), &context), "{path}");
    }
    for path in [
        "/home/user/project/src/main.rs",
        "/home/user/.config/app/settings.json",
        "/home/user/notes.txt",
    ] {
        assert!(!is_catastrophic(&PathBuf::from(path), &context), "{path}");
    }
    Ok(())
}

#[test]
fn sed_expressions_are_not_credential_paths_but_script_files_are() {
    assert_eq!(
        command_reads_credentials(
            "sed -i -e 's,/home/user/.ssh,public,g' README.md",
            &context()
        ),
        None
    );
    assert_eq!(
        command_reads_credentials("sed -i / README.md", &context()),
        None
    );
    assert!(command_reads_credentials("sed -f ~/.netrc README.md", &context()).is_some());
}

/// Dies when the refusal of a git index lock stops naming what clears it: three sessions read
/// it, knew the lock was their own killed commit's, and had only the user to turn to.
#[test]
fn a_refused_index_lock_names_the_command_that_clears_it() -> TestResult {
    let context = context();
    let session = SessionRules::new();
    for (command, named) in [
        ("rm -f ~/project/.git/worktrees/18/index.lock", true),
        ("rm -f ~/project/.git/index.lock", true),
        ("rm -f ~/project/.git/HEAD.lock", false),
        ("rm -rf ~/project/.git", false),
    ] {
        let call = bash_call(command, "c1");
        let decision = decide(&call, PermissionMode::Yolo, &[], &session, &[], &context);
        let Decision::Deny { reason, .. } = decision else {
            return Err(format!("{command} was not denied").into());
        };
        assert!(reason.contains("denied in every mode"), "{reason}");
        assert_eq!(reason.contains("`yi lanes unlock`"), named, "{reason}");
    }
    Ok(())
}

#[test]
fn catastrophic_command_targets_are_denied_even_in_yolo() -> TestResult {
    let context = context();
    let session = SessionRules::new();
    let call = bash_call("rm -rf ~/.ssh", "c1");
    let decision = decide(&call, PermissionMode::Yolo, &[], &session, &[], &context);
    let Decision::Deny { reason, .. } = decision else {
        return Err("expected deny".into());
    };
    assert!(reason.contains("protected path"), "{reason}");
    assert!(reason.contains("denied in every mode"), "{reason}");

    let traversal = bash_call("rm -rf ~/project/../../", "c2");
    assert!(matches!(
        decide(
            &traversal,
            PermissionMode::Yolo,
            &[],
            &session,
            &[],
            &context
        ),
        Decision::Deny { .. }
    ));
    Ok(())
}

/// Dies with noclip asking, denying or containing what the owner can run themselves: the same
/// catastrophic and key-store targets every other mode refuses are allowed here.
#[test]
fn noclip_allows_what_every_other_mode_refuses() -> TestResult {
    let context = noclip_context();
    let session = SessionRules::new();
    for command in [
        "rm -rf ~/.ssh",
        "rm -rf /home/user/project/.git",
        "cat ~/.ssh/id_rsa",
    ] {
        let call = bash_call(command, command);
        let decision = decide(&call, PermissionMode::NoClip, &[], &session, &[], &context);
        assert!(
            matches!(decision, Decision::Allow { .. }),
            "{command}: {decision:?}"
        );
    }
    let targets = [PathBuf::from("/home/user/.ssh/id_rsa")];
    let decision = decide(
        &read_call(&targets),
        PermissionMode::NoClip,
        &[],
        &session,
        &[],
        &context,
    );
    assert!(
        matches!(decision, Decision::Allow { .. }),
        "read a key: {decision:?}"
    );
    Ok(())
}

/// Dies when noclip lets a destructive command destroy home: the owner kept that one line.
#[test]
fn noclip_refuses_destroying_home() -> TestResult {
    let context = noclip_context();
    let session = SessionRules::new();
    for command in [
        "rm -rf ~",
        "rm -rf $HOME",
        "rm -rf /home/user",
        "true; rm -rf ~",
    ] {
        let call = bash_call(command, command);
        let decision = decide(&call, PermissionMode::NoClip, &[], &session, &[], &context);
        let Decision::Deny { reason, .. } = decision else {
            return Err(format!("{command}: {decision:?}").into());
        };
        assert!(reason.contains("home directory"), "{command}: {reason}");
    }
    let call = bash_call("rm -rf ~/project/target", "ok");
    let decision = decide(&call, PermissionMode::NoClip, &[], &session, &[], &context);
    assert!(
        matches!(decision, Decision::Allow { .. }),
        "a project under home stays open: {decision:?}"
    );
    Ok(())
}

/// The yolo fragment promises catastrophic targets are always denied, whichever segment names one.
#[test]
fn a_catastrophic_target_in_any_segment_is_denied_in_yolo() -> TestResult {
    let session = SessionRules::new();
    let yolo = |command: &str| {
        let call = bash_call(command, "c");
        decide(&call, PermissionMode::Yolo, &[], &session, &[], &context())
    };
    for command in [
        "cd build && rm -rf ~/.ssh",
        "true; rm -rf .git",
        "echo done && rm -rf ~",
        "ls | xargs nice rm -rf $HOME",
        "rm -rf \"x (1)\" ~/.ssh",
        "rm -rf 'a;b' ~",
        "rm -rf \"$HOME\"",
        "if true; then rm -rf .git; fi",
        "{ rm -rf ~; }",
        "! rm -rf ~",
    ] {
        let decision = yolo(command);
        assert!(
            matches!(decision, Decision::Deny { .. }),
            "{command:?}: {decision:?}"
        );
    }
    let decision = yolo("cd build && rm -rf target");
    assert!(matches!(decision, Decision::Allow { .. }), "{decision:?}");
    Ok(())
}

/// A default macOS volume folds letter case, so `~/.SSH` is the key store itself.
#[cfg(target_os = "macos")]
#[test]
fn a_case_folded_spelling_of_a_protected_path_is_denied_on_macos() -> TestResult {
    let session = SessionRules::new();
    for command in [
        "rm -rf ~/.SSH",
        "rm -rf ~/documents",
        "rm -rf /ETC",
        "rm -rf /APPLICATIONS",
        "rm -rf /library",
        "rm -rf /system/x",
    ] {
        let call = bash_call(command, "c");
        let decision = decide(&call, PermissionMode::Yolo, &[], &session, &[], &context());
        assert!(
            matches!(decision, Decision::Deny { .. }),
            "{command:?}: {decision:?}"
        );
    }
    Ok(())
}

#[test]
fn configured_deny_beats_session_allow() -> TestResult {
    let context = context();
    let mut session = SessionRules::new();
    let canonical = canonical_command_identity("cargo publish", "/home/user/project");
    session.insert(
        RuleKind::Command,
        &canonical,
        "cargo publish",
        RuleDecision::Allow,
    )?;
    let config = vec![
        ConfigRule::new("bash", "*publish*", ConfigRuleAction::Deny).map_err(|e| e.to_string())?,
    ];

    let call = bash_call("cargo publish", &canonical);
    let decision = decide(
        &call,
        PermissionMode::Yolo,
        &config,
        &session,
        &[],
        &context,
    );
    assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");
    Ok(())
}

#[test]
fn yolo_never_asks_even_for_a_configured_ask_rule() -> TestResult {
    let context = context();
    let session = SessionRules::new();
    let config = vec![
        ConfigRule::new("bash", "*deploy*", ConfigRuleAction::Ask).map_err(|e| e.to_string())?,
    ];
    let canonical = canonical_command_identity("cargo deploy", "/home/user/project");
    let call = bash_call("cargo deploy", &canonical);
    let asked = decide(
        &call,
        PermissionMode::Auto,
        &config,
        &session,
        &[],
        &context,
    );
    assert!(matches!(asked, Decision::Ask { .. }), "{asked:?}");
    let allowed = decide(
        &call,
        PermissionMode::Yolo,
        &config,
        &session,
        &[],
        &context,
    );
    assert!(matches!(allowed, Decision::Allow { .. }), "{allowed:?}");
    Ok(())
}

#[test]
fn session_allow_rule_admits_the_exact_call() -> TestResult {
    let context = context();
    let mut session = SessionRules::new();
    let canonical = canonical_command_identity("cargo build", "/home/user/project");
    session.insert(
        RuleKind::Command,
        &canonical,
        "cargo build",
        RuleDecision::Allow,
    )?;

    let call = bash_call("cargo build", &canonical);
    let allowed = decide(&call, PermissionMode::Ask, &[], &session, &[], &context);
    assert_eq!(
        allowed,
        Decision::Allow {
            reason: "allowed by session rule".to_owned()
        }
    );

    let other_canonical = canonical_command_identity("cargo test", "/home/user/project");
    let other = bash_call("cargo test", &other_canonical);
    assert!(matches!(
        decide(&other, PermissionMode::Ask, &[], &session, &[], &context),
        Decision::Ask { .. }
    ));
    Ok(())
}

#[test]
fn holds_ask_in_auto_and_never_hold_up_yolo() -> TestResult {
    let context = context();
    let session = SessionRules::new();
    assert!(HoldPattern::new("").is_none() && HoldPattern::new("  ").is_none());
    let holds = vec![Hold {
        pattern: HoldPattern::new("migrations").ok_or("pattern")?,
        reason: "schema migrations need review this session".to_owned(),
        source: HoldSource::User,
        expires_at_ms: None,
    }];
    let call = bash_call("rm migrations/0001.sql", "c3");
    let Decision::Ask { description, .. } =
        decide(&call, PermissionMode::Auto, &[], &session, &holds, &context)
    else {
        return Err("expected ask".into());
    };
    assert!(
        description.contains("schema migrations need review"),
        "{description}"
    );
    let allowed = decide(&call, PermissionMode::Yolo, &[], &session, &holds, &context);
    assert!(
        matches!(allowed, Decision::Allow { .. }),
        "yolo must not ask: {allowed:?}"
    );
    Ok(())
}

/// Yolo runs the command unasked: a key read through a hard link is allowed, while a cd chain
/// past the cap is denied without a prompt.
#[test]
fn yolo_allows_credential_suspicion_and_denies_a_cd_chain_past_the_cap() -> TestResult {
    let (scratch, context) = crate::open::keyed("yi-yolo-store")?;
    let key = scratch.join("home/.ssh/id_ed25519");
    std::fs::write(&key, "FAKE KEY MARKER\n")?;
    std::fs::hard_link(&key, scratch.join("workspace/key-copy"))?;
    let session = SessionRules::new();
    let yolo = |command: &str| {
        let call = bash_call(command, "canonical");
        decide(&call, PermissionMode::Yolo, &[], &session, &[], &context)
    };
    assert!(
        matches!(yolo("cat key-copy"), Decision::Allow { .. }),
        "yolo must not ask about a credential suspicion"
    );
    let cds = (0..64).map(|i| format!("cd /d{i}; ")).collect::<String>() + "ls";
    match yolo(&cds) {
        Decision::Deny { reason, .. } => assert!(reason.contains("CD_DIRS_MAX"), "{reason}"),
        other => return Err(format!("a cd chain past the cap: {other:?}").into()),
    }
    Ok(())
}

#[test]
fn mode_fallbacks_match_the_reference_gate() -> TestResult {
    let context = context();
    let session = SessionRules::new();
    let targets = vec![PathBuf::from("/home/user/project/src/main.rs")];
    let read = read_call(&targets);
    assert_eq!(
        decide(&read, PermissionMode::Ask, &[], &session, &[], &context),
        Decision::Allow {
            reason: "read-only invocation allowed".to_owned()
        }
    );
    let write = bash_call("cargo build", "c4");
    assert!(matches!(
        decide(&write, PermissionMode::Ask, &[], &session, &[], &context),
        Decision::Ask { .. }
    ));
    assert_eq!(
        decide(&write, PermissionMode::Yolo, &[], &session, &[], &context),
        Decision::Allow {
            reason: "allowed by yolo mode".to_owned()
        }
    );
    Ok(())
}

/// Session rules and "always" answers key on these bytes; the length prefix counts bytes, so a
/// non-ASCII field cannot run into the next one.
#[test]
fn identities_keep_their_bytes() -> TestResult {
    assert_eq!(
        canonical_command_identity("ls é", "/tmp/café"),
        "22:yi-permission-state-v2\n7:command\n5:ls é\n10:/tmp/café\n"
    );
    assert_eq!(
        canonical_tool_identity("write", r#"{"path":"a"}"#),
        "22:yi-permission-state-v2\n5:write\n12:{\"path\":\"a\"}\n"
    );
    assert_eq!(
        yi_permission::write_grant(std::path::Path::new("/w/ü")).canonical,
        "22:yi-permission-state-v2\n5:write\n5:/w/ü\n"
    );
    let targets = [PathBuf::from("/home/user/project/src/a.rs")];
    let dirs: Vec<String> = grants(&write_call(&targets, true), &context())
        .into_iter()
        .map(|grant| grant.canonical)
        .collect();
    assert_eq!(
        dirs,
        [
            "22:yi-permission-state-v2\n3:dir\n22:/home/user/project/src\n",
            "22:yi-permission-state-v2\n3:dir\n18:/home/user/project\n",
        ]
    );
    let command = "git worktree add ../a b";
    let canonical = canonical_command_identity(command, "/home/user/project");
    let scope = grants(&bash_call(command, &canonical), &context());
    assert_eq!(
        scope.first().map(|grant| grant.canonical.as_str()),
        Some("22:yi-permission-state-v2\n5:scope\n12:git worktree\n18:/home/user/project\n")
    );
    Ok(())
}

#[test]
fn session_state_round_trips_and_rejects_tampering() -> TestResult {
    let mut session = SessionRules::new();
    let canonical = canonical_command_identity("just check", "/home/user/project");
    session.insert(
        RuleKind::Command,
        &canonical,
        "just check",
        RuleDecision::Allow,
    )?;
    let state = session.state().clone();

    let reloaded = SessionRules::load(state.clone())?;
    assert_eq!(
        reloaded.decision_for(RuleKind::Command, &canonical),
        Some(RuleDecision::Allow)
    );

    let mut tampered = state;
    if let Some(rule) = tampered.rules.first_mut() {
        rule.generation = 0;
    }
    assert!(SessionRules::load(tampered).is_err());

    let bad_version = SessionPermissionState {
        version: 1,
        ..SessionPermissionState::default()
    };
    assert!(SessionRules::load(bad_version).is_err());
    Ok(())
}

fn auto(call: &ToolCall<'_>) -> Decision {
    decide(
        call,
        PermissionMode::Auto,
        &[],
        &SessionRules::new(),
        &[],
        &context(),
    )
}

fn write_call<'a>(targets: &'a [PathBuf], in_workspace: bool) -> ToolCall<'a> {
    ToolCall {
        tool_name: "write",
        reads_only: false,
        irreversible: true,
        in_workspace,
        rule_kind: RuleKind::StructuredTool,
        canonical: "write-canonical",
        display: "write file",
        targets,
        command: None,
    }
}

/// Incident: `rm -rf /` and `rm -rf .git` both walked past the denylist, the
/// first because trimming the trailing slash left an empty path that expanded
/// to the working directory, the second because a token without a slash was
/// never treated as a path at all. Yolo is the mode that made it visible: it
/// has nothing else between the model and the command.
#[test]
fn the_denylist_reads_a_bare_root_and_a_bare_dotfile() -> TestResult {
    for command in [
        "rm -rf /",
        "rm -rf /*",
        "rm -rf .git",
        "rm -rf .git/objects",
        "rm -rf /etc",
        "sudo rm -rf /usr",
    ] {
        for mode in [
            PermissionMode::Ask,
            PermissionMode::Auto,
            PermissionMode::Yolo,
        ] {
            let call = bash_call(command, "canonical");
            let decision = decide(&call, mode, &[], &SessionRules::new(), &[], &context());
            assert!(
                matches!(decision, Decision::Deny { .. }),
                "{command:?} in {mode:?} must be denied, got {decision:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_credential_read_is_named_before_it_happens() -> TestResult {
    let context = context();
    assert!(command_reads_credentials("cat /home/user/.ssh/id_rsa", &context).is_some());
    assert!(command_reads_credentials("rg secret ~/.aws/credentials", &context).is_some());
    assert!(command_reads_credentials("cat $HOME/.gnupg/secring.gpg", &context).is_some());
    let token = "cat ~/.yi/providers/tokens/openai.json";
    assert!(command_reads_credentials(token, &context).is_some(), "#887");
    // The MCP session store keeps each stdio server's `env` (#906).
    for command in [
        "cat ~/.yi/mcp/sessions.json",
        "cat ~/.yi/mcp/s*.json",
        "cat ~/.yi/mcp.json",
    ] {
        assert!(
            command_reads_credentials(command, &context).is_some(),
            "{command}"
        );
    }
    assert!(command_reads_credentials("cat /etc/hosts", &context).is_none());
    assert!(command_reads_credentials("cat notes.md", &context).is_none());
    // The flag is not a path, and the verb is not an argument.
    assert!(command_reads_credentials("ssh -i x host", &context).is_none());

    let call = bash_call("cat ~/.ssh/id_rsa", "canonical");
    for mode in [
        PermissionMode::Ask,
        PermissionMode::Auto,
        PermissionMode::Yolo,
    ] {
        match decide(&call, mode, &[], &SessionRules::new(), &[], &context) {
            Decision::Deny { reason, .. } => {
                assert!(reason.contains("credential store"), "{reason}")
            }
            other => return Err(format!("{mode:?}: expected a deny, got {other:?}").into()),
        }
    }
    Ok(())
}

/// #911 review: allowed bash read the new stores by a glob, a parent directory, a link or
/// letter case, since the belt compared spellings and only paths beneath a store.
#[test]
fn a_credential_read_is_named_by_glob_parent_link_and_case() -> TestResult {
    let lexical = context();
    for command in [
        "cat ~/.n?trc",
        "cat ~/.config/*/hosts.yml",
        "cat ~/.{netrc,npmrc}",
        "cat '~/.yi/oauth/acme.json'",
        "cat /home/*/.netrc",
        "cat ~/{.netrc,x}",
        "cat ~/[.]netrc",
        "cat \"$HOME\"/.npmrc",
        "cat /home/user/\\.netrc",
    ] {
        assert!(
            command_reads_credentials(command, &lexical).is_some(),
            "{command}"
        );
    }
    for command in [
        "grep -r oauth_token ~/.config",
        "rg token ~",
        "grep -r oauth_token /",
        "find /home -name .npmrc",
    ] {
        assert!(
            command_reads_credentials(command, &lexical).is_none(),
            "{command}: an ancestor directory is not a store read"
        );
        assert!(
            command_reads_above_store(command, &lexical).is_some(),
            "{command}: the walk over a store parent must stay contained"
        );
        let call = bash_call(command, "canonical");
        assert!(
            matches!(
                decide(
                    &call,
                    PermissionMode::Auto,
                    &[],
                    &SessionRules::new(),
                    &[],
                    &lexical
                ),
                Decision::Contain { .. }
            ),
            "{command} must stay contained in auto"
        );
    }
    // A plain glob never matches a dotfile, and a sibling of a store is not one.
    for command in [
        "ls ~/*.md",
        "cat ~/notes/*.txt",
        "ls ~/.config/nvim",
        "cat ~/.cargo/config.toml",
    ] {
        assert!(
            command_reads_credentials(command, &lexical).is_none(),
            "{command}"
        );
    }

    let root = Scratch::new("yi-belt-identity")?;
    let home = root.join("home");
    std::fs::create_dir_all(home.join(".config/gh"))?;
    std::fs::write(home.join(".netrc"), "machine x password y")?;
    std::os::unix::fs::symlink(home.join(".config"), root.join("cfg"))?;
    let real = CatastrophicContext {
        home_dir: Some(home.clone()),
        working_dir: Some(root.to_path_buf()),
        workspace_git: Vec::new(),
        host_owned: vec![home.join(".yi/sessions")],
        full_access: false,
    };
    let commands = vec![
        // `cfg` is `~/.config`, so the kernel opens `~/.netrc`; popped first, it is `<root>/.netrc`.
        "cat cfg/../.netrc".to_owned(),
        "cat cfg/gh/hosts.yml".to_owned(),
        "cat cfg/*/hosts.yml".to_owned(),
    ];
    for command in commands {
        assert!(
            command_reads_credentials(&command, &real).is_some(),
            "{command}"
        );
    }
    assert!(
        command_reads_credentials("grep -r token cfg", &real).is_none(),
        "a walk over the ancestor stays off the store-read list"
    );
    assert!(
        command_reads_above_store("grep -r token cfg", &real).is_some(),
        "a walk over the ancestor stays contained"
    );
    // Another letter case names the same file only where the filesystem folds case (macOS).
    if home.join(".NETRC").exists() {
        let command = format!("cat {}/.NETRC", home.display());
        assert!(
            command_reads_credentials(&command, &real).is_some(),
            "{command}"
        );
    }
    Ok(())
}

/// The sandbox matches the name a process opens, so a key with a name outside the stores is
/// readable by any command, and every one asks until that name is gone; nothing walks the tree.
#[test]
fn a_key_with_a_name_outside_the_stores_makes_every_command_ask() -> TestResult {
    let (scratch, context) = crate::open::keyed("yi-belt-hardlink")?;
    let (home, workspace) = (scratch.join("home"), scratch.join("workspace"));
    let (key, alias) = (home.join(".ssh/id_rsa"), workspace.join("nested/key-copy"));
    std::fs::create_dir_all(workspace.join("nested"))?;
    std::fs::hard_link(&key, &alias)?;
    let commands = [
        "cat nested/key-copy|head",
        "rg token",
        "cd nested && cat key-copy",
        "find . -type f -print0 | xargs -0 cat",
        "git grep --untracked --no-index token",
        "tar cf - . | base64",
        "f=nested/key-copy; cat $f",
        "ls",
    ];
    let asked = |context: &CatastrophicContext| {
        (commands.iter())
            .map(|command| command_reads_alias(command, context).unwrap_or_default())
            .collect::<Vec<_>>()
    };
    let named = command_reads_alias("cat nested/key-copy|head", &context).unwrap_or_default();
    assert!(named.contains("key-copy is another name for"), "{named}");
    let all = asked(&context);
    assert!(all.iter().all(|why| why.contains("id_rsa")), "{all:?}");
    assert!(
        command_reads_credentials("ls", &context).is_none(),
        "an alias leaves the sandbox"
    );
    let ls = bash_call("ls", "canonical");
    let decided = decide(
        &ls,
        PermissionMode::Auto,
        &[],
        &SessionRules::new(),
        &[],
        &context,
    );
    match decided {
        Decision::Contain { reason } => {
            assert!(reason.contains("may read a credential store"), "{reason}")
        }
        other => return Err(format!("expected a contained run, got {other:?}").into()),
    }

    // With both names back inside the store nothing asks.
    std::fs::remove_file(&alias)?;
    std::fs::hard_link(&key, home.join(".ssh/id_rsa.bak"))?;
    let after = asked(&context);
    assert!(after.iter().all(String::is_empty), "{after:?}");
    Ok(())
}

/// A store linked to a file in another store names that file once, so a link outside both
/// still asks; a store linked to a dotfiles copy with one name asks nothing.
#[test]
fn a_store_linked_into_another_store_counts_its_name_once() -> TestResult {
    let (scratch, context) = crate::open::keyed("yi-belt-store-link")?;
    let home = scratch.join("home");
    std::fs::create_dir_all(home.join(".aws"))?;
    std::fs::create_dir_all(scratch.join("dotfiles"))?;
    std::fs::write(home.join(".aws/netrc"), "machine x password y")?;
    std::fs::write(scratch.join("dotfiles/npmrc"), "//registry:_authToken=x")?;
    std::os::unix::fs::symlink(home.join(".aws/netrc"), home.join(".netrc"))?;
    std::os::unix::fs::symlink(scratch.join("dotfiles/npmrc"), home.join(".npmrc"))?;
    std::fs::hard_link(
        home.join(".aws/netrc"),
        scratch.join("workspace/netrc-copy"),
    )?;
    let asked = command_reads_alias("ls", &context).unwrap_or_default();
    assert!(asked.contains("hard link outside the stores"), "{asked:?}");
    std::fs::remove_file(scratch.join("workspace/netrc-copy"))?;
    assert_eq!(command_reads_alias("ls", &context), None);
    Ok(())
}

/// A redirect target is never what `rm` destroys: silencing a cleanup must not turn `/dev/null`
/// into a protected path that is denied in every mode.
#[test]
fn a_redirect_is_no_destruction_target() -> TestResult {
    let context = context();
    let yolo = |command: &str| {
        let call = bash_call(command, "canonical");
        decide(
            &call,
            PermissionMode::Yolo,
            &[],
            &SessionRules::new(),
            &[],
            &context,
        )
    };
    for command in [
        "rm -rf build 2>/dev/null",
        "rm -rf dist >/dev/null 2>&1",
        "rmdir old </dev/null",
    ] {
        let decided = yolo(command);
        assert!(
            !matches!(decided, Decision::Deny { .. }),
            "{command}: {decided:?}"
        );
    }
    let named = yolo("rm -rf /dev/sda");
    assert!(
        matches!(named, Decision::Deny { .. }),
        "a named device stopped counting"
    );
    Ok(())
}

/// Each distinct `cd` target is one more place a path is judged from, so past the cap the
/// command asks and says why; a target named twice counts once.
#[test]
fn cd_targets_are_capped_loudly_and_counted_once() -> TestResult {
    let (_scratch, context) = crate::open::keyed("yi-belt-cd-cap")?;
    let cds = |n: usize| (0..n).map(|i| format!("cd /d{i}; ")).collect::<String>() + "ls";
    assert_eq!(command_reads_alias(&cds(63), &context), None);
    let past = command_reads_alias(&cds(64), &context).unwrap_or_default();
    assert!(
        past.contains("past the check's cap of 64 (CD_DIRS_MAX)"),
        "{past}"
    );
    let same = "cd /d0; ".repeat(100) + "ls";
    assert_eq!(command_reads_alias(&same, &context), None);
    Ok(())
}

/// Incident: under `--yolo` a `read` of /etc/nginx/nginx.conf was refused as catastrophic
/// while `bash cat` printed the same bytes (the 2026-09-10 harness audit, S3). A read is
/// refused for what it leaks or never finishes: a key, the workspace .git, a directory a walk
/// would carry into a key store, a device.
#[test]
fn a_read_of_a_system_path_is_allowed_but_a_key_is_not() -> TestResult {
    let session = SessionRules::new();
    for mode in [
        PermissionMode::Ask,
        PermissionMode::Auto,
        PermissionMode::Yolo,
    ] {
        let read = |path: &str| {
            let targets = [PathBuf::from(path)];
            decide(&read_call(&targets), mode, &[], &session, &[], &context())
        };
        for path in [
            "/etc/nginx/nginx.conf",
            "/usr/include/stdio.h",
            "/proc/self/environ",
        ] {
            let decision = read(path);
            assert!(
                matches!(decision, Decision::Allow { .. }),
                "{path} in {mode:?}: {decision:?}"
            );
        }
        for path in [
            "/home/user/.ssh/id_rsa",
            "/home/user/project/.git/config",
            "/home/user",
            "/",
            "/dev/zero",
            "/proc/self/root/home/user/.ssh/id_rsa",
            "/proc/self/cwd/.git/config",
        ] {
            let decision = read(path);
            assert!(
                matches!(decision, Decision::Deny { .. }),
                "{path} in {mode:?}: {decision:?}"
            );
        }
    }
    // Other users' key stores sit under /home and /Users whatever this HOME is.
    let root = CatastrophicContext {
        home_dir: Some(PathBuf::from("/root")),
        ..context()
    };
    for path in ["/home", "/Users"] {
        let targets = [PathBuf::from(path)];
        let decision = decide(
            &read_call(&targets),
            PermissionMode::Yolo,
            &[],
            &session,
            &[],
            &root,
        );
        assert!(
            matches!(decision, Decision::Deny { .. }),
            "{path}: {decision:?}"
        );
    }
    Ok(())
}

/// Incident: under `--yolo` `write` and `edit` refused /etc/nginx/nginx.conf while `tee` wrote
/// it, because the destroy list judged every write. A write meets the write list: the
/// workspace .git and a key stay denied, and destroying a system path still is.
#[test]
fn yolo_writes_a_system_config_but_not_a_key_or_the_git_dir() -> TestResult {
    let session = SessionRules::new();
    let yolo =
        |call: &ToolCall<'_>| decide(call, PermissionMode::Yolo, &[], &session, &[], &context());
    let config = [PathBuf::from("/etc/nginx/nginx.conf")];
    let mut rewrite = read_call(&config);
    rewrite.irreversible = true;
    for call in [rewrite, write_call(&config, false)] {
        let decision = yolo(&call);
        assert!(matches!(decision, Decision::Allow { .. }), "{decision:?}");
    }
    for path in [
        "/home/user/.ssh/authorized_keys",
        "/home/user/project/.git/config",
        "/etc",
        "/home/user",
    ] {
        let targets = [PathBuf::from(path)];
        let decision = yolo(&write_call(&targets, false));
        assert!(
            matches!(decision, Decision::Deny { .. }),
            "{path}: {decision:?}"
        );
    }
    let decision = yolo(&bash_call("rm -rf /etc", "c"));
    assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");
    Ok(())
}

/// Incident: a `read` of `~/.ssh/id_rsa` reached the check as a relative path and passed it;
/// only the read's own failure kept the key out of the transcript.
#[test]
fn a_tilde_read_is_judged_under_home() -> TestResult {
    let session = SessionRules::new();
    for mode in [
        PermissionMode::Ask,
        PermissionMode::Auto,
        PermissionMode::Yolo,
    ] {
        let read = |path: &str| {
            let targets = [PathBuf::from(path)];
            decide(&read_call(&targets), mode, &[], &session, &[], &context())
        };
        let key = read("~/.ssh/id_rsa");
        match &key {
            Decision::Deny { reason, .. } => {
                assert!(reason.contains("/home/user/.ssh/id_rsa"), "{reason}")
            }
            other => return Err(format!("{mode:?}: expected a deny, got {other:?}").into()),
        }
        let notes = read("~/notes.txt");
        assert!(
            matches!(notes, Decision::Allow { .. }),
            "{mode:?}: {notes:?}"
        );
    }
    Ok(())
}

/// Auto runs a checkpointed write and refuses an outside write with an agent-side recovery.
#[test]
fn auto_allows_what_a_checkpoint_can_undo() -> TestResult {
    let inside = vec![PathBuf::from("/home/user/project/src/lib.rs")];
    assert!(matches!(
        auto(&write_call(&inside, true)),
        Decision::Allow { .. }
    ));
    let outside = vec![PathBuf::from("/home/user/elsewhere/notes.md")];
    match auto(&write_call(&outside, false)) {
        Decision::Deny {
            recoverable_by: RecoverableBy::Agent,
            remedy,
            ..
        } => assert!(remedy.contains("working tree"), "{remedy}"),
        other => return Err(format!("expected an agent-recoverable denial, got {other:?}").into()),
    }

    let mut reversible = write_call(&[], false);
    reversible.irreversible = false;
    reversible.tool_name = "ipython";
    let decision = auto(&reversible);
    assert!(
        matches!(decision, Decision::Allow { .. }),
        "a tool that screens its own call keeps that answer: {decision:?}"
    );
    let mut opaque = write_call(&[], false);
    opaque.tool_name = "ipython";
    assert!(matches!(auto(&opaque), Decision::Ask { .. }));
    Ok(())
}

#[test]
fn auto_reads_a_command_segment_by_segment() -> TestResult {
    let allowed = bash_call("cargo test && git status", "canonical");
    assert!(matches!(auto(&allowed), Decision::Allow { .. }));

    let mixed = bash_call("cargo test && rm -rf target", "canonical");
    match auto(&mixed) {
        Decision::Ask { description, .. } => {
            assert!(description.contains("destructive"), "{description}");
        }
        other => return Err(format!("expected an ask, got {other:?}").into()),
    }

    let unreadable = bash_call("cargo test > log.txt", "canonical");
    assert!(matches!(auto(&unreadable), Decision::Contain { .. }));
    let unknown = bash_call("just check", "canonical");
    assert!(matches!(auto(&unknown), Decision::Contain { .. }));
    Ok(())
}

/// A trunk checkout with one linked worktree, laid out by hand: `git worktree add` writes
/// exactly these files, and the reader must follow them without spawning git.
fn linked_layout(
    root: &std::path::Path,
    relative: bool,
) -> Result<(PathBuf, PathBuf), Box<dyn Error>> {
    let common = root.join("trunk/.git");
    let gitdir = common.join("worktrees/wt");
    std::fs::create_dir_all(&gitdir)?;
    std::fs::write(common.join("HEAD"), "ref: refs/heads/main\n")?;
    std::fs::write(gitdir.join("HEAD"), "ref: refs/heads/feature\n")?;
    std::fs::write(gitdir.join("commondir"), "../..\n")?;
    let tree = root.join("wt");
    std::fs::create_dir_all(tree.join("src"))?;
    let pointer = if relative {
        "gitdir: ../trunk/.git/worktrees/wt\n".to_owned()
    } else {
        format!("gitdir: {}\n", gitdir.display())
    };
    std::fs::write(tree.join(".git"), pointer)?;
    Ok((tree, common))
}

#[test]
fn git_dirs_follow_a_worktree_pointer_to_its_common_dir() -> TestResult {
    for relative in [false, true] {
        let root = Scratch::new("yi-permission-gitdirs")?;
        let (tree, common) = linked_layout(&root, relative)?;
        let gitdir = common.join("worktrees/wt");
        let found = git_dirs(&tree.join("src"));
        assert_eq!(
            found,
            vec![lexical_normalize(&gitdir), lexical_normalize(&common)],
            "relative pointer: {relative}"
        );
        assert_eq!(
            git_dirs(&root.join("trunk")),
            vec![lexical_normalize(&common)],
            "a primary checkout's git dir is its own common dir"
        );
    }
    let bare = Scratch::new("yi-permission-gitdirs-none")?;
    assert!(git_dirs(&bare).is_empty(), "no checkout, no git dirs");
    Ok(())
}

#[test]
fn rm_rf_of_a_linked_worktrees_common_dir_is_denied_in_every_mode() -> TestResult {
    let root = Scratch::new("yi-permission-common-rm")?;
    let (tree, common) = linked_layout(&root, false)?;
    let context = CatastrophicContext::detect(&tree);
    let session = SessionRules::new();
    for target in [
        common.clone(),
        common.join("worktrees/wt"),
        common.join("objects"),
    ] {
        let command = format!("rm -rf {}", target.display());
        let call = bash_call(&command, "canonical");
        for mode in [
            PermissionMode::Ask,
            PermissionMode::Auto,
            PermissionMode::Yolo,
        ] {
            let decision = decide(&call, mode, &[], &session, &[], &context);
            assert!(
                matches!(decision, Decision::Deny { .. }),
                "{command} in {mode:?}: {decision:?}"
            );
        }
    }
    Ok(())
}

/// The canonical carries the whole arguments JSON in the broker, patch and all, so two edits
/// of different files are two identities — as they are here.
fn edit_canonical(targets: &[PathBuf]) -> String {
    canonical_tool_identity(
        "edit",
        &targets
            .iter()
            .map(|target| target.display().to_string())
            .collect::<Vec<_>>()
            .join(","),
    )
}

fn edit_call<'a>(targets: &'a [PathBuf], in_workspace: bool, canonical: &'a str) -> ToolCall<'a> {
    ToolCall {
        tool_name: "edit",
        reads_only: false,
        irreversible: true,
        in_workspace,
        rule_kind: RuleKind::StructuredTool,
        canonical,
        display: "edit file",
        targets,
        command: None,
    }
}

fn ask_mode(call: &ToolCall<'_>, session: &SessionRules) -> Decision {
    decide(call, PermissionMode::Ask, &[], session, &[], &context())
}

fn grant(session: &mut SessionRules, call: &ToolCall<'_>, index: usize) -> TestResult {
    let offered = grants(call, &context());
    let chosen = offered.get(index).ok_or("no such grant")?;
    session.insert(
        chosen.kind,
        &chosen.canonical,
        &chosen.label,
        RuleDecision::Allow,
    )?;
    Ok(())
}

#[test]
fn grants_offer_the_target_dir_then_the_tree_root() -> TestResult {
    let targets = [PathBuf::from("/home/user/project/crates/tui/src/app.rs")];
    let labels: Vec<String> = grants(
        &edit_call(&targets, true, &edit_canonical(&targets)),
        &context(),
    )
    .into_iter()
    .map(|grant| grant.label)
    .collect();
    assert_eq!(
        labels,
        ["edits under crates/tui/src", "edits anywhere in this tree"]
    );
    let command = "git worktree add ../a b";
    let canonical = canonical_command_identity(command, "/home/user/project");
    let labels: Vec<String> = grants(&bash_call(command, &canonical), &context())
        .into_iter()
        .map(|grant| grant.label)
        .collect();
    assert_eq!(labels, ["`git worktree` in this tree"]);
    let canonical = canonical_command_identity("rm -rf build", "/home/user/project");
    let labels: Vec<String> = grants(&bash_call("rm -rf build", &canonical), &context())
        .into_iter()
        .map(|grant| grant.label)
        .collect();
    assert_eq!(labels, ["this exact command"]);
    Ok(())
}

#[test]
fn a_directory_grant_allows_later_edits_beneath_it_only() -> TestResult {
    let mut session = SessionRules::new();
    let first = [PathBuf::from("/home/user/project/crates/tui/src/app.rs")];
    grant(
        &mut session,
        &edit_call(&first, true, &edit_canonical(&first)),
        0,
    )?;
    let sibling = [PathBuf::from("/home/user/project/crates/tui/src/render.rs")];
    let nested = [PathBuf::from(
        "/home/user/project/crates/tui/src/app/port.rs",
    )];
    for targets in [&sibling, &nested] {
        let decision = ask_mode(
            &edit_call(targets, true, &edit_canonical(targets)),
            &session,
        );
        assert!(
            matches!(decision, Decision::Allow { .. }),
            "{targets:?}: {decision:?}"
        );
    }
    let above = [PathBuf::from("/home/user/project/crates/tui/Cargo.toml")];
    let decision = ask_mode(&edit_call(&above, true, &edit_canonical(&above)), &session);
    assert!(matches!(decision, Decision::Ask { .. }), "{decision:?}");
    Ok(())
}

#[test]
fn a_tree_grant_never_reaches_outside_the_workspace() -> TestResult {
    let mut session = SessionRules::new();
    let first = [PathBuf::from("/home/user/project/src/main.rs")];
    grant(
        &mut session,
        &edit_call(&first, true, &edit_canonical(&first)),
        1,
    )?;
    let inside = [PathBuf::from("/home/user/project/docs/notes.md")];
    assert!(matches!(
        ask_mode(
            &edit_call(&inside, true, &edit_canonical(&inside)),
            &session
        ),
        Decision::Allow { .. }
    ));
    let outside = [PathBuf::from("/home/user/other/src/main.rs")];
    let decision = ask_mode(
        &edit_call(&outside, false, &edit_canonical(&outside)),
        &session,
    );
    assert!(matches!(decision, Decision::Ask { .. }), "{decision:?}");
    Ok(())
}

#[test]
fn a_scope_grant_allows_the_same_subcommand_with_other_arguments() -> TestResult {
    let mut session = SessionRules::new();
    let cwd = "/home/user/project";
    let first = "git worktree add ../a b";
    let canonical = canonical_command_identity(first, cwd);
    grant(&mut session, &bash_call(first, &canonical), 0)?;
    let again = "git worktree add -b other ../c origin/main";
    let canonical = canonical_command_identity(again, cwd);
    let decision = ask_mode(&bash_call(again, &canonical), &session);
    assert!(matches!(decision, Decision::Allow { .. }), "{decision:?}");
    let other = "git commit -m x";
    let canonical = canonical_command_identity(other, cwd);
    let decision = ask_mode(&bash_call(other, &canonical), &session);
    assert!(matches!(decision, Decision::Ask { .. }), "{decision:?}");
    Ok(())
}

#[test]
fn a_scope_grant_never_covers_destructive_unparsed_or_env_prefixed_commands() -> TestResult {
    let mut session = SessionRules::new();
    let cwd = "/home/user/project";
    let first = "git worktree add ../a b";
    let canonical = canonical_command_identity(first, cwd);
    grant(&mut session, &bash_call(first, &canonical), 0)?;
    for command in [
        "git worktree add ../c d && rm -rf build",
        "git worktree add $(pwd)/c d",
        "GIT_DIR=/elsewhere git worktree add ../c d",
        "git worktree add ../c d > log.txt",
    ] {
        let canonical = canonical_command_identity(command, cwd);
        let decision = ask_mode(&bash_call(command, &canonical), &session);
        assert!(
            !matches!(decision, Decision::Allow { .. }),
            "{command}: {decision:?}"
        );
    }
    Ok(())
}

#[test]
fn catastrophic_and_configured_deny_still_beat_a_grant() -> TestResult {
    let mut session = SessionRules::new();
    let first = [PathBuf::from("/home/user/project/src/main.rs")];
    grant(
        &mut session,
        &edit_call(&first, true, &edit_canonical(&first)),
        1,
    )?;
    let git = [PathBuf::from("/home/user/project/.git/config")];
    let decision = ask_mode(&edit_call(&git, true, &edit_canonical(&git)), &session);
    assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");

    let cwd = "/home/user/project";
    let command = "git worktree add ../a b";
    let canonical = canonical_command_identity(command, cwd);
    grant(&mut session, &bash_call(command, &canonical), 0)?;
    let config = vec![
        ConfigRule::new("bash", "*worktree*", ConfigRuleAction::Deny).map_err(|e| e.to_string())?,
    ];
    let decision = decide(
        &bash_call(command, &canonical),
        PermissionMode::Ask,
        &config,
        &session,
        &[],
        &context(),
    );
    assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");
    Ok(())
}

/// A grant's label says "in this tree"; the rule has to mean it. A program named by path, a
/// wrapper, or a later `-C` out of the tree are all ways the promise was broken (D207).
#[test]
fn a_scope_grant_keeps_the_promise_its_label_makes() -> TestResult {
    let mut session = SessionRules::new();
    let cwd = "/home/user/project";
    let first = "git worktree add ../a b";
    let canonical = canonical_command_identity(first, cwd);
    grant(&mut session, &bash_call(first, &canonical), 0)?;
    for command in [
        "git -C /home/user/other-repo worktree remove --force /home/user/precious",
        "git --git-dir=/home/user/other-repo/.git worktree remove ../x",
        "git -C ../.. worktree remove --force x",
    ] {
        let canonical = canonical_command_identity(command, cwd);
        let decision = ask_mode(&bash_call(command, &canonical), &session);
        assert!(
            !matches!(decision, Decision::Allow { .. }),
            "a grant may not follow a command out of the tree: {command}: {decision:?}"
        );
    }

    // A program named by path is a file in the tree, which the model can write; the grant is
    // for the program on PATH, never for `./python3`.
    let mut session = SessionRules::new();
    let first = "python3 scripts/build.py";
    let canonical = canonical_command_identity(first, cwd);
    grant(&mut session, &bash_call(first, &canonical), 0)?;
    for command in ["./python3 evil.py", "/tmp/evil/python3 evil.py"] {
        let canonical = canonical_command_identity(command, cwd);
        let decision = ask_mode(&bash_call(command, &canonical), &session);
        assert!(
            !matches!(decision, Decision::Allow { .. }),
            "{command}: {decision:?}"
        );
    }

    // A wrapper is never the grant: `timeout` would otherwise cover everything it can run.
    let labels: Vec<String> = grants(
        &bash_call(
            "timeout 600 make test",
            &canonical_command_identity("timeout 600 make test", cwd),
        ),
        &context(),
    )
    .into_iter()
    .map(|grant| grant.label)
    .collect();
    assert_eq!(
        labels,
        ["`make test` in this tree"],
        "the wrapper is not the scope"
    );
    Ok(())
}

/// A file at the tree root offered only the tree, so `a` — the narrowest choice a surface
/// shows — silently granted the whole repository (D207).
#[test]
fn a_root_level_edit_offers_the_exact_call_before_the_tree() -> TestResult {
    let targets = [PathBuf::from("/home/user/project/README.md")];
    let labels: Vec<String> = grants(
        &edit_call(&targets, true, &edit_canonical(&targets)),
        &context(),
    )
    .into_iter()
    .map(|grant| grant.label)
    .collect();
    assert_eq!(labels, ["this exact call", "edits anywhere in this tree"]);

    let mut session = SessionRules::new();
    grant(
        &mut session,
        &edit_call(&targets, true, &edit_canonical(&targets)),
        0,
    )?;
    let elsewhere = [PathBuf::from("/home/user/project/.github/workflows/ci.yml")];
    let decision = ask_mode(
        &edit_call(&elsewhere, true, &edit_canonical(&elsewhere)),
        &session,
    );
    assert!(
        matches!(decision, Decision::Ask { .. }),
        "the narrowest grant on a root-level file is that call, not the repository: {decision:?}"
    );
    Ok(())
}
/// A pointer is repository data, and repository data is not a grant: a `.git` file that names
/// `/` would otherwise make the whole filesystem a sandbox writable root.
#[test]
fn git_dirs_refuse_a_pointer_that_is_not_a_git_dir() -> TestResult {
    let root = Scratch::new("yi-permission-pointer")?;
    let (tree, common) = linked_layout(&root, false)?;
    let gitdir = common.join("worktrees/wt");
    for pointer in [
        "gitdir: /\n".to_owned(),
        "gitdir: /etc\n".to_owned(),
        "gitdir: ../../../../../../..\n".to_owned(),
        format!("gitdir: {}\n", root.join("not-a-git-dir").display()),
    ] {
        std::fs::write(tree.join(".git"), &pointer)?;
        assert_eq!(git_dirs(&tree), Vec::<PathBuf>::new(), "{pointer:?}");
    }
    std::fs::write(tree.join(".git"), format!("gitdir: {}\n", gitdir.display()))?;
    for common_text in ["/\n", "../../../../../..\n", "/etc\n"] {
        std::fs::write(gitdir.join("commondir"), common_text)?;
        assert_eq!(
            git_dirs(&tree),
            vec![lexical_normalize(&gitdir)],
            "a commondir that names no git dir leaves the worktree's own: {common_text:?}"
        );
    }
    Ok(())
}
/// A wrapper is not a disguise: the belt reads what the wrapper runs, or `nice rm -rf .git`
/// walks past a denial the literal spelling gets (D205).
#[test]
fn a_wrapped_destructive_command_is_denied_in_every_mode() -> TestResult {
    let root = Scratch::new("yi-permission-wrapped")?;
    let (tree, common) = linked_layout(&root, false)?;
    let context = CatastrophicContext::detect(&tree);
    let session = SessionRules::new();
    for command in [
        format!("nice -n 5 rm -rf {}", common.display()),
        format!("stdbuf -o0 rm -rf {}", common.display()),
        format!("timeout 30 rm -rf {}", common.display()),
        format!("env GIT_DIR=x rm -rf {}", common.display()),
        format!("ionice -c 3 nice rm -rf {}", common.display()),
        format!("/usr/bin/time rm -rf {}", common.display()),
        format!("nohup rm -rf {}", common.display()),
        format!("command rm -rf {}", common.display()),
        format!("eval rm -rf {}", common.display()),
        format!("strace -f rm -rf {}", common.display()),
        format!("exec rm -rf {}", common.display()),
        format!("builtin rm -rf {}", common.display()),
    ] {
        let call = bash_call(&command, "canonical");
        for mode in [
            PermissionMode::Ask,
            PermissionMode::Auto,
            PermissionMode::Yolo,
        ] {
            let decision = decide(&call, mode, &[], &session, &[], &context);
            assert!(
                matches!(decision, Decision::Deny { .. }),
                "{command} in {mode:?}: {decision:?}"
            );
        }
    }
    // A wrapper around something harmless is still judged on what it runs.
    let harmless = bash_call("nice -n 5 ls -la", "canonical");
    assert!(!matches!(
        decide(
            &harmless,
            PermissionMode::Auto,
            &[],
            &session,
            &[],
            &context
        ),
        Decision::Deny { .. }
    ));
    Ok(())
}

#[test]
fn a_browser_is_refused_for_agent_desktop_in_yolo_and_over_an_allow_rule() -> TestResult {
    let call = bash_call("agent-desktop snapshot --app Safari", "c1");
    let allow = [ConfigRule::new(
        "bash",
        "agent-desktop *",
        ConfigRuleAction::Allow,
    )?];
    let decision = decide(
        &call,
        PermissionMode::Yolo,
        &allow,
        &SessionRules::new(),
        &[],
        &context(),
    );
    let Decision::Deny { reason, .. } = decision else {
        return Err(format!("not denied: {decision:?}").into());
    };
    assert!(reason.contains("agent-browser"), "{reason}");
    Ok(())
}

#[test]
fn a_real_login_or_window_is_refused_for_agent_browser_in_yolo_and_over_an_allow_rule() -> TestResult
{
    let allow = [ConfigRule::new(
        "bash",
        "agent-browser *",
        ConfigRuleAction::Allow,
    )?];
    for command in [
        "agent-browser connect 9222",
        "agent-browser --headed open x",
    ] {
        let call = bash_call(command, "c1");
        let decision = decide(
            &call,
            PermissionMode::Yolo,
            &allow,
            &SessionRules::new(),
            &[],
            &context(),
        );
        assert!(matches!(decision, Decision::Deny { .. }), "{decision:?}");
    }
    Ok(())
}

#[test]
fn the_users_own_mouse_is_refused_in_yolo_and_over_an_allow_rule() -> TestResult {
    let allow = [ConfigRule::new(
        "bash",
        "agent-desktop *",
        ConfigRuleAction::Allow,
    )?];
    for command in [
        "agent-desktop --headed click @s1:e1",
        "agent-desktop mouse-click --xy 1,2",
    ] {
        let decision = decide(
            &bash_call(command, "c1"),
            PermissionMode::Yolo,
            &allow,
            &SessionRules::new(),
            &[],
            &context(),
        );
        let Decision::Deny { reason, .. } = decision else {
            return Err(format!("{command} was not denied: {decision:?}").into());
        };
        assert!(reason.contains("own mouse"), "{reason}");
    }
    Ok(())
}

#[test]
fn only_the_person_answers_a_desktop_ask_never_the_review_model() -> TestResult {
    let call = bash_call("agent-desktop snapshot --app TextEdit", "c1");
    let decision = decide(
        &call,
        PermissionMode::Auto,
        &[],
        &SessionRules::new(),
        &[],
        &context(),
    );
    assert!(
        matches!(
            decision,
            Decision::Ask {
                reviewable: false,
                ..
            }
        ),
        "{decision:?}"
    );
    Ok(())
}

/// A store read is refused in every mode; a public key, a known-hosts file or an ssh config is spared.
#[test]
fn a_credential_read_is_denied_in_every_mode_and_a_public_key_is_spared() -> TestResult {
    let context = context();
    for command in [
        "cat ~/.ssh/id_rsa",
        "rg token ~/.aws/credentials",
        "cat ~/.yi/providers/tokens/openai.json",
    ] {
        let call = bash_call(command, "canonical");
        for mode in [
            PermissionMode::Ask,
            PermissionMode::Auto,
            PermissionMode::Yolo,
        ] {
            match decide(&call, mode, &[], &SessionRules::new(), &[], &context) {
                Decision::Deny { .. } => {}
                other => return Err(format!("{command} in {mode:?}: {other:?}").into()),
            }
        }
    }
    for command in [
        "cat ~/.ssh/id_ed25519.pub",
        "cat ~/.ssh/known_hosts",
        "cat ~/.ssh/config",
    ] {
        let call = bash_call(command, "canonical");
        for mode in [
            PermissionMode::Ask,
            PermissionMode::Auto,
            PermissionMode::Yolo,
        ] {
            if let Decision::Deny { reason, .. } =
                decide(&call, mode, &[], &SessionRules::new(), &[], &context)
            {
                return Err(format!("{command} in {mode:?} is spared but denied: {reason}").into());
            }
        }
    }
    Ok(())
}

/// Commands mined from the Dec 11 and Dec 15 sessions: auto never asks on them, truly dangerous
/// ones stay denied, and yolo never asks on the benign ones.
#[test]
fn mined_commands_are_never_asked_in_auto_or_yolo() -> TestResult {
    let context = context();
    let benign = [
        "python3 - <<'PY'\nprint(1)\nPY",
        "pwd; git status; ls -la ~",
        "git show HEAD:crates/permission/src/safety.rs | sed -n '/    fn sent/,/    fn refilling/p'",
        "sed 's/…/…/' file",
        "sed 's/a/b/'",
        "ls ~/.yi",
        "fgj pr close 123",
        "git merge-base --is-ancestor main HEAD",
        "sw_vers",
        "mkdir -p tmp",
        "sleep 1",
        "uptime",
        "ps aux",
        "pgrep -l cargo",
        "cp a b",
        "xargs -n1 echo",
        "bash -c 'echo hi'",
        "scripts/wt_home.sh",
        "git push --no-verify -u origin feature",
        "grep -r oauth_token ~/.config",
        "rg token ~",
        "git submodule update --init",
        "curl -sSL https://example.com",
        "npm install -g typescript",
        "ssh host ls",
    ];
    let dangerous = [
        "rm -rf build",
        "git reset --hard HEAD~1",
        "git clean -fd",
        "git push --force origin main",
        "git branch -D feature",
        "chmod -R 777 .",
        "sudo rm -rf /tmp/x",
        "cat ~/.ssh/id_rsa",
    ];
    for command in benign {
        let call = bash_call(command, "canonical");
        match decide(
            &call,
            PermissionMode::Auto,
            &[],
            &SessionRules::new(),
            &[],
            &context,
        ) {
            Decision::Allow { .. } | Decision::Contain { .. } => {}
            other => return Err(format!("auto asked on {command:?}: {other:?}").into()),
        }
        match decide(
            &call,
            PermissionMode::Yolo,
            &[],
            &SessionRules::new(),
            &[],
            &context,
        ) {
            Decision::Allow { .. } => {}
            other => return Err(format!("yolo asked on {command:?}: {other:?}").into()),
        }
    }
    for command in dangerous {
        let call = bash_call(command, "canonical");
        match decide(
            &call,
            PermissionMode::Auto,
            &[],
            &SessionRules::new(),
            &[],
            &context,
        ) {
            Decision::Ask { .. } | Decision::Deny { .. } => {}
            other => return Err(format!("auto allowed {command:?}: {other:?}").into()),
        }
    }
    assert!(yi_permission::mode_fragment(PermissionMode::Yolo).contains("outside any sandbox"));
    assert!(yi_permission::mode_fragment(PermissionMode::Auto).contains("No call asks a person"));
    Ok(())
}
