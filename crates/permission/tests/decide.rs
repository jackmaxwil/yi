#![allow(dead_code)]

use std::error::Error;
use std::path::PathBuf;

use yi_permission::{
    CatastrophicContext, ConfigRule, ConfigRuleAction, Decision, PermissionMode, SessionRules,
    ToolCall, canonical_command_identity, canonical_tool_identity, command_reads_above_store,
    command_reads_alias, command_reads_credentials, decide, git_dirs, grants, is_catastrophic,
    lexical_normalize,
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

#[test]
fn network_policy_and_auto_public_rules_match_the_design() -> TestResult {
    let context = context();
    assert_eq!(
        yi_permission::network_policy(PermissionMode::Yolo).as_str(),
        "open"
    );
    assert_eq!(
        yi_permission::network_policy(PermissionMode::Auto).as_str(),
        "public"
    );
    assert_eq!(
        yi_permission::network_policy(PermissionMode::Ask).as_str(),
        "off"
    );
    assert!(
        yi_permission::mode_fragment(PermissionMode::Auto)
            .contains("Public network destinations are allowed")
    );
    let auto = |command: &str| {
        let call = bash_call(command, "canonical");
        decide(
            &call,
            PermissionMode::Auto,
            &[],
            &SessionRules::new(),
            &[],
            &context,
        )
    };
    for command in [
        "curl -sS https://example.com",
        "ssh example.com ls",
        "curl -sS https://example.com | head -3",
    ] {
        match auto(command) {
            Decision::Allow { .. } | Decision::Contain { .. } => {}
            other => return Err(format!("auto refused public {command:?}: {other:?}").into()),
        }
    }
    for command in [
        "curl http://192.0.2.1/secret",
        "curl http://169.254.169.254/latest/meta-data",
        "ssh host.local",
        "curl http://[fe80::1]/",
        "curl http://localhost:3000/",
    ] {
        match auto(command) {
            Decision::Deny { reason, .. } if reason.contains("non-public") => {}
            other => {
                return Err(format!("auto did not refuse private {command:?}: {other:?}").into());
            }
        }
    }
    for command in [
        "curl http://192.0.2.1/secret",
        "curl http://169.254.169.254/",
        "ssh host.local",
    ] {
        let call = bash_call(command, "canonical");
        match decide(
            &call,
            PermissionMode::Yolo,
            &[],
            &SessionRules::new(),
            &[],
            &context,
        ) {
            Decision::Allow { .. } => {}
            other => return Err(format!("yolo refused {command:?}: {other:?}").into()),
        }
    }
    Ok(())
}
